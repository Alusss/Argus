//! Load, uptime, process counts, temperature and host information.

use std::fs;
use std::path::Path;

use crate::sample::{LoadSample, ProcSample};

pub fn parse_loadavg(text: &str) -> LoadSample {
    let mut parts = text.split_whitespace();
    let load1 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let load5 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let load15 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let (running, total) = parts
        .next()
        .and_then(|v| v.split_once('/'))
        .map(|(a, b)| (a.parse::<u32>().unwrap_or(0), b.parse::<u32>().unwrap_or(0)))
        .unwrap_or((0, 0));
    LoadSample {
        load1,
        load5,
        load15,
        running,
        total,
    }
}

pub fn read_loadavg() -> LoadSample {
    fs::read_to_string("/proc/loadavg")
        .map(|t| parse_loadavg(&t))
        .unwrap_or_default()
}

pub fn parse_uptime(text: &str) -> u64 {
    text.split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0)
        .max(0.0) as u64
}

pub fn read_uptime() -> u64 {
    fs::read_to_string("/proc/uptime")
        .map(|t| parse_uptime(&t))
        .unwrap_or(0)
}

pub fn parse_proc_counts(text: &str) -> (u32, u32) {
    let mut running = 0;
    let mut blocked = 0;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("procs_running ") {
            running = rest.trim().parse().unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("procs_blocked ") {
            blocked = rest.trim().parse().unwrap_or(0);
        }
    }
    (running, blocked)
}

pub fn count_processes() -> u32 {
    let Ok(entries) = fs::read_dir("/proc") else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .map(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                .unwrap_or(false)
        })
        .count() as u32
}

pub fn read_proc_sample() -> Option<ProcSample> {
    let stat = fs::read_to_string("/proc/stat").ok()?;
    let (running, blocked) = parse_proc_counts(&stat);
    Some(ProcSample {
        running,
        blocked,
        total: count_processes(),
    })
}

/// Highest hwmon temperature in degrees Celsius, if any sensor is readable.
pub fn read_temp_max() -> Option<f32> {
    let base = Path::new("/sys/class/hwmon");
    let entries = fs::read_dir(base).ok()?;
    let mut max: Option<f32> = None;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(files) = fs::read_dir(&dir) else {
            continue;
        };
        for file in files.flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.starts_with("temp") || !name.ends_with("_input") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(file.path()) else {
                continue;
            };
            let Ok(milli) = raw.trim().parse::<i64>() else {
                continue;
            };
            let celsius = milli as f32 / 1000.0;
            if (-40.0..=200.0).contains(&celsius) {
                max = Some(max.map_or(celsius, |m: f32| m.max(celsius)));
            }
        }
    }
    max
}

#[derive(Debug, Clone, Default)]
pub struct SystemInfo {
    pub hostname: String,
    pub kernel: String,
    pub distro: String,
    pub cpu_model: String,
    pub cores: u32,
    pub mem_total_bytes: u64,
}

pub fn read_system_info(cores: u32, mem_total_bytes: u64) -> SystemInfo {
    let hostname = nix::unistd::gethostname()
        .ok()
        .and_then(|s| s.into_string().ok())
        .unwrap_or_else(|| "unknown-host".into());
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let distro = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("PRETTY_NAME=")
                    .map(|v| v.trim_matches('"').to_string())
            })
        })
        .unwrap_or_else(|| "Linux".to_string());
    let cpu_model = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                if key.trim() == "model name" {
                    Some(value.trim().to_string())
                } else {
                    None
                }
            })
        })
        .unwrap_or_else(|| "Unknown CPU".to_string());
    SystemInfo {
        hostname,
        kernel,
        distro,
        cpu_model,
        cores,
        mem_total_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_loadavg() {
        let l = parse_loadavg("0.52 0.58 0.59 2/345 12345\n");
        assert_eq!(l.load1, 0.52);
        assert_eq!(l.load5, 0.58);
        assert_eq!(l.load15, 0.59);
        assert_eq!(l.running, 2);
        assert_eq!(l.total, 345);
    }

    #[test]
    fn parses_uptime() {
        assert_eq!(parse_uptime("12345.67 999.0\n"), 12345);
    }

    #[test]
    fn parses_proc_counts() {
        let text = "cpu 1 2 3\nprocs_running 3\nprocs_blocked 1\n";
        assert_eq!(parse_proc_counts(text), (3, 1));
    }
}
