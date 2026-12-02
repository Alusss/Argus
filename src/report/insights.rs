//! Rule-based analysis, alerts and conclusions for a report.

use crate::config::{Config, Language};
use crate::report::aggregate::ReportData;
use crate::util::{format_bytes, format_duration, format_pct, format_si_bytes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum InsightLevel {
    Good,
    Info,
    Warn,
    Critical,
}

impl InsightLevel {
    pub fn label(self, lang: Language) -> &'static str {
        match (self, lang) {
            (InsightLevel::Good, Language::En) => "Healthy",
            (InsightLevel::Good, Language::Zh) => "正常",
            (InsightLevel::Info, Language::En) => "Info",
            (InsightLevel::Info, Language::Zh) => "提示",
            (InsightLevel::Warn, Language::En) => "Warning",
            (InsightLevel::Warn, Language::Zh) => "警告",
            (InsightLevel::Critical, Language::En) => "Critical",
            (InsightLevel::Critical, Language::Zh) => "严重",
        }
    }

    pub fn css_color(self) -> &'static str {
        match self {
            InsightLevel::Good => "#16a34a",
            InsightLevel::Info => "#2563eb",
            InsightLevel::Warn => "#d97706",
            InsightLevel::Critical => "#dc2626",
        }
    }

    pub fn css_bg(self) -> &'static str {
        match self {
            InsightLevel::Good => "#dcfce7",
            InsightLevel::Info => "#dbeafe",
            InsightLevel::Warn => "#fef3c7",
            InsightLevel::Critical => "#fee2e2",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Insight {
    pub level: InsightLevel,
    pub title: String,
    pub detail: String,
}

fn t(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Zh => zh,
    }
}

pub fn overall_level(insights: &[Insight]) -> InsightLevel {
    // Informational findings (traffic, coverage notes) do not change the
    // overall health status; only warnings and critical findings do.
    insights
        .iter()
        .map(|i| i.level)
        .filter(|level| *level >= InsightLevel::Warn)
        .max()
        .unwrap_or(InsightLevel::Good)
}

/// Analyze the report data and produce ordered insights.
pub fn analyze(data: &ReportData, cfg: &Config) -> Vec<Insight> {
    let lang = data.language;
    let mut out = Vec::new();
    let a = &cfg.alerts;

    // CPU
    let cpu_level = if data.cpu.p95 >= a.cpu_critical_pct {
        InsightLevel::Critical
    } else if data.cpu.max >= a.cpu_critical_pct || data.cpu.p95 >= a.cpu_warn_pct {
        InsightLevel::Warn
    } else {
        InsightLevel::Good
    };
    out.push(Insight {
        level: cpu_level,
        title: t(lang, "CPU load", "CPU 负载").to_string(),
        detail: match lang {
            Language::En => format!(
                "Average {:.1}%, peak {:.1}%, p95 {:.1}%. {}",
                data.cpu.avg,
                data.cpu.max,
                data.cpu.p95,
                if cpu_level >= InsightLevel::Warn {
                    "Sustained CPU pressure can slow down all services."
                } else {
                    "CPU capacity is sufficient for the observed workload."
                }
            ),
            Language::Zh => format!(
                "平均 {:.1}%，峰值 {:.1}%，P95 {:.1}%。{}",
                data.cpu.avg,
                data.cpu.max,
                data.cpu.p95,
                if cpu_level >= InsightLevel::Warn {
                    "持续高 CPU 占用会拖慢所有服务。"
                } else {
                    "CPU 容量足以支撑当前负载。"
                }
            ),
        },
    });

    // Memory
    let mem_level = if data.mem.p95 >= a.memory_critical_pct {
        InsightLevel::Critical
    } else if data.mem.max >= a.memory_critical_pct || data.mem.p95 >= a.memory_warn_pct {
        InsightLevel::Warn
    } else {
        InsightLevel::Good
    };
    out.push(Insight {
        level: mem_level,
        title: t(lang, "Memory usage", "内存使用").to_string(),
        detail: match lang {
            Language::En => format!(
                "Average {:.1}%, peak {:.1}% of {} total.",
                data.mem.avg,
                data.mem.max,
                format_bytes(data.mem_total_bytes as f64)
            ),
            Language::Zh => format!(
                "平均 {:.1}%，峰值 {:.1}%，总内存 {}。",
                data.mem.avg,
                data.mem.max,
                format_bytes(data.mem_total_bytes as f64)
            ),
        },
    });

    // Swap
    if data.swap.max > 0.5 {
        let level = if data.swap.max >= 50.0 {
            InsightLevel::Warn
        } else {
            InsightLevel::Info
        };
        out.push(Insight {
            level,
            title: t(lang, "Swap usage", "Swap 使用").to_string(),
            detail: match lang {
                Language::En => format!(
                    "Swap peaked at {:.1}% (average {:.1}%). Heavy swap use usually means memory pressure.",
                    data.swap.max, data.swap.avg
                ),
                Language::Zh => format!(
                    "Swap 峰值 {:.1}%（平均 {:.1}%）。大量使用 Swap 通常意味着内存压力。",
                    data.swap.max, data.swap.avg
                ),
            },
        });
    }

    // Disk
    if let Some(worst) = data.mounts.iter().max_by(|a, b| {
        a.usage_max
            .partial_cmp(&b.usage_max)
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        let level = if worst.usage_max >= a.disk_critical_pct {
            InsightLevel::Critical
        } else if worst.usage_max >= a.disk_warn_pct {
            InsightLevel::Warn
        } else {
            InsightLevel::Good
        };
        out.push(Insight {
            level,
            title: t(lang, "Disk capacity", "磁盘容量").to_string(),
            detail: match lang {
                Language::En => format!(
                    "{} ({}) peaked at {:.1}% with {} free at the end of the period.",
                    worst.mount,
                    worst.fs,
                    worst.usage_max,
                    format_bytes(worst.avail_bytes as f64)
                ),
                Language::Zh => format!(
                    "{}（{}）峰值占用 {:.1}%，期末剩余 {}。",
                    worst.mount,
                    worst.fs,
                    worst.usage_max,
                    format_bytes(worst.avail_bytes as f64)
                ),
            },
        });
    }

    // Load
    if data.cores > 0 {
        let per_core = data.load.avg1 / data.cores as f64;
        let level = if per_core >= a.load_warn_per_core * 2.0 {
            InsightLevel::Critical
        } else if per_core >= a.load_warn_per_core {
            InsightLevel::Warn
        } else {
            InsightLevel::Good
        };
        out.push(Insight {
            level,
            title: t(lang, "System load", "系统负载").to_string(),
            detail: match lang {
                Language::En => format!(
                    "1-minute load averaged {:.2} ({:.2} per core) across {} cores, peak {:.2}.",
                    data.load.avg1, per_core, data.cores, data.load.max1
                ),
                Language::Zh => format!(
                    "1 分钟负载平均 {:.2}（每核 {:.2}），共 {} 核，峰值 {:.2}。",
                    data.load.avg1, per_core, data.cores, data.load.max1
                ),
            },
        });
    }

    // Temperature
    if let Some(temp) = &data.temp {
        let level = if temp.p95 >= a.temperature_critical_c {
            InsightLevel::Critical
        } else if temp.max >= a.temperature_critical_c || temp.p95 >= a.temperature_warn_c {
            InsightLevel::Warn
        } else {
            InsightLevel::Good
        };
        out.push(Insight {
            level,
            title: t(lang, "Temperature", "温度").to_string(),
            detail: match lang {
                Language::En => format!(
                    "Peak {:.1}°C, average {:.1}°C. {}",
                    temp.max,
                    temp.avg,
                    if level >= InsightLevel::Warn {
                        "Check airflow and cooling."
                    } else {
                        "Thermals are within the configured range."
                    }
                ),
                Language::Zh => format!(
                    "峰值 {:.1}°C，平均 {:.1}°C。{}",
                    temp.max,
                    temp.avg,
                    if level >= InsightLevel::Warn {
                        "请检查散热与风道。"
                    } else {
                        "温度处于配置的正常范围。"
                    }
                ),
            },
        });
    }

    // Bandwidth
    if let Some(util) = data.peak_public_utilization(cfg) {
        let level = if util >= a.bandwidth_critical_pct {
            InsightLevel::Critical
        } else if util >= a.bandwidth_warn_pct {
            InsightLevel::Warn
        } else {
            InsightLevel::Good
        };
        out.push(Insight {
            level,
            title: t(lang, "Public bandwidth", "公网带宽").to_string(),
            detail: match lang {
                Language::En => format!(
                    "Peak utilization {:.1}% of the configured public bandwidth cap.",
                    util
                ),
                Language::Zh => format!("公网带宽峰值利用率 {:.1}%（相对配置的带宽上限）。", util),
            },
        });
    }

    // Monthly uplink quota
    if let Some(uplink) = &data.uplink {
        let level = match uplink.level() {
            crate::uplink::UplinkLevel::Good => InsightLevel::Good,
            crate::uplink::UplinkLevel::Info => InsightLevel::Info,
            crate::uplink::UplinkLevel::Warning => InsightLevel::Warn,
            crate::uplink::UplinkLevel::Critical => InsightLevel::Critical,
        };
        let detail = if uplink.quota_bytes == 0 {
            match lang {
                Language::En => format!(
                    "This month used {} of uplink traffic. No free quota is configured; set uplink.free_quota_gb to enable warnings.",
                    format_si_bytes(uplink.month_bytes as f64)
                ),
                Language::Zh => format!(
                    "本月已使用上行流量 {}。尚未配置免费额度；设置 uplink.free_quota_gb 后可启用预警。",
                    format_si_bytes(uplink.month_bytes as f64)
                ),
            }
        } else {
            let remaining = uplink.quota_bytes.saturating_sub(uplink.month_bytes);
            match lang {
                Language::En => format!(
                    "This month used {} of {} ({:.1}%), {} remaining. Period traffic {}.",
                    format_si_bytes(uplink.month_bytes as f64),
                    format_si_bytes(uplink.quota_bytes as f64),
                    uplink.utilization_pct,
                    format_si_bytes(remaining as f64),
                    format_si_bytes(uplink.period_bytes as f64)
                ),
                Language::Zh => format!(
                    "本月已使用上行流量 {} / {}（{:.1}%），剩余 {}。本周期流量 {}。",
                    format_si_bytes(uplink.month_bytes as f64),
                    format_si_bytes(uplink.quota_bytes as f64),
                    uplink.utilization_pct,
                    format_si_bytes(remaining as f64),
                    format_si_bytes(uplink.period_bytes as f64)
                ),
            }
        };
        out.push(Insight {
            level,
            title: t(lang, "Uplink quota", "上行流量额度").to_string(),
            detail,
        });
    }

    // Coverage
    if data.coverage_pct < 99.0 {
        let level = if data.coverage_pct < 80.0 {
            InsightLevel::Warn
        } else {
            InsightLevel::Info
        };
        out.push(Insight {
            level,
            title: t(lang, "Data coverage", "数据覆盖率").to_string(),
            detail: match lang {
                Language::En => format!(
                    "Samples cover {:.1}% of the period ({} missing). The daemon may have been stopped or the host was offline.",
                    data.coverage_pct,
                    format_duration(data.downtime_secs as f64)
                ),
                Language::Zh => format!(
                    "采样覆盖 {:.1}% 的周期（缺失 {}）。可能是服务停止或主机离线。",
                    data.coverage_pct,
                    format_duration(data.downtime_secs as f64)
                ),
            },
        });
    }

    // Traffic summary
    out.push(Insight {
        level: InsightLevel::Info,
        title: t(lang, "Network traffic", "网络流量").to_string(),
        detail: crate::report::aggregate::traffic_line(data, lang),
    });

    // Alert durations
    let warn_secs = data.alerts.total_warn_secs();
    let critical_secs = data.alerts.total_critical_secs();
    if warn_secs > 0 || critical_secs > 0 {
        let level = if critical_secs > 0 {
            InsightLevel::Critical
        } else {
            InsightLevel::Info
        };
        out.push(Insight {
            level,
            title: t(lang, "Threshold events", "阈值事件").to_string(),
            detail: match lang {
                Language::En => format!(
                    "Metrics stayed above warning thresholds for {} and above critical thresholds for {}.",
                    format_duration(warn_secs as f64),
                    format_duration(critical_secs as f64)
                ),
                Language::Zh => format!(
                    "指标处于警告阈值以上共 {}，严重阈值以上共 {}。",
                    format_duration(warn_secs as f64),
                    format_duration(critical_secs as f64)
                ),
            },
        });
    }

    out
}

/// One-paragraph conclusion used at the top of the report.
pub fn conclusion(data: &ReportData, insights: &[Insight]) -> String {
    let lang = data.language;
    let level = overall_level(insights);
    let problems: Vec<&Insight> = insights
        .iter()
        .filter(|i| i.level >= InsightLevel::Warn)
        .collect();
    let top: Vec<String> = problems.iter().take(3).map(|i| i.title.clone()).collect();

    match (level, lang) {
        (InsightLevel::Critical, Language::En) => format!(
            "Critical thresholds were reached during this period ({}). Immediate attention is recommended. Peak CPU {:.1}%, peak memory {:.1}%, peak disk {:.1}%.",
            top.join(", "),
            data.cpu.max,
            data.mem.max,
            data.peaks.disk_usage.value
        ),
        (InsightLevel::Critical, Language::Zh) => format!(
            "本周期触发了严重阈值（{}），建议立即处理。CPU 峰值 {:.1}%，内存峰值 {:.1}%，磁盘峰值 {:.1}%。",
            top.join("、"),
            data.cpu.max,
            data.mem.max,
            data.peaks.disk_usage.value
        ),
        (InsightLevel::Warn, Language::En) => format!(
            "The server stayed online, but {} need attention. Peak CPU {:.1}%, peak memory {:.1}%, peak disk {:.1}%.",
            if top.is_empty() {
                "some metrics".to_string()
            } else {
                top.join(", ")
            },
            data.cpu.max,
            data.mem.max,
            data.peaks.disk_usage.value
        ),
        (InsightLevel::Warn, Language::Zh) => format!(
            "服务器整体在线，但{}需要关注。CPU 峰值 {:.1}%，内存峰值 {:.1}%，磁盘峰值 {:.1}%。",
            if top.is_empty() {
                "部分指标".to_string()
            } else {
                top.join("、")
            },
            data.cpu.max,
            data.mem.max,
            data.peaks.disk_usage.value
        ),
        (_, Language::En) => format!(
            "The server ran smoothly during this period. Average CPU {:.1}%, average memory {:.1}%, peak disk {:.1}%, data coverage {}.",
            data.cpu.avg,
            data.mem.avg,
            data.peaks.disk_usage.value,
            format_pct(data.coverage_pct)
        ),
        (_, Language::Zh) => format!(
            "本周期服务器运行平稳。CPU 平均 {:.1}%，内存平均 {:.1}%，磁盘峰值 {:.1}%，数据覆盖率 {}。",
            data.cpu.avg,
            data.mem.avg,
            data.peaks.disk_usage.value,
            format_pct(data.coverage_pct)
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::report::aggregate::{ReportData, Timeline};
    use crate::report::{Period, ReportKind};
    use crate::summary::{
        AlertSummary, CpuBreakdown, LoadSummary, MetricSummary, MountSummary, Peaks, TrafficSummary,
    };
    use chrono::NaiveDate;

    fn data(cpu: f64, mem: f64, disk: f64) -> ReportData {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        ReportData {
            kind: ReportKind::Daily,
            period: Period {
                kind: ReportKind::Daily,
                key: "2026-12-01".into(),
                start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                end: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
                label: "Dec 1".into(),
                window: None,
            },
            hostname: "host".into(),
            distro: "Debian".into(),
            kernel: "6.1".into(),
            cpu_model: "CPU".into(),
            cores: 2,
            mem_total_bytes: 1000,
            timezone: "UTC".into(),
            generated_at: chrono::Utc::now().with_timezone(&tz),
            language: Language::En,
            timeline: Timeline::default(),
            expected_days: 1,
            data_days: 1,
            coverage_pct: 100.0,
            downtime_secs: 0,
            total_samples: 100,
            cpu: MetricSummary {
                avg: cpu,
                min: cpu,
                max: cpu,
                p95: cpu,
            },
            cpu_breakdown: CpuBreakdown::default(),
            mem: MetricSummary {
                avg: mem,
                min: mem,
                max: mem,
                p95: mem,
            },
            swap: MetricSummary::default(),
            load: LoadSummary {
                avg1: 0.5,
                max1: 1.0,
                avg5: 0.5,
                avg15: 0.5,
            },
            mounts: vec![MountSummary {
                mount: "/".into(),
                fs: "ext4".into(),
                usage_max: disk,
                avail_bytes: 100,
                ..Default::default()
            }],
            disks: vec![],
            nets: vec![],
            public: TrafficSummary::default(),
            private: TrafficSummary::default(),
            tcp: None,
            procs: None,
            temp: None,
            alerts: AlertSummary::default(),
            peaks: Peaks {
                disk_usage: crate::summary::PeakValue {
                    value: disk,
                    ts: Some(1),
                },
                ..Default::default()
            },
            core_peak: 0.0,
            core_peak_index: 0,
            daily: vec![],
            pressure: None,
            mem_detail: Default::default(),
            uplink: None,
        }
    }

    #[test]
    fn healthy_report_has_good_level() {
        let cfg = Config::default();
        let d = data(10.0, 20.0, 30.0);
        let insights = analyze(&d, &cfg);
        assert_eq!(overall_level(&insights), InsightLevel::Good);
        assert!(conclusion(&d, &insights).contains("smoothly"));
    }

    #[test]
    fn high_cpu_is_critical() {
        let cfg = Config::default();
        let d = data(99.0, 20.0, 30.0);
        let insights = analyze(&d, &cfg);
        assert_eq!(overall_level(&insights), InsightLevel::Critical);
        assert!(conclusion(&d, &insights).contains("Critical"));
    }

    #[test]
    fn high_disk_is_warn() {
        let cfg = Config::default();
        let d = data(10.0, 20.0, 85.0);
        let insights = analyze(&d, &cfg);
        assert_eq!(overall_level(&insights), InsightLevel::Warn);
    }

    #[test]
    fn coverage_gap_is_reported() {
        let cfg = Config::default();
        let mut d = data(10.0, 20.0, 30.0);
        d.coverage_pct = 50.0;
        let insights = analyze(&d, &cfg);
        assert!(insights.iter().any(|i| i.title == "Data coverage"));
    }
}
