//! Memory, pressure, socket, file-descriptor, entropy and conntrack metrics.

use std::collections::HashMap;
use std::fs;
use std::io;

use crate::sample::{ConntrackSample, FdSample, MemSample, PressureLine, PressureSample, Sockstat};

pub fn parse_meminfo(text: &str) -> MemSample {
    let mut values: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((key, rest)) = line.split_once(':') {
            if let Some(raw) = rest.split_whitespace().next() {
                if let Ok(v) = raw.parse::<u64>() {
                    values.insert(key.trim(), v);
                }
            }
        }
    }
    let kb = |key: &str| values.get(key).copied().unwrap_or(0).saturating_mul(1024);
    let total = kb("MemTotal");
    let free = kb("MemFree");
    let buffers = kb("Buffers");
    let cached_raw = kb("Cached");
    let sreclaimable = kb("SReclaimable");
    let shmem = kb("Shmem");
    let cached = cached_raw
        .saturating_add(sreclaimable)
        .saturating_sub(shmem);
    let available = {
        let reported = kb("MemAvailable");
        if reported > 0 {
            reported
        } else {
            free.saturating_add(buffers).saturating_add(cached)
        }
    };
    let swap_total = kb("SwapTotal");
    let swap_free = kb("SwapFree");
    MemSample {
        total_bytes: total,
        available_bytes: available.min(total),
        used_bytes: total.saturating_sub(available.min(total)),
        free_bytes: free,
        buffers_bytes: buffers,
        cached_bytes: cached,
        swap_total_bytes: swap_total,
        swap_used_bytes: swap_total.saturating_sub(swap_free),
        dirty_bytes: kb("Dirty"),
        writeback_bytes: kb("Writeback"),
    }
}

pub fn read_meminfo() -> io::Result<MemSample> {
    let text = fs::read_to_string("/proc/meminfo")?;
    Ok(parse_meminfo(&text))
}

pub fn parse_pressure_line(text: &str) -> PressureLine {
    let mut line = PressureLine::default();
    for part in text.split_whitespace() {
        if let Some((key, value)) = part.split_once('=') {
            match key {
                "avg10" => line.avg10 = value.parse().unwrap_or(0.0),
                "avg60" => line.avg60 = value.parse().unwrap_or(0.0),
                "avg300" => line.avg300 = value.parse().unwrap_or(0.0),
                "total" => line.total_us = value.parse().unwrap_or(0),
                _ => {}
            }
        }
    }
    line
}

/// Parse a PSI file and return (some, full).
pub fn parse_pressure_file(text: &str) -> (PressureLine, PressureLine) {
    let mut some = PressureLine::default();
    let mut full = PressureLine::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("some ") {
            some = parse_pressure_line(rest);
        } else if let Some(rest) = line.strip_prefix("full ") {
            full = parse_pressure_line(rest);
        }
    }
    (some, full)
}

fn read_optional(path: &str) -> Option<String> {
    fs::read_to_string(path).ok()
}

pub fn read_pressure() -> Option<PressureSample> {
    let cpu = read_optional("/proc/pressure/cpu");
    let mem = read_optional("/proc/pressure/memory");
    let io = read_optional("/proc/pressure/io");
    if cpu.is_none() && mem.is_none() && io.is_none() {
        return None;
    }
    let (cpu_some, _) = cpu.as_deref().map(parse_pressure_file).unwrap_or_default();
    let (mem_some, mem_full) = mem.as_deref().map(parse_pressure_file).unwrap_or_default();
    let (io_some, io_full) = io.as_deref().map(parse_pressure_file).unwrap_or_default();
    Some(PressureSample {
        cpu_some,
        mem_some,
        mem_full,
        io_some,
        io_full,
    })
}

fn parse_kv_pairs(text: &str) -> HashMap<String, u64> {
    let mut map = HashMap::new();
    let mut parts = text.split_whitespace();
    while let Some(key) = parts.next() {
        if let Some(value) = parts.next() {
            if let Ok(v) = value.parse::<u64>() {
                map.insert(key.trim_end_matches(':').to_string(), v);
            }
        }
    }
    map
}

pub fn parse_sockstat(text: &str) -> Sockstat {
    let mut out = Sockstat::default();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("TCP:") {
            let map = parse_kv_pairs(rest);
            out.tcp_inuse = out
                .tcp_inuse
                .saturating_add(*map.get("inuse").unwrap_or(&0));
            out.tcp_tw = out.tcp_tw.saturating_add(*map.get("tw").unwrap_or(&0));
            out.tcp_alloc = out
                .tcp_alloc
                .saturating_add(*map.get("alloc").unwrap_or(&0));
        } else if let Some(rest) = line.strip_prefix("TCP6:") {
            let map = parse_kv_pairs(rest);
            out.tcp_inuse = out
                .tcp_inuse
                .saturating_add(*map.get("inuse").unwrap_or(&0));
            out.tcp_tw = out.tcp_tw.saturating_add(*map.get("tw").unwrap_or(&0));
            out.tcp_alloc = out
                .tcp_alloc
                .saturating_add(*map.get("alloc").unwrap_or(&0));
        } else if let Some(rest) = line.strip_prefix("sockets:") {
            let map = parse_kv_pairs(rest);
            out.sockets_used = *map.get("used").unwrap_or(&0);
        }
    }
    out
}

pub fn read_sockstat() -> Option<Sockstat> {
    read_optional("/proc/net/sockstat").map(|text| parse_sockstat(&text))
}

pub fn parse_file_nr(text: &str) -> Option<FdSample> {
    let mut parts = text.split_whitespace();
    let allocated = parts.next()?.parse().ok()?;
    let _unused: u64 = parts.next()?.parse().ok()?;
    let max = parts.next()?.parse().ok()?;
    Some(FdSample { allocated, max })
}

pub fn read_file_nr() -> Option<FdSample> {
    read_optional("/proc/sys/fs/file-nr").and_then(|t| parse_file_nr(&t))
}

pub fn read_entropy() -> Option<u32> {
    read_optional("/proc/sys/kernel/random/entropy_avail")
        .and_then(|t| t.trim().parse::<u32>().ok())
}

pub fn read_conntrack() -> Option<ConntrackSample> {
    let count = read_optional("/proc/sys/net/netfilter/nf_conntrack_count")?
        .trim()
        .parse::<u64>()
        .ok()?;
    let max = read_optional("/proc/sys/net/netfilter/nf_conntrack_max")
        .and_then(|t| t.trim().parse::<u64>().ok())
        .unwrap_or(0);
    Some(ConntrackSample { count, max })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMINFO: &str = "\
MemTotal:       16384000 kB
MemFree:         1000000 kB
MemAvailable:    8000000 kB
Buffers:          200000 kB
Cached:          4000000 kB
SReclaimable:     300000 kB
Shmem:            100000 kB
SwapTotal:       2000000 kB
SwapFree:        1500000 kB
Dirty:              1024 kB
Writeback:             0 kB
";

    #[test]
    fn parses_meminfo() {
        let m = parse_meminfo(MEMINFO);
        assert_eq!(m.total_bytes, 16_384_000 * 1024);
        assert_eq!(m.available_bytes, 8_000_000 * 1024);
        assert_eq!(m.used_bytes, (16_384_000 - 8_000_000) * 1024);
        assert_eq!(m.cached_bytes, (4_000_000 + 300_000 - 100_000) * 1024);
        assert_eq!(m.swap_used_bytes, 500_000 * 1024);
    }

    #[test]
    fn falls_back_to_free_plus_buffers_plus_cached() {
        let text = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 200 kB\n";
        let m = parse_meminfo(text);
        assert_eq!(m.available_bytes, 350 * 1024);
    }

    #[test]
    fn parses_pressure() {
        let text = "some avg10=1.23 avg60=0.50 avg300=0.10 total=123456\n\
                    full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n";
        let (some, full) = parse_pressure_file(text);
        assert_eq!(some.avg10, 1.23);
        assert_eq!(some.total_us, 123456);
        assert_eq!(full.avg10, 0.0);
    }

    #[test]
    fn parses_sockstat() {
        let text = "sockets: used 123\nTCP: inuse 5 orphan 0 tw 2 alloc 8 mem 1\n\
                    TCP6: inuse 3 orphan 0 tw 1 alloc 4 mem 1\n";
        let s = parse_sockstat(text);
        assert_eq!(s.sockets_used, 123);
        assert_eq!(s.tcp_inuse, 8);
        assert_eq!(s.tcp_tw, 3);
        assert_eq!(s.tcp_alloc, 12);
    }

    #[test]
    fn parses_file_nr() {
        let f = parse_file_nr("1024\t0\t9223372036854775807\n").unwrap();
        assert_eq!(f.allocated, 1024);
        assert_eq!(f.max, 9223372036854775807);
    }
}
