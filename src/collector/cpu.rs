//! CPU counters from /proc/stat.

use std::fs;
use std::io;

use crate::sample::CpuSample;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTimes {
    pub fn total(&self) -> u64 {
        self.user
            .saturating_add(self.nice)
            .saturating_add(self.system)
            .saturating_add(self.idle)
            .saturating_add(self.iowait)
            .saturating_add(self.irq)
            .saturating_add(self.softirq)
            .saturating_add(self.steal)
    }

    fn delta(&self, prev: &CpuTimes) -> CpuTimes {
        CpuTimes {
            user: self.user.saturating_sub(prev.user),
            nice: self.nice.saturating_sub(prev.nice),
            system: self.system.saturating_sub(prev.system),
            idle: self.idle.saturating_sub(prev.idle),
            iowait: self.iowait.saturating_sub(prev.iowait),
            irq: self.irq.saturating_sub(prev.irq),
            softirq: self.softirq.saturating_sub(prev.softirq),
            steal: self.steal.saturating_sub(prev.steal),
        }
    }

    /// Convert a counter delta into percentages.
    pub fn percentages(&self, prev: &CpuTimes, cores: u32) -> CpuSample {
        let d = self.delta(prev);
        let total = d.total();
        if total == 0 {
            return CpuSample {
                cores,
                ..CpuSample::default()
            };
        }
        let pct = |v: u64| (v as f64 / total as f64 * 100.0) as f32;
        let idle_all = d.idle.saturating_add(d.iowait);
        let busy = total.saturating_sub(idle_all);
        CpuSample {
            core_usage: Vec::new(),
            usage_pct: (busy as f64 / total as f64 * 100.0) as f32,
            user_pct: pct(d.user),
            nice_pct: pct(d.nice),
            system_pct: pct(d.system),
            idle_pct: pct(d.idle),
            iowait_pct: pct(d.iowait),
            irq_pct: pct(d.irq),
            softirq_pct: pct(d.softirq),
            steal_pct: pct(d.steal),
            cores,
        }
    }
}

fn parse_times(rest: &str) -> Option<CpuTimes> {
    let fields: Vec<u64> = rest
        .split_whitespace()
        .filter_map(|v| v.parse::<u64>().ok())
        .collect();
    if fields.len() < 8 {
        return None;
    }
    Some(CpuTimes {
        user: fields[0],
        nice: fields[1],
        system: fields[2],
        idle: fields[3],
        iowait: fields[4],
        irq: fields[5],
        softirq: fields[6],
        steal: fields[7],
    })
}

/// Parse the aggregate `cpu` line together with every per-core line.
pub fn parse_cpu_stat_full(text: &str) -> Option<(CpuTimes, Vec<CpuTimes>)> {
    let mut times = None;
    let mut cores = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("cpu") else {
            continue;
        };
        if rest.starts_with(' ') || rest.starts_with('\t') {
            times = parse_times(rest);
        } else if let Some((index, rest)) = rest.split_once(char::is_whitespace) {
            if !index.is_empty() && index.chars().all(|c| c.is_ascii_digit()) {
                if let Some(t) = parse_times(rest) {
                    cores.push(t);
                }
            }
        }
    }
    times.map(|t| (t, cores))
}

/// Parse the aggregate `cpu` line from /proc/stat and count per-core lines.
pub fn parse_cpu_stat(text: &str) -> Option<(CpuTimes, u32)> {
    parse_cpu_stat_full(text).map(|(times, cores)| (times, cores.len().max(1) as u32))
}

pub fn read_cpu() -> io::Result<(CpuTimes, Vec<CpuTimes>)> {
    let text = fs::read_to_string("/proc/stat")?;
    parse_cpu_stat_full(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no cpu line"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "\
cpu  100 2 50 800 10 1 2 3 0 0
cpu0 50 1 25 400 5 1 1 1 0 0
cpu1 50 1 25 400 5 0 1 2 0 0
intr 123
";

    #[test]
    fn parses_aggregate_and_cores() {
        let (times, cores) = parse_cpu_stat(STAT).unwrap();
        assert_eq!(times.user, 100);
        assert_eq!(times.steal, 3);
        assert_eq!(cores, 2);
    }

    #[test]
    fn computes_percentages() {
        let prev = CpuTimes {
            user: 100,
            idle: 100,
            ..Default::default()
        };
        let curr = CpuTimes {
            user: 150,
            system: 50,
            idle: 200,
            ..Default::default()
        };
        let pct = curr.percentages(&prev, 2);
        // delta: user 50, system 50, idle 100 -> total 200, busy 100
        assert!((pct.usage_pct - 50.0).abs() < 0.01);
        assert!((pct.user_pct - 25.0).abs() < 0.01);
        assert!((pct.system_pct - 25.0).abs() < 0.01);
        assert_eq!(pct.cores, 2);
    }

    #[test]
    fn zero_delta_is_safe() {
        let t = CpuTimes::default();
        let pct = t.percentages(&t, 1);
        assert_eq!(pct.usage_pct, 0.0);
    }
}
