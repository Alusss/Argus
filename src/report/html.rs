//! Self-contained HTML report rendering for email and web.

use std::fmt::Write as _;

use base64::Engine as _;

use crate::config::Language;
use crate::report::aggregate::ReportData;
use crate::report::charts::Chart;
use crate::report::insights::{conclusion, overall_level, Insight, InsightLevel};
use crate::report::ReportKind;
use crate::util::{format_bitrate, format_bytes, format_duration, format_si_bytes, html_escape};

/// BCP 47 language tag for the HTML `lang` attribute. Using the precise
/// `zh-CN` (rather than bare `zh`) improves screen-reader pronunciation and
/// font selection; internal `Language::Zh` handling is unchanged.
fn html_lang(lang: Language) -> &'static str {
    match lang {
        Language::En => "en",
        Language::Zh => "zh-CN",
    }
}

/// Pick a KPI value color that reflects alert state, so an abnormal metric
/// stands out when scanning the KPI row instead of staying in its category hue.
fn kpi_color(value: f64, warn: f64, critical: f64, base: &'static str) -> &'static str {
    if value >= critical {
        "#dc2626"
    } else if value >= warn {
        "#d97706"
    } else {
        base
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Embed {
    /// Inline images referenced as `cid:argus-<key>`.
    Cid,
    /// Images embedded as data URIs, for hosted web pages.
    DataUri,
}

const CARD: &str = "background:#ffffff;border:1px solid #e2e8f0;border-radius:12px;padding:18px 20px;margin:0 0 16px 0;";
const H2: &str = "margin:0 0 12px 0;font-size:16px;line-height:1.4;color:#0f172a;";
const MUTED: &str = "color:#64748b;font-size:12px;line-height:1.6;";
const TABLE: &str = "width:100%;border-collapse:collapse;font-size:13px;line-height:1.5;";

fn t(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Zh => zh,
    }
}

pub fn cid_for(key: &str) -> String {
    format!("argus-{key}")
}

#[derive(Default)]
struct OverviewAcc {
    days: u32,
    cpu_avg: f64,
    cpu_max: f64,
    mem_avg: f64,
    mem_max: f64,
    disk_max: f64,
    disk_end: f64,
    rx_total: u64,
    tx_total: u64,
    coverage: f64,
}

/// Rows for the period overview table. Short periods list every day; long
/// periods (quarterly and above) collapse to months so the table stays
/// readable in email clients.
fn overview_rows(data: &ReportData) -> Vec<Vec<String>> {
    let mut grouped: std::collections::BTreeMap<String, OverviewAcc> =
        std::collections::BTreeMap::new();
    let monthly = data.daily.len() > 45;
    for day in &data.daily {
        let key = if monthly {
            day.date.format("%Y-%m").to_string()
        } else {
            day.date.format("%m-%d").to_string()
        };
        let acc = grouped.entry(key).or_default();
        acc.days += 1;
        acc.cpu_avg += day.cpu_avg;
        acc.cpu_max = acc.cpu_max.max(day.cpu_max);
        acc.mem_avg += day.mem_avg;
        acc.mem_max = acc.mem_max.max(day.mem_max);
        acc.disk_max = acc.disk_max.max(day.disk_max);
        acc.disk_end = day.disk_end;
        acc.rx_total = acc.rx_total.saturating_add(day.public_rx_total);
        acc.tx_total = acc.tx_total.saturating_add(day.public_tx_total);
        acc.coverage += day.coverage as f64;
    }
    grouped
        .into_iter()
        .map(|(label, acc)| {
            let days = acc.days.max(1) as f64;
            vec![
                label,
                format!("{:.1}% / {:.1}%", acc.cpu_avg / days, acc.cpu_max),
                format!("{:.1}% / {:.1}%", acc.mem_avg / days, acc.mem_max),
                format!("{:.1}% / {:.1}%", acc.disk_max, acc.disk_end),
                format_bytes(acc.rx_total as f64),
                format_bytes(acc.tx_total as f64),
                format!("{:.0}%", acc.coverage / days),
            ]
        })
        .collect()
}

/// Full report, used for email bodies and uploaded HTML pages.
pub fn render(
    data: &ReportData,
    charts: &[Chart],
    embed: Embed,
    cfg: &crate::config::Config,
) -> String {
    let lang = data.language;
    let insights = crate::report::insights::analyze(data, cfg);
    let level = overall_level(&insights);
    let summary = conclusion(data, &insights);
    let title = format!(
        "{} · {} {}",
        data.hostname,
        data.kind.label(lang),
        data.period.label
    );

    let mut html = String::with_capacity(64 * 1024);
    let _ = write!(
        html,
        r#"<!doctype html>
<html lang="{lc}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light">
<title>{title}</title>
<style>
.kpi-grid{{font-size:0;margin:0 -6px 10px -6px;}}
.kpi-card{{display:inline-block;vertical-align:top;box-sizing:border-box;padding:0 6px 12px 6px;font-size:12px;}}
@media only screen and (max-width:1100px){{.kpi-card{{width:33.3333% !important;}}}}
@media only screen and (max-width:760px){{.kpi-card{{width:50% !important;}}}}
@media only screen and (max-width:520px){{.kpi-card{{width:100% !important;}}}}
@media only screen and (max-width:760px){{
.report-table{{font-size:11px !important;}}
.report-table th,.report-table td{{padding:6px 4px !important;}}
.report-table td{{overflow-wrap:anywhere;}}
}}
</style>
</head>
<body style="margin:0;padding:0;background:#eef2f7;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'Helvetica Neue',Arial,'PingFang SC','Microsoft YaHei',sans-serif;color:#0f172a;">
<div style="max-width:1240px;margin:0 auto;padding:24px 12px;">
"#,
        lc = html_lang(lang),
        title = html_escape(&title)
    );

    // Header
    let _ = write!(
        html,
        r#"<div style="background:#0f172a;border-radius:14px;padding:26px 28px;margin:0 0 16px 0;color:#ffffff;">
<div style="font-size:12px;letter-spacing:.08em;text-transform:uppercase;color:#94a3b8;">Argus · {kind}</div>
<div style="font-size:26px;font-weight:700;margin:6px 0 4px 0;overflow-wrap:anywhere;">{host}</div>
<div style="font-size:13px;color:#cbd5e1;">{period} · {generated}</div>
<div style="font-size:12px;color:#94a3b8;margin-top:6px;">{distro} · {kernel} · {cores} cores · {mem}</div>
</div>"#,
        kind = data.kind.label(lang),
        host = html_escape(&data.hostname),
        period = html_escape(&data.period.label),
        generated = data.generated_at.format("%Y-%m-%d %H:%M:%S %Z"),
        distro = html_escape(&data.distro),
        kernel = html_escape(&data.kernel),
        cores = data.cores,
        mem = format_bytes(data.mem_total_bytes as f64),
    );

    // Status banner
    let _ = write!(
        html,
        r#"<div style="background:{bg};border-left:4px solid {color};border-radius:10px;padding:16px 18px;margin:0 0 16px 0;">
<div style="font-size:12px;font-weight:700;color:{color};text-transform:uppercase;letter-spacing:.06em;">{level}</div>
<div style="font-size:14px;line-height:1.7;color:#1e293b;margin-top:4px;">{summary}</div>
</div>"#,
        bg = level.css_bg(),
        color = level.css_color(),
        level = level.label(lang),
        summary = html_escape(&summary),
    );

    // KPI cards
    let worst_mount = data.mounts.iter().max_by(|a, b| {
        a.usage_max
            .partial_cmp(&b.usage_max)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let disk_value = worst_mount
        .map(|m| format!("{:.1}%", m.usage_max))
        .unwrap_or_else(|| "-".to_string());
    let disk_sub = worst_mount
        .map(|m| format!("{} · {}", m.mount, format_bytes(m.avail_bytes as f64)))
        .unwrap_or_else(|| t(lang, "no mount data", "无挂载点数据").to_string());
    let traffic_value = format_bytes(data.total_public_bytes() as f64);
    let traffic_sub = if data.kind == ReportKind::Hourly || data.kind == ReportKind::Daily {
        format!(
            "↓ {} · ↑ {}",
            format_bytes(data.public.rx_total as f64),
            format_bytes(data.public.tx_total as f64)
        )
    } else {
        let days = data.daily.len().max(1) as f64;
        format!(
            "{} {}/{} · ↓ {} · ↑ {}",
            t(lang, "avg", "日均"),
            format_bytes(data.total_public_bytes() as f64 / days),
            t(lang, "day", "天"),
            format_bytes(data.public.rx_total as f64),
            format_bytes(data.public.tx_total as f64)
        )
    };
    let kpi_count = if data.uplink.is_some() { 6 } else { 5 };
    let kpi_width = 100.0 / kpi_count as f64;
    let uplink_card = data
        .uplink
        .as_ref()
        .map(|uplink| {
            let value = if uplink.quota_bytes > 0 {
                format!("{:.1}%", uplink.utilization_pct)
            } else {
                format_si_bytes(uplink.month_bytes as f64)
            };
            let sub = if uplink.quota_bytes > 0 {
                format!(
                    "{} / {}",
                    format_si_bytes(uplink.month_bytes as f64),
                    format_si_bytes(uplink.quota_bytes as f64)
                )
            } else {
                format!(
                    "{} {}",
                    t(lang, "month-to-date", "月累计"),
                    format_si_bytes(uplink.month_bytes as f64)
                )
            };
            kpi(
                t(lang, "Monthly uplink", "本月上行"),
                &value,
                &sub,
                uplink.level().css_color(),
                kpi_width,
            )
        })
        .unwrap_or_default();
    let mut kpis = vec![
        kpi(
            t(lang, "CPU average", "CPU 平均"),
            &format!("{:.1}%", data.cpu.avg),
            &format!("{} {:.1}%", t(lang, "peak", "峰值"), data.cpu.max),
            kpi_color(
                data.cpu.avg,
                cfg.alerts.cpu_warn_pct,
                cfg.alerts.cpu_critical_pct,
                "#2563eb",
            ),
            kpi_width,
        ),
        kpi(
            t(lang, "Memory average", "内存平均"),
            &format!("{:.1}%", data.mem.avg),
            &format!("{} {:.1}%", t(lang, "peak", "峰值"), data.mem.max),
            kpi_color(
                data.mem.avg,
                cfg.alerts.memory_warn_pct,
                cfg.alerts.memory_critical_pct,
                "#16a34a",
            ),
            kpi_width,
        ),
        kpi(
            t(lang, "Disk peak", "磁盘峰值"),
            &disk_value,
            &disk_sub,
            kpi_color(
                worst_mount.map(|m| m.usage_max).unwrap_or(0.0),
                cfg.alerts.disk_warn_pct,
                cfg.alerts.disk_critical_pct,
                "#d97706",
            ),
            kpi_width,
        ),
        kpi(
            t(lang, "Public traffic", "公网流量"),
            &traffic_value,
            &traffic_sub,
            "#7c3aed",
            kpi_width,
        ),
    ];
    if !uplink_card.is_empty() {
        kpis.push(uplink_card);
    }
    kpis.push(kpi(
        t(lang, "Data coverage", "数据覆盖率"),
        &format!("{:.1}%", data.coverage_pct),
        &format!(
            "{} {}",
            t(lang, "missing", "缺失"),
            format_duration(data.downtime_secs as f64)
        ),
        "#0891b2",
        kpi_width,
    ));
    let _ = write!(html, r#"<div class="kpi-grid">"#);
    for card in &kpis {
        let _ = write!(html, "{card}");
    }
    let _ = write!(html, "</div>");

    // Period overview: daily detail for weekly/monthly, monthly rollup for
    // quarterly and longer reports.
    if matches!(
        data.kind,
        ReportKind::Weekly
            | ReportKind::Semimonthly
            | ReportKind::Monthly
            | ReportKind::Quarterly
            | ReportKind::Semiannual
            | ReportKind::Annual
    ) && !data.daily.is_empty()
    {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Period overview", "周期概览")
        );
        let rows = overview_rows(data);
        let _ = write!(
            html,
            "{}",
            table(
                &[
                    t(lang, "Date", "日期"),
                    t(lang, "CPU avg / peak", "CPU 平均 / 峰值"),
                    t(lang, "Memory avg / peak", "内存平均 / 峰值"),
                    t(lang, "Disk peak / end", "磁盘峰值 / 期末"),
                    t(lang, "Download", "下行流量"),
                    t(lang, "Upload", "上行流量"),
                    t(lang, "Coverage", "覆盖率"),
                ],
                &rows
            )
        );
        let _ = write!(
            html,
            r#"<div style="{MUTED}margin-top:8px;">{}</div>"#,
            if data.data_days < data.expected_days {
                match lang {
                    Language::En => format!(
                        "Data available for {} of {} days; missing days appear as gaps in the charts.",
                        data.data_days, data.expected_days
                    ),
                    Language::Zh => format!(
                        "共 {} 天中有 {} 天有数据；缺失日期在图表中显示为空白。",
                        data.expected_days, data.data_days
                    ),
                }
            } else if data.daily.len() > 45 {
                t(
                    lang,
                    "Long periods are grouped by month; peaks are the maximum over the month.",
                    "长周期按月汇总；峰值为该月内的最大值。",
                )
                .to_string()
            } else {
                t(
                    lang,
                    "Daily values are averaged over each day's samples.",
                    "每日数值为该日采样的平均值。",
                )
                .to_string()
            }
        );
        let _ = write!(html, "</div>");
    }

    // Charts
    if !charts.is_empty() {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Trends", "趋势图")
        );
        let tz = data
            .timezone
            .parse::<chrono_tz::Tz>()
            .unwrap_or(chrono_tz::Tz::UTC);
        let scope = match data.kind {
            ReportKind::Hourly => match lang {
                Language::En => format!(
                    "Window {} · {} × 5-minute buckets · coverage {:.1}%",
                    data.period.label,
                    data.timeline.labels.len(),
                    data.coverage_pct
                ),
                Language::Zh => format!(
                    "窗口 {} · {} 个 5 分钟桶 · 覆盖率 {:.1}%",
                    data.period.label,
                    data.timeline.labels.len(),
                    data.coverage_pct
                ),
            },
            ReportKind::Daily => match lang {
                Language::En => format!(
                    "Window {} · hourly profile · coverage {:.1}%",
                    data.period.range_text(&tz),
                    data.coverage_pct
                ),
                Language::Zh => format!(
                    "窗口 {} · 小时画像 · 覆盖率 {:.1}%",
                    data.period.range_text(&tz),
                    data.coverage_pct
                ),
            },
            _ => match lang {
                Language::En => format!(
                    "Window {} · period values · coverage {:.1}%",
                    data.period.range_text(&tz),
                    data.coverage_pct
                ),
                Language::Zh => format!(
                    "窗口 {} · 周期数值 · 覆盖率 {:.1}%",
                    data.period.range_text(&tz),
                    data.coverage_pct
                ),
            },
        };
        let _ = write!(
            html,
            r#"<div style="{MUTED}margin:-6px 0 14px 0;">{}</div>"#,
            scope
        );
        for chart in charts {
            let src = match embed {
                Embed::Cid => format!("cid:{}", cid_for(chart.key)),
                Embed::DataUri => format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&chart.png)
                ),
            };
            let _ = write!(
                html,
                r#"<div style="margin:0 0 18px 0;">
<div style="font-size:13px;font-weight:600;color:#334155;margin:0 0 6px 0;">{title}</div>
<img src="{src}" alt="{alt}" width="100%" style="width:100%;max-width:100%;height:auto;display:block;border:1px solid #e2e8f0;border-radius:8px;">
</div>"#,
                title = html_escape(&chart.title),
                src = src,
                alt = html_escape(&chart.title),
            );
        }
        let _ = write!(html, "</div>");
    }

    // CPU & memory
    let _ = write!(
        html,
        r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
        t(lang, "CPU and memory", "CPU 与内存")
    );
    let mut cpu_rows = vec![
        vec![
            t(lang, "Average", "平均").to_string(),
            format!("{:.2}%", data.cpu.avg),
        ],
        vec![
            t(lang, "Minimum", "最低").to_string(),
            format!("{:.2}%", data.cpu.min),
        ],
        vec![
            t(lang, "Maximum", "最高").to_string(),
            format!("{:.2}%", data.cpu.max),
        ],
        vec![
            t(lang, "P95", "P95").to_string(),
            format!("{:.2}%", data.cpu.p95),
        ],
        vec![
            t(lang, "user / nice / system", "用户 / nice / 系统").to_string(),
            format!(
                "{:.1}% / {:.1}% / {:.1}%",
                data.cpu_breakdown.user, data.cpu_breakdown.nice, data.cpu_breakdown.system
            ),
        ],
        vec![
            t(
                lang,
                "iowait / irq / softirq / steal",
                "iowait / 硬中断 / 软中断 / steal",
            )
            .to_string(),
            format!(
                "{:.1}% / {:.1}% / {:.1}% / {:.1}%",
                data.cpu_breakdown.iowait,
                data.cpu_breakdown.irq,
                data.cpu_breakdown.softirq,
                data.cpu_breakdown.steal
            ),
        ],
        vec![
            t(lang, "Memory average / peak", "内存平均 / 峰值").to_string(),
            format!("{:.1}% / {:.1}%", data.mem.avg, data.mem.max),
        ],
        vec![
            t(lang, "Swap average / peak", "Swap 平均 / 峰值").to_string(),
            format!("{:.1}% / {:.1}%", data.swap.avg, data.swap.max),
        ],
        vec![
            t(lang, "Load 1m / 5m / 15m", "负载 1 分钟 / 5 分钟 / 15 分钟").to_string(),
            format!(
                "{:.2} / {:.2} / {:.2} (max 1m {:.2})",
                data.load.avg1, data.load.avg5, data.load.avg15, data.load.max1
            ),
        ],
        vec![
            t(lang, "Memory available average", "可用内存平均").to_string(),
            format_bytes(data.mem_detail.available_avg),
        ],
        vec![
            t(
                lang,
                "Page cache / buffers average",
                "页缓存 / Buffers 平均",
            )
            .to_string(),
            format!(
                "{} / {}",
                format_bytes(data.mem_detail.cached_avg),
                format_bytes(data.mem_detail.buffers_avg)
            ),
        ],
        vec![
            t(lang, "Dirty / writeback peak", "脏页 / 回写峰值").to_string(),
            format!(
                "{} / {}",
                format_bytes(data.mem_detail.dirty_max),
                format_bytes(data.mem_detail.writeback_max)
            ),
        ],
    ];
    if data.core_peak > 0.0 {
        cpu_rows.push(vec![
            t(lang, "Hottest CPU core peak", "最热 CPU 核心峰值").to_string(),
            format!("{:.2}% (cpu{})", data.core_peak, data.core_peak_index),
        ]);
    }
    let _ = write!(
        html,
        "{}",
        table(
            &[t(lang, "Metric", "指标"), t(lang, "Value", "值")],
            &cpu_rows
        )
    );
    let _ = write!(html, "</div>");

    // Pressure stall information (Linux PSI)
    if let Some(pressure) = &data.pressure {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Pressure (PSI)", "压力指标（PSI）")
        );
        let rows = vec![
            vec![
                t(lang, "CPU some avg / peak", "CPU some 平均 / 峰值").to_string(),
                format!(
                    "{:.2}% / {:.2}%",
                    pressure.cpu_some_avg, pressure.cpu_some_max
                ),
            ],
            vec![
                t(lang, "Memory some avg / peak", "内存 some 平均 / 峰值").to_string(),
                format!(
                    "{:.2}% / {:.2}%",
                    pressure.mem_some_avg, pressure.mem_some_max
                ),
            ],
            vec![
                t(lang, "Memory full avg / peak", "内存 full 平均 / 峰值").to_string(),
                format!(
                    "{:.2}% / {:.2}%",
                    pressure.mem_full_avg, pressure.mem_full_max
                ),
            ],
            vec![
                t(lang, "I/O some avg / peak", "I/O some 平均 / 峰值").to_string(),
                format!(
                    "{:.2}% / {:.2}%",
                    pressure.io_some_avg, pressure.io_some_max
                ),
            ],
            vec![
                t(lang, "I/O full avg / peak", "I/O full 平均 / 峰值").to_string(),
                format!(
                    "{:.2}% / {:.2}%",
                    pressure.io_full_avg, pressure.io_full_max
                ),
            ],
        ];
        let _ = write!(
            html,
            "{}",
            table(&[t(lang, "Metric", "指标"), t(lang, "Value", "值")], &rows)
        );
        let _ = write!(html, "</div>");
    }

    // Disk
    if !data.mounts.is_empty() {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Disk usage", "磁盘使用")
        );
        let rows: Vec<Vec<String>> = data
            .mounts
            .iter()
            .map(|m| {
                vec![
                    m.mount.clone(),
                    m.fs.clone(),
                    format_bytes(m.total_bytes as f64),
                    format_bytes(m.used_bytes as f64),
                    format_bytes(m.avail_bytes as f64),
                    format!("{:.1}%", m.usage_avg),
                    format!("{:.1}%", m.usage_max),
                    format!("{:.1}%", m.usage_end),
                    format!("{}/{}", m.inodes_used, m.inodes_total),
                    format!("{:.1}% / {:.1}%", m.inode_usage_avg, m.inode_usage_max),
                ]
            })
            .collect();
        let _ = write!(
            html,
            "{}",
            table(
                &[
                    t(lang, "Mount", "挂载点"),
                    t(lang, "FS", "文件系统"),
                    t(lang, "Total", "总量"),
                    t(lang, "Used", "已用"),
                    t(lang, "Available", "可用"),
                    t(lang, "Avg", "平均"),
                    t(lang, "Peak", "峰值"),
                    t(lang, "End", "期末"),
                    t(lang, "Inodes", "Inode"),
                    t(lang, "Inode avg/peak", "Inode 平均/峰值"),
                ],
                &rows
            )
        );
        let _ = write!(html, "</div>");
    }

    // Disk IO
    if !data.disks.is_empty() {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Disk throughput", "磁盘吞吐")
        );
        let rows: Vec<Vec<String>> = data
            .disks
            .iter()
            .map(|d| {
                vec![
                    d.device.clone(),
                    format_bytes(d.read_avg),
                    format_bytes(d.read_max),
                    format_bytes(d.write_avg),
                    format_bytes(d.write_max),
                    format!("{:.1}% / {:.1}%", d.util_avg, d.util_max),
                    format!("{:.2} / {:.2} ms", d.await_avg, d.await_max),
                ]
            })
            .collect();
        let _ = write!(
            html,
            "{}",
            table(
                &[
                    t(lang, "Device", "设备"),
                    t(lang, "Read avg", "读平均"),
                    t(lang, "Read peak", "读峰值"),
                    t(lang, "Write avg", "写平均"),
                    t(lang, "Write peak", "写峰值"),
                    t(lang, "Util avg/peak", "Util 平均/峰值"),
                    t(lang, "Await avg/peak", "Await 平均/峰值"),
                ],
                &rows
            )
        );
        let _ = write!(html, "</div>");
    }

    // Network
    if !data.nets.is_empty() {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Network interfaces", "网络接口")
        );
        let mut rows: Vec<Vec<String>> = data
            .nets
            .iter()
            .map(|n| {
                vec![
                    n.name.clone(),
                    match n.kind {
                        crate::sample::IfaceKind::Public => t(lang, "Public", "公网").to_string(),
                        crate::sample::IfaceKind::Private => t(lang, "Private", "内网").to_string(),
                        crate::sample::IfaceKind::Unknown => t(lang, "Unknown", "未知").to_string(),
                    },
                    format_bytes(n.rx_total as f64),
                    format_bytes(n.tx_total as f64),
                    format_bitrate(n.rx_peak * 8.0),
                    format_bitrate(n.tx_peak * 8.0),
                    format!("{} / {}", n.rx_errors, n.tx_errors),
                    format!("{} / {}", n.rx_drops, n.tx_drops),
                ]
            })
            .collect();
        rows.push(vec![
            t(lang, "Public total", "公网合计").to_string(),
            String::new(),
            format_bytes(data.public.rx_total as f64),
            format_bytes(data.public.tx_total as f64),
            format_bitrate(data.public.rx_peak * 8.0),
            format_bitrate(data.public.tx_peak * 8.0),
            format!("{} / {}", data.public.rx_errors, data.public.tx_errors),
            format!("{} / {}", data.public.rx_drops, data.public.tx_drops),
        ]);
        rows.push(vec![
            t(lang, "Private total", "内网合计").to_string(),
            String::new(),
            format_bytes(data.private.rx_total as f64),
            format_bytes(data.private.tx_total as f64),
            format_bitrate(data.private.rx_peak * 8.0),
            format_bitrate(data.private.tx_peak * 8.0),
            format!("{} / {}", data.private.rx_errors, data.private.tx_errors),
            format!("{} / {}", data.private.rx_drops, data.private.tx_drops),
        ]);
        let _ = write!(
            html,
            "{}",
            table(
                &[
                    t(lang, "Interface", "接口"),
                    t(lang, "Type", "类型"),
                    t(lang, "Downloaded", "下行流量"),
                    t(lang, "Uploaded", "上行流量"),
                    t(lang, "Down peak", "下行峰值"),
                    t(lang, "Up peak", "上行峰值"),
                    t(lang, "Errors rx/tx", "错误 收/发"),
                    t(lang, "Drops rx/tx", "丢包 收/发"),
                ],
                &rows
            )
        );
        let down_cap = cfg.network.public_cap_down_bps();
        let up_cap = cfg.network.public_cap_up_bps();
        if down_cap.is_some() || up_cap.is_some() {
            let mut parts = Vec::new();
            if let Some(cap) = down_cap {
                parts.push(format!(
                    "{} {:.1}% ({} / {})",
                    t(lang, "down", "下行"),
                    data.public.rx_peak / cap * 100.0,
                    format_bitrate(data.public.rx_peak * 8.0),
                    format_bitrate(cap * 8.0)
                ));
            }
            if let Some(cap) = up_cap {
                parts.push(format!(
                    "{} {:.1}% ({} / {})",
                    t(lang, "up", "上行"),
                    data.public.tx_peak / cap * 100.0,
                    format_bitrate(data.public.tx_peak * 8.0),
                    format_bitrate(cap * 8.0)
                ));
            }
            let _ = write!(
                html,
                r#"<div style="{MUTED}margin-top:8px;">{}: {}</div>"#,
                t(lang, "Peak vs public bandwidth", "峰值占公网带宽"),
                parts.join(" · ")
            );
        }
        let _ = write!(html, "</div>");
    }

    // Monthly uplink quota
    if let Some(uplink) = &data.uplink {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Uplink traffic", "上行流量")
        );
        let quota_text = if uplink.quota_bytes > 0 {
            format_si_bytes(uplink.quota_bytes as f64)
        } else {
            t(lang, "not configured", "未配置").to_string()
        };
        let remaining = if uplink.quota_bytes == 0 {
            t(lang, "unknown", "未知").to_string()
        } else if uplink.month_bytes <= uplink.quota_bytes {
            format_si_bytes((uplink.quota_bytes - uplink.month_bytes) as f64)
        } else {
            format!(
                "{} {}",
                t(lang, "exceeded by", "超出"),
                format_si_bytes((uplink.month_bytes - uplink.quota_bytes) as f64)
            )
        };
        let utilization = if uplink.quota_bytes > 0 {
            format!("{:.1}%", uplink.utilization_pct)
        } else {
            t(lang, "n/a", "无").to_string()
        };
        let rows = vec![
            vec![
                t(lang, "Report period total", "本周期累计").to_string(),
                format_si_bytes(uplink.period_bytes as f64),
            ],
            vec![
                format!(
                    "{} {} → {}",
                    t(lang, "Month-to-date from", "月累计起始"),
                    uplink.month_start,
                    uplink.cutoff
                ),
                format_si_bytes(uplink.month_bytes as f64),
            ],
            vec![
                t(lang, "Free monthly quota", "每月免费额度").to_string(),
                quota_text,
            ],
            vec![t(lang, "Remaining", "剩余").to_string(), remaining],
            vec![
                t(lang, "Utilization", "使用率").to_string(),
                utilization.clone(),
            ],
            vec![
                t(lang, "Chart granularity", "图表粒度").to_string(),
                uplink.granularity.label(lang).to_string(),
            ],
        ];
        let _ = write!(
            html,
            "{}",
            table(&[t(lang, "Metric", "指标"), t(lang, "Value", "值")], &rows)
        );
        if uplink.quota_bytes > 0 {
            let pct = uplink.utilization_pct.clamp(0.0, 100.0);
            let mut markers = vec!["0%".to_string()];
            for threshold in &uplink.thresholds {
                markers.push(format!("{}%", threshold.pct));
            }
            if markers.last().map(String::as_str) != Some("100%") {
                markers.push("100%".to_string());
            }
            let marker_html: Vec<String> = markers
                .into_iter()
                .map(|marker| format!("<span>{marker}</span>"))
                .collect();
            let _ = write!(
                html,
                r#"<div style="height:10px;background:#e2e8f0;border-radius:999px;overflow:hidden;margin:14px 0 6px 0;">
<div style="width:{pct:.1}%;height:100%;background:{color};"></div></div>
<div style="font-size:11px;color:#64748b;display:flex;justify-content:space-between;">
{markers}
</div>"#,
                pct = pct,
                color = uplink.level().css_color(),
                markers = marker_html.join("")
            );
        }
        if !uplink.alert_enabled {
            let _ = write!(
                html,
                r#"<div style="{MUTED}margin-top:8px;">{}</div>"#,
                t(lang, "Quota alerts are disabled.", "流量预警已关闭。")
            );
        } else if uplink.quota_bytes == 0 {
            let _ = write!(
                html,
                r#"<div style="{MUTED}margin-top:8px;">{}</div>"#,
                t(
                    lang,
                    "Set uplink.free_quota_gb to enable quota warnings.",
                    "设置 uplink.free_quota_gb 后可启用额度预警。"
                )
            );
        } else if uplink.thresholds.is_empty() {
            let _ = write!(
                html,
                r#"<div style="{MUTED}margin-top:8px;">{}</div>"#,
                t(
                    lang,
                    "No warning thresholds are configured.",
                    "未配置流量预警阈值。"
                )
            );
        } else {
            let mut chips = Vec::new();
            for threshold in &uplink.thresholds {
                let color = if threshold.crossed {
                    if threshold.pct >= 90 {
                        "#dc2626"
                    } else {
                        "#d97706"
                    }
                } else {
                    "#94a3b8"
                };
                chips.push(format!(
                    r#"<span style="display:inline-block;margin:2px 6px 2px 0;padding:2px 8px;border-radius:999px;background:#f1f5f9;color:{color};font-size:11px;font-weight:700;">{pct}%</span>"#,
                    color = color,
                    pct = threshold.pct
                ));
            }
            let _ = write!(
                html,
                r#"<div style="margin-top:10px;font-size:12px;color:#475569;">{}: {}</div>"#,
                t(lang, "Warning thresholds", "预警阈值"),
                chips.join("")
            );
        }
        let _ = write!(html, "</div>");
    }

    // Alerts are only worth a section when a threshold was actually crossed;
    // an all-zero table adds noise to every routine report.
    let alerts_hit = [
        &data.alerts.cpu,
        &data.alerts.memory,
        &data.alerts.disk,
        &data.alerts.bandwidth,
        &data.alerts.temperature,
    ]
    .iter()
    .any(|m| m.warn_secs > 0 || m.critical_secs > 0);
    if alerts_hit {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "Alert thresholds", "告警阈值")
        );
        let alert_rows = vec![
            alert_row(lang, "CPU", &data.alerts.cpu, "%"),
            alert_row(lang, "Memory", &data.alerts.memory, "%"),
            alert_row(lang, "Disk", &data.alerts.disk, "%"),
            alert_row(lang, "Bandwidth", &data.alerts.bandwidth, "%"),
            alert_row(lang, "Temperature", &data.alerts.temperature, "°C"),
        ];
        let _ = write!(
            html,
            "{}",
            table(
                &[
                    t(lang, "Metric", "指标"),
                    t(lang, "Warning time", "警告时长"),
                    t(lang, "Critical time", "严重时长"),
                    t(lang, "Peak", "峰值"),
                ],
                &alert_rows
            )
        );
        let _ = write!(html, "</div>");
    }

    // Insights
    let _ = write!(
        html,
        r#"<div style="{CARD}"><div style="{H2}">{title}</div>"#,
        title = t(lang, "Analysis & alerts", "分析与告警")
    );
    if insights.is_empty() {
        let _ = write!(
            html,
            r#"<div style="{MUTED}">{}</div>"#,
            t(lang, "No findings.", "暂无分析结果。")
        );
    } else {
        for insight in &insights {
            let _ = write!(
                html,
                r#"<div style="padding:10px 0;border-bottom:1px solid #f1f5f9;">
<span style="display:inline-block;background:{bg};color:{color};font-size:11px;font-weight:700;padding:2px 8px;border-radius:999px;margin-right:8px;">{level}</span>
<span style="font-size:13px;font-weight:600;color:#0f172a;">{title}</span>
<div style="font-size:12px;line-height:1.65;color:#475569;margin-top:4px;">{detail}</div>
</div>"#,
                bg = insight.level.css_bg(),
                color = insight.level.css_color(),
                level = insight.level.label(lang),
                title = html_escape(&insight.title),
                detail = html_escape(&insight.detail),
            );
        }
    }
    let _ = write!(html, "</div>");

    // Tables. Static host details add little to a frequent hourly email; they
    // stay in daily and longer reports where the audience is broader.
    if data.kind != ReportKind::Hourly {
        let _ = write!(
            html,
            r#"<div style="{CARD}"><div style="{H2}">{}</div>"#,
            t(lang, "System information", "系统信息")
        );
        let mut system_rows = vec![
            vec![
                t(lang, "Hostname", "主机名").to_string(),
                data.hostname.clone(),
            ],
            vec![
                t(lang, "Operating system", "操作系统").to_string(),
                data.distro.clone(),
            ],
            vec![t(lang, "Kernel", "内核").to_string(), data.kernel.clone()],
            vec![
                t(lang, "CPU model", "CPU 型号").to_string(),
                data.cpu_model.clone(),
            ],
            vec![
                t(lang, "CPU cores", "CPU 核心数").to_string(),
                data.cores.to_string(),
            ],
            vec![
                t(lang, "Memory total", "内存总量").to_string(),
                format_bytes(data.mem_total_bytes as f64),
            ],
            vec![
                t(lang, "Timezone", "时区").to_string(),
                data.timezone.clone(),
            ],
            vec![
                t(lang, "Report period", "报告周期").to_string(),
                data.period.range_text(
                    &data
                        .timezone
                        .parse::<chrono_tz::Tz>()
                        .unwrap_or(chrono_tz::Tz::UTC),
                ),
            ],
            vec![
                t(lang, "Generated at", "生成时间").to_string(),
                data.generated_at.format("%Y-%m-%d %H:%M:%S %Z").to_string(),
            ],
            vec![
                t(lang, "Samples", "采样数").to_string(),
                if data.kind == ReportKind::Hourly {
                    format!(
                        "{} ({:.1}% of window)",
                        data.total_samples, data.coverage_pct
                    )
                } else {
                    format!(
                        "{} ({} / {} days)",
                        data.total_samples, data.data_days, data.expected_days
                    )
                },
            ],
        ];
        if cfg.uplink.has_location() {
            let mut location = Vec::new();
            if !cfg.uplink.country.is_empty() {
                location.push(cfg.uplink.country.clone());
            }
            if !cfg.uplink.region.is_empty() {
                location.push(cfg.uplink.region.clone());
            }
            if !cfg.uplink.city.is_empty() {
                location.push(cfg.uplink.city.clone());
            }
            if !location.is_empty() {
                system_rows.push(vec![
                    t(lang, "Location", "位置").to_string(),
                    location.join(" / "),
                ]);
            }
            if !cfg.uplink.public_ip.is_empty() {
                system_rows.push(vec![
                    t(lang, "Public IP", "公网 IP").to_string(),
                    cfg.uplink.public_ip.clone(),
                ]);
            }
            if !cfg.uplink.location_source.is_empty() {
                system_rows.push(vec![
                    t(lang, "Location source", "位置来源").to_string(),
                    cfg.uplink.location_source.clone(),
                ]);
            }
        }
        let _ = write!(
            html,
            "{}",
            table(
                &[t(lang, "Item", "项目"), t(lang, "Value", "值")],
                &system_rows
            )
        );
        let _ = write!(html, "</div>");
    }

    // Footer
    let _ = write!(
        html,
        r#"<div style="text-align:center;font-size:11px;line-height:1.7;color:#64748b;padding:8px 0 24px 0;">
Generated by Argus v{version} · {generated} · {tz}<br>
{note}
</div>
</div>
</body>
</html>"#,
        version = env!("CARGO_PKG_VERSION"),
        generated = data.generated_at.format("%Y-%m-%d %H:%M:%S %Z"),
        tz = html_escape(&data.timezone),
        note = t(
            lang,
            "This report was generated automatically from local system metrics.",
            "本报告由系统本地指标自动生成。"
        ),
    );

    html
}

fn kpi(label: &str, value: &str, sub: &str, color: &str, width: f64) -> String {
    format!(
        r#"<div class="kpi-card" style="width:{width:.4}%;">
<div style="background:#ffffff;border:1px solid #e2e8f0;border-radius:12px;padding:14px 10px;min-height:78px;box-sizing:border-box;">
<div style="font-size:11px;line-height:1.4;color:#64748b;overflow-wrap:anywhere;">{label}</div>
<div style="font-size:18px;font-weight:700;line-height:1.3;color:{color};margin:4px 0 2px 0;overflow-wrap:anywhere;">{value}</div>
<div style="font-size:11px;line-height:1.4;color:#64748b;overflow-wrap:anywhere;">{sub}</div>
</div></div>"#,
        width = width,
        label = html_escape(label),
        value = html_escape(value),
        sub = html_escape(sub),
    )
}

fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"<table class="report-table" style="{TABLE}"><thead><tr>"#
    );
    for (i, header) in headers.iter().enumerate() {
        let align = if i == 0 { "left" } else { "right" };
        let _ = write!(
            out,
            r#"<th scope="col" style="text-align:{align};padding:8px 10px;background:#f8fafc;border-bottom:1px solid #e2e8f0;font-size:12px;color:#475569;font-weight:600;">{header}</th>"#,
            align = align,
            header = html_escape(header)
        );
    }
    let _ = write!(out, "</tr></thead><tbody>");
    for row in rows {
        let _ = write!(out, "<tr>");
        for (i, cell) in row.iter().enumerate() {
            let align = if i == 0 { "left" } else { "right" };
            let _ = write!(
                out,
                r#"<td style="text-align:{align};padding:8px 10px;border-bottom:1px solid #f1f5f9;color:#334155;vertical-align:top;">{cell}</td>"#,
                align = align,
                cell = html_escape(cell)
            );
        }
        let _ = write!(out, "</tr>");
    }
    let _ = write!(out, "</tbody></table>");
    out
}

fn alert_row(
    lang: Language,
    name: &str,
    metric: &crate::summary::AlertMetric,
    unit: &str,
) -> Vec<String> {
    vec![
        name.to_string(),
        format_duration(metric.warn_secs as f64),
        format_duration(metric.critical_secs as f64),
        if metric.peak_ts.is_some() {
            format!("{:.1}{unit}", metric.peak)
        } else {
            t(lang, "n/a", "无").to_string()
        },
    ]
}

/// Compact email used when the full report is hosted on Kodo.
pub fn render_link(data: &ReportData, url: &str, cfg: &crate::config::Config) -> String {
    let lang = data.language;
    let insights = crate::report::insights::analyze(data, cfg);
    let level = overall_level(&insights);
    let summary = conclusion(data, &insights);
    let title = format!(
        "{} · {} {}",
        data.hostname,
        data.kind.label(lang),
        data.period.label
    );
    let mut html = String::with_capacity(16 * 1024);
    let _ = write!(
        html,
        r#"<!doctype html><html lang="{lc}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light"><title>{title}</title>
<style>
.kpi-grid{{font-size:0;margin:0 -6px 10px -6px;}}
.kpi-card{{display:inline-block;vertical-align:top;box-sizing:border-box;padding:0 6px 12px 6px;font-size:12px;}}
@media only screen and (max-width:600px){{.kpi-card{{width:100% !important;}}}}
</style></head>
<body style="margin:0;padding:0;background:#eef2f7;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Arial,'PingFang SC','Microsoft YaHei',sans-serif;color:#0f172a;">
<div style="max-width:680px;margin:0 auto;padding:24px 12px;">
<div style="background:#0f172a;border-radius:14px;padding:24px 26px;color:#fff;">
<div style="font-size:12px;letter-spacing:.08em;text-transform:uppercase;color:#94a3b8;">Argus · {kind}</div>
<div style="font-size:24px;font-weight:700;margin:6px 0 4px 0;">{host}</div>
<div style="font-size:13px;color:#cbd5e1;">{period} · {generated}</div>
</div>
<div style="background:{bg};border-left:4px solid {color};border-radius:10px;padding:16px 18px;margin:16px 0;">
<div style="font-size:12px;font-weight:700;color:{color};text-transform:uppercase;letter-spacing:.06em;">{level}</div>
<div style="font-size:14px;line-height:1.7;color:#1e293b;margin-top:4px;">{summary}</div>
</div>
<div class="kpi-grid">{kpi1}{kpi2}{kpi3}</div>
<div style="text-align:center;margin:24px 0;">
<a href="{url}" style="display:inline-block;background:#2563eb;color:#ffffff;text-decoration:none;font-size:15px;font-weight:600;padding:13px 28px;border-radius:10px;">{button}</a>
<div style="font-size:11px;color:#64748b;margin-top:10px;word-break:break-all;">{url_text}</div>
</div>
<div style="font-size:11px;line-height:1.7;color:#64748b;text-align:center;padding:8px 0 24px 0;">Generated by Argus v{version} · {tz}</div>
</div></body></html>"#,
        lc = html_lang(lang),
        title = html_escape(&title),
        kind = data.kind.label(lang),
        host = html_escape(&data.hostname),
        period = html_escape(&data.period.label),
        generated = data.generated_at.format("%Y-%m-%d %H:%M:%S %Z"),
        bg = level.css_bg(),
        color = level.css_color(),
        level = level.label(lang),
        summary = html_escape(&summary),
        kpi1 = kpi(
            t(lang, "CPU average", "CPU 平均"),
            &format!("{:.1}%", data.cpu.avg),
            &format!("{} {:.1}%", t(lang, "peak", "峰值"), data.cpu.max),
            kpi_color(
                data.cpu.avg,
                cfg.alerts.cpu_warn_pct,
                cfg.alerts.cpu_critical_pct,
                "#2563eb",
            ),
            33.3333
        ),
        kpi2 = kpi(
            t(lang, "Memory average", "内存平均"),
            &format!("{:.1}%", data.mem.avg),
            &format!("{} {:.1}%", t(lang, "peak", "峰值"), data.mem.max),
            kpi_color(
                data.mem.avg,
                cfg.alerts.memory_warn_pct,
                cfg.alerts.memory_critical_pct,
                "#16a34a",
            ),
            33.3333
        ),
        kpi3 = kpi(
            t(lang, "Public traffic", "公网流量"),
            &format_bytes(data.total_public_bytes() as f64),
            &format!(
                "{} {:.1}%",
                t(lang, "coverage", "覆盖率"),
                data.coverage_pct
            ),
            "#7c3aed",
            33.3333
        ),
        url = html_escape(url),
        button = t(lang, "View full report", "查看完整报告"),
        url_text = html_escape(url),
        version = env!("CARGO_PKG_VERSION"),
        tz = html_escape(&data.timezone),
    );
    html
}

/// Plain-text fallback for email clients that reject HTML.
pub fn render_text(data: &ReportData, cfg: &crate::config::Config) -> String {
    let lang = data.language;
    let insights = crate::report::insights::analyze(data, cfg);
    let summary = conclusion(data, &insights);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} · {} {}",
        data.hostname,
        data.kind.label(lang),
        data.period.label
    );
    let _ = writeln!(out, "{}", "=".repeat(48));
    let _ = writeln!(out, "{summary}\n");
    let _ = writeln!(
        out,
        "{}: {:.1}% (max {:.1}%)",
        t(lang, "CPU", "CPU"),
        data.cpu.avg,
        data.cpu.max
    );
    let _ = writeln!(
        out,
        "{}: {:.1}% (max {:.1}%)",
        t(lang, "Memory", "内存"),
        data.mem.avg,
        data.mem.max
    );
    let _ = writeln!(
        out,
        "{}: {}",
        t(lang, "Public traffic", "公网流量"),
        format_bytes(data.total_public_bytes() as f64)
    );
    if let Some(uplink) = &data.uplink {
        let _ = writeln!(
            out,
            "{}: {} ({}: {}, {}: {})",
            t(lang, "Uplink traffic", "上行流量"),
            format_si_bytes(uplink.period_bytes as f64),
            t(lang, "month-to-date", "月累计"),
            format_si_bytes(uplink.month_bytes as f64),
            t(lang, "free quota", "免费额度"),
            if uplink.quota_bytes > 0 {
                format_si_bytes(uplink.quota_bytes as f64)
            } else {
                t(lang, "not configured", "未配置").to_string()
            }
        );
    }
    let _ = writeln!(
        out,
        "{}: {:.1}%",
        t(lang, "Data coverage", "数据覆盖率"),
        data.coverage_pct
    );
    let _ = writeln!(
        out,
        "{}: {}",
        t(lang, "Generated at", "生成时间"),
        data.generated_at
    );
    out
}

/// Insights rendered separately for tests and diagnostics.
pub fn insight_line(insight: &Insight) -> String {
    format!(
        "[{}] {}: {}",
        insight.level.label(Language::En),
        insight.title,
        insight.detail
    )
}

/// Overall level exposed for subject prefixes.
pub fn report_level(data: &ReportData, cfg: &crate::config::Config) -> InsightLevel {
    let insights = crate::report::insights::analyze(data, cfg);
    overall_level(&insights)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::aggregate::{ReportData, Timeline};
    use crate::report::charts::Chart;
    use crate::report::{Period, ReportKind};
    use crate::summary::{
        CpuBreakdown, IfaceSummary, LoadSummary, MetricSummary, MountSummary, Peaks, TrafficSummary,
    };
    use crate::uplink::{Granularity, UplinkPoint, UplinkReport, UplinkThreshold};
    use chrono::NaiveDate;

    fn data() -> ReportData {
        let cfg = crate::config::Config::default();
        let tz = cfg.tz().unwrap();
        ReportData {
            kind: ReportKind::Daily,
            period: Period {
                kind: ReportKind::Daily,
                key: "2026-12-01".into(),
                start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                end: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
                label: "Dec 1, 2026".into(),
                window: None,
            },
            hostname: "web<01>".into(),
            distro: "Debian 13".into(),
            kernel: "6.1".into(),
            cpu_model: "CPU".into(),
            cores: 2,
            mem_total_bytes: 1024,
            timezone: "Asia/Shanghai".into(),
            generated_at: chrono::Utc::now().with_timezone(&tz),
            language: Language::En,
            timeline: Timeline {
                end_label: None,
                labels: vec!["00:00".into()],
                cpu_avg: vec![10.0],
                cpu_max: vec![20.0],
                mem_avg: vec![30.0],
                mem_max: vec![40.0],
                load: vec![0.5],
                rx: vec![100.0],
                tx: vec![50.0],
                disk_max: vec![50.0],
                temp: vec![None],
                tcp: vec![None],
                procs: vec![None],
            },
            expected_days: 1,
            data_days: 1,
            coverage_pct: 100.0,
            downtime_secs: 0,
            total_samples: 100,
            cpu: MetricSummary {
                avg: 10.0,
                min: 5.0,
                max: 20.0,
                p95: 18.0,
            },
            cpu_breakdown: CpuBreakdown::default(),
            mem: MetricSummary {
                avg: 30.0,
                min: 20.0,
                max: 40.0,
                p95: 38.0,
            },
            swap: MetricSummary::default(),
            load: LoadSummary {
                avg1: 0.5,
                max1: 1.0,
                avg5: 0.4,
                avg15: 0.3,
            },
            mounts: vec![MountSummary {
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
            disks: vec![],
            nets: vec![],
            public: TrafficSummary {
                rx_total: 1000,
                tx_total: 500,
                ..Default::default()
            },
            private: TrafficSummary::default(),
            tcp: None,
            procs: None,
            temp: None,
            alerts: Default::default(),
            peaks: Peaks::default(),
            core_peak: 0.0,
            core_peak_index: 0,
            daily: vec![],
            pressure: None,
            mem_detail: Default::default(),
            uplink: None,
        }
    }

    #[test]
    fn full_html_escapes_and_embeds() {
        let d = data();
        let charts = vec![Chart {
            key: "cpu",
            title: "CPU".into(),
            png: vec![0x89, b'P', b'N', b'G'],
            px_width: 960,
        }];
        let html = render(&d, &charts, Embed::Cid, &crate::config::Config::default());
        assert!(html.contains("web&lt;01&gt;"));
        assert!(html.contains("cid:argus-cpu"));
        assert!(html.contains("Analysis & alerts"));
        assert!(html.contains("width=\"100%\""));
        assert!(html.contains("class=\"kpi-grid\""));
        assert!(html.contains("class=\"kpi-card\""));
        assert!(html.contains("@media only screen and (max-width:1100px)"));
        assert!(html.contains("Disk usage"));
        let web = render(
            &d,
            &charts,
            Embed::DataUri,
            &crate::config::Config::default(),
        );
        assert!(web.contains("data:image/png;base64,"));
    }

    #[test]
    fn bandwidth_note_uses_bits_for_cap_display() {
        let mut d = data();
        d.public.rx_peak = 375_000.0;
        d.public.tx_peak = 187_500.0;
        d.nets = vec![IfaceSummary {
            name: "eth0".into(),
            kind: crate::sample::IfaceKind::Public,
            rx_peak: 375_000.0,
            tx_peak: 187_500.0,
            ..Default::default()
        }];
        let mut cfg = crate::config::Config::default();
        cfg.network.public_downlink_mbps = 3.0;
        cfg.network.public_uplink_mbps = 3.0;
        let html = render(&d, &[], Embed::Cid, &cfg);
        assert!(html.contains("3.00 Mbps / 3.00 Mbps"), "{html}");
        assert!(html.contains("1.50 Mbps / 3.00 Mbps"), "{html}");
    }

    #[test]
    fn uplink_section_renders_quota_and_thresholds() {
        let mut d = data();
        d.uplink = Some(UplinkReport {
            period_bytes: 120_000_000,
            month_bytes: 17_000_000_000,
            quota_bytes: 20_000_000_000,
            month_start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            cutoff: "2026-12-03 12:00".into(),
            utilization_pct: 85.0,
            alert_enabled: true,
            thresholds: vec![
                UplinkThreshold {
                    pct: 60,
                    crossed: true,
                },
                UplinkThreshold {
                    pct: 80,
                    crossed: true,
                },
                UplinkThreshold {
                    pct: 90,
                    crossed: false,
                },
                UplinkThreshold {
                    pct: 100,
                    crossed: false,
                },
            ],
            series: vec![UplinkPoint {
                label: "12-01".into(),
                bytes: 120_000_000,
            }],
            granularity: Granularity::Day,
        });
        let html = render(&d, &[], Embed::Cid, &crate::config::Config::default());
        assert!(html.contains("Uplink traffic"));
        assert!(html.contains("Monthly uplink"));
        assert!(html.contains("85.0%"));
        assert!(html.contains("Warning thresholds"));
    }

    #[test]
    fn link_html_contains_url() {
        let d = data();
        let html = render_link(
            &d,
            "https://example.com/report.html",
            &crate::config::Config::default(),
        );
        assert!(html.contains("https://example.com/report.html"));
        assert!(html.contains("View full report"));
    }

    #[test]
    fn chinese_labels_are_used() {
        let mut d = data();
        d.language = Language::Zh;
        let html = render(&d, &[], Embed::Cid, &crate::config::Config::default());
        assert!(html.contains("分析与告警"));
        assert!(html.contains("系统信息"));
    }

    #[test]
    fn text_fallback_has_metrics() {
        let d = data();
        let text = render_text(&d, &crate::config::Config::default());
        assert!(text.contains("CPU"));
        assert!(text.contains("Memory"));
    }
}
