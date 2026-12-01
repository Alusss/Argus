//! Compact daily summaries used by long-term reports.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, NaiveDate, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::sample::{IfaceKind, Sample};
use crate::util::midnight;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MetricSummary {
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub p95: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuBreakdown {
    pub user: f64,
    pub nice: f64,
    pub system: f64,
    pub iowait: f64,
    pub irq: f64,
    pub softirq: f64,
    pub steal: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoadSummary {
    pub avg1: f64,
    pub max1: f64,
    pub avg5: f64,
    pub avg15: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MountSummary {
    pub mount: String,
    pub device: String,
    pub fs: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    pub usage_avg: f64,
    pub usage_max: f64,
    pub usage_end: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskIoSummary {
    pub device: String,
    pub read_avg: f64,
    pub read_max: f64,
    pub write_avg: f64,
    pub write_max: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IfaceSummary {
    pub name: String,
    pub kind: IfaceKind,
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_peak: f64,
    pub tx_peak: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrafficSummary {
    pub rx_total: u64,
    pub tx_total: u64,
    pub rx_peak: f64,
    pub tx_peak: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlertMetric {
    pub warn_secs: u64,
    pub critical_secs: u64,
    pub peak: f64,
    pub peak_ts: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AlertSummary {
    pub cpu: AlertMetric,
    pub memory: AlertMetric,
    pub disk: AlertMetric,
    pub bandwidth: AlertMetric,
    pub temperature: AlertMetric,
}

impl AlertSummary {
    pub fn total_warn_secs(&self) -> u64 {
        self.cpu.warn_secs
            + self.memory.warn_secs
            + self.disk.warn_secs
            + self.bandwidth.warn_secs
            + self.temperature.warn_secs
    }

    pub fn total_critical_secs(&self) -> u64 {
        self.cpu.critical_secs
            + self.memory.critical_secs
            + self.disk.critical_secs
            + self.bandwidth.critical_secs
            + self.temperature.critical_secs
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PeakValue {
    pub value: f64,
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Peaks {
    pub cpu: PeakValue,
    pub memory: PeakValue,
    pub public_rx: PeakValue,
    pub public_tx: PeakValue,
    pub private_rx: PeakValue,
    pub private_tx: PeakValue,
    pub disk_usage: PeakValue,
    pub temperature: PeakValue,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HourlyPoint {
    pub hour: u8,
    pub cpu: Option<f64>,
    pub iowait: Option<f64>,
    pub mem: Option<f64>,
    pub load: Option<f64>,
    pub public_rx: Option<f64>,
    pub public_tx: Option<f64>,
    pub private_rx: Option<f64>,
    pub private_tx: Option<f64>,
    pub disk_read: Option<f64>,
    pub disk_write: Option<f64>,
    pub tcp: Option<f64>,
    pub procs: Option<f64>,
    pub temp: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DailySummary {
    pub version: u32,
    pub date: String,
    pub interval_secs: u64,
    #[serde(default)]
    pub cores: u32,
    #[serde(default)]
    pub mem_total_bytes: u64,
    pub samples: u64,
    pub expected_samples: u64,
    pub coverage_pct: f32,
    pub downtime_secs: u64,
    pub cpu: MetricSummary,
    pub cpu_breakdown: CpuBreakdown,
    pub mem: MetricSummary,
    pub swap: MetricSummary,
    pub load: LoadSummary,
    pub disk_usage: Vec<MountSummary>,
    pub disk_io: Vec<DiskIoSummary>,
    pub nets: Vec<IfaceSummary>,
    pub public: TrafficSummary,
    pub private: TrafficSummary,
    pub tcp: MetricSummary,
    pub procs: MetricSummary,
    pub temp: Option<MetricSummary>,
    pub alerts: AlertSummary,
    pub peaks: Peaks,
    pub hourly: Vec<HourlyPoint>,
}

impl DailySummary {
    pub fn empty(date: &str) -> Self {
        Self {
            version: 1,
            date: date.to_string(),
            ..Default::default()
        }
    }
}

#[derive(Default)]
struct Accumulator {
    values: Vec<f64>,
}

impl Accumulator {
    fn add(&mut self, value: f64) {
        if value.is_finite() {
            self.values.push(value);
        }
    }

    fn summary(&mut self) -> MetricSummary {
        if self.values.is_empty() {
            return MetricSummary::default();
        }
        self.values
            .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let n = self.values.len();
        let sum: f64 = self.values.iter().sum();
        let idx = ((n as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(n - 1);
        MetricSummary {
            avg: sum / n as f64,
            min: self.values[0],
            max: self.values[n - 1],
            p95: self.values[idx],
        }
    }
}

impl PeakValue {
    fn update(&mut self, value: f64, ts: i64) {
        if value > self.value || self.ts.is_none() {
            self.value = value;
            self.ts = Some(ts);
        }
    }

    fn finish(&self) -> PeakValue {
        self.clone()
    }
}

#[derive(Default)]
struct HourAccumulator {
    cpu: Accumulator,
    iowait: Accumulator,
    mem: Accumulator,
    load: Accumulator,
    public_rx: Accumulator,
    public_tx: Accumulator,
    private_rx: Accumulator,
    private_tx: Accumulator,
    disk_read: Accumulator,
    disk_write: Accumulator,
    tcp: Accumulator,
    procs: Accumulator,
    temp: Accumulator,
}

impl HourAccumulator {
    fn finish(&mut self, hour: u8) -> HourlyPoint {
        let one = |acc: &mut Accumulator| -> Option<f64> {
            let s = acc.summary();
            if acc.values.is_empty() {
                None
            } else {
                Some(s.avg)
            }
        };
        HourlyPoint {
            hour,
            cpu: one(&mut self.cpu),
            iowait: one(&mut self.iowait),
            mem: one(&mut self.mem),
            load: one(&mut self.load),
            public_rx: one(&mut self.public_rx),
            public_tx: one(&mut self.public_tx),
            private_rx: one(&mut self.private_rx),
            private_tx: one(&mut self.private_tx),
            disk_read: one(&mut self.disk_read),
            disk_write: one(&mut self.disk_write),
            tcp: one(&mut self.tcp),
            procs: one(&mut self.procs),
            temp: one(&mut self.temp),
        }
    }
}

#[derive(Default)]
struct IfaceAccumulator {
    kind: IfaceKind,
    rx_total: u64,
    tx_total: u64,
    rx_peak: f64,
    tx_peak: f64,
}

impl IfaceAccumulator {
    fn add(&mut self, iface: &crate::sample::NetIface, dt_secs: f64) {
        self.kind = iface.kind;
        self.rx_total = self
            .rx_total
            .saturating_add((iface.rx_bps * dt_secs).max(0.0) as u64);
        self.tx_total = self
            .tx_total
            .saturating_add((iface.tx_bps * dt_secs).max(0.0) as u64);
        self.rx_peak = self.rx_peak.max(iface.rx_bps);
        self.tx_peak = self.tx_peak.max(iface.tx_bps);
    }
}

#[derive(Default)]
struct MountAccumulator {
    latest: crate::sample::DiskUsage,
    usage: Accumulator,
}

fn alert_update(
    metric: &mut AlertMetric,
    value: f64,
    ts: i64,
    warn: f64,
    critical: f64,
    interval: u64,
) {
    if value > metric.peak || metric.peak_ts.is_none() {
        metric.peak = value;
        metric.peak_ts = Some(ts);
    }
    if value >= critical {
        metric.critical_secs = metric.critical_secs.saturating_add(interval);
    } else if value >= warn {
        metric.warn_secs = metric.warn_secs.saturating_add(interval);
    }
}

/// Build a daily summary from raw samples. Samples must belong to `date`.
pub fn summarize_day(cfg: &Config, date: NaiveDate, samples: &[Sample]) -> DailySummary {
    let tz = cfg.tz().unwrap_or(chrono_tz::Tz::UTC);
    let day_start = midnight(date, &tz);
    let day_end = midnight(date + chrono::Duration::days(1), &tz);
    let expected_secs = (day_end - day_start).num_seconds().max(1) as u64;
    summarize(cfg, date, samples, expected_secs, true)
}

/// Build a summary for an arbitrary window (an hour, a DST day, ...).
/// Samples must already be limited to the window.
pub fn summarize_window(
    cfg: &Config,
    date: NaiveDate,
    samples: &[Sample],
    expected_secs: u64,
) -> DailySummary {
    summarize(cfg, date, samples, expected_secs, false)
}

fn summarize(
    cfg: &Config,
    date: NaiveDate,
    samples: &[Sample],
    expected_secs: u64,
    include_hourly: bool,
) -> DailySummary {
    if samples.is_empty() {
        return DailySummary::empty(&date.to_string());
    }
    let tz = cfg.tz().unwrap_or(chrono_tz::Tz::UTC);
    let interval = samples
        .first()
        .map(|s| (s.interval_ms as f64 / 1000.0).round() as u64)
        .filter(|v| *v >= 1)
        .unwrap_or(cfg.storage.sample_interval_secs);
    let expected_secs = expected_secs.max(1);
    let expected_samples = (expected_secs / interval).max(1);
    let cores = samples.iter().map(|s| s.cpu.cores).max().unwrap_or(0);
    let mem_total_bytes = samples.iter().map(|s| s.mem.total_bytes).max().unwrap_or(0);

    let mut sorted: Vec<&Sample> = samples.iter().collect();
    sorted.sort_by_key(|s| s.ts);

    let mut cpu = Accumulator::default();
    let mut mem = Accumulator::default();
    let mut swap = Accumulator::default();
    let mut load1 = Accumulator::default();
    let mut load5 = Accumulator::default();
    let mut load15 = Accumulator::default();
    let mut tcp = Accumulator::default();
    let mut procs = Accumulator::default();
    let mut temp = Accumulator::default();
    let mut breakdown = CpuBreakdown::default();
    let mut disks: BTreeMap<String, (DiskIoSummary, Accumulator, Accumulator)> = BTreeMap::new();
    let mut mounts: BTreeMap<String, MountAccumulator> = BTreeMap::new();
    let mut ifaces: BTreeMap<String, IfaceAccumulator> = BTreeMap::new();
    let mut public = TrafficSummary::default();
    let mut private = TrafficSummary::default();
    let mut alerts = AlertSummary::default();
    let mut peaks = Peaks::default();
    let mut hours: Vec<HourAccumulator> = (0..24).map(|_| HourAccumulator::default()).collect();

    let mut cpu_count = 0u64;
    for sample in &sorted {
        let ts = sample.ts;
        let dt_secs = sample.interval_ms as f64 / 1000.0;

        cpu.add(sample.cpu.usage_pct as f64);
        mem.add(sample.mem_usage_pct());
        swap.add(sample.swap_usage_pct());
        load1.add(sample.load.load1 as f64);
        load5.add(sample.load.load5 as f64);
        load15.add(sample.load.load15 as f64);
        if let Some(s) = &sample.sockstat {
            tcp.add(s.tcp_inuse as f64);
        }
        if let Some(p) = &sample.procs {
            procs.add(p.total as f64);
        }
        if let Some(t) = sample.temp_max_c {
            temp.add(t as f64);
            peaks.temperature.update(t as f64, ts);
            alert_update(
                &mut alerts.temperature,
                t as f64,
                ts,
                cfg.alerts.temperature_warn_c,
                cfg.alerts.temperature_critical_c,
                interval,
            );
        }

        breakdown.user += sample.cpu.user_pct as f64;
        breakdown.nice += sample.cpu.nice_pct as f64;
        breakdown.system += sample.cpu.system_pct as f64;
        breakdown.iowait += sample.cpu.iowait_pct as f64;
        breakdown.irq += sample.cpu.irq_pct as f64;
        breakdown.softirq += sample.cpu.softirq_pct as f64;
        breakdown.steal += sample.cpu.steal_pct as f64;
        cpu_count += 1;

        peaks.cpu.update(sample.cpu.usage_pct as f64, ts);
        peaks.memory.update(sample.mem_usage_pct(), ts);
        alert_update(
            &mut alerts.cpu,
            sample.cpu.usage_pct as f64,
            ts,
            cfg.alerts.cpu_warn_pct,
            cfg.alerts.cpu_critical_pct,
            interval,
        );
        alert_update(
            &mut alerts.memory,
            sample.mem_usage_pct(),
            ts,
            cfg.alerts.memory_warn_pct,
            cfg.alerts.memory_critical_pct,
            interval,
        );
        let disk_max = sample.max_disk_usage_pct();
        peaks.disk_usage.update(disk_max, ts);
        alert_update(
            &mut alerts.disk,
            disk_max,
            ts,
            cfg.alerts.disk_warn_pct,
            cfg.alerts.disk_critical_pct,
            interval,
        );

        for disk in &sample.disks {
            let entry = mounts.entry(disk.mount.clone()).or_default();
            entry.latest = disk.clone();
            entry.usage.add(disk.usage_pct as f64);
        }

        let mut hour_disk_read = 0.0;
        let mut hour_disk_write = 0.0;
        for io in &sample.disk_io {
            let entry = disks.entry(io.device.clone()).or_insert_with(|| {
                (
                    DiskIoSummary {
                        device: io.device.clone(),
                        ..Default::default()
                    },
                    Accumulator::default(),
                    Accumulator::default(),
                )
            });
            entry.1.add(io.read_bps);
            entry.2.add(io.write_bps);
            hour_disk_read += io.read_bps;
            hour_disk_write += io.write_bps;
        }

        for iface in &sample.nets {
            let entry = ifaces
                .entry(iface.name.clone())
                .or_insert_with(|| IfaceAccumulator {
                    kind: iface.kind,
                    ..Default::default()
                });
            entry.add(iface, dt_secs);
        }

        peaks.public_rx.update(sample.net_totals.public_rx_bps, ts);
        peaks.public_tx.update(sample.net_totals.public_tx_bps, ts);
        peaks
            .private_rx
            .update(sample.net_totals.private_rx_bps, ts);
        peaks
            .private_tx
            .update(sample.net_totals.private_tx_bps, ts);
        if let Some(util) = sample.public_max_utilization(
            cfg.network.public_cap_up_bps(),
            cfg.network.public_cap_down_bps(),
        ) {
            alert_update(
                &mut alerts.bandwidth,
                util,
                ts,
                cfg.alerts.bandwidth_warn_pct,
                cfg.alerts.bandwidth_critical_pct,
                interval,
            );
        }

        if include_hourly {
            let hour = DateTime::<Utc>::from_timestamp(ts, 0)
                .map(|d| d.with_timezone(&tz).hour())
                .unwrap_or(0) as usize;
            let h = &mut hours[hour.min(23)];
            h.cpu.add(sample.cpu.usage_pct as f64);
            h.iowait.add(sample.cpu.iowait_pct as f64);
            h.mem.add(sample.mem_usage_pct());
            h.load.add(sample.load.load1 as f64);
            h.public_rx.add(sample.net_totals.public_rx_bps);
            h.public_tx.add(sample.net_totals.public_tx_bps);
            h.private_rx.add(sample.net_totals.private_rx_bps);
            h.private_tx.add(sample.net_totals.private_tx_bps);
            h.disk_read.add(hour_disk_read);
            h.disk_write.add(hour_disk_write);
            if let Some(s) = &sample.sockstat {
                h.tcp.add(s.tcp_inuse as f64);
            }
            if let Some(p) = &sample.procs {
                h.procs.add(p.total as f64);
            }
            if let Some(t) = sample.temp_max_c {
                h.temp.add(t as f64);
            }
        }
    }

    if cpu_count > 0 {
        breakdown.user /= cpu_count as f64;
        breakdown.nice /= cpu_count as f64;
        breakdown.system /= cpu_count as f64;
        breakdown.iowait /= cpu_count as f64;
        breakdown.irq /= cpu_count as f64;
        breakdown.softirq /= cpu_count as f64;
        breakdown.steal /= cpu_count as f64;
    }

    let mut mount_list = Vec::new();
    for (mount, mut entry) in mounts {
        let m = entry.usage.summary();
        mount_list.push(MountSummary {
            mount,
            device: entry.latest.device,
            fs: entry.latest.fs,
            total_bytes: entry.latest.total_bytes,
            used_bytes: entry.latest.used_bytes,
            avail_bytes: entry.latest.avail_bytes,
            usage_avg: m.avg,
            usage_max: m.max,
            usage_end: entry.latest.usage_pct as f64,
        });
    }

    let mut disk_list = Vec::new();
    for (_, (mut summary, mut read, mut write)) in disks {
        let r = read.summary();
        let w = write.summary();
        summary.read_avg = r.avg;
        summary.read_max = r.max;
        summary.write_avg = w.avg;
        summary.write_max = w.max;
        disk_list.push(summary);
    }

    let mut net_list = Vec::new();
    for (name, acc) in ifaces {
        let rx_total = acc.rx_total;
        let tx_total = acc.tx_total;
        if acc.kind == IfaceKind::Public {
            public.rx_total = public.rx_total.saturating_add(rx_total);
            public.tx_total = public.tx_total.saturating_add(tx_total);
            public.rx_peak = public.rx_peak.max(acc.rx_peak);
            public.tx_peak = public.tx_peak.max(acc.tx_peak);
        } else if acc.kind == IfaceKind::Private {
            private.rx_total = private.rx_total.saturating_add(rx_total);
            private.tx_total = private.tx_total.saturating_add(tx_total);
            private.rx_peak = private.rx_peak.max(acc.rx_peak);
            private.tx_peak = private.tx_peak.max(acc.tx_peak);
        }
        net_list.push(IfaceSummary {
            name,
            kind: acc.kind,
            rx_total,
            tx_total,
            rx_peak: acc.rx_peak,
            tx_peak: acc.tx_peak,
        });
    }
    net_list.sort_by(|a, b| a.name.cmp(&b.name));

    let covered_secs = (samples.len() as u64)
        .saturating_mul(interval)
        .min(expected_secs);
    let coverage_pct = (covered_secs as f64 / expected_secs as f64 * 100.0).min(100.0) as f32;
    let downtime_secs = expected_secs.saturating_sub(covered_secs);

    let hourly = if include_hourly {
        hours
            .iter_mut()
            .enumerate()
            .map(|(hour, acc)| acc.finish(hour as u8))
            .collect()
    } else {
        Vec::new()
    };

    let temp_summary = {
        let s = temp.summary();
        if temp.values.is_empty() {
            None
        } else {
            Some(s)
        }
    };

    DailySummary {
        version: 1,
        date: date.to_string(),
        interval_secs: interval,
        cores,
        mem_total_bytes,
        samples: samples.len() as u64,
        expected_samples,
        coverage_pct,
        downtime_secs,
        cpu: cpu.summary(),
        cpu_breakdown: breakdown,
        mem: mem.summary(),
        swap: swap.summary(),
        load: LoadSummary {
            avg1: load1.summary().avg,
            max1: load1.summary().max,
            avg5: load5.summary().avg,
            avg15: load15.summary().avg,
        },
        disk_usage: mount_list,
        disk_io: disk_list,
        nets: net_list,
        public,
        private,
        tcp: tcp.summary(),
        procs: procs.summary(),
        temp: temp_summary,
        alerts,
        peaks: Peaks {
            cpu: peaks.cpu.finish(),
            memory: peaks.memory.finish(),
            public_rx: peaks.public_rx.finish(),
            public_tx: peaks.public_tx.finish(),
            private_rx: peaks.private_rx.finish(),
            private_tx: peaks.private_tx.finish(),
            disk_usage: peaks.disk_usage.finish(),
            temperature: peaks.temperature.finish(),
        },
        hourly,
    }
}

/// Helper for reports: return the local hour for a timestamp.
pub fn local_hour(ts: i64, tz: &chrono_tz::Tz) -> u8 {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(tz).hour() as u8)
        .unwrap_or(0)
}

/// Helper for reports: local date for a timestamp.
pub fn local_date(ts: i64, tz: &chrono_tz::Tz) -> NaiveDate {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(tz).date_naive())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
}

/// Merge hourly points across days into a typical 24-hour profile.
pub fn hourly_profile(days: &[DailySummary]) -> Vec<HourlyPoint> {
    let mut acc: Vec<(u32, HashMap<&'static str, f64>)> =
        (0..24).map(|_| (0, HashMap::new())).collect();
    for day in days {
        for point in &day.hourly {
            let idx = (point.hour as usize).min(23);
            let (count, sums) = &mut acc[idx];
            let mut add = |key: &'static str, value: Option<f64>| {
                if let Some(v) = value {
                    *sums.entry(key).or_insert(0.0) += v;
                }
            };
            add("cpu", point.cpu);
            add("iowait", point.iowait);
            add("mem", point.mem);
            add("load", point.load);
            add("public_rx", point.public_rx);
            add("public_tx", point.public_tx);
            add("private_rx", point.private_rx);
            add("private_tx", point.private_tx);
            add("disk_read", point.disk_read);
            add("disk_write", point.disk_write);
            add("tcp", point.tcp);
            add("procs", point.procs);
            add("temp", point.temp);
            if point.cpu.is_some() {
                *count += 1;
            }
        }
    }
    acc.into_iter()
        .enumerate()
        .map(|(hour, (count, sums))| {
            let avg = |key: &str| {
                if count == 0 {
                    None
                } else {
                    sums.get(key).map(|v| v / count as f64)
                }
            };
            HourlyPoint {
                hour: hour as u8,
                cpu: avg("cpu"),
                iowait: avg("iowait"),
                mem: avg("mem"),
                load: avg("load"),
                public_rx: avg("public_rx"),
                public_tx: avg("public_tx"),
                private_rx: avg("private_rx"),
                private_tx: avg("private_tx"),
                disk_read: avg("disk_read"),
                disk_write: avg("disk_write"),
                tcp: avg("tcp"),
                procs: avg("procs"),
                temp: avg("temp"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::{
        CpuSample, DiskIo, DiskUsage, LoadSample, MemSample, NetIface, NetTotals, Sockstat,
    };

    fn sample(ts: i64, cpu: f32, mem_used: u64) -> Sample {
        Sample {
            ts,
            interval_ms: 10_000,
            cpu: CpuSample {
                usage_pct: cpu,
                user_pct: cpu / 2.0,
                system_pct: cpu / 2.0,
                cores: 2,
                ..Default::default()
            },
            load: LoadSample {
                load1: 1.0,
                load5: 1.0,
                load15: 1.0,
                ..Default::default()
            },
            mem: MemSample {
                total_bytes: 1000,
                available_bytes: 1000 - mem_used,
                used_bytes: mem_used,
                ..Default::default()
            },
            disks: vec![DiskUsage {
                mount: "/".into(),
                device: "/dev/sda1".into(),
                fs: "ext4".into(),
                total_bytes: 1000,
                used_bytes: 500,
                avail_bytes: 500,
                usage_pct: 50.0,
                ..Default::default()
            }],
            disk_io: vec![DiskIo {
                device: "sda".into(),
                read_bps: 100.0,
                write_bps: 50.0,
                ..Default::default()
            }],
            nets: vec![NetIface {
                name: "eth0".into(),
                kind: IfaceKind::Public,
                rx_bps: 100.0,
                tx_bps: 50.0,
                rx_bytes_total: 1000,
                tx_bytes_total: 500,
                ..Default::default()
            }],
            net_totals: NetTotals {
                public_rx_bps: 100.0,
                public_tx_bps: 50.0,
                ..Default::default()
            },
            sockstat: Some(Sockstat {
                tcp_inuse: 10,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn summarizes_basic_metrics() {
        let cfg = Config::default();
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let tz = cfg.tz().unwrap();
        let base = midnight(date, &tz).timestamp();
        let samples = vec![
            sample(base + 10, 10.0, 200),
            sample(base + 20, 30.0, 300),
            sample(base + 30, 20.0, 250),
        ];
        let s = summarize_day(&cfg, date, &samples);
        assert_eq!(s.samples, 3);
        assert!((s.cpu.avg - 20.0).abs() < 0.01);
        assert!((s.cpu.max - 30.0).abs() < 0.01);
        assert!((s.mem.avg - 25.0).abs() < 0.01);
        assert_eq!(s.public.rx_total, 3000);
        assert_eq!(s.public.tx_total, 1500);
        assert_eq!(s.disk_usage.len(), 1);
        assert_eq!(s.nets.len(), 1);
        assert!(s.hourly.iter().any(|h| h.cpu.is_some()));
        assert!(s.coverage_pct > 0.0);
    }

    #[test]
    fn integrates_traffic_from_rates() {
        let cfg = Config::default();
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let tz = cfg.tz().unwrap();
        let base = midnight(date, &tz).timestamp();
        let mut a = sample(base + 10, 10.0, 200);
        a.net_totals.public_rx_bps = 100.0;
        a.net_totals.public_tx_bps = 50.0;
        a.nets[0].rx_bps = 100.0;
        a.nets[0].tx_bps = 50.0;
        let mut b = sample(base + 20, 10.0, 200);
        b.net_totals.public_rx_bps = 200.0;
        b.net_totals.public_tx_bps = 100.0;
        b.nets[0].rx_bps = 200.0;
        b.nets[0].tx_bps = 100.0;
        let s = summarize_day(&cfg, date, &[a, b]);
        // 100*10 + 200*10 = 3000 bytes in; 50*10 + 100*10 = 1500 out.
        assert_eq!(s.public.rx_total, 3000);
        assert_eq!(s.public.tx_total, 1500);
    }

    #[test]
    fn alerts_and_peaks() {
        let mut cfg = Config::default();
        cfg.alerts.cpu_warn_pct = 50.0;
        cfg.alerts.cpu_critical_pct = 80.0;
        cfg.alerts.disk_warn_pct = 40.0;
        cfg.alerts.disk_critical_pct = 90.0;
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let tz = cfg.tz().unwrap();
        let base = midnight(date, &tz).timestamp();
        let s = summarize_day(
            &cfg,
            date,
            &[sample(base + 10, 60.0, 200), sample(base + 20, 90.0, 200)],
        );
        assert_eq!(s.alerts.cpu.warn_secs, 10);
        assert_eq!(s.alerts.cpu.critical_secs, 10);
        assert_eq!(s.alerts.disk.warn_secs, 20);
        assert_eq!(s.peaks.cpu.value, 90.0);
    }

    #[test]
    fn empty_summary() {
        let s = DailySummary::empty("2026-12-01");
        assert_eq!(s.samples, 0);
        assert!(s.hourly.is_empty());
    }
}
