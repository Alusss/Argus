//! Report periods, scheduling math and report generation.

pub mod aggregate;
pub mod charts;
pub mod html;
pub mod insights;

use std::fmt;
use std::str::FromStr;

use anyhow::{bail, Result};
use chrono::{
    DateTime, Datelike, Duration, Months, NaiveDate, NaiveTime, TimeZone, Timelike, Utc, Weekday,
};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::config::{Language, ReportSchedule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Hourly,
    Daily,
    Weekly,
    Semimonthly,
    Monthly,
    Quarterly,
    Semiannual,
    Annual,
}

impl ReportKind {
    pub const ALL: [ReportKind; 8] = [
        ReportKind::Hourly,
        ReportKind::Daily,
        ReportKind::Weekly,
        ReportKind::Semimonthly,
        ReportKind::Monthly,
        ReportKind::Quarterly,
        ReportKind::Semiannual,
        ReportKind::Annual,
    ];

    pub fn config_name(self) -> &'static str {
        match self {
            ReportKind::Hourly => "hourly",
            ReportKind::Daily => "daily",
            ReportKind::Weekly => "weekly",
            ReportKind::Semimonthly => "semimonthly",
            ReportKind::Monthly => "monthly",
            ReportKind::Quarterly => "quarterly",
            ReportKind::Semiannual => "semiannual",
            ReportKind::Annual => "annual",
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        match (self, lang) {
            (ReportKind::Hourly, Language::En) => "Hourly report",
            (ReportKind::Hourly, Language::Zh) => "时报",
            (ReportKind::Daily, Language::En) => "Daily report",
            (ReportKind::Daily, Language::Zh) => "日报",
            (ReportKind::Weekly, Language::En) => "Weekly report",
            (ReportKind::Weekly, Language::Zh) => "周报",
            (ReportKind::Semimonthly, Language::En) => "Semi-monthly report",
            (ReportKind::Semimonthly, Language::Zh) => "半月报",
            (ReportKind::Monthly, Language::En) => "Monthly report",
            (ReportKind::Monthly, Language::Zh) => "月报",
            (ReportKind::Quarterly, Language::En) => "Quarterly report",
            (ReportKind::Quarterly, Language::Zh) => "季报",
            (ReportKind::Semiannual, Language::En) => "Semi-annual report",
            (ReportKind::Semiannual, Language::Zh) => "半年报",
            (ReportKind::Annual, Language::En) => "Annual report",
            (ReportKind::Annual, Language::Zh) => "年报",
        }
    }

    /// The most recent scheduled delivery time at or before `now`.
    pub fn latest_due(&self, now: DateTime<Tz>, schedule: &ReportSchedule) -> Option<DateTime<Tz>> {
        let send = schedule.time().ok()?;
        let tz = now.timezone().to_owned();
        let today = now.date_naive();
        if *self == ReportKind::Hourly {
            let mut candidate = now
                .with_minute(send.minute())?
                .with_second(0)?
                .with_nanosecond(0)?;
            if candidate > now {
                candidate -= Duration::hours(1);
            }
            return Some(candidate);
        }
        let mut candidates: Vec<NaiveDate> = Vec::new();
        match self {
            ReportKind::Hourly => unreachable!("hourly handled above"),
            ReportKind::Daily => {
                candidates.push(today);
                candidates.push(today - Duration::days(1));
            }
            ReportKind::Weekly => {
                let monday = today - Duration::days(today.weekday().num_days_from_monday() as i64);
                candidates.push(monday);
                candidates.push(monday - Duration::days(7));
            }
            ReportKind::Semimonthly => {
                let first = today.with_day(1).unwrap_or(today);
                let prev = first.checked_sub_months(Months::new(1)).unwrap_or(first);
                for month_start in [prev, first] {
                    candidates.push(month_start);
                    if let Some(sixteenth) = month_start.with_day(16) {
                        candidates.push(sixteenth);
                    }
                }
            }
            ReportKind::Monthly => {
                let first = today.with_day(1).unwrap_or(today);
                candidates.push(first);
                if let Some(prev) = first.checked_sub_months(Months::new(1)) {
                    candidates.push(prev);
                }
            }
            ReportKind::Quarterly => {
                let mut cursor = quarter_start(today);
                for _ in 0..3 {
                    candidates.push(cursor);
                    match cursor.checked_sub_months(Months::new(3)) {
                        Some(prev) => cursor = prev,
                        None => break,
                    }
                }
            }
            ReportKind::Semiannual => {
                let year = today.year();
                for y in [year - 1, year] {
                    for month in [1, 7] {
                        if let Some(d) = NaiveDate::from_ymd_opt(y, month, 1) {
                            candidates.push(d);
                        }
                    }
                }
            }
            ReportKind::Annual => {
                for y in [today.year() - 1, today.year()] {
                    if let Some(d) = NaiveDate::from_ymd_opt(y, 1, 1) {
                        candidates.push(d);
                    }
                }
            }
        }
        candidates.sort();
        for date in candidates.iter().rev() {
            if let Some(dt) = local_datetime(*date, send, &tz) {
                if dt <= now {
                    return Some(dt);
                }
            }
        }
        None
    }

    /// The next scheduled delivery time strictly after `now`.
    pub fn next_due(&self, now: DateTime<Tz>, schedule: &ReportSchedule) -> Option<DateTime<Tz>> {
        let send = schedule.time().ok()?;
        if *self == ReportKind::Hourly {
            let mut candidate = now
                .with_minute(send.minute())?
                .with_second(0)?
                .with_nanosecond(0)?;
            if candidate <= now {
                candidate += Duration::hours(1);
            }
            return Some(candidate);
        }
        let tz = now.timezone().to_owned();
        let mut date = now.date_naive();
        for _ in 0..=370 {
            if let Some(dt) = local_datetime(date, send, &tz) {
                if dt > now && self.latest_due(dt, schedule) == Some(dt) {
                    return Some(dt);
                }
            }
            date += Duration::days(1);
        }
        None
    }

    /// Build the reporting period that ends when a scheduled delivery fires.
    pub fn period_for(&self, due: DateTime<Tz>, lang: Language) -> Period {
        if *self == ReportKind::Hourly {
            let end = due
                .with_minute(0)
                .and_then(|dt| dt.with_second(0))
                .and_then(|dt| dt.with_nanosecond(0))
                .unwrap_or(due);
            let start = end - Duration::hours(1);
            let key = start.format("%Y-%m-%dT%H").to_string();
            let start_date = start.date_naive();
            let label = hourly_label(start, end, lang);
            let mut period = Period::new(
                *self,
                key,
                start_date,
                start_date + Duration::days(1),
                label,
            );
            period.window = Some((start.timestamp(), end.timestamp()));
            return period;
        }
        let due = due.date_naive();
        match self {
            ReportKind::Hourly => unreachable!("hourly handled above"),
            ReportKind::Daily => {
                let start = due - Duration::days(1);
                let key = start.format("%Y-%m-%d").to_string();
                let label = match lang {
                    Language::En => start.format("%b %-d, %Y").to_string(),
                    Language::Zh => {
                        format!("{}年{}月{}日", start.year(), start.month(), start.day())
                    }
                };
                Period::new(*self, key, start, due, label)
            }
            ReportKind::Weekly => {
                let start = due - Duration::days(7);
                let end = due;
                let iso = start.iso_week();
                let key = format!("{}-W{:02}", iso.year(), iso.week());
                let last = end - Duration::days(1);
                let label = match lang {
                    Language::En => format!(
                        "Week {}, {} ({} – {})",
                        iso.week(),
                        iso.year(),
                        start.format("%b %-d"),
                        last.format("%b %-d, %Y")
                    ),
                    Language::Zh => format!(
                        "{}年第{}周（{}月{}日–{}月{}日）",
                        iso.year(),
                        iso.week(),
                        start.month(),
                        start.day(),
                        last.month(),
                        last.day()
                    ),
                };
                Period::new(*self, key, start, end, label)
            }
            ReportKind::Semimonthly => {
                if due.day() == 16 {
                    let start = due.with_day(1).unwrap_or(due);
                    let key = format!("{}-A", start.format("%Y-%m"));
                    let label = match lang {
                        Language::En => {
                            format!("{} 1–15, {}", month_name(start.month()), start.year())
                        }
                        Language::Zh => format!("{}年{}月1日–15日", start.year(), start.month()),
                    };
                    Period::new(*self, key, start, due, label)
                } else {
                    let end = due;
                    let prev_month_last = end - Duration::days(1);
                    let start = prev_month_last.with_day(16).unwrap_or(prev_month_last);
                    let key = format!("{}-B", start.format("%Y-%m"));
                    let label = match lang {
                        Language::En => format!(
                            "{} 16–{}, {}",
                            month_name(start.month()),
                            prev_month_last.day(),
                            start.year()
                        ),
                        Language::Zh => format!(
                            "{}年{}月16日–{}日",
                            start.year(),
                            start.month(),
                            prev_month_last.day()
                        ),
                    };
                    Period::new(*self, key, start, end, label)
                }
            }
            ReportKind::Monthly => {
                let end = due.with_day(1).unwrap_or(due);
                let start = end.checked_sub_months(Months::new(1)).unwrap_or(end);
                let key = start.format("%Y-%m").to_string();
                let label = match lang {
                    Language::En => format!("{} {}", month_name(start.month()), start.year()),
                    Language::Zh => format!("{}年{}月", start.year(), start.month()),
                };
                Period::new(*self, key, start, end, label)
            }
            ReportKind::Quarterly => {
                let end = quarter_start(due);
                let start = end.checked_sub_months(Months::new(3)).unwrap_or(end);
                let q = quarter_number(start);
                let key = format!("{}-Q{}", start.year(), q);
                let label = match lang {
                    Language::En => format!("Q{} {}", q, start.year()),
                    Language::Zh => format!("{}年第{}季度", start.year(), q),
                };
                Period::new(*self, key, start, end, label)
            }
            ReportKind::Semiannual => {
                let (start, end) = if due.month() == 1 {
                    let start = NaiveDate::from_ymd_opt(due.year() - 1, 7, 1).unwrap_or(due);
                    (start, due)
                } else {
                    let start = NaiveDate::from_ymd_opt(due.year(), 1, 1).unwrap_or(due);
                    (start, due)
                };
                let half = if start.month() <= 6 { 1 } else { 2 };
                let key = format!("{}-H{}", start.year(), half);
                let label = match lang {
                    Language::En => format!("H{} {}", half, start.year()),
                    Language::Zh => format!(
                        "{}年{}半年",
                        start.year(),
                        if half == 1 { "上" } else { "下" }
                    ),
                };
                Period::new(*self, key, start, end, label)
            }
            ReportKind::Annual => {
                let end = NaiveDate::from_ymd_opt(due.year(), 1, 1).unwrap_or(due);
                let start = NaiveDate::from_ymd_opt(due.year() - 1, 1, 1).unwrap_or(end);
                let key = start.year().to_string();
                let label = match lang {
                    Language::En => start.year().to_string(),
                    Language::Zh => format!("{}年", start.year()),
                };
                Period::new(*self, key, start, end, label)
            }
        }
    }

    /// All periods of this kind that have completed by `now`, newest first.
    /// Used by the CLI to resolve `--date`.
    pub fn period_containing(&self, date: NaiveDate, lang: Language, tz: &Tz) -> Period {
        let due = match self {
            ReportKind::Hourly => date + Duration::days(1),
            ReportKind::Daily => date + Duration::days(1),
            ReportKind::Weekly => {
                date + Duration::days(7 - date.weekday().num_days_from_monday() as i64)
            }
            ReportKind::Semimonthly => {
                if date.day() <= 15 {
                    date.with_day(16).unwrap_or(date)
                } else {
                    (date.with_day(1).unwrap_or(date) + Months::new(1))
                        .with_day(1)
                        .unwrap_or(date)
                }
            }
            ReportKind::Monthly => (date.with_day(1).unwrap_or(date) + Months::new(1))
                .with_day(1)
                .unwrap_or(date),
            ReportKind::Quarterly => quarter_start(date)
                .checked_add_months(Months::new(3))
                .unwrap_or(date),
            ReportKind::Semiannual => {
                if date.month() <= 6 {
                    NaiveDate::from_ymd_opt(date.year(), 7, 1).unwrap_or(date)
                } else {
                    NaiveDate::from_ymd_opt(date.year() + 1, 1, 1).unwrap_or(date)
                }
            }
            ReportKind::Annual => NaiveDate::from_ymd_opt(date.year() + 1, 1, 1).unwrap_or(date),
        };
        let due = local_datetime(due, NaiveTime::MIN, tz)
            .unwrap_or_else(|| due.and_time(NaiveTime::MIN).and_utc().with_timezone(tz));
        self.period_for(due, lang)
    }

    /// Build the period for one local clock hour.
    pub fn period_at_hour(date: NaiveDate, hour: u32, tz: &Tz, lang: Language) -> Option<Period> {
        let start = local_datetime(date, NaiveTime::from_hms_opt(hour, 0, 0)?, tz)?;
        Some(ReportKind::Hourly.period_for(start + Duration::hours(1), lang))
    }

    /// Parse a compact hourly period key (`YYYY-MM-DDTHH`).
    pub fn parse_hourly_key(key: &str) -> Option<(NaiveDate, u32)> {
        if key.len() != 13 {
            return None;
        }
        let (date, hour) = key.split_once('T')?;
        let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
        let hour: u32 = hour.parse().ok()?;
        (hour < 24).then_some((date, hour))
    }
}

impl fmt::Display for ReportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.config_name())
    }
}

impl FromStr for ReportKind {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "hourly" | "hour" => Ok(ReportKind::Hourly),
            "daily" | "day" => Ok(ReportKind::Daily),
            "weekly" | "week" => Ok(ReportKind::Weekly),
            "semimonthly" | "half-month" | "halfmonth" => Ok(ReportKind::Semimonthly),
            "monthly" | "month" => Ok(ReportKind::Monthly),
            "quarterly" | "quarter" => Ok(ReportKind::Quarterly),
            "semiannual" | "half-year" | "halfyear" => Ok(ReportKind::Semiannual),
            "annual" | "yearly" | "year" => Ok(ReportKind::Annual),
            other => bail!(
                "unknown report kind '{other}' (expected hourly, daily, weekly, semimonthly, monthly, quarterly, semiannual or annual)"
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Period {
    pub kind: ReportKind,
    pub key: String,
    pub start: NaiveDate,
    /// Exclusive end date.
    pub end: NaiveDate,
    pub label: String,
    /// Exact local time window for sub-day reports. Only hourly reports use it.
    pub window: Option<(i64, i64)>,
}

impl Period {
    fn new(kind: ReportKind, key: String, start: NaiveDate, end: NaiveDate, label: String) -> Self {
        Self {
            kind,
            key,
            start,
            end,
            label,
            window: None,
        }
    }

    /// Human-readable range, with clock times for hourly reports.
    pub fn range_text(&self, tz: &Tz) -> String {
        if let Some((start, end)) = self.window {
            let format = |ts: i64| {
                DateTime::<Utc>::from_timestamp(ts, 0)
                    .map(|dt| dt.with_timezone(tz).format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "-".to_string())
            };
            format!("{} – {}", format(start), format(end))
        } else {
            let last = self.end - Duration::days(1);
            format!("{} – {}", self.start, last)
        }
    }

    pub fn days(&self) -> Vec<NaiveDate> {
        let mut out = Vec::new();
        let mut day = self.start;
        while day < self.end {
            out.push(day);
            day += Duration::days(1);
        }
        out
    }

    pub fn expected_days(&self) -> usize {
        (self.end - self.start).num_days().max(0) as usize
    }
}

fn quarter_start(date: NaiveDate) -> NaiveDate {
    let month = ((date.month() - 1) / 3) * 3 + 1;
    NaiveDate::from_ymd_opt(date.year(), month, 1).unwrap_or(date)
}

fn quarter_number(date: NaiveDate) -> u32 {
    (date.month() - 1) / 3 + 1
}

fn hourly_label(start: DateTime<Tz>, end: DateTime<Tz>, lang: Language) -> String {
    let same_day = start.date_naive() == end.date_naive();
    match lang {
        Language::En if same_day => format!(
            "{} – {}",
            start.format("%b %-d, %Y %H:%M"),
            end.format("%H:%M")
        ),
        Language::En => format!(
            "{} – {}",
            start.format("%b %-d, %Y %H:%M"),
            end.format("%b %-d, %Y %H:%M")
        ),
        Language::Zh if same_day => format!(
            "{}年{}月{}日 {:02}:{:02}–{:02}:{:02}",
            start.year(),
            start.month(),
            start.day(),
            start.hour(),
            start.minute(),
            end.hour(),
            end.minute()
        ),
        Language::Zh => format!(
            "{}年{}月{}日 {:02}:{:02}–{}年{}月{}日 {:02}:{:02}",
            start.year(),
            start.month(),
            start.day(),
            start.hour(),
            start.minute(),
            end.year(),
            end.month(),
            end.day(),
            end.hour(),
            end.minute()
        ),
    }
}

fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    NAMES
        .get((month.saturating_sub(1)) as usize)
        .copied()
        .unwrap_or("")
}

pub fn local_datetime(date: NaiveDate, time: chrono::NaiveTime, tz: &Tz) -> Option<DateTime<Tz>> {
    let naive = date.and_time(time);
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| tz.from_local_datetime(&naive).latest())
}

/// Monday of the ISO week containing `date`.
pub fn week_start(date: NaiveDate) -> NaiveDate {
    date - Duration::days(date.weekday().num_days_from_monday() as i64)
}

pub fn is_weekend(date: NaiveDate) -> bool {
    matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Language, ReportSchedule};

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Tz> {
        let tz: Tz = "Asia/Shanghai".parse().unwrap();
        local_datetime(
            NaiveDate::from_ymd_opt(y, m, d).unwrap(),
            chrono::NaiveTime::from_hms_opt(h, min, 0).unwrap(),
            &tz,
        )
        .unwrap()
    }

    fn schedule(hour: u32) -> ReportSchedule {
        ReportSchedule {
            enabled: true,
            send_time: format!("{hour:02}:00"),
        }
    }

    fn tz() -> Tz {
        "Asia/Shanghai".parse().unwrap()
    }

    #[test]
    fn hourly_due_and_period() {
        let now = at(2026, 12, 1, 9, 3);
        let schedule = ReportSchedule {
            enabled: true,
            send_time: "00:05".into(),
        };
        let due = ReportKind::Hourly.latest_due(now, &schedule).unwrap();
        assert_eq!(due, at(2026, 12, 1, 8, 5));

        let p = ReportKind::Hourly.period_for(due, Language::En);
        assert_eq!(p.key, "2026-12-01T07");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(
            p.window,
            Some((
                at(2026, 12, 1, 7, 0).timestamp(),
                at(2026, 12, 1, 8, 0).timestamp()
            ))
        );
        assert!(p.label.contains("07:00"));
        assert!(p.label.contains("08:00"));
        assert_eq!(p.range_text(&tz()), "2026-12-01 07:00 – 2026-12-01 08:00");
    }

    #[test]
    fn hourly_period_crosses_midnight() {
        let due = at(2026, 12, 1, 0, 0);
        let p = ReportKind::Hourly.period_for(due, Language::Zh);
        assert_eq!(p.key, "2026-11-30T23");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(p.window.map(|(s, e)| e - s), Some(3600));
        assert!(p.label.contains("23:00"));
        assert!(p.label.contains("00:00"));
    }

    #[test]
    fn period_at_hour_roundtrips() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let p = ReportKind::period_at_hour(date, 14, &tz(), Language::En).unwrap();
        assert_eq!(p.key, "2026-12-01T14");
        assert_eq!(
            p.window,
            Some((
                at(2026, 12, 1, 14, 0).timestamp(),
                at(2026, 12, 1, 15, 0).timestamp()
            ))
        );
    }

    #[test]
    fn parses_compact_hourly_keys() {
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        assert_eq!(
            ReportKind::parse_hourly_key("2026-12-01T07"),
            Some((date, 7))
        );
        assert_eq!(
            ReportKind::parse_hourly_key("2026-12-01T00"),
            Some((date, 0))
        );
        assert_eq!(ReportKind::parse_hourly_key("2026-12-01T24"), None);
        assert_eq!(ReportKind::parse_hourly_key("2026-12-01T7"), None);
        assert_eq!(ReportKind::parse_hourly_key("2026-12-01"), None);
        assert_eq!(ReportKind::parse_hourly_key("not-a-key"), None);
    }

    #[test]
    fn daily_due_and_period() {
        let now = at(2026, 12, 1, 9, 0);
        let due = ReportKind::Daily.latest_due(now, &schedule(8)).unwrap();
        assert_eq!(
            due.date_naive(),
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
        );
        let p = ReportKind::Daily.period_for(due, Language::En);
        assert_eq!(p.key, "2026-11-30");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(p.days().len(), 1);
    }

    #[test]
    fn daily_before_send_time_uses_yesterday() {
        let now = at(2026, 12, 1, 7, 0);
        let due = ReportKind::Daily.latest_due(now, &schedule(8)).unwrap();
        assert_eq!(
            due.date_naive(),
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap()
        );
    }

    #[test]
    fn weekly_periods() {
        let now = at(2026, 12, 7, 9, 0); // Monday
        let due = ReportKind::Weekly.latest_due(now, &schedule(8)).unwrap();
        assert_eq!(
            due.date_naive(),
            NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()
        );
        let p = ReportKind::Weekly.period_for(due, Language::En);
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 7).unwrap());
        assert_eq!(p.key, "2026-W49");
    }

    #[test]
    fn semimonthly_periods() {
        let now = at(2026, 12, 16, 9, 0);
        let due = ReportKind::Semimonthly
            .latest_due(now, &schedule(8))
            .unwrap();
        assert_eq!(
            due.date_naive(),
            NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()
        );
        let p = ReportKind::Semimonthly.period_for(due, Language::En);
        assert_eq!(p.key, "2026-12-A");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());

        let now = at(2027, 1, 1, 9, 0);
        let due = ReportKind::Semimonthly
            .latest_due(now, &schedule(8))
            .unwrap();
        let p = ReportKind::Semimonthly.period_for(due, Language::En);
        assert_eq!(p.key, "2026-12-B");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
    }

    #[test]
    fn monthly_and_quarterly_periods() {
        let now = at(2026, 12, 1, 9, 0);
        let due = ReportKind::Monthly.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Monthly.period_for(due, Language::En);
        assert_eq!(p.key, "2026-11");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());

        let now = at(2026, 10, 1, 9, 0);
        let due = ReportKind::Quarterly.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Quarterly.period_for(due, Language::En);
        assert_eq!(p.key, "2026-Q3");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 7, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 10, 1).unwrap());
    }

    #[test]
    fn semiannual_and_annual() {
        let now = at(2027, 1, 1, 9, 0);
        let due = ReportKind::Semiannual
            .latest_due(now, &schedule(8))
            .unwrap();
        let p = ReportKind::Semiannual.period_for(due, Language::En);
        assert_eq!(p.key, "2026-H2");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 7, 1).unwrap());

        let due = ReportKind::Annual.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Annual.period_for(due, Language::En);
        assert_eq!(p.key, "2026");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert_eq!(p.expected_days(), 365);
    }

    #[test]
    fn period_containing_matches_period_for() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
        let p = ReportKind::Weekly.period_containing(d, Language::En, &tz());
        assert_eq!(p.key, "2026-W47");
        let p = ReportKind::Monthly.period_containing(d, Language::En, &tz());
        assert_eq!(p.key, "2026-11");
        let p = ReportKind::Annual.period_containing(d, Language::En, &tz());
        assert_eq!(p.key, "2026");
        let p = ReportKind::Hourly.period_containing(d, Language::En, &tz());
        assert_eq!(p.key, "2026-11-18T23");
    }

    #[test]
    fn parse_report_kind() {
        assert_eq!("Daily".parse::<ReportKind>().unwrap(), ReportKind::Daily);
        assert_eq!("yearly".parse::<ReportKind>().unwrap(), ReportKind::Annual);
        assert_eq!("hourly".parse::<ReportKind>().unwrap(), ReportKind::Hourly);
        assert_eq!("hour".parse::<ReportKind>().unwrap(), ReportKind::Hourly);
    }

    #[test]
    fn next_due_is_strictly_in_the_future() {
        let now = at(2026, 12, 1, 9, 0);
        let next = ReportKind::Daily.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2026, 12, 2, 8, 0));

        let next = ReportKind::Hourly.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2026, 12, 1, 10, 0));
        assert_eq!(ReportKind::Hourly.latest_due(now, &schedule(8)), Some(now));

        // Weekly reports fire on Monday.
        let next = ReportKind::Weekly.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2026, 12, 7, 8, 0));

        // Monthly reports fire on the first day of the next month.
        let next = ReportKind::Monthly.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2027, 1, 1, 8, 0));

        // Annual reports fire on January 1.
        let next = ReportKind::Annual.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2027, 1, 1, 8, 0));
    }
}
