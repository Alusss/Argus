//! Aggregate daily summaries into a report data set.

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;

use crate::config::{Config, Language};
use crate::report::{Period, ReportKind};
use crate::sample::Sample;
use crate::summary::{
    hourly_profile, AlertMetric, AlertSummary, CpuBreakdown, DailySummary, DiskIoSummary,
    IfaceSummary, LoadSummary, MemDetail, MetricSummary, MountSummary, Peaks, PressureSummary,
    TrafficSummary,
};
use crate::uplink::UplinkReport;
use crate::util::{format_bitrate, format_bytes};

#[derive(Debug, Clone, Default)]
pub struct DailyPoint {
    pub date: NaiveDate,
    pub label: String,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    pub mem_avg: f64,
    pub mem_max: f64,
    pub load_avg: f64,
    pub public_rx_total: u64,
    pub public_tx_total: u64,
    pub private_rx_total: u64,
    pub private_tx_total: u64,
    pub disk_max: f64,
    pub disk_end: f64,
    pub public_rx_peak: f64,
    pub public_tx_peak: f64,
    pub tcp_avg: Option<f64>,
    pub procs_avg: Option<f64>,
    pub temp_avg: Option<f64>,
    pub coverage: f32,
}

#[derive(Debug, Clone, Default)]
pub struct Timeline {
    pub labels: Vec<String>,
    /// Label for the exclusive end boundary of the last bucket (for example
    /// 08:00 for a 07:00-08:00 hourly window). Charts plot each value as a
    /// full bucket and use this for the final x-axis tick.
    pub end_label: Option<String>,
    pub cpu_avg: Vec<f64>,
    pub cpu_max: Vec<f64>,
    pub mem_avg: Vec<f64>,
    pub mem_max: Vec<f64>,
    pub load: Vec<f64>,
    pub rx: Vec<f64>,
    pub tx: Vec<f64>,
    pub disk_max: Vec<f64>,
    pub temp: Vec<Option<f64>>,
    pub tcp: Vec<Option<f64>>,
    pub procs: Vec<Option<f64>>,
}

impl Timeline {
    pub fn is_empty(&self) -> bool {
        self.labels.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct ReportData {
    pub kind: ReportKind,
    pub period: Period,
    pub hostname: String,
    pub distro: String,
    pub kernel: String,
    pub cpu_model: String,
    pub cores: u32,
    pub mem_total_bytes: u64,
    pub timezone: String,
    pub generated_at: DateTime<Tz>,
    pub language: Language,
    pub timeline: Timeline,
    pub expected_days: usize,
    pub data_days: usize,
    pub coverage_pct: f64,
    pub downtime_secs: u64,
    pub total_samples: u64,
    pub cpu: MetricSummary,
    pub cpu_breakdown: CpuBreakdown,
    pub mem: MetricSummary,
    pub swap: MetricSummary,
    pub load: LoadSummary,
    pub mounts: Vec<MountSummary>,
    pub disks: Vec<DiskIoSummary>,
    pub nets: Vec<IfaceSummary>,
    pub public: TrafficSummary,
    pub private: TrafficSummary,
    pub tcp: Option<MetricSummary>,
    pub procs: Option<MetricSummary>,
    pub temp: Option<MetricSummary>,
    pub alerts: AlertSummary,
    pub peaks: Peaks,
    pub core_peak: f32,
    pub core_peak_index: u32,
    pub daily: Vec<DailyPoint>,
    pub pressure: Option<PressureSummary>,
    pub mem_detail: MemDetail,
    pub uplink: Option<UplinkReport>,
}

impl ReportData {
    pub fn has_data(&self) -> bool {
        self.data_days > 0 && self.total_samples > 0
    }

    pub fn total_public_bytes(&self) -> u64 {
        self.public.rx_total.saturating_add(self.public.tx_total)
    }

    pub fn total_private_bytes(&self) -> u64 {
        self.private.rx_total.saturating_add(self.private.tx_total)
    }

    pub fn availability_pct(&self) -> f64 {
        self.coverage_pct.clamp(0.0, 100.0)
    }

    /// Peak public utilization (0-100) if bandwidth caps are configured.
    pub fn peak_public_utilization(&self, cfg: &Config) -> Option<f64> {
        let up = cfg.network.public_cap_up_bps();
        let down = cfg.network.public_cap_down_bps();
        let rx = down.map(|cap| self.peaks.public_rx.value / cap * 100.0);
        let tx = up.map(|cap| self.peaks.public_tx.value / cap * 100.0);
        match (rx, tx) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

#[derive(Default)]
struct MetricMerge {
    sum: f64,
    weight: u64,
    min: Option<f64>,
    max: f64,
    p95: f64,
    seen: bool,
}

impl MetricMerge {
    fn add(&mut self, metric: &MetricSummary, weight: u64) {
        let weight = weight.max(1);
        self.sum += metric.avg * weight as f64;
        self.weight += weight;
        self.min = Some(self.min.map_or(metric.min, |v| v.min(metric.min)));
        self.max = self.max.max(metric.max);
        self.p95 = self.p95.max(metric.p95);
        self.seen = true;
    }

    fn finish(&self) -> MetricSummary {
        if !self.seen {
            return MetricSummary::default();
        }
        MetricSummary {
            avg: self.sum / self.weight.max(1) as f64,
            min: self.min.unwrap_or(0.0),
            max: self.max,
            p95: self.p95,
        }
    }
}

#[derive(Default)]
struct AvgMaxMerge {
    sum: f64,
    weight: u64,
    max: f64,
    seen: bool,
}

impl AvgMaxMerge {
    fn add(&mut self, avg: f64, max: f64, weight: u64) {
        let weight = weight.max(1);
        self.sum += avg * weight as f64;
        self.weight += weight;
        self.max = self.max.max(max);
        self.seen = true;
    }

    fn finish(&self) -> (f64, f64) {
        if !self.seen {
            (0.0, 0.0)
        } else {
            (self.sum / self.weight.max(1) as f64, self.max)
        }
    }
}

#[derive(Default)]
struct PressureMerge {
    cpu_some: AvgMaxMerge,
    mem_some: AvgMaxMerge,
    mem_full: AvgMaxMerge,
    io_some: AvgMaxMerge,
    io_full: AvgMaxMerge,
}

impl PressureMerge {
    fn add(&mut self, pressure: &PressureSummary, weight: u64) {
        self.cpu_some
            .add(pressure.cpu_some_avg, pressure.cpu_some_max, weight);
        self.mem_some
            .add(pressure.mem_some_avg, pressure.mem_some_max, weight);
        self.mem_full
            .add(pressure.mem_full_avg, pressure.mem_full_max, weight);
        self.io_some
            .add(pressure.io_some_avg, pressure.io_some_max, weight);
        self.io_full
            .add(pressure.io_full_avg, pressure.io_full_max, weight);
    }

    fn finish(self) -> Option<PressureSummary> {
        if !self.cpu_some.seen
            && !self.mem_some.seen
            && !self.mem_full.seen
            && !self.io_some.seen
            && !self.io_full.seen
        {
            return None;
        }
        let (cpu_some_avg, cpu_some_max) = self.cpu_some.finish();
        let (mem_some_avg, mem_some_max) = self.mem_some.finish();
        let (mem_full_avg, mem_full_max) = self.mem_full.finish();
        let (io_some_avg, io_some_max) = self.io_some.finish();
        let (io_full_avg, io_full_max) = self.io_full.finish();
        Some(PressureSummary {
            cpu_some_avg,
            cpu_some_max,
            mem_some_avg,
            mem_some_max,
            mem_full_avg,
            mem_full_max,
            io_some_avg,
            io_some_max,
            io_full_avg,
            io_full_max,
        })
    }
}

#[derive(Default)]
struct MemDetailMerge {
    available: AvgMaxMerge,
    cached: AvgMaxMerge,
    buffers: AvgMaxMerge,
    dirty: AvgMaxMerge,
    writeback: AvgMaxMerge,
}

impl MemDetailMerge {
    fn add(&mut self, detail: &MemDetail, weight: u64) {
        self.available.add(detail.available_avg, 0.0, weight);
        self.cached.add(detail.cached_avg, 0.0, weight);
        self.buffers.add(detail.buffers_avg, 0.0, weight);
        self.dirty.add(0.0, detail.dirty_max, weight);
        self.writeback.add(0.0, detail.writeback_max, weight);
    }

    fn finish(self) -> MemDetail {
        MemDetail {
            available_avg: self.available.finish().0,
            cached_avg: self.cached.finish().0,
            buffers_avg: self.buffers.finish().0,
            dirty_max: self.dirty.finish().1,
            writeback_max: self.writeback.finish().1,
        }
    }
}

#[derive(Default)]
struct MountMerge {
    latest: Option<MountSummary>,
    sum: f64,
    weight: u64,
    max: f64,
    inode_sum: f64,
    inode_max: f64,
}

impl MountMerge {
    fn add(&mut self, mount: &MountSummary, weight: u64) {
        let weight = weight.max(1);
        self.sum += mount.usage_avg * weight as f64;
        self.inode_sum += mount.inode_usage_avg * weight as f64;
        self.weight += weight;
        self.max = self.max.max(mount.usage_max);
        self.inode_max = self.inode_max.max(mount.inode_usage_max);
        self.latest = Some(mount.clone());
    }

    fn finish(self, mount: String) -> Option<MountSummary> {
        let mut latest = self.latest?;
        latest.mount = mount;
        latest.usage_avg = self.sum / self.weight.max(1) as f64;
        latest.usage_max = self.max;
        latest.inode_usage_avg = self.inode_sum / self.weight.max(1) as f64;
        latest.inode_usage_max = self.inode_max;
        Some(latest)
    }
}

#[derive(Default)]
struct DiskMerge {
    sum_read: f64,
    sum_write: f64,
    sum_util: f64,
    sum_await: f64,
    weight: u64,
    max_read: f64,
    max_write: f64,
    max_util: f64,
    max_await: f64,
    device: String,
    seen: bool,
}

impl DiskMerge {
    fn add(&mut self, disk: &DiskIoSummary, weight: u64) {
        let weight = weight.max(1);
        self.sum_read += disk.read_avg * weight as f64;
        self.sum_write += disk.write_avg * weight as f64;
        self.sum_util += disk.util_avg * weight as f64;
        self.sum_await += disk.await_avg * weight as f64;
        self.weight += weight;
        self.max_read = self.max_read.max(disk.read_max);
        self.max_write = self.max_write.max(disk.write_max);
        self.max_util = self.max_util.max(disk.util_max);
        self.max_await = self.max_await.max(disk.await_max);
        self.device = disk.device.clone();
        self.seen = true;
    }

    fn finish(self) -> Option<DiskIoSummary> {
        if !self.seen {
            return None;
        }
        Some(DiskIoSummary {
            device: self.device,
            read_avg: self.sum_read / self.weight.max(1) as f64,
            read_max: self.max_read,
            write_avg: self.sum_write / self.weight.max(1) as f64,
            write_max: self.max_write,
            util_avg: self.sum_util / self.weight.max(1) as f64,
            util_max: self.max_util,
            await_avg: self.sum_await / self.weight.max(1) as f64,
            await_max: self.max_await,
        })
    }
}

fn merge_peak(target: &mut crate::summary::PeakValue, source: &crate::summary::PeakValue) {
    if source.ts.is_none() {
        return;
    }
    if target.ts.is_none() || source.value > target.value {
        target.value = source.value;
        target.ts = source.ts;
    }
}

fn merge_alert(target: &mut AlertMetric, source: &AlertMetric) {
    target.warn_secs = target.warn_secs.saturating_add(source.warn_secs);
    target.critical_secs = target.critical_secs.saturating_add(source.critical_secs);
    if source.peak_ts.is_some() && (target.peak_ts.is_none() || source.peak > target.peak) {
        target.peak = source.peak;
        target.peak_ts = source.peak_ts;
    }
}

/// Build report data from daily summaries within the period.
pub fn build(
    cfg: &Config,
    kind: ReportKind,
    period: Period,
    days: Vec<DailySummary>,
    generated_at: DateTime<Tz>,
) -> ReportData {
    let mut days: Vec<DailySummary> = days
        .into_iter()
        .filter(|d| {
            NaiveDate::parse_from_str(&d.date, "%Y-%m-%d")
                .map(|date| date >= period.start && date < period.end)
                .unwrap_or(false)
        })
        .collect();
    days.sort_by(|a, b| a.date.cmp(&b.date));

    let expected_days = period.expected_days().max(1);
    let data_days = days.iter().filter(|d| d.samples > 0).count();
    let total_samples: u64 = days.iter().map(|d| d.samples).sum();
    let downtime_secs: u64 = days.iter().map(|d| d.downtime_secs).sum();
    let coverage_pct = if days.is_empty() {
        0.0
    } else {
        days.iter().map(|d| d.coverage_pct as f64).sum::<f64>() / expected_days as f64
    }
    .clamp(0.0, 100.0);

    let mut cpu = MetricMerge::default();
    let mut mem = MetricMerge::default();
    let mut swap = MetricMerge::default();
    let mut tcp = MetricMerge::default();
    let mut procs = MetricMerge::default();
    let mut temp = MetricMerge::default();
    let mut breakdown = CpuBreakdown::default();
    let mut breakdown_weight = 0u64;
    let mut load1_sum = 0.0;
    let mut load5_sum = 0.0;
    let mut load15_sum = 0.0;
    let mut load_weight = 0u64;
    let mut load_max = 0.0f64;
    let mut mounts: std::collections::BTreeMap<String, MountMerge> = Default::default();
    let mut disks: std::collections::BTreeMap<String, DiskMerge> = Default::default();
    let mut nets: std::collections::BTreeMap<String, IfaceSummary> = Default::default();
    let mut public = TrafficSummary::default();
    let mut private = TrafficSummary::default();
    let mut pressure = PressureMerge::default();
    let mut mem_detail = MemDetailMerge::default();
    let mut core_peak = 0f32;
    let mut core_peak_index = 0u32;
    let mut alerts = AlertSummary::default();
    let mut peaks = Peaks::default();
    let mut daily_points = Vec::new();
    let mut cores = 0u32;
    let mut mem_total_bytes = 0u64;

    for day in &days {
        let weight = day.samples.max(1);
        cpu.add(&day.cpu, weight);
        mem.add(&day.mem, weight);
        swap.add(&day.swap, weight);
        if day.tcp.avg > 0.0 || day.tcp.max > 0.0 {
            tcp.add(&day.tcp, weight);
        }
        if day.procs.avg > 0.0 || day.procs.max > 0.0 {
            procs.add(&day.procs, weight);
        }
        if let Some(t) = &day.temp {
            temp.add(t, weight);
        }
        cores = cores.max(day.cores);
        mem_total_bytes = mem_total_bytes.max(day.mem_total_bytes);

        breakdown.user += day.cpu_breakdown.user * weight as f64;
        breakdown.nice += day.cpu_breakdown.nice * weight as f64;
        breakdown.system += day.cpu_breakdown.system * weight as f64;
        breakdown.iowait += day.cpu_breakdown.iowait * weight as f64;
        breakdown.irq += day.cpu_breakdown.irq * weight as f64;
        breakdown.softirq += day.cpu_breakdown.softirq * weight as f64;
        breakdown.steal += day.cpu_breakdown.steal * weight as f64;
        breakdown_weight += weight;

        load1_sum += day.load.avg1 * weight as f64;
        load5_sum += day.load.avg5 * weight as f64;
        load15_sum += day.load.avg15 * weight as f64;
        load_weight += weight;
        load_max = load_max.max(day.load.max1);

        for mount in &day.disk_usage {
            mounts
                .entry(mount.mount.clone())
                .or_default()
                .add(mount, weight);
        }
        for disk in &day.disk_io {
            disks
                .entry(disk.device.clone())
                .or_default()
                .add(disk, weight);
        }
        for net in &day.nets {
            let entry = nets
                .entry(net.name.clone())
                .or_insert_with(|| IfaceSummary {
                    name: net.name.clone(),
                    kind: net.kind,
                    ..Default::default()
                });
            entry.kind = net.kind;
            entry.rx_total = entry.rx_total.saturating_add(net.rx_total);
            entry.tx_total = entry.tx_total.saturating_add(net.tx_total);
            entry.rx_peak = entry.rx_peak.max(net.rx_peak);
            entry.tx_peak = entry.tx_peak.max(net.tx_peak);
            entry.rx_errors = entry.rx_errors.saturating_add(net.rx_errors);
            entry.tx_errors = entry.tx_errors.saturating_add(net.tx_errors);
            entry.rx_drops = entry.rx_drops.saturating_add(net.rx_drops);
            entry.tx_drops = entry.tx_drops.saturating_add(net.tx_drops);
        }
        public.rx_total = public.rx_total.saturating_add(day.public.rx_total);
        public.tx_total = public.tx_total.saturating_add(day.public.tx_total);
        public.rx_peak = public.rx_peak.max(day.public.rx_peak);
        public.tx_peak = public.tx_peak.max(day.public.tx_peak);
        public.rx_errors = public.rx_errors.saturating_add(day.public.rx_errors);
        public.tx_errors = public.tx_errors.saturating_add(day.public.tx_errors);
        public.rx_drops = public.rx_drops.saturating_add(day.public.rx_drops);
        public.tx_drops = public.tx_drops.saturating_add(day.public.tx_drops);
        private.rx_total = private.rx_total.saturating_add(day.private.rx_total);
        private.tx_total = private.tx_total.saturating_add(day.private.tx_total);
        private.rx_peak = private.rx_peak.max(day.private.rx_peak);
        private.tx_peak = private.tx_peak.max(day.private.tx_peak);
        private.rx_errors = private.rx_errors.saturating_add(day.private.rx_errors);
        private.tx_errors = private.tx_errors.saturating_add(day.private.tx_errors);
        private.rx_drops = private.rx_drops.saturating_add(day.private.rx_drops);
        private.tx_drops = private.tx_drops.saturating_add(day.private.tx_drops);
        if day.core_peak > core_peak {
            core_peak = day.core_peak;
            core_peak_index = day.core_peak_index;
        }
        if let Some(p) = &day.pressure {
            pressure.add(p, weight);
        }
        mem_detail.add(&day.mem_detail, weight);

        merge_alert(&mut alerts.cpu, &day.alerts.cpu);
        merge_alert(&mut alerts.memory, &day.alerts.memory);
        merge_alert(&mut alerts.disk, &day.alerts.disk);
        merge_alert(&mut alerts.bandwidth, &day.alerts.bandwidth);
        merge_alert(&mut alerts.temperature, &day.alerts.temperature);

        merge_peak(&mut peaks.cpu, &day.peaks.cpu);
        merge_peak(&mut peaks.memory, &day.peaks.memory);
        merge_peak(&mut peaks.public_rx, &day.peaks.public_rx);
        merge_peak(&mut peaks.public_tx, &day.peaks.public_tx);
        merge_peak(&mut peaks.private_rx, &day.peaks.private_rx);
        merge_peak(&mut peaks.private_tx, &day.peaks.private_tx);
        merge_peak(&mut peaks.disk_usage, &day.peaks.disk_usage);
        merge_peak(&mut peaks.temperature, &day.peaks.temperature);

        if kind != ReportKind::Daily && kind != ReportKind::Hourly {
            if let Ok(date) = NaiveDate::parse_from_str(&day.date, "%Y-%m-%d") {
                daily_points.push(DailyPoint {
                    date,
                    label: date.format("%m-%d").to_string(),
                    cpu_avg: day.cpu.avg,
                    cpu_max: day.cpu.max,
                    mem_avg: day.mem.avg,
                    mem_max: day.mem.max,
                    load_avg: day.load.avg1,
                    public_rx_total: day.public.rx_total,
                    public_tx_total: day.public.tx_total,
                    private_rx_total: day.private.rx_total,
                    private_tx_total: day.private.tx_total,
                    disk_max: day.peaks.disk_usage.value,
                    disk_end: day
                        .disk_usage
                        .iter()
                        .map(|m| m.usage_end)
                        .fold(0.0, f64::max),
                    public_rx_peak: day.public.rx_peak,
                    public_tx_peak: day.public.tx_peak,
                    tcp_avg: (day.tcp.avg > 0.0).then_some(day.tcp.avg),
                    procs_avg: (day.procs.avg > 0.0).then_some(day.procs.avg),
                    temp_avg: day.temp.as_ref().map(|t| t.avg),
                    coverage: day.coverage_pct,
                });
            }
        }
    }

    if breakdown_weight > 0 {
        let w = breakdown_weight as f64;
        breakdown.user /= w;
        breakdown.nice /= w;
        breakdown.system /= w;
        breakdown.iowait /= w;
        breakdown.irq /= w;
        breakdown.softirq /= w;
        breakdown.steal /= w;
    }

    let mount_list: Vec<MountSummary> = mounts
        .into_iter()
        .filter_map(|(name, merge)| merge.finish(name))
        .collect();
    let disk_list: Vec<DiskIoSummary> = disks
        .into_values()
        .filter_map(|merge| merge.finish())
        .collect();
    let mut net_list: Vec<IfaceSummary> = nets.into_values().collect();
    net_list.sort_by(|a, b| a.name.cmp(&b.name));

    let timeline = match kind {
        ReportKind::Daily => build_daily_timeline(&days),
        ReportKind::Hourly => Timeline::default(),
        _ => build_period_timeline(&period, &daily_points),
    };

    let last_day = days.iter().rev().find(|d| d.samples > 0);
    let system = crate::collector::system::read_system_info(
        cores.max(last_day.map(|d| d.cores).unwrap_or(0)),
        mem_total_bytes.max(last_day.map(|d| d.mem_total_bytes).unwrap_or(0)),
    );
    let cores = cores.max(system.cores);
    let mem_total_bytes = mem_total_bytes.max(system.mem_total_bytes);

    ReportData {
        kind,
        period,
        hostname: cfg.display_hostname(),
        distro: system.distro,
        kernel: system.kernel,
        cpu_model: system.cpu_model,
        cores,
        mem_total_bytes,
        timezone: cfg.general.timezone.clone(),
        generated_at,
        language: cfg.language(),
        timeline,
        expected_days,
        data_days,
        coverage_pct,
        downtime_secs,
        total_samples,
        cpu: cpu.finish(),
        cpu_breakdown: breakdown,
        mem: mem.finish(),
        swap: swap.finish(),
        load: LoadSummary {
            avg1: if load_weight > 0 {
                load1_sum / load_weight as f64
            } else {
                0.0
            },
            max1: load_max,
            avg5: if load_weight > 0 {
                load5_sum / load_weight as f64
            } else {
                0.0
            },
            avg15: if load_weight > 0 {
                load15_sum / load_weight as f64
            } else {
                0.0
            },
        },
        mounts: mount_list,
        disks: disk_list,
        nets: net_list,
        public,
        private,
        tcp: tcp.seen.then(|| tcp.finish()),
        procs: procs.seen.then(|| procs.finish()),
        temp: temp.seen.then(|| temp.finish()),
        alerts,
        peaks,
        core_peak,
        core_peak_index,
        daily: daily_points,
        pressure: pressure.finish(),
        mem_detail: mem_detail.finish(),
        uplink: None,
    }
}

/// Build an hourly report from raw samples inside `period.window`.
pub fn build_hourly(
    cfg: &Config,
    period: Period,
    summary: DailySummary,
    samples: &[Sample],
    generated_at: DateTime<Tz>,
) -> ReportData {
    let mut data = build(cfg, ReportKind::Hourly, period, vec![summary], generated_at);
    data.timeline = hourly_timeline(cfg, &data.period, samples);
    data
}

const HOURLY_BUCKETS: usize = 12;

#[derive(Default, Clone, Copy)]
struct BucketAcc {
    cpu_sum: f64,
    cpu_max: f64,
    mem_sum: f64,
    mem_max: f64,
    load_sum: f64,
    rx_sum: f64,
    tx_sum: f64,
    disk_max: f64,
    samples: u32,
    temp_sum: f64,
    temp_samples: u32,
    tcp_sum: f64,
    tcp_samples: u32,
    proc_sum: f64,
    proc_samples: u32,
}

impl BucketAcc {
    fn add(&mut self, sample: &Sample) {
        let cpu = sample.cpu.usage_pct as f64;
        let mem = sample.mem_usage_pct();
        self.cpu_sum += cpu;
        self.cpu_max = self.cpu_max.max(cpu);
        self.mem_sum += mem;
        self.mem_max = self.mem_max.max(mem);
        self.load_sum += sample.load.load1 as f64;
        self.rx_sum += sample.net_totals.public_rx_bps;
        self.tx_sum += sample.net_totals.public_tx_bps;
        self.disk_max = self.disk_max.max(sample.max_disk_usage_pct());
        self.samples += 1;
        if let Some(temp) = sample.temp_max_c {
            self.temp_sum += temp as f64;
            self.temp_samples += 1;
        }
        if let Some(sockstat) = &sample.sockstat {
            self.tcp_sum += sockstat.tcp_inuse as f64;
            self.tcp_samples += 1;
        }
        if let Some(procs) = &sample.procs {
            self.proc_sum += procs.total as f64;
            self.proc_samples += 1;
        }
    }

    fn avg(sum: f64, count: u32) -> f64 {
        if count == 0 {
            f64::NAN
        } else {
            sum / count as f64
        }
    }

    fn avg_opt(sum: f64, count: u32) -> Option<f64> {
        (count > 0).then(|| sum / count as f64)
    }
}

fn hourly_timeline(cfg: &Config, period: &Period, samples: &[Sample]) -> Timeline {
    let Some((start, end)) = period.window else {
        return Timeline::default();
    };
    let span = (end - start).max(1);
    let bucket_secs = span as f64 / HOURLY_BUCKETS as f64;
    let mut buckets = vec![BucketAcc::default(); HOURLY_BUCKETS];
    for sample in samples {
        if sample.ts < start || sample.ts >= end {
            continue;
        }
        let index =
            (((sample.ts - start) as f64 / bucket_secs).floor() as usize).min(HOURLY_BUCKETS - 1);
        buckets[index].add(sample);
    }

    let tz = cfg.tz().unwrap_or(Tz::UTC);
    let mut timeline = Timeline::default();
    for (index, bucket) in buckets.iter().enumerate() {
        let ts = start + (bucket_secs * index as f64) as i64;
        let label = DateTime::<Utc>::from_timestamp(ts, 0)
            .map(|dt| dt.with_timezone(&tz).format("%H:%M").to_string())
            .unwrap_or_default();
        timeline.labels.push(label);
        timeline
            .cpu_avg
            .push(BucketAcc::avg(bucket.cpu_sum, bucket.samples));
        timeline.cpu_max.push(if bucket.samples == 0 {
            f64::NAN
        } else {
            bucket.cpu_max
        });
        timeline
            .mem_avg
            .push(BucketAcc::avg(bucket.mem_sum, bucket.samples));
        timeline.mem_max.push(if bucket.samples == 0 {
            f64::NAN
        } else {
            bucket.mem_max
        });
        timeline
            .load
            .push(BucketAcc::avg(bucket.load_sum, bucket.samples));
        timeline
            .rx
            .push(BucketAcc::avg(bucket.rx_sum, bucket.samples));
        timeline
            .tx
            .push(BucketAcc::avg(bucket.tx_sum, bucket.samples));
        timeline.disk_max.push(if bucket.samples == 0 {
            f64::NAN
        } else {
            bucket.disk_max
        });
        timeline
            .temp
            .push(BucketAcc::avg_opt(bucket.temp_sum, bucket.temp_samples));
        timeline
            .tcp
            .push(BucketAcc::avg_opt(bucket.tcp_sum, bucket.tcp_samples));
        timeline
            .procs
            .push(BucketAcc::avg_opt(bucket.proc_sum, bucket.proc_samples));
    }
    timeline.end_label = DateTime::<Utc>::from_timestamp(end, 0)
        .map(|dt| dt.with_timezone(&tz).format("%H:%M").to_string());
    timeline
}

fn build_daily_timeline(days: &[DailySummary]) -> Timeline {
    let hourly = hourly_profile(days);
    let mut t = Timeline::default();
    if !hourly.iter().any(|p| p.cpu.is_some()) {
        return t;
    }
    // Keep all 24 hours so missing data appears as a gap, not as a chart that
    // silently starts at the first collected hour.
    for point in &hourly {
        t.labels.push(format!("{:02}:00", point.hour));
        let value = |v: Option<f64>| v.unwrap_or(f64::NAN);
        t.cpu_avg.push(value(point.cpu));
        t.cpu_max.push(value(point.cpu_max.or(point.cpu)));
        t.mem_avg.push(value(point.mem));
        t.mem_max.push(value(point.mem_max.or(point.mem)));
        t.load.push(value(point.load));
        t.rx.push(value(point.public_rx));
        t.tx.push(value(point.public_tx));
        t.disk_max.push(f64::NAN);
        t.temp.push(point.temp);
        t.tcp.push(point.tcp);
        t.procs.push(point.procs);
    }
    t.end_label = Some("24:00".to_string());
    t
}

fn build_period_timeline(period: &Period, daily: &[DailyPoint]) -> Timeline {
    let mut t = Timeline::default();
    if daily.is_empty() {
        return t;
    }
    let by_date: std::collections::BTreeMap<NaiveDate, &DailyPoint> =
        daily.iter().map(|point| (point.date, point)).collect();
    let mut cursor = period.start;
    while cursor < period.end {
        t.labels.push(cursor.format("%m-%d").to_string());
        if let Some(point) = by_date.get(&cursor) {
            t.cpu_avg.push(point.cpu_avg);
            t.cpu_max.push(point.cpu_max);
            t.mem_avg.push(point.mem_avg);
            t.mem_max.push(point.mem_max);
            t.load.push(point.load_avg);
            t.rx.push(point.public_rx_total as f64);
            t.tx.push(point.public_tx_total as f64);
            t.disk_max.push(point.disk_max);
            t.temp.push(point.temp_avg);
        } else {
            t.cpu_avg.push(f64::NAN);
            t.cpu_max.push(f64::NAN);
            t.mem_avg.push(f64::NAN);
            t.mem_max.push(f64::NAN);
            t.load.push(f64::NAN);
            t.rx.push(f64::NAN);
            t.tx.push(f64::NAN);
            t.disk_max.push(f64::NAN);
            t.temp.push(None);
        }
        t.tcp.push(None);
        t.procs.push(None);
        let Some(next) = cursor.succ_opt() else {
            break;
        };
        cursor = next;
    }
    t.end_label = Some(period.end.format("%m-%d").to_string());
    t
}

/// Human summary line used in the email body and report footer.
pub fn traffic_line(data: &ReportData, lang: Language) -> String {
    let total = format_bytes(data.total_public_bytes() as f64);
    match lang {
        Language::En => format!(
            "Public traffic {} (down {} · up {}), peak down {} · up {}",
            total,
            format_bytes(data.public.rx_total as f64),
            format_bytes(data.public.tx_total as f64),
            format_bitrate(data.public.rx_peak * 8.0),
            format_bitrate(data.public.tx_peak * 8.0)
        ),
        Language::Zh => format!(
            "公网流量 {}（下行 {} · 上行 {}），峰值下行 {} · 上行 {}",
            total,
            format_bytes(data.public.rx_total as f64),
            format_bytes(data.public.tx_total as f64),
            format_bitrate(data.public.rx_peak * 8.0),
            format_bitrate(data.public.tx_peak * 8.0)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Language;
    use crate::report::{Period, ReportKind};
    use crate::sample::IfaceKind;
    use crate::summary::{
        AlertMetric, CpuBreakdown, DailySummary, DiskIoSummary, HourlyPoint, LoadSummary,
        MetricSummary, MountSummary, PeakValue, Peaks, TrafficSummary,
    };

    fn metric(avg: f64, max: f64) -> MetricSummary {
        MetricSummary {
            avg,
            min: avg.min(max),
            max,
            p95: max,
        }
    }

    fn day(date: &str, samples: u64, cpu: f64) -> DailySummary {
        DailySummary {
            version: 1,
            date: date.into(),
            interval_secs: 10,
            cores: 2,
            core_peak: (cpu + 5.0) as f32,
            core_peak_index: 1,
            mem_total_bytes: 1000,
            samples,
            expected_samples: 8640,
            coverage_pct: 100.0,
            downtime_secs: 0,
            cpu: metric(cpu, cpu + 10.0),
            cpu_breakdown: CpuBreakdown {
                user: cpu / 2.0,
                system: cpu / 2.0,
                ..Default::default()
            },
            mem: metric(50.0, 60.0),
            swap: metric(0.0, 0.0),
            load: LoadSummary {
                avg1: 1.0,
                max1: 2.0,
                avg5: 1.0,
                avg15: 1.0,
            },
            disk_usage: vec![MountSummary {
                mount: "/".into(),
                device: "/dev/sda1".into(),
                fs: "ext4".into(),
                total_bytes: 1000,
                used_bytes: 500,
                avail_bytes: 500,
                usage_avg: 50.0,
                usage_max: 55.0,
                usage_end: 50.0,
                ..Default::default()
            }],
            disk_io: vec![DiskIoSummary {
                device: "sda".into(),
                read_avg: 100.0,
                read_max: 200.0,
                write_avg: 50.0,
                write_max: 100.0,
                ..Default::default()
            }],
            nets: vec![IfaceSummary {
                name: "eth0".into(),
                kind: IfaceKind::Public,
                rx_total: 1000,
                tx_total: 500,
                rx_peak: 10.0,
                tx_peak: 5.0,
                ..Default::default()
            }],
            public: TrafficSummary {
                rx_total: 1000,
                tx_total: 500,
                rx_peak: 10.0,
                tx_peak: 5.0,
                ..Default::default()
            },
            private: TrafficSummary::default(),
            tcp: metric(10.0, 20.0),
            procs: metric(100.0, 120.0),
            temp: Some(metric(40.0, 50.0)),
            alerts: AlertSummary {
                cpu: AlertMetric {
                    warn_secs: 10,
                    critical_secs: 0,
                    peak: cpu + 10.0,
                    peak_ts: Some(1),
                },
                ..Default::default()
            },
            peaks: Peaks {
                cpu: PeakValue {
                    value: cpu + 10.0,
                    ts: Some(1),
                },
                memory: PeakValue {
                    value: 60.0,
                    ts: Some(1),
                },
                public_rx: PeakValue {
                    value: 10.0,
                    ts: Some(1),
                },
                public_tx: PeakValue {
                    value: 5.0,
                    ts: Some(1),
                },
                ..Default::default()
            },
            pressure: None,
            mem_detail: Default::default(),
            hourly: vec![],
        }
    }

    fn period() -> Period {
        Period {
            kind: ReportKind::Daily,
            key: "2026-12-01".into(),
            start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            end: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
            label: "Dec 1, 2026".into(),
            window: None,
        }
    }

    #[test]
    fn aggregates_days() {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        let p = period();
        let data = build(
            &cfg,
            ReportKind::Daily,
            p,
            vec![day("2026-12-01", 100, 20.0)],
            chrono::Utc::now().with_timezone(&tz),
        );
        assert_eq!(data.data_days, 1);
        assert!((data.cpu.avg - 20.0).abs() < 0.01);
        assert_eq!(data.public.rx_total, 1000);
        assert_eq!(data.mounts.len(), 1);
        assert!(data.temp.is_some());
        assert_eq!(data.coverage_pct, 100.0);
        assert_eq!(data.availability_pct(), 100.0);
    }

    #[test]
    fn filters_out_of_period_days() {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        let data = build(
            &cfg,
            ReportKind::Daily,
            period(),
            vec![day("2026-11-30", 100, 20.0), day("2026-12-01", 100, 30.0)],
            chrono::Utc::now().with_timezone(&tz),
        );
        assert_eq!(data.data_days, 1);
        assert!((data.cpu.avg - 30.0).abs() < 0.01);
    }

    #[test]
    fn empty_data_is_safe() {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        let data = build(
            &cfg,
            ReportKind::Daily,
            period(),
            vec![],
            chrono::Utc::now().with_timezone(&tz),
        );
        assert!(!data.has_data());
        assert_eq!(data.coverage_pct, 0.0);
        assert_eq!(data.timeline.labels.len(), 0);
    }

    #[test]
    fn timeline_uses_hours_for_daily_reports() {
        let mut day = DailySummary::empty("2026-12-01");
        day.samples = 1;
        day.hourly = vec![HourlyPoint {
            hour: 3,
            cpu: Some(10.0),
            cpu_max: Some(25.0),
            ..Default::default()
        }];
        let t = build_daily_timeline(&[day]);
        assert_eq!(t.labels.len(), 24);
        assert_eq!(t.labels[3], "03:00");
        assert_eq!(t.cpu_avg[3], 10.0);
        assert_eq!(t.cpu_max[3], 25.0);
        assert!(t.cpu_avg[0].is_nan());
        assert_eq!(t.end_label.as_deref(), Some("24:00"));
    }

    #[test]
    fn period_timeline_covers_the_full_period_and_leaves_gaps() {
        let p = Period {
            kind: ReportKind::Weekly,
            key: "2026-W49".into(),
            start: NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
            end: NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
            label: "Week 49".into(),
            window: None,
        };
        let point = DailyPoint {
            date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            label: "12-01".into(),
            cpu_avg: 10.0,
            cpu_max: 20.0,
            ..Default::default()
        };
        let t = build_period_timeline(&p, &[point]);
        assert_eq!(t.labels.len(), 7);
        assert_eq!(t.labels.first().map(String::as_str), Some("11-30"));
        assert_eq!(t.labels.last().map(String::as_str), Some("12-06"));
        assert_eq!(t.end_label.as_deref(), Some("12-07"));
        assert!(t.cpu_avg[0].is_nan());
        assert_eq!(t.cpu_avg[1], 10.0);
        assert!(t.cpu_avg[6].is_nan());
    }

    #[test]
    fn hourly_timeline_uses_five_minute_buckets() {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        let due = crate::report::local_datetime(
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            chrono::NaiveTime::from_hms_opt(9, 0, 0).unwrap(),
            &tz,
        )
        .unwrap();
        let period = ReportKind::Hourly.period_for(due, Language::En);
        let start = period.window.unwrap().0;
        let samples: Vec<Sample> = [0i64, 4, 5, 59]
            .into_iter()
            .map(|minute| {
                let mut sample = Sample {
                    ts: start + minute * 60,
                    interval_ms: 10_000,
                    ..Default::default()
                };
                sample.cpu.usage_pct = minute as f32;
                sample
            })
            .collect();
        let timeline = hourly_timeline(&cfg, &period, &samples);
        assert_eq!(timeline.labels.len(), 12);
        assert_eq!(timeline.labels[0], "08:00");
        assert_eq!(timeline.labels[1], "08:05");
        assert_eq!(timeline.cpu_avg[0], 2.0);
        assert_eq!(timeline.cpu_avg[1], 5.0);
        assert_eq!(timeline.cpu_avg[11], 59.0);
        assert_eq!(timeline.end_label.as_deref(), Some("09:00"));
    }

    #[test]
    fn traffic_line_is_bilingual() {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        let data = build(
            &cfg,
            ReportKind::Daily,
            period(),
            vec![day("2026-12-01", 100, 20.0)],
            chrono::Utc::now().with_timezone(&tz),
        );
        assert!(traffic_line(&data, Language::En).contains("Public traffic"));
        assert!(traffic_line(&data, Language::Zh).contains("公网流量"));
    }
}
