//! One collected sample and its component metrics.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sample {
    /// Unix timestamp (seconds).
    pub ts: i64,
    /// Measured interval used to derive rates.
    pub interval_ms: u64,
    pub uptime_secs: u64,
    pub cpu: CpuSample,
    pub load: LoadSample,
    pub mem: MemSample,
    pub pressure: Option<PressureSample>,
    pub disks: Vec<DiskUsage>,
    pub disk_io: Vec<DiskIo>,
    pub nets: Vec<NetIface>,
    pub net_totals: NetTotals,
    pub sockstat: Option<Sockstat>,
    pub procs: Option<ProcSample>,
    pub fds: Option<FdSample>,
    pub entropy: Option<u32>,
    pub conntrack: Option<ConntrackSample>,
    pub temp_max_c: Option<f32>,
}

impl Sample {
    pub fn mem_usage_pct(&self) -> f64 {
        if self.mem.total_bytes == 0 {
            0.0
        } else {
            self.mem.used_bytes as f64 / self.mem.total_bytes as f64 * 100.0
        }
    }

    pub fn swap_usage_pct(&self) -> f64 {
        if self.mem.swap_total_bytes == 0 {
            0.0
        } else {
            self.mem.swap_used_bytes as f64 / self.mem.swap_total_bytes as f64 * 100.0
        }
    }

    pub fn max_disk_usage_pct(&self) -> f64 {
        self.disks
            .iter()
            .map(|d| d.usage_pct as f64)
            .fold(0.0, f64::max)
    }

    pub fn public_tx_utilization(&self, cap_bps: Option<f64>) -> Option<f64> {
        cap_bps
            .filter(|cap| *cap > 0.0)
            .map(|cap| self.net_totals.public_tx_bps / cap * 100.0)
    }

    pub fn public_rx_utilization(&self, cap_bps: Option<f64>) -> Option<f64> {
        cap_bps
            .filter(|cap| *cap > 0.0)
            .map(|cap| self.net_totals.public_rx_bps / cap * 100.0)
    }

    pub fn public_max_utilization(
        &self,
        up_cap: Option<f64>,
        down_cap: Option<f64>,
    ) -> Option<f64> {
        match (
            self.public_tx_utilization(up_cap),
            self.public_rx_utilization(down_cap),
        ) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CpuSample {
    /// Busy percentage excluding iowait.
    pub usage_pct: f32,
    pub user_pct: f32,
    pub nice_pct: f32,
    pub system_pct: f32,
    pub idle_pct: f32,
    pub iowait_pct: f32,
    pub irq_pct: f32,
    pub softirq_pct: f32,
    pub steal_pct: f32,
    pub cores: u32,
    /// Busy percentage of each logical CPU. Empty when the kernel or a cached
    /// sample did not provide per-core counters.
    #[serde(default)]
    pub core_usage: Vec<f32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoadSample {
    pub load1: f32,
    pub load5: f32,
    pub load15: f32,
    pub running: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemSample {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub buffers_bytes: u64,
    pub cached_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub dirty_bytes: u64,
    pub writeback_bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PressureSample {
    pub cpu_some: PressureLine,
    pub mem_some: PressureLine,
    pub mem_full: PressureLine,
    pub io_some: PressureLine,
    pub io_full: PressureLine,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PressureLine {
    pub avg10: f32,
    pub avg60: f32,
    pub avg300: f32,
    pub total_us: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskUsage {
    pub mount: String,
    pub device: String,
    pub fs: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
    pub usage_pct: f32,
    pub inodes_total: u64,
    pub inodes_used: u64,
    pub inode_usage_pct: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskIo {
    pub device: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub read_iops: f64,
    pub write_iops: f64,
    pub util_pct: f32,
    pub await_ms: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IfaceKind {
    Public,
    Private,
    #[default]
    Unknown,
}

impl IfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            IfaceKind::Public => "public",
            IfaceKind::Private => "private",
            IfaceKind::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetIface {
    pub name: String,
    pub kind: IfaceKind,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_pps: f64,
    pub tx_pps: f64,
    pub rx_bytes_total: u64,
    pub tx_bytes_total: u64,
    pub rx_errors_total: u64,
    pub tx_errors_total: u64,
    pub rx_drops_total: u64,
    pub tx_drops_total: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetTotals {
    pub public_rx_bps: f64,
    pub public_tx_bps: f64,
    pub private_rx_bps: f64,
    pub private_tx_bps: f64,
    pub unknown_rx_bps: f64,
    pub unknown_tx_bps: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sockstat {
    pub tcp_inuse: u64,
    pub tcp_tw: u64,
    pub tcp_alloc: u64,
    pub sockets_used: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProcSample {
    pub running: u32,
    pub blocked: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FdSample {
    pub allocated: u64,
    pub max: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConntrackSample {
    pub count: u64,
    pub max: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentages_handle_zero_totals() {
        let s = Sample::default();
        assert_eq!(s.mem_usage_pct(), 0.0);
        assert_eq!(s.swap_usage_pct(), 0.0);
        assert_eq!(s.max_disk_usage_pct(), 0.0);
        assert_eq!(s.public_max_utilization(None, None), None);
        assert_eq!(s.public_max_utilization(Some(1.0), Some(1.0)), Some(0.0));
    }

    #[test]
    fn percentages_are_computed() {
        let mut s = Sample::default();
        s.mem.total_bytes = 1000;
        s.mem.used_bytes = 250;
        s.mem.swap_total_bytes = 100;
        s.mem.swap_used_bytes = 10;
        s.net_totals.public_tx_bps = 50.0;
        s.net_totals.public_rx_bps = 100.0;
        assert_eq!(s.mem_usage_pct(), 25.0);
        assert_eq!(s.swap_usage_pct(), 10.0);
        assert_eq!(
            s.public_max_utilization(Some(100.0), Some(200.0)),
            Some(50.0)
        );
    }
}
