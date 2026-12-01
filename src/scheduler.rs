//! Report scheduling, generation, delivery and retention maintenance.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration as StdDuration, Instant};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;

use crate::config::Config;
use crate::delivery::{email, kodo, prepare_email};
use crate::report::aggregate;
use crate::report::charts;
use crate::report::html::{self, Embed};
use crate::report::{Period, ReportKind};
use crate::storage::{self, Store};
use crate::summary::{summarize_day, DailySummary};

/// Result of generating and delivering one report.
#[derive(Debug, Clone)]
pub struct ReportOutcome {
    pub kind: ReportKind,
    pub period: Period,
    pub path: PathBuf,
    pub url: Option<String>,
    pub emailed: bool,
    pub status: &'static str,
}

#[derive(Debug, Clone, Default)]
struct RetryState {
    attempts: u32,
    next_at: Option<DateTime<Utc>>,
}

/// Load (or build on demand) the summaries that cover a report period.
pub fn summaries_for_period(
    cfg: &Config,
    store: &Store,
    period: &Period,
) -> Result<Vec<DailySummary>> {
    let mut days = Vec::new();
    for day in period.days() {
        if let Some(summary) = store
            .load_summary(day)
            .with_context(|| format!("cannot load summary for {day}"))?
        {
            days.push(summary);
            continue;
        }
        let samples = store
            .read_day(day)
            .with_context(|| format!("cannot read samples for {day}"))?;
        if samples.is_empty() {
            continue;
        }
        let summary = summarize_day(cfg, day, &samples);
        store
            .save_summary(&summary)
            .with_context(|| format!("cannot save summary for {day}"))?;
        days.push(summary);
    }
    Ok(days)
}

/// Generate a report, store it locally, optionally upload it and email it.
pub fn generate_report(
    cfg: &Config,
    store: &Store,
    kind: ReportKind,
    period: Period,
    now: DateTime<Tz>,
    send_email: bool,
) -> Result<ReportOutcome> {
    let days = summaries_for_period(cfg, store, &period)?;
    if days.is_empty() {
        bail!(
            "no samples available for {} {} ({} – {})",
            kind.config_name(),
            period.key,
            period.start,
            period.end
        );
    }
    let data = aggregate::build(cfg, kind, period.clone(), days, now);
    let charts = charts::render_all(&data);

    // The hosted copy is always self-contained.
    let web_html = html::render(&data, &charts, Embed::DataUri, cfg);
    let path = store.save_report(kind.config_name(), &period.key, &web_html)?;

    let mut hosted_url = None;
    if cfg.kodo.enabled {
        let key = kodo::object_key(cfg, &data);
        let version = now.timestamp();
        match kodo::upload(cfg, &key, web_html.as_bytes(), version) {
            Ok(url) => hosted_url = Some(url),
            Err(err) => {
                tracing::warn!(
                    kind = kind.config_name(),
                    period = %period.key,
                    error = %err,
                    "Kodo upload failed"
                );
                if !cfg.email.fallback_to_full_email {
                    return Err(err.context("Kodo upload failed and email fallback is disabled"));
                }
            }
        }
    }

    let mut emailed = false;
    if send_email && cfg.email.enabled {
        let prepared = prepare_email(cfg, &data, &charts, hosted_url.as_deref());
        email::send(
            cfg,
            &prepared.subject,
            &prepared.html,
            &prepared.text,
            &prepared.images,
        )
        .with_context(|| {
            format!(
                "cannot send {} report for {}",
                kind.config_name(),
                period.key
            )
        })?;
        emailed = true;
    } else if send_email && !cfg.email.enabled {
        tracing::debug!(
            kind = kind.config_name(),
            period = %period.key,
            "email is disabled; report stored locally"
        );
    }

    let status = if emailed { "sent" } else { "stored" };
    tracing::info!(
        kind = kind.config_name(),
        period = %period.key,
        path = %path.display(),
        url = hosted_url.as_deref().unwrap_or(""),
        emailed,
        "report generated"
    );
    Ok(ReportOutcome {
        kind,
        period,
        path,
        url: hosted_url,
        emailed,
        status,
    })
}

/// Long-running scheduler driven by the daemon loop.
pub struct Scheduler {
    cfg: Config,
    store: Store,
    state: storage::State,
    retry: HashMap<ReportKind, RetryState>,
    last_summary_refresh: Option<Instant>,
    last_summary_date: Option<NaiveDate>,
    last_cleanup: Option<Instant>,
    last_tick_date: Option<NaiveDate>,
}

impl Scheduler {
    pub fn new(cfg: Config, store: Store) -> Self {
        let state = store.load_state();
        Self {
            cfg,
            store,
            state,
            retry: HashMap::new(),
            last_summary_refresh: None,
            last_summary_date: None,
            last_cleanup: None,
            last_tick_date: None,
        }
    }

    pub fn state(&self) -> &storage::State {
        &self.state
    }

    /// Refresh daily summaries. Incomplete days are rebuilt periodically and
    /// the previous day is rebuilt once after midnight so it is complete.
    pub fn refresh_summaries(&mut self, now: DateTime<Tz>, force_recent: bool) -> Result<usize> {
        let today = now.date_naive();
        let yesterday = today - Duration::days(1);
        let refresh_today = force_recent
            || self.last_summary_date != Some(today)
            || self
                .last_summary_refresh
                .map(|t| t.elapsed() >= StdDuration::from_secs(300))
                .unwrap_or(true);

        let mut built = 0usize;
        for day in self.store.sample_days() {
            let recent = day == today || (force_recent && day == yesterday);
            let has_summary = self.store.has_summary(day);
            if has_summary && !recent {
                continue;
            }
            if day == today && has_summary && !refresh_today {
                continue;
            }
            let samples = self
                .store
                .read_day(day)
                .with_context(|| format!("cannot read samples for {day}"))?;
            if samples.is_empty() {
                continue;
            }
            let summary = summarize_day(&self.cfg, day, &samples);
            self.store.save_summary(&summary)?;
            self.state.last_summary = Some(day.to_string());
            built += 1;
        }

        self.last_summary_refresh = Some(Instant::now());
        self.last_summary_date = Some(today);
        if built > 0 {
            self.store.save_state(&self.state)?;
            tracing::info!(days = built, "daily summaries updated");
        }
        Ok(built)
    }

    /// One scheduling pass: refresh data, deliver due reports, run cleanup.
    pub fn tick(&mut self, now: DateTime<Tz>) -> Result<()> {
        let today = now.date_naive();
        let new_day = self.last_tick_date != Some(today);
        self.refresh_summaries(now, new_day)?;
        self.last_tick_date = Some(today);

        // Reports whose period began before the daemon was first installed
        // would only contain partial data and are intentionally skipped.
        if self.state.installed_at.is_none() {
            self.state.installed_at = Some(now.timestamp());
            self.store.save_state(&self.state)?;
        }
        let install_date = self
            .state
            .installed_at
            .and_then(|ts| DateTime::<Utc>::from_timestamp(ts, 0))
            .map(|dt| dt.with_timezone(&now.timezone().to_owned()).date_naive())
            .unwrap_or(today);

        for kind in ReportKind::ALL {
            let schedule = self.cfg.report_schedule(kind);
            if !schedule.enabled {
                continue;
            }
            let Some(due) = kind.latest_due(now, schedule) else {
                continue;
            };
            if !within_catch_up(now, due, self.cfg.reports.catch_up_hours) {
                continue;
            }
            let period = kind.period_for(due.date_naive(), self.cfg.general.language);
            if period.start < install_date {
                continue;
            }
            if storage::already_sent(&self.state, kind.config_name(), &period.key) {
                continue;
            }
            if let Some(retry) = self.retry.get(&kind) {
                if retry
                    .next_at
                    .map(|t| t > now.with_timezone(&Utc))
                    .unwrap_or(false)
                {
                    continue;
                }
            }

            match generate_report(&self.cfg, &self.store, kind, period.clone(), now, true) {
                Ok(outcome) => {
                    storage::mark_sent(
                        &mut self.state,
                        kind.config_name(),
                        &outcome.period.key,
                        outcome.status,
                    );
                    self.store.save_state(&self.state)?;
                    self.retry.remove(&kind);
                }
                Err(err) => {
                    let retry = self.retry.entry(kind).or_default();
                    retry.attempts = retry.attempts.saturating_add(1);
                    let delay = retry_delay_secs(retry.attempts);
                    retry.next_at = Some(now.with_timezone(&Utc) + Duration::seconds(delay as i64));
                    tracing::error!(
                        kind = kind.config_name(),
                        period = %period.key,
                        attempt = retry.attempts,
                        retry_in_secs = delay,
                        error = %err,
                        "report delivery failed; will retry"
                    );
                }
            }
        }

        self.maybe_cleanup(now)?;
        Ok(())
    }

    fn maybe_cleanup(&mut self, now: DateTime<Tz>) -> Result<()> {
        let due = self
            .last_cleanup
            .map(|t| t.elapsed() >= StdDuration::from_secs(6 * 3600))
            .unwrap_or(true);
        if !due {
            return Ok(());
        }
        self.last_cleanup = Some(Instant::now());
        let report = self.store.cleanup(now, &self.cfg)?;
        self.state.last_cleanup = Some(now.timestamp());
        self.store.save_state(&self.state)?;
        if report.anything() {
            tracing::info!(
                samples = report.samples_deleted,
                summaries = report.summaries_deleted,
                reports = report.reports_deleted,
                freed_bytes = report.freed_bytes,
                reasons = ?report.reasons,
                "retention cleanup completed"
            );
        }
        Ok(())
    }

    /// Final flush before shutdown: build summaries for the current day.
    pub fn shutdown(&mut self, now: DateTime<Tz>) {
        if let Err(err) = self.refresh_summaries(now, true) {
            tracing::warn!(error = %err, "failed to refresh summaries during shutdown");
        }
        if let Err(err) = self.store.save_state(&self.state) {
            tracing::warn!(error = %err, "failed to save scheduler state during shutdown");
        }
    }
}

fn within_catch_up(now: DateTime<Tz>, due: DateTime<Tz>, catch_up_hours: u64) -> bool {
    let elapsed = now.signed_duration_since(due);
    if elapsed < Duration::zero() {
        return false;
    }
    if catch_up_hours == 0 {
        elapsed <= Duration::minutes(5)
    } else {
        elapsed <= Duration::hours(catch_up_hours.min(168) as i64)
    }
}

fn retry_delay_secs(attempts: u32) -> u64 {
    let exponent = attempts.saturating_sub(1).min(6);
    60u64.saturating_mul(1u64 << exponent).min(3600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Language};
    use crate::report::local_datetime;
    use crate::sample::Sample;

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Tz> {
        let tz: Tz = "Asia/Shanghai".parse().unwrap();
        local_datetime(
            NaiveDate::from_ymd_opt(y, m, d).unwrap(),
            chrono::NaiveTime::from_hms_opt(h, min, 0).unwrap(),
            &tz,
        )
        .unwrap()
    }

    fn setup() -> (tempfile::TempDir, Config, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().join("data");
        cfg.general.language = Language::En;
        cfg.storage.sample_interval_secs = 10;
        cfg.email.enabled = false;
        cfg.kodo.enabled = false;
        let store = Store::new(&cfg).unwrap();
        (dir, cfg, store)
    }

    #[test]
    fn catch_up_window() {
        let now = at(2026, 12, 1, 9, 0);
        assert!(within_catch_up(now, at(2026, 12, 1, 8, 0), 24));
        assert!(!within_catch_up(now, at(2026, 12, 1, 8, 0), 0));
        assert!(!within_catch_up(now, at(2026, 12, 1, 9, 1), 24));
    }

    #[test]
    fn retry_delay_grows_and_caps() {
        assert_eq!(retry_delay_secs(1), 60);
        assert_eq!(retry_delay_secs(2), 120);
        assert_eq!(retry_delay_secs(3), 240);
        assert_eq!(retry_delay_secs(30), 3600);
    }

    #[test]
    fn generates_and_stores_report_without_email() {
        let (_dir, cfg, store) = setup();
        let now = at(2026, 12, 1, 9, 0);
        let mut sample = Sample {
            ts: local_datetime(
                NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
                chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
                &cfg.tz().unwrap(),
            )
            .unwrap()
            .timestamp(),
            interval_ms: 10_000,
            ..Default::default()
        };
        sample.cpu.usage_pct = 12.0;
        sample.cpu.cores = 2;
        sample.mem.total_bytes = 1000;
        sample.mem.used_bytes = 400;
        store.append_sample(&sample).unwrap();

        let due = at(2026, 12, 1, 8, 0);
        let period = ReportKind::Daily.period_for(due.date_naive(), Language::En);
        let outcome = generate_report(&cfg, &store, ReportKind::Daily, period, now, true).unwrap();
        assert!(!outcome.emailed);
        assert_eq!(outcome.status, "stored");
        assert!(outcome.path.exists());
        assert!(outcome.path.to_string_lossy().contains("2026-11-30"));
    }

    #[test]
    fn empty_period_is_an_error() {
        let (_dir, cfg, store) = setup();
        let now = at(2026, 12, 1, 9, 0);
        let period = ReportKind::Daily
            .period_for(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), Language::En);
        assert!(generate_report(&cfg, &store, ReportKind::Daily, period, now, true).is_err());
    }

    #[test]
    fn scheduler_marks_report_stored() {
        let (_dir, cfg, store) = setup();
        let tz = cfg.tz().unwrap();
        let ts = local_datetime(
            NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(),
            chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
            &tz,
        )
        .unwrap()
        .timestamp();
        let mut sample = Sample {
            ts,
            interval_ms: 10_000,
            ..Default::default()
        };
        sample.cpu.usage_pct = 20.0;
        sample.mem.total_bytes = 1000;
        sample.mem.used_bytes = 500;
        store.append_sample(&sample).unwrap();

        let installed = local_datetime(
            NaiveDate::from_ymd_opt(2026, 11, 29).unwrap(),
            chrono::NaiveTime::from_hms_opt(0, 0, 0).unwrap(),
            &tz,
        )
        .unwrap()
        .timestamp();
        let mut state = store.load_state();
        state.installed_at = Some(installed);
        store.save_state(&state).unwrap();

        let mut scheduler = Scheduler::new(cfg.clone(), store);
        let now = at(2026, 12, 1, 9, 0);
        scheduler.tick(now).unwrap();
        assert!(storage::already_sent(
            scheduler.state(),
            "daily",
            "2026-11-30"
        ));
        assert!(scheduler
            .state()
            .sent
            .get("daily")
            .map(|r| r.status == "stored")
            .unwrap_or(false));
    }
}
