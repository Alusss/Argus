//! Network interface counters from /proc/net/dev and interface classification.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use nix::ifaddrs::getifaddrs;

use crate::config::NetworkConfig;
use crate::sample::{IfaceKind, NetIface, NetTotals};
use crate::util::matches_any;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NetCounters {
    pub rx_bytes: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub rx_drops: u64,
    pub tx_bytes: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub tx_drops: u64,
}

pub fn parse_net_dev(text: &str) -> BTreeMap<String, NetCounters> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((name, rest)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains('|') {
            continue;
        }
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 16 {
            continue;
        }
        let num = |idx: usize| fields[idx].parse::<u64>().unwrap_or(0);
        out.insert(
            name.to_string(),
            NetCounters {
                rx_bytes: num(0),
                rx_packets: num(1),
                rx_errors: num(2),
                rx_drops: num(3),
                tx_bytes: num(8),
                tx_packets: num(9),
                tx_errors: num(10),
                tx_drops: num(11),
            },
        );
    }
    out
}

pub fn read_net_dev(collect_exclude: &[String]) -> BTreeMap<String, NetCounters> {
    let Ok(text) = fs::read_to_string("/proc/net/dev") else {
        return BTreeMap::new();
    };
    let mut map = parse_net_dev(&text);
    map.retain(|name, _| name != "lo" && !matches_any(collect_exclude, name));
    map
}

pub fn ipv4_is_public(ip: Ipv4Addr) -> bool {
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || is_cgnat(ip))
}

fn is_cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

pub fn ipv6_is_public(ip: Ipv6Addr) -> bool {
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local())
}

fn classify_ip(ip: IpAddr) -> Option<IfaceKind> {
    match ip {
        IpAddr::V4(v4) => {
            if ipv4_is_public(v4) {
                Some(IfaceKind::Public)
            } else if v4.is_loopback() || v4.is_unspecified() {
                None
            } else {
                Some(IfaceKind::Private)
            }
        }
        IpAddr::V6(v6) => {
            if ipv6_is_public(v6) {
                Some(IfaceKind::Public)
            } else if v6.is_loopback() || v6.is_unspecified() {
                None
            } else {
                Some(IfaceKind::Private)
            }
        }
    }
}

/// Classify interfaces by configured overrides first, then by IP scope.
pub fn classify_interfaces(cfg: &NetworkConfig) -> HashMap<String, IfaceKind> {
    let mut observed: HashMap<String, (bool, bool)> = HashMap::new();
    if let Ok(addrs) = getifaddrs() {
        for ifaddr in addrs {
            let name = ifaddr.interface_name;
            let mut kind = None;
            if let Some(addr) = ifaddr.address {
                if let Some(v4) = addr.as_sockaddr_in() {
                    kind = classify_ip(IpAddr::V4(v4.ip()));
                } else if let Some(v6) = addr.as_sockaddr_in6() {
                    kind = classify_ip(IpAddr::V6(v6.ip()));
                }
            }
            if let Some(kind) = kind {
                let entry = observed.entry(name).or_insert((false, false));
                match kind {
                    IfaceKind::Public => entry.0 = true,
                    IfaceKind::Private => entry.1 = true,
                    IfaceKind::Unknown => {}
                }
            }
        }
    }

    let mut out = HashMap::new();
    for name in observed.keys() {
        let kind = if cfg.public_interfaces.iter().any(|n| n == name) {
            IfaceKind::Public
        } else if cfg.private_interfaces.iter().any(|n| n == name) {
            IfaceKind::Private
        } else {
            let (public, private) = observed[name];
            if public {
                IfaceKind::Public
            } else if private {
                IfaceKind::Private
            } else {
                IfaceKind::Unknown
            }
        };
        out.insert(name.clone(), kind);
    }
    for name in cfg
        .public_interfaces
        .iter()
        .chain(cfg.private_interfaces.iter())
    {
        out.entry(name.clone()).or_insert_with(|| {
            if cfg.public_interfaces.iter().any(|n| n == name) {
                IfaceKind::Public
            } else {
                IfaceKind::Private
            }
        });
    }
    out
}

fn delta(curr: u64, prev: u64) -> u64 {
    curr.saturating_sub(prev)
}

pub fn net_from(
    prev: &BTreeMap<String, NetCounters>,
    curr: &BTreeMap<String, NetCounters>,
    interval_ms: u64,
    kinds: &HashMap<String, IfaceKind>,
) -> (Vec<NetIface>, NetTotals) {
    let dt = (interval_ms.max(1) as f64) / 1000.0;
    let mut interfaces = Vec::with_capacity(curr.len());
    let mut totals = NetTotals::default();
    for (name, now) in curr {
        // A newly seen interface (hot-plug, first sample after start) has no
        // baseline. Reporting the cumulative counter as one interval's traffic
        // would create a false bandwidth spike, so emit a zero rate for this
        // cycle; the counter itself is still recorded for the next delta.
        let (rx_bytes, tx_bytes, rx_packets, tx_packets) = match prev.get(name) {
            Some(old) => (
                delta(now.rx_bytes, old.rx_bytes),
                delta(now.tx_bytes, old.tx_bytes),
                delta(now.rx_packets, old.rx_packets),
                delta(now.tx_packets, old.tx_packets),
            ),
            None => (0, 0, 0, 0),
        };
        let iface = NetIface {
            name: name.clone(),
            kind: kinds.get(name).copied().unwrap_or(IfaceKind::Unknown),
            rx_bps: rx_bytes as f64 / dt,
            tx_bps: tx_bytes as f64 / dt,
            rx_pps: rx_packets as f64 / dt,
            tx_pps: tx_packets as f64 / dt,
            rx_bytes_total: now.rx_bytes,
            tx_bytes_total: now.tx_bytes,
            rx_errors_total: now.rx_errors,
            tx_errors_total: now.tx_errors,
            rx_drops_total: now.rx_drops,
            tx_drops_total: now.tx_drops,
        };
        match iface.kind {
            IfaceKind::Public => {
                totals.public_rx_bps += iface.rx_bps;
                totals.public_tx_bps += iface.tx_bps;
            }
            IfaceKind::Private => {
                totals.private_rx_bps += iface.rx_bps;
                totals.private_tx_bps += iface.tx_bps;
            }
            IfaceKind::Unknown => {
                totals.unknown_rx_bps += iface.rx_bps;
                totals.unknown_tx_bps += iface.tx_bps;
            }
        }
        interfaces.push(iface);
    }
    (interfaces, totals)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET_DEV: &str = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
  eth0: 5000 50 1 2 0 0 0 0 7000 70 3 4 0 0 0 0
";

    #[test]
    fn parses_net_dev() {
        let map = parse_net_dev(NET_DEV);
        assert_eq!(map.len(), 2);
        let eth0 = map.get("eth0").unwrap();
        assert_eq!(eth0.rx_bytes, 5000);
        assert_eq!(eth0.rx_packets, 50);
        assert_eq!(eth0.rx_errors, 1);
        assert_eq!(eth0.rx_drops, 2);
        assert_eq!(eth0.tx_bytes, 7000);
        assert_eq!(eth0.tx_errors, 3);
        assert_eq!(eth0.tx_drops, 4);
    }

    #[test]
    fn computes_rates_and_totals() {
        let prev = BTreeMap::from([(
            "eth0".to_string(),
            NetCounters {
                rx_bytes: 1000,
                tx_bytes: 2000,
                ..Default::default()
            },
        )]);
        let curr = BTreeMap::from([(
            "eth0".to_string(),
            NetCounters {
                rx_bytes: 3000,
                tx_bytes: 6000,
                ..Default::default()
            },
        )]);
        let kinds = HashMap::from([("eth0".to_string(), IfaceKind::Public)]);
        let (ifaces, totals) = net_from(&prev, &curr, 2000, &kinds);
        assert_eq!(ifaces.len(), 1);
        assert!((ifaces[0].rx_bps - 1000.0).abs() < 0.01);
        assert!((ifaces[0].tx_bps - 2000.0).abs() < 0.01);
        assert_eq!(totals.public_rx_bps, 1000.0);
        assert_eq!(totals.public_tx_bps, 2000.0);
    }

    #[test]
    fn long_wall_gap_divides_by_the_full_window() {
        let prev = BTreeMap::from([(
            "eth0".to_string(),
            NetCounters {
                rx_bytes: 1000,
                tx_bytes: 2_000,
                ..Default::default()
            },
        )]);
        // 7_742_986 bytes over 21s is ~2.95 Mbps, not the 6.14 Mbps that
        // dividing by a stale 10s interval would report.
        let curr = BTreeMap::from([(
            "eth0".to_string(),
            NetCounters {
                rx_bytes: 1000,
                tx_bytes: 7_744_986,
                ..Default::default()
            },
        )]);
        let kinds = HashMap::from([("eth0".to_string(), IfaceKind::Public)]);
        let (ifaces, _) = net_from(&prev, &curr, 21_000, &kinds);
        assert!((ifaces[0].tx_bps - 368_713.62).abs() < 1.0);
    }

    #[test]
    fn ip_scope_helpers() {
        assert!(ipv4_is_public(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!ipv4_is_public(Ipv4Addr::new(10, 0, 0, 1)));
        assert!(!ipv4_is_public(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(!ipv4_is_public(Ipv4Addr::new(192, 168, 1, 1)));
        assert!(ipv6_is_public("2001:4860:4860::8888".parse().unwrap()));
        assert!(!ipv6_is_public("fd00::1".parse().unwrap()));
        assert!(!ipv6_is_public("fe80::1".parse().unwrap()));
    }
}
