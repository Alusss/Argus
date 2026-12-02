//! Monthly public-uplink accounting and quota warnings.
//!
//! Daily summaries are the long-term source of truth for traffic totals. The
//! current partial day is summarized from raw samples so an hourly/daily
//! report generated before the next summary still has an exact month-to-date
//! value.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use chrono_tz::Tz;

use crate::config::{Config, Language};
use crate::report::aggregate::ReportData;
use crate::report::{Period, ReportKind};
use crate::storage::Store;
use crate::summary::{summarize_day, summarize_window};
use crate::util::midnight;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    FiveMinutes,
    Hour,
    Day,
    Week,
    Month,
}

impl Granularity {
    pub fn label(self, lang: Language) -> &'static str {
        match (self, lang) {
            (Granularity::FiveMinutes, Language::En) => "5-minute",
            (Granularity::FiveMinutes, Language::Zh) => "5 分钟",
            (Granularity::Hour, Language::En) => "hourly",
            (Granularity::Hour, Language::Zh) => "小时",
            (Granularity::Day, Language::En) => "daily",
            (Granularity::Day, Language::Zh) => "每日",
            (Granularity::Week, Language::En) => "weekly",
            (Granularity::Week, Language::Zh) => "每周",
            (Granularity::Month, Language::En) => "monthly",
            (Granularity::Month, Language::Zh) => "每月",
        }
    }
}

#[derive(Debug, Clone)]
pub struct UplinkPoint {
    pub label: String,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct UplinkThreshold {
    pub pct: u64,
    pub crossed: bool,
}

#[derive(Debug, Clone)]
pub struct UplinkReport {
    /// Public uplink bytes inside the report period.
    pub period_bytes: u64,
    /// Public uplink bytes from the start of the cutoff calendar month.
    pub month_bytes: u64,
    /// Configured free monthly quota; 0 means unknown.
    pub quota_bytes: u64,
    pub month_start: NaiveDate,
    pub cutoff: String,
    pub utilization_pct: f64,
    pub alert_enabled: bool,
    pub thresholds: Vec<UplinkThreshold>,
    pub series: Vec<UplinkPoint>,
    pub granularity: Granularity,
}

impl UplinkReport {
    pub fn highest_crossed(&self) -> Option<u64> {
        self.thresholds
            .iter()
            .filter(|threshold| threshold.crossed)
            .map(|threshold| threshold.pct)
            .max()
    }

    pub fn level(&self) -> UplinkLevel {
        match self.highest_crossed() {
            Some(pct) if pct >= 100 => UplinkLevel::Critical,
            Some(pct) if pct >= 90 => UplinkLevel::Critical,
            Some(_) => UplinkLevel::Warning,
            None => UplinkLevel::Good,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UplinkLevel {
    Good,
    Info,
    Warning,
    Critical,
}

impl UplinkLevel {
    pub fn label(self, lang: Language) -> &'static str {
        match (self, lang) {
            (UplinkLevel::Good, Language::En) => "normal",
            (UplinkLevel::Good, Language::Zh) => "正常",
            (UplinkLevel::Info, Language::En) => "notice",
            (UplinkLevel::Info, Language::Zh) => "提示",
            (UplinkLevel::Warning, Language::En) => "warning",
            (UplinkLevel::Warning, Language::Zh) => "警告",
            (UplinkLevel::Critical, Language::En) => "critical",
            (UplinkLevel::Critical, Language::Zh) => "严重",
        }
    }

    pub fn css_color(self) -> &'static str {
        match self {
            UplinkLevel::Good => "#16a34a",
            UplinkLevel::Info => "#2563eb",
            UplinkLevel::Warning => "#d97706",
            UplinkLevel::Critical => "#dc2626",
        }
    }

    pub fn css_bg(self) -> &'static str {
        match self {
            UplinkLevel::Good => "#dcfce7",
            UplinkLevel::Info => "#dbeafe",
            UplinkLevel::Warning => "#fef3c7",
            UplinkLevel::Critical => "#fee2e2",
        }
    }
}

/// Attach uplink accounting to a report. No-op when the feature is disabled.
pub fn enrich(
    cfg: &Config,
    store: &Store,
    data: &mut ReportData,
    period: &Period,
    now: DateTime<Tz>,
) -> Result<()> {
    if !cfg.uplink.enabled {
        data.uplink = None;
        return Ok(());
    }
    let tz = cfg.tz()?;
    let cutoff = cutoff_timestamp(period, now.timestamp(), &tz);
    let last = DateTime::<Utc>::from_timestamp(cutoff.saturating_sub(1), 0)
        .map(|dt| dt.with_timezone(&tz).date_naive())
        .unwrap_or_else(|| now.date_naive());
    let month_start = last.with_day(1).unwrap_or(last);
    let month_bytes = month_to_date(cfg, store, month_start, last, cutoff, &tz)?;
    let quota_bytes = cfg.uplink.quota_bytes();
    let utilization_pct = if quota_bytes > 0 {
        month_bytes as f64 / quota_bytes as f64 * 100.0
    } else {
        0.0
    };
    let thresholds = if cfg.uplink.alert_enabled && quota_bytes > 0 {
        cfg.uplink
            .sorted_thresholds()
            .into_iter()
            .map(|pct| UplinkThreshold {
                pct,
                crossed: utilization_pct >= pct as f64,
            })
            .collect()
    } else {
        Vec::new()
    };
    let (mut series, granularity) = series(data, period);
    scale_to_total(&mut series, data.public.tx_total);
    let cutoff_text = DateTime::<Utc>::from_timestamp(cutoff, 0)
        .map(|dt| dt.with_timezone(&tz).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".to_string());
    data.uplink = Some(UplinkReport {
        period_bytes: data.public.tx_total,
        month_bytes,
        quota_bytes,
        month_start,
        cutoff: cutoff_text,
        utilization_pct,
        alert_enabled: cfg.uplink.alert_enabled,
        thresholds,
        series,
        granularity,
    });
    Ok(())
}

fn cutoff_timestamp(period: &Period, now: i64, tz: &Tz) -> i64 {
    let end = if let Some((_, end)) = period.window {
        end
    } else {
        midnight(period.end, tz).timestamp()
    };
    end.min(now).max(0)
}

fn month_to_date(
    cfg: &Config,
    store: &Store,
    month_start: NaiveDate,
    last: NaiveDate,
    cutoff: i64,
    tz: &Tz,
) -> Result<u64> {
    let mut total = 0u64;
    let mut date = month_start;
    while date <= last {
        let next_midnight = midnight(date + Duration::days(1), tz).timestamp();
        let full_day = cutoff >= next_midnight;
        if full_day {
            if let Some(summary) = store.load_summary(date)? {
                total = total.saturating_add(summary.public.tx_total);
            } else {
                let samples = store.read_day(date)?;
                if !samples.is_empty() {
                    total =
                        total.saturating_add(summarize_day(cfg, date, &samples).public.tx_total);
                }
            }
        } else {
            let day_start = midnight(date, tz).timestamp();
            let samples = store.read_day(date)?;
            let samples: Vec<_> = samples
                .into_iter()
                .filter(|sample| sample.ts < cutoff)
                .collect();
            if !samples.is_empty() {
                let expected = (cutoff - day_start).max(1) as u64;
                total = total.saturating_add(
                    summarize_window(cfg, date, &samples, expected)
                        .public
                        .tx_total,
                );
            }
        }
        date += Duration::days(1);
    }
    Ok(total)
}

fn series(data: &ReportData, period: &Period) -> (Vec<UplinkPoint>, Granularity) {
    match data.kind {
        ReportKind::Hourly => {
            let bucket_secs = period
                .window
                .map(|(start, end)| (end - start).max(1) as f64)
                .unwrap_or(3600.0)
                / data.timeline.labels.len().max(1) as f64;
            let mut out = Vec::with_capacity(data.timeline.labels.len());
            for (label, value) in data.timeline.labels.iter().zip(data.timeline.tx.iter()) {
                out.push(UplinkPoint {
                    label: label.clone(),
                    bytes: if value.is_finite() {
                        (*value * bucket_secs).max(0.0) as u64
                    } else {
                        0
                    },
                });
            }
            (out, Granularity::FiveMinutes)
        }
        ReportKind::Daily => {
            let mut out = Vec::with_capacity(data.timeline.labels.len());
            for (label, value) in data.timeline.labels.iter().zip(data.timeline.tx.iter()) {
                out.push(UplinkPoint {
                    label: label.clone(),
                    bytes: if value.is_finite() {
                        (*value * 3600.0).max(0.0) as u64
                    } else {
                        0
                    },
                });
            }
            (out, Granularity::Hour)
        }
        ReportKind::Weekly | ReportKind::Semimonthly | ReportKind::Monthly => {
            let by_date: BTreeMap<NaiveDate, u64> = data
                .daily
                .iter()
                .map(|point| (point.date, point.public_tx_total))
                .collect();
            let mut out = Vec::new();
            let mut date = period.start;
            while date < period.end {
                out.push(UplinkPoint {
                    label: date.format("%m-%d").to_string(),
                    bytes: by_date.get(&date).copied().unwrap_or(0),
                });
                date += Duration::days(1);
            }
            (out, Granularity::Day)
        }
        ReportKind::Quarterly => (group_days(data, period, 7, "%m-%d"), Granularity::Week),
        ReportKind::Semiannual | ReportKind::Annual => {
            (group_months(data, period), Granularity::Month)
        }
    }
}

fn group_days(
    data: &ReportData,
    period: &Period,
    chunk_days: i64,
    format: &str,
) -> Vec<UplinkPoint> {
    let by_date: BTreeMap<NaiveDate, u64> = data
        .daily
        .iter()
        .map(|point| (point.date, point.public_tx_total))
        .collect();
    let mut out = Vec::new();
    let mut start = period.start;
    while start < period.end {
        let end = (start + Duration::days(chunk_days)).min(period.end);
        let bytes = by_date
            .range(start..end)
            .fold(0u64, |sum, (_, value)| sum.saturating_add(*value));
        out.push(UplinkPoint {
            label: start.format(format).to_string(),
            bytes,
        });
        start = end;
    }
    out
}

fn group_months(data: &ReportData, period: &Period) -> Vec<UplinkPoint> {
    let mut groups: BTreeMap<String, u64> = BTreeMap::new();
    let mut month = NaiveDate::from_ymd_opt(period.start.year(), period.start.month(), 1)
        .unwrap_or(period.start);
    while month < period.end {
        groups.insert(month.format("%Y-%m").to_string(), 0);
        month = month
            .checked_add_months(Months::new(1))
            .unwrap_or(period.end);
    }
    for point in &data.daily {
        if point.date < period.start || point.date >= period.end {
            continue;
        }
        let label = point.date.format("%Y-%m").to_string();
        let entry = groups.entry(label).or_insert(0);
        *entry = entry.saturating_add(point.public_tx_total);
    }
    groups
        .into_iter()
        .map(|(label, bytes)| UplinkPoint { label, bytes })
        .collect()
}

fn scale_to_total(points: &mut [UplinkPoint], total: u64) {
    let sum: u64 = points.iter().map(|point| point.bytes).sum();
    if total == 0 || sum == total {
        return;
    }
    if sum == 0 {
        if let Some(last) = points.last_mut() {
            last.bytes = total;
        }
        return;
    }
    let factor = total as f64 / sum as f64;
    let mut assigned = 0u64;
    let len = points.len();
    for (index, point) in points.iter_mut().enumerate() {
        if index + 1 == len {
            point.bytes = total.saturating_sub(assigned);
        } else {
            point.bytes = (point.bytes as f64 * factor).round() as u64;
            assigned = assigned.saturating_add(point.bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::sample::{IfaceKind, NetIface, Sample};
    use crate::summary::DailySummary;

    fn summary(date: &str, tx: u64) -> DailySummary {
        let mut summary = DailySummary::empty(date);
        summary.samples = 1;
        summary.public.tx_total = tx;
        summary
    }

    #[test]
    fn month_to_date_sums_summaries_and_partial_day() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().join("data");
        let store = Store::new(&cfg).unwrap();
        let tz = cfg.tz().unwrap();
        let d1 = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        store.save_summary(&summary("2026-12-01", 1_000)).unwrap();
        store.save_summary(&summary("2026-12-02", 2_000)).unwrap();
        let d3 = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let sample = Sample {
            ts: midnight(d3, &tz).timestamp() + 10,
            interval_ms: 10_000,
            nets: vec![NetIface {
                name: "eth0".into(),
                kind: IfaceKind::Public,
                tx_bps: 100.0,
                tx_bytes_total: 1_000,
                ..Default::default()
            }],
            ..Default::default()
        };
        store.append_sample(&sample).unwrap();
        let cutoff = midnight(d3, &tz).timestamp() + 30;
        let total = month_to_date(&cfg, &store, d1, d3, cutoff, &tz).unwrap();
        assert_eq!(total, 4_000);
    }

    #[test]
    fn thresholds_and_quota_are_sorted_and_crossed() {
        let report = UplinkReport {
            period_bytes: 1,
            month_bytes: 85,
            quota_bytes: 100,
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
            ],
            series: vec![],
            granularity: Granularity::Day,
        };
        assert_eq!(report.highest_crossed(), Some(80));
        assert_eq!(report.level(), UplinkLevel::Warning);
    }
}
