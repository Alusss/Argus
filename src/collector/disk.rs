//! Filesystem usage from statvfs and disk throughput from /proc/diskstats.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::config::CollectConfig;
use crate::sample::{DiskIo, DiskUsage};
use crate::util::matches_any;

const PSEUDO_FILESYSTEMS: &[&str] = &[
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "tmpfs",
    "cgroup",
    "cgroup2",
    "pstore",
    "securityfs",
    "debugfs",
    "tracefs",
    "configfs",
    "fusectl",
    "mqueue",
    "hugetlbfs",
    "bpf",
    "autofs",
    "binfmt_misc",
    "rpc_pipefs",
    "nsfs",
    "squashfs",
    "fuse.lxcfs",
    "fuse.gvfsd-fuse",
    "fuse.portal",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub device: String,
    pub mount: String,
    pub fs: String,
}

fn unescape_mount(value: &str) -> String {
    value
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

pub fn parse_mounts(text: &str) -> Vec<MountEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 3 {
            continue;
        }
        let mount = unescape_mount(fields[1]);
        if !seen.insert(mount.clone()) {
            continue;
        }
        out.push(MountEntry {
            device: unescape_mount(fields[0]),
            mount,
            fs: fields[2].to_string(),
        });
    }
    out
}

pub fn read_mounts() -> Vec<MountEntry> {
    fs::read_to_string("/proc/self/mounts")
        .or_else(|_| fs::read_to_string("/proc/mounts"))
        .map(|text| parse_mounts(&text))
        .unwrap_or_default()
}

fn stat_mount(entry: &MountEntry) -> Option<DiskUsage> {
    let stat = nix::sys::statvfs::statvfs(entry.mount.as_str()).ok()?;
    let block = stat.fragment_size();
    let total = stat.blocks().saturating_mul(block);
    let free = stat.blocks_free().saturating_mul(block);
    let avail = stat.blocks_available().saturating_mul(block);
    let used = total.saturating_sub(free);
    let denom = used.saturating_add(avail);
    let usage_pct = if denom == 0 {
        0.0
    } else {
        used as f64 / denom as f64 * 100.0
    };
    let inodes_total = stat.files();
    let inodes_used = inodes_total.saturating_sub(stat.files_free());
    let inode_usage_pct = if inodes_total == 0 {
        0.0
    } else {
        inodes_used as f64 / inodes_total as f64 * 100.0
    };
    Some(DiskUsage {
        mount: entry.mount.clone(),
        device: entry.device.clone(),
        fs: entry.fs.clone(),
        total_bytes: total,
        used_bytes: used,
        avail_bytes: avail,
        usage_pct: usage_pct as f32,
        inodes_total,
        inodes_used,
        inode_usage_pct: inode_usage_pct as f32,
    })
}

fn dedupe_mounts(mut mounts: Vec<DiskUsage>) -> Vec<DiskUsage> {
    // Bind mounts (for example the private /var/tmp systemd creates when
    // PrivateTmp=yes) report identical filesystem statistics. Keep the
    // shortest mount path so the real mount point wins.
    mounts.sort_by(|a, b| {
        a.mount
            .len()
            .cmp(&b.mount.len())
            .then_with(|| a.mount.cmp(&b.mount))
    });
    let mut seen = HashSet::new();
    mounts.retain(|m| {
        seen.insert((
            m.device.clone(),
            m.fs.clone(),
            m.total_bytes,
            m.used_bytes,
            m.avail_bytes,
        ))
    });
    mounts.sort_by(|a, b| a.mount.cmp(&b.mount));
    mounts
}

pub fn read_disk_usage(cfg: &CollectConfig) -> Vec<DiskUsage> {
    let mounts: Vec<DiskUsage> = read_mounts()
        .into_iter()
        .filter(|m| !PSEUDO_FILESYSTEMS.contains(&m.fs.as_str()))
        .filter(|m| !matches_any(&cfg.mount_exclude, &m.mount))
        .filter_map(|m| stat_mount(&m))
        .collect();
    dedupe_mounts(mounts)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskCounters {
    pub reads: u64,
    pub sectors_read: u64,
    pub ms_reading: u64,
    pub writes: u64,
    pub sectors_written: u64,
    pub ms_writing: u64,
    pub ios_in_progress: u64,
    pub ms_io: u64,
}

pub fn parse_diskstats(text: &str) -> HashMap<String, DiskCounters> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 14 {
            continue;
        }
        let name = fields[2].to_string();
        let num = |idx: usize| fields[idx].parse::<u64>().unwrap_or(0);
        out.insert(
            name,
            DiskCounters {
                reads: num(3),
                sectors_read: num(5),
                ms_reading: num(6),
                writes: num(7),
                sectors_written: num(9),
                ms_writing: num(10),
                ios_in_progress: num(11),
                ms_io: num(12),
            },
        );
    }
    out
}

fn is_physical_disk(name: &str) -> bool {
    if !has_physical_prefix(name) {
        return false;
    }
    let sys_block = Path::new("/sys/block");
    if sys_block.exists() {
        sys_block.join(name).exists()
    } else {
        true
    }
}

fn has_physical_prefix(name: &str) -> bool {
    const PREFIXES: &[&str] = &["sd", "vd", "xvd", "hd", "nvme", "mmcblk"];
    if !PREFIXES.iter().any(|p| name.starts_with(p)) {
        return false;
    }
    // Whole-disk names for sd/vd/xvd/hd never end in a digit; partitions do.
    // nvme0n1 and mmcblk0 are whole disks and may end in a digit.
    if name.starts_with("nvme") || name.starts_with("mmcblk") {
        return true;
    }
    !name.chars().last().is_some_and(|c| c.is_ascii_digit())
}

pub fn read_diskstats(cfg: &CollectConfig) -> HashMap<String, DiskCounters> {
    if !cfg.disk_io {
        return HashMap::new();
    }
    let Ok(text) = fs::read_to_string("/proc/diskstats") else {
        return HashMap::new();
    };
    let mut counters = parse_diskstats(&text);
    counters.retain(|name, _| is_physical_disk(name));
    counters
}

fn delta(curr: u64, prev: u64) -> u64 {
    curr.saturating_sub(prev)
}

pub fn disk_io_from(
    prev: &HashMap<String, DiskCounters>,
    curr: &HashMap<String, DiskCounters>,
    interval_ms: u64,
) -> Vec<DiskIo> {
    let dt_secs = (interval_ms.max(1) as f64) / 1000.0;
    let mut out = Vec::with_capacity(curr.len());
    for (name, now) in curr {
        // A newly seen disk has no baseline; treating its cumulative counters
        // as a single interval would produce a false IO spike.
        let (sectors_read, sectors_written, reads, writes, ms_io, wait_ms) = match prev.get(name) {
            Some(old) => (
                delta(now.sectors_read, old.sectors_read),
                delta(now.sectors_written, old.sectors_written),
                delta(now.reads, old.reads),
                delta(now.writes, old.writes),
                delta(now.ms_io, old.ms_io),
                delta(now.ms_reading, old.ms_reading)
                    .saturating_add(delta(now.ms_writing, old.ms_writing)),
            ),
            None => (0, 0, 0, 0, 0, 0),
        };
        let ios = reads.saturating_add(writes);
        let util = (ms_io as f64 / (dt_secs * 1000.0) * 100.0).clamp(0.0, 100.0);
        let await_ms = if ios > 0 {
            wait_ms as f64 / ios as f64
        } else {
            0.0
        };
        out.push(DiskIo {
            device: name.clone(),
            read_bps: sectors_read as f64 * 512.0 / dt_secs,
            write_bps: sectors_written as f64 * 512.0 / dt_secs,
            read_iops: reads as f64 / dt_secs,
            write_iops: writes as f64 / dt_secs,
            util_pct: util as f32,
            await_ms: await_ms as f32,
        });
    }
    out.sort_by(|a, b| a.device.cmp(&b.device));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mounts_and_unescapes() {
        let text = "/dev/sda1 / ext4 rw,relatime 0 0\n\
                    /dev/sdb1 /mnt/my\\040disk xfs rw 0 0\n\
                    proc /proc proc rw 0 0\n";
        let mounts = parse_mounts(text);
        assert_eq!(mounts.len(), 3);
        assert_eq!(mounts[1].mount, "/mnt/my disk");
    }

    #[test]
    fn parses_diskstats() {
        let text = "   8       0 sda 100 0 2000 50 200 0 4000 80 0 130 0\n\
                       8       1 sda1 10 0 100 5 20 0 200 8 0 13 0\n";
        let map = parse_diskstats(text);
        assert_eq!(map.len(), 2);
        let sda = map.get("sda").unwrap();
        assert_eq!(sda.reads, 100);
        assert_eq!(sda.sectors_read, 2000);
        assert_eq!(sda.writes, 200);
        assert_eq!(sda.sectors_written, 4000);
        assert_eq!(sda.ms_io, 130);
    }

    #[test]
    fn computes_io_rates_and_handles_resets() {
        let prev = HashMap::from([(
            "sda".to_string(),
            DiskCounters {
                reads: 100,
                sectors_read: 2000,
                ms_reading: 50,
                writes: 100,
                sectors_written: 2000,
                ms_writing: 50,
                ms_io: 100,
                ..Default::default()
            },
        )]);
        let curr = HashMap::from([(
            "sda".to_string(),
            DiskCounters {
                reads: 110,
                sectors_read: 2200,
                ms_reading: 55,
                writes: 120,
                sectors_written: 2400,
                ms_writing: 60,
                ms_io: 120,
                ..Default::default()
            },
        )]);
        let io = disk_io_from(&prev, &curr, 10_000);
        assert_eq!(io.len(), 1);
        assert!((io[0].read_bps - 10_240.0).abs() < 0.1);
        assert!((io[0].write_bps - 20_480.0).abs() < 0.1);
        assert!((io[0].read_iops - 1.0).abs() < 0.01);
        assert!((io[0].write_iops - 2.0).abs() < 0.01);

        let reset = HashMap::from([("sda".to_string(), DiskCounters::default())]);
        let io = disk_io_from(&curr, &reset, 10_000);
        assert_eq!(io[0].read_bps, 0.0);
    }

    #[test]
    fn dedupes_bind_mounts_of_the_same_filesystem() {
        let usage = |mount: &str, total: u64, used: u64| DiskUsage {
            mount: mount.to_string(),
            device: "/dev/vda3".to_string(),
            fs: "ext4".to_string(),
            total_bytes: total,
            used_bytes: used,
            avail_bytes: total - used,
            usage_pct: 0.0,
            inodes_total: 0,
            inodes_used: 0,
            inode_usage_pct: 0.0,
        };
        let mounts = vec![
            usage("/var/tmp", 100, 40),
            usage("/", 100, 40),
            usage("/boot/efi", 100, 10),
            usage("/srv", 100, 50),
        ];
        let out = dedupe_mounts(mounts);
        let names: Vec<&str> = out.iter().map(|m| m.mount.as_str()).collect();
        assert_eq!(names, vec!["/", "/boot/efi", "/srv"]);
    }

    #[test]
    fn filters_virtual_disks() {
        assert!(has_physical_prefix("sda"));
        assert!(has_physical_prefix("nvme0n1"));
        assert!(has_physical_prefix("vda"));
        assert!(!has_physical_prefix("loop0"));
        assert!(!has_physical_prefix("dm-0"));
        assert!(!has_physical_prefix("sda1"));
    }
}
