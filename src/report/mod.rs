//! Report periods, scheduling math and report generation.

pub mod aggregate;
pub mod charts;
pub mod html;
pub mod insights;

use std::fmt;
use std::str::FromStr;

use anyhow::{bail, Result};
use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, TimeZone, Weekday};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::config::{Language, ReportSchedule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Daily,
    Weekly,
    Semimonthly,
    Monthly,
    Quarterly,
    Semiannual,
    Annual,
}

impl ReportKind {
    pub const ALL: [ReportKind; 7] = [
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
        let mut candidates: Vec<NaiveDate> = Vec::new();
        match self {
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
                let current_q_start = quarter_start(today);
                candidates.push(current_q_start);
                for _ in 0..2 {
                    if let Some(prev) = current_q_start.checked_sub_months(Months::new(3)) {
                        candidates.push(prev);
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
    pub fn period_for(&self, due: NaiveDate, lang: Language) -> Period {
        match self {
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
    pub fn period_containing(&self, date: NaiveDate, lang: Language) -> Period {
        let due = match self {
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
        self.period_for(due, lang)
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
            "daily" | "day" => Ok(ReportKind::Daily),
            "weekly" | "week" => Ok(ReportKind::Weekly),
            "semimonthly" | "half-month" | "halfmonth" => Ok(ReportKind::Semimonthly),
            "monthly" | "month" => Ok(ReportKind::Monthly),
            "quarterly" | "quarter" => Ok(ReportKind::Quarterly),
            "semiannual" | "half-year" | "halfyear" => Ok(ReportKind::Semiannual),
            "annual" | "yearly" | "year" => Ok(ReportKind::Annual),
            other => bail!(
                "unknown report kind '{other}' (expected daily, weekly, semimonthly, monthly, quarterly, semiannual or annual)"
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
}

impl Period {
    fn new(kind: ReportKind, key: String, start: NaiveDate, end: NaiveDate, label: String) -> Self {
        Self {
            kind,
            key,
            start,
            end,
            label,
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

    #[test]
    fn daily_due_and_period() {
        let now = at(2026, 12, 1, 9, 0);
        let due = ReportKind::Daily.latest_due(now, &schedule(8)).unwrap();
        assert_eq!(
            due.date_naive(),
            NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
        );
        let p = ReportKind::Daily.period_for(due.date_naive(), Language::En);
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
        let p = ReportKind::Weekly.period_for(due.date_naive(), Language::En);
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
        let p = ReportKind::Semimonthly.period_for(due.date_naive(), Language::En);
        assert_eq!(p.key, "2026-12-A");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());

        let now = at(2027, 1, 1, 9, 0);
        let due = ReportKind::Semimonthly
            .latest_due(now, &schedule(8))
            .unwrap();
        let p = ReportKind::Semimonthly.period_for(due.date_naive(), Language::En);
        assert_eq!(p.key, "2026-12-B");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 12, 16).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
    }

    #[test]
    fn monthly_and_quarterly_periods() {
        let now = at(2026, 12, 1, 9, 0);
        let due = ReportKind::Monthly.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Monthly.period_for(due.date_naive(), Language::En);
        assert_eq!(p.key, "2026-11");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());

        let now = at(2026, 10, 1, 9, 0);
        let due = ReportKind::Quarterly.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Quarterly.period_for(due.date_naive(), Language::En);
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
        let p = ReportKind::Semiannual.period_for(due.date_naive(), Language::En);
        assert_eq!(p.key, "2026-H2");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 7, 1).unwrap());

        let due = ReportKind::Annual.latest_due(now, &schedule(8)).unwrap();
        let p = ReportKind::Annual.period_for(due.date_naive(), Language::En);
        assert_eq!(p.key, "2026");
        assert_eq!(p.start, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert_eq!(p.end, NaiveDate::from_ymd_opt(2027, 1, 1).unwrap());
        assert_eq!(p.expected_days(), 365);
    }

    #[test]
    fn period_containing_matches_period_for() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 18).unwrap();
        let p = ReportKind::Weekly.period_containing(d, Language::En);
        assert_eq!(p.key, "2026-W47");
        let p = ReportKind::Monthly.period_containing(d, Language::En);
        assert_eq!(p.key, "2026-11");
        let p = ReportKind::Annual.period_containing(d, Language::En);
        assert_eq!(p.key, "2026");
    }

    #[test]
    fn parse_report_kind() {
        assert_eq!("Daily".parse::<ReportKind>().unwrap(), ReportKind::Daily);
        assert_eq!("yearly".parse::<ReportKind>().unwrap(), ReportKind::Annual);
        assert!("hourly".parse::<ReportKind>().is_err());
    }

    #[test]
    fn next_due_is_strictly_in_the_future() {
        let now = at(2026, 12, 1, 9, 0);
        let next = ReportKind::Daily.next_due(now, &schedule(8)).unwrap();
        assert_eq!(next, at(2026, 12, 2, 8, 0));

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
