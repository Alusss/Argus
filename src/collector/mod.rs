//! Metric collection from /proc and /sys.

pub mod cpu;
pub mod disk;
pub mod memory;
pub mod net;
pub mod system;

use std::collections::{BTreeMap, HashMap};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

use crate::config::Config;
use crate::sample::{IfaceKind, Sample};

use self::cpu::CpuTimes;
use self::disk::DiskCounters;
use self::net::NetCounters;

pub struct Collector {
    cfg: Config,
    prev_cpu: Option<(CpuTimes, u32)>,
    prev_disks: HashMap<String, DiskCounters>,
    prev_net: BTreeMap<String, NetCounters>,
    kinds: HashMap<String, IfaceKind>,
    last_classify: Instant,
    last_sample: Option<Instant>,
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
        }
    }

    /// Read counters once so the next sample can compute rates.
    pub fn baseline(&mut self) -> Result<()> {
        let (times, cores) = cpu::read_cpu().context("read /proc/stat")?;
        self.prev_cpu = Some((times, cores));
        self.prev_disks = disk::read_diskstats(&self.cfg.collect);
        self.prev_net = net::read_net_dev(&self.cfg.collect.interface_exclude);
        self.last_sample = Some(Instant::now());
        Ok(())
    }

    pub fn interval_secs(&self) -> u64 {
        self.cfg.storage.sample_interval_secs
    }

    /// Collect one sample. `baseline()` should be called first; otherwise the
    /// first sample contains counters but zero rates.
    pub fn collect(&mut self) -> Result<Sample> {
        let now = Instant::now();
        let interval_ms = self
            .last_sample
            .map(|t| now.duration_since(t).as_millis().max(1) as u64)
            .unwrap_or(self.cfg.storage.sample_interval_secs * 1000);

        let (times, cores) = cpu::read_cpu().context("read /proc/stat")?;
        let cpu_sample = match self.prev_cpu {
            Some((prev, _)) => times.percentages(&prev, cores),
            None => crate::sample::CpuSample {
                cores,
                ..Default::default()
            },
        };
        self.prev_cpu = Some((times, cores));

        let mem = memory::read_meminfo().context("read /proc/meminfo")?;
        let load = system::read_loadavg();
        let uptime_secs = system::read_uptime();

        let pressure = if self.cfg.collect.pressure {
            memory::read_pressure()
        } else {
            None
        };
        let disks = disk::read_disk_usage(&self.cfg.collect);
        let curr_disks = disk::read_diskstats(&self.cfg.collect);
        let disk_io = if self.cfg.collect.disk_io {
            disk::disk_io_from(&self.prev_disks, &curr_disks, interval_ms)
        } else {
            Vec::new()
        };
        self.prev_disks = curr_disks;

        if self.last_classify.elapsed().as_secs() >= 300 {
            self.kinds = net::classify_interfaces(&self.cfg.network);
            self.last_classify = Instant::now();
        }
        let curr_net = net::read_net_dev(&self.cfg.collect.interface_exclude);
        let (nets, net_totals) = net::net_from(&self.prev_net, &curr_net, interval_ms, &self.kinds);
        self.prev_net = curr_net;

        let sockstat = if self.cfg.collect.network_connections {
            memory::read_sockstat()
        } else {
            None
        };
        let procs = if self.cfg.collect.processes {
            system::read_proc_sample()
        } else {
            None
        };
        let fds = if self.cfg.collect.file_descriptors {
            memory::read_file_nr()
        } else {
            None
        };
        let entropy = if self.cfg.collect.entropy {
            memory::read_entropy()
        } else {
            None
        };
        let conntrack = if self.cfg.collect.conntrack {
            memory::read_conntrack()
        } else {
            None
        };
        let temp_max_c = if self.cfg.collect.temperature {
            system::read_temp_max()
        } else {
            None
        };

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.last_sample = Some(now);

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
