//! Metric collection from /proc and /sys.

pub mod cpu;
pub mod disk;
pub mod memory;
pub mod net;
pub mod system;

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use crate::config::Config;
use crate::sample::{
    ConntrackSample, DiskUsage, FdSample, IfaceKind, ProcSample, Sample, Sockstat,
};

use self::cpu::CpuTimes;
use self::disk::DiskCounters;
use self::net::NetCounters;

/// Interface kind classification reads only static config, but re-running it
/// every tick is wasteful. Five minutes matches the network settings change
/// cadence while keeping hot-plug detection responsive.
const INTERFACE_CLASSIFY_SECS: u64 = 300;

/// Last values of slow metrics, reused until their next refresh is due.
#[derive(Default)]
struct CachedMetrics {
    disks: Vec<DiskUsage>,
    sockstat: Option<Sockstat>,
    procs: Option<ProcSample>,
    fds: Option<FdSample>,
    entropy: Option<u32>,
    conntrack: Option<ConntrackSample>,
    temp_max_c: Option<f32>,
}

pub struct Collector {
    cfg: Config,
    prev_cpu: Option<(CpuTimes, Vec<CpuTimes>)>,
    prev_disks: HashMap<String, DiskCounters>,
    prev_net: BTreeMap<String, NetCounters>,
    kinds: HashMap<String, IfaceKind>,
    last_classify: Instant,
    last_sample: Option<SystemTime>,
    cache: CachedMetrics,
    last_disk_usage: Option<Instant>,
    last_connections: Option<Instant>,
    last_processes: Option<Instant>,
    last_health: Option<Instant>,
    last_temperature: Option<Instant>,
}

fn due(last: Option<Instant>, now: Instant, interval_secs: u64) -> bool {
    match last {
        None => true,
        Some(t) => now.saturating_duration_since(t) >= Duration::from_secs(interval_secs.max(1)),
    }
}

impl Collector {
    pub fn new(cfg: Config) -> Self {
        let kinds = net::classify_interfaces(&cfg.network);
        Self {
            cfg,
            prev_cpu: None,
            prev_disks: HashMap::new(),
            prev_net: BTreeMap::new(),
            kinds,
            last_classify: Instant::now(),
            last_sample: None,
            cache: CachedMetrics::default(),
            last_disk_usage: None,
            last_connections: None,
            last_processes: None,
            last_health: None,
            last_temperature: None,
        }
    }

    /// Read counters once so the next sample can compute rates.
    pub fn baseline(&mut self) -> Result<()> {
        let (times, cores) = cpu::read_cpu().context("read /proc/stat")?;
        self.prev_cpu = Some((times, cores));
        self.prev_disks = disk::read_diskstats(&self.cfg.collect);
        self.prev_net = net::read_net_dev(&self.cfg.collect.interface_exclude);
        self.last_sample = Some(SystemTime::now());
        Ok(())
    }

    pub fn interval_secs(&self) -> u64 {
        self.cfg.storage.sample_interval_secs
    }

    /// Collect one sample. `baseline()` should be called first; otherwise the
    /// first sample contains counters but zero rates.
    pub fn collect(&mut self) -> Result<Sample> {
        let now = Instant::now();
        let now_wall = SystemTime::now();
        // Rates must use the same clock as the counter window. A wall-clock
        // gap longer than the scheduler tick means the process or VM was
        // paused; using the monotonic delta there would overstate throughput
        // (counters kept moving while CLOCK_MONOTONIC did not).
        let interval_ms = self
            .last_sample
            .and_then(|t| now_wall.duration_since(t).ok())
            .map(|d| d.as_millis().max(1) as u64)
            .unwrap_or(self.cfg.storage.sample_interval_secs * 1000);

        let (times, core_times) = cpu::read_cpu().context("read /proc/stat")?;
        let cores = core_times.len().max(1) as u32;
        let cpu_sample = match &self.prev_cpu {
            Some((prev, prev_cores)) => {
                let mut sample = times.percentages(prev, cores);
                sample.core_usage = core_times
                    .iter()
                    .zip(prev_cores.iter())
                    .map(|(curr, prev)| curr.percentages(prev, 1).usage_pct)
                    .collect();
                sample
            }
            None => crate::sample::CpuSample {
                cores,
                core_usage: Vec::new(),
                ..Default::default()
            },
        };
        self.prev_cpu = Some((times, core_times));

        let mem = memory::read_meminfo().context("read /proc/meminfo")?;
        let load = system::read_loadavg();
        let uptime_secs = system::read_uptime();

        let pressure = if self.cfg.collect.pressure {
            memory::read_pressure()
        } else {
            None
        };

        let storage = &self.cfg.storage;
        let granularity = &storage.granularity;
        if due(
            self.last_disk_usage,
            now,
            storage.effective_secs(granularity.disk_usage_secs),
        ) {
            self.cache.disks = disk::read_disk_usage(&self.cfg.collect);
            self.last_disk_usage = Some(now);
        }
        let disks = self.cache.disks.clone();

        let curr_disks = disk::read_diskstats(&self.cfg.collect);
        let disk_io = if self.cfg.collect.disk_io {
            disk::disk_io_from(&self.prev_disks, &curr_disks, interval_ms)
        } else {
            Vec::new()
        };
        self.prev_disks = curr_disks;

        if self.last_classify.elapsed().as_secs() >= INTERFACE_CLASSIFY_SECS {
            self.kinds = net::classify_interfaces(&self.cfg.network);
            self.last_classify = Instant::now();
        }
        let curr_net = net::read_net_dev(&self.cfg.collect.interface_exclude);
        let (nets, net_totals) = net::net_from(&self.prev_net, &curr_net, interval_ms, &self.kinds);
        self.prev_net = curr_net;

        if due(
            self.last_connections,
            now,
            storage.effective_secs(granularity.connections_secs),
        ) {
            self.cache.sockstat = if self.cfg.collect.network_connections {
                memory::read_sockstat()
            } else {
                None
            };
            self.last_connections = Some(now);
        }
        let sockstat = self.cache.sockstat.clone();

        if due(
            self.last_processes,
            now,
            storage.effective_secs(granularity.processes_secs),
        ) {
            self.cache.procs = if self.cfg.collect.processes {
                system::read_proc_sample()
            } else {
                None
            };
            self.last_processes = Some(now);
        }
        let procs = self.cache.procs.clone();

        if due(
            self.last_health,
            now,
            storage.effective_secs(granularity.health_secs),
        ) {
            self.cache.fds = if self.cfg.collect.file_descriptors {
                memory::read_file_nr()
            } else {
                None
            };
            self.cache.entropy = if self.cfg.collect.entropy {
                memory::read_entropy()
            } else {
                None
            };
            self.cache.conntrack = if self.cfg.collect.conntrack {
                memory::read_conntrack()
            } else {
                None
            };
            self.last_health = Some(now);
        }
        let fds = self.cache.fds.clone();
        let entropy = self.cache.entropy;
        let conntrack = self.cache.conntrack.clone();

        if due(
            self.last_temperature,
            now,
            storage.effective_secs(granularity.temperature_secs),
        ) {
            self.cache.temp_max_c = if self.cfg.collect.temperature {
                system::read_temp_max()
            } else {
                None
            };
            self.last_temperature = Some(now);
        }
        let temp_max_c = self.cache.temp_max_c;

        let ts = now_wall
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.last_sample = Some(now_wall);

        Ok(Sample {
            ts,
            interval_ms,
            uptime_secs,
            cpu: cpu_sample,
            load,
            mem,
            pressure,
            disks,
            disk_io,
            nets,
            net_totals,
            sockstat,
            procs,
            fds,
            entropy,
            conntrack,
            temp_max_c,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_metrics_are_refreshed_on_their_own_cadence() {
        let now = Instant::now();
        assert!(due(None, now, 60));
        assert!(!due(Some(now), now, 60));
        assert!(!due(Some(now - Duration::from_secs(29)), now, 30));
        assert!(due(Some(now - Duration::from_secs(30)), now, 30));
    }

    #[test]
    fn granularity_never_runs_faster_than_the_base_tick() {
        let cfg = Config::default();
        assert_eq!(cfg.storage.effective_secs(0), 10);
        assert_eq!(cfg.storage.effective_secs(5), 10);
        assert_eq!(cfg.storage.effective_secs(60), 60);
    }
}
