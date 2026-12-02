//! Report scheduling, generation, delivery and retention maintenance.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration as StdDuration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use chrono_tz::Tz;

use crate::config::{Config, DeliveryMode};
use crate::delivery::{auto_plan, email, kodo, prepare_email, AutoPlan};
use crate::report::aggregate;
use crate::report::charts;
use crate::report::html::{self, Embed};
use crate::report::{Period, ReportKind};
use crate::sample::Sample;
use crate::storage::{self, Store};
use crate::summary::{summarize_day, summarize_window, DailySummary};
use crate::uplink;
use crate::util::sanitize_key_segment;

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

/// The period has no raw samples, so retrying cannot help.
#[derive(Debug)]
pub struct NoSamples {
    pub kind: ReportKind,
    pub key: String,
}

impl std::fmt::Display for NoSamples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "no samples available for {} {}",
            self.kind.config_name(),
            self.key
        )
    }
}

impl std::error::Error for NoSamples {}

#[derive(Debug, Clone, Default)]
struct RetryState {
    period: String,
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

/// Raw samples inside an exact time window (used by hourly reports).
pub fn samples_for_period(store: &Store, period: &Period) -> Result<Vec<Sample>> {
    let Some((start, end)) = period.window else {
        return Ok(Vec::new());
    };
    let mut samples = Vec::new();
    for day in period.days() {
        for sample in store
            .read_day(day)
            .with_context(|| format!("cannot read samples for {day}"))?
        {
            if sample.ts >= start && sample.ts < end {
                samples.push(sample);
            }
        }
    }
    samples.sort_by_key(|s| s.ts);
    Ok(samples)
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
    let mut data = if kind == ReportKind::Hourly {
        let samples = samples_for_period(store, &period)?;
        if samples.is_empty() {
            return Err(anyhow::Error::new(NoSamples {
                kind,
                key: period.key.clone(),
            }));
        }
        let expected_secs = period
            .window
            .map(|(start, end)| (end - start).max(1) as u64)
            .unwrap_or(3600);
        let summary = summarize_window(cfg, period.start, &samples, expected_secs);
        aggregate::build_hourly(cfg, period.clone(), summary, &samples, now)
    } else {
        let days = summaries_for_period(cfg, store, &period)?;
        if days.is_empty() {
            return Err(anyhow::Error::new(NoSamples {
                kind,
                key: period.key.clone(),
            }));
        }
        aggregate::build(cfg, kind, period.clone(), days, now)
    };
    uplink::enrich(cfg, store, &mut data, &period, now)?;
    let charts = charts::render_all(&data, cfg);

    // The hosted copy is always self-contained.
    let web_html = html::render(&data, &charts, Embed::DataUri, cfg);
    let path = store.save_report(kind.config_name(), &period.key, &web_html)?;

    let mut hosted_url = None;
    let mode = cfg.delivery_mode();
    let auto_plan = if mode == DeliveryMode::Auto {
        let email_html = html::render(&data, &charts, Embed::Cid, cfg);
        Some(auto_plan(
            email_html.len(),
            cfg.delivery.auto_max_html_kb,
            cfg.kodo_ready(),
        ))
    } else {
        None
    };
    let should_upload = match auto_plan {
        Some(AutoPlan::LinkPreview) => true,
        Some(_) => false,
        None => mode.uses_kodo(),
    };
    let mut attach_html = matches!(auto_plan, Some(AutoPlan::FullEmailWithAttachment));
    if mode == DeliveryMode::Auto && attach_html {
        tracing::warn!(
            kind = kind.config_name(),
            period = %period.key,
            kodo_ready = cfg.kodo_ready(),
            "auto delivery is using full email with HTML attachment"
        );
    }
    if should_upload {
        let key = kodo::object_key(cfg, &data);
        let version = now.timestamp();
        match kodo::upload(cfg, &key, web_html.as_bytes(), version) {
            Ok(url) => hosted_url = Some(url),
            Err(err) => {
                tracing::warn!(
                    kind = kind.config_name(),
                    period = %period.key,
                    mode = mode.as_str(),
                    error = %err,
                    "Kodo upload failed"
                );
                if auto_plan.is_some() {
                    attach_html = true;
                } else if mode == DeliveryMode::Link && !cfg.email.fallback_to_full_email {
                    return Err(err.context("Kodo upload failed and email fallback is disabled"));
                }
            }
        }
    }

    let mut attachments = Vec::new();
    if attach_html {
        let filename = format!(
            "argus-{}-{}.html",
            sanitize_key_segment(kind.config_name()),
            sanitize_key_segment(&period.key)
        );
        attachments.push(email::Attachment {
            filename,
            content_type: "text/html; charset=utf-8".to_string(),
            data: web_html.clone().into_bytes(),
        });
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
            &attachments,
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
        hosted = hosted_url.is_some(),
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
            last_cleanup: None,
            last_tick_date: None,
        }
    }

    pub fn state(&self) -> &storage::State {
        &self.state
    }

    /// Refresh daily summaries on startup and when the local date changes.
    /// Current-day summaries are not rebuilt on every scheduler tick: scheduled
    /// reports only cover completed periods, and rebuilding them every few
    /// minutes would read the whole day's samples for no benefit.
    pub fn refresh_summaries(&mut self, now: DateTime<Tz>, force_recent: bool) -> Result<usize> {
        let today = now.date_naive();
        let yesterday = today - Duration::days(1);
        let mut built = 0usize;
        for day in self.store.sample_days() {
            let samples = self
                .store
                .read_day(day)
                .with_context(|| format!("cannot read samples for {day}"))?;
            let has_summary = self.store.has_summary(day);
            // A summary is stale when the sample file now holds more records
            // than the summary was built from. This catches the case where a
            // crash left a partial summary for a day that is no longer today
            // or yesterday — which would otherwise never be rebuilt.
            let stale = if has_summary {
                let recorded = self
                    .store
                    .load_summary(day)
                    .ok()
                    .flatten()
                    .map(|s| s.samples)
                    .unwrap_or(0);
                samples.len() as u64 > recorded
            } else {
                true
            };
            let rebuild = if day == today {
                force_recent || !has_summary || stale
            } else if day == yesterday {
                // The last completed day feeds daily and longer reports.
                // Always rebuild it at startup and at midnight so a shutdown
                // before midnight cannot leave an incomplete summary in use.
                true
            } else {
                !has_summary || stale
            };
            if !rebuild || samples.is_empty() {
                continue;
            }
            let summary = summarize_day(&self.cfg, day, &samples);
            self.store.save_summary(&summary)?;
            self.state.last_summary = Some(day.to_string());
            built += 1;
        }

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
        if new_day {
            // Rebuild recent summaries only when the date actually changes.
            // On startup, existing summaries are kept to avoid re-reading a
            // full day of samples after every service restart.
            let midnight_rollover = self.last_tick_date.is_some();
            self.refresh_summaries(now, midnight_rollover)?;
        }
        self.last_tick_date = Some(today);

        // Reports whose period began before the daemon was first installed
        // would only contain partial data and are intentionally skipped.
        if self.state.installed_at.is_none() {
            self.state.installed_at = Some(now.timestamp());
            self.store.save_state(&self.state)?;
        }
        let installed_at = self.state.installed_at.unwrap_or_else(|| now.timestamp());
        let install_date = DateTime::<Utc>::from_timestamp(installed_at, 0)
            .map(|dt| dt.with_timezone(&now.timezone().to_owned()).date_naive())
            .unwrap_or(today);
        let now_utc = now.with_timezone(&Utc);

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
            let period = kind.period_for(due, self.cfg.language());
            let started_before_install = if kind == ReportKind::Hourly {
                period
                    .window
                    .map(|(start, _)| start < installed_at)
                    .unwrap_or(true)
            } else {
                period.start < install_date
            };
            if started_before_install {
                continue;
            }
            if storage::already_sent(&self.state, kind.config_name(), &period.key) {
                continue;
            }
            if let Some(retry) = self.retry.get(&kind) {
                if retry.period == period.key && retry.next_at.map(|t| t > now_utc).unwrap_or(false)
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
                Err(err) if err.downcast_ref::<NoSamples>().is_some() => {
                    tracing::info!(
                        kind = kind.config_name(),
                        period = %period.key,
                        "no samples in period; skipping without retry"
                    );
                    storage::mark_sent(&mut self.state, kind.config_name(), &period.key, "empty");
                    self.store.save_state(&self.state)?;
                    self.retry.remove(&kind);
                }
                Err(err) => {
                    let retry = self.retry.entry(kind).or_default();
                    if retry.period != period.key {
                        retry.period = period.key.clone();
                        retry.attempts = 0;
                        retry.next_at = None;
                    }
                    retry.attempts = retry.attempts.saturating_add(1);
                    let delay = retry_delay_secs(retry.attempts);
                    retry.next_at = Some(now_utc + Duration::seconds(delay as i64));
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
        cfg.general.language = Some(Language::En);
        cfg.storage.sample_interval_secs = 10;
        cfg.email.enabled = false;
        cfg.kodo.enabled = false;
        let store = Store::new(&cfg).unwrap();
        (dir, cfg, store)
    }

    #[test]
    fn startup_rebuilds_yesterday_summary() {
        let (_dir, cfg, store) = setup();
        let tz = cfg.tz().unwrap();
        let now = at(2026, 12, 1, 9, 0);
        let yesterday = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        let mut sample = Sample {
            ts: local_datetime(
                yesterday,
                chrono::NaiveTime::from_hms_opt(12, 0, 0).unwrap(),
                &tz,
            )
            .unwrap()
            .timestamp(),
            interval_ms: 10_000,
            ..Default::default()
        };
        sample.cpu.usage_pct = 42.0;
        sample.cpu.cores = 2;
        sample.mem.total_bytes = 1000;
        sample.mem.used_bytes = 500;
        store.append_sample(&sample).unwrap();
        store
            .save_summary(&DailySummary::empty(&yesterday.to_string()))
            .unwrap();

        let mut scheduler = Scheduler::new(cfg, store);
        scheduler.refresh_summaries(now, false).unwrap();
        let summary = scheduler.store.load_summary(yesterday).unwrap().unwrap();
        assert_eq!(summary.samples, 1);
        assert!((summary.cpu.avg - 42.0).abs() < 0.01);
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
        let period = ReportKind::Daily.period_for(due, Language::En);
        let outcome = generate_report(&cfg, &store, ReportKind::Daily, period, now, true).unwrap();
        assert!(!outcome.emailed);
        assert_eq!(outcome.status, "stored");
        assert!(outcome.path.exists());
        assert!(outcome.path.to_string_lossy().contains("2026-11-30"));
    }

    #[test]
    fn generates_hourly_report_from_raw_samples() {
        let (_dir, cfg, store) = setup();
        let tz = cfg.tz().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        for minute in [10, 25, 40, 55] {
            let mut sample = Sample {
                ts: local_datetime(
                    date,
                    chrono::NaiveTime::from_hms_opt(8, minute, 0).unwrap(),
                    &tz,
                )
                .unwrap()
                .timestamp(),
                interval_ms: 10_000,
                ..Default::default()
            };
            sample.cpu.usage_pct = 20.0 + minute as f32 / 10.0;
            sample.cpu.cores = 2;
            sample.mem.total_bytes = 1000;
            sample.mem.used_bytes = 300;
            store.append_sample(&sample).unwrap();
        }

        let now = at(2026, 12, 1, 9, 1);
        let period = ReportKind::Hourly.period_for(at(2026, 12, 1, 9, 0), Language::En);
        let outcome = generate_report(&cfg, &store, ReportKind::Hourly, period, now, true).unwrap();
        assert_eq!(outcome.status, "stored");
        let path = outcome.path.to_string_lossy().to_string();
        assert!(path.contains("hourly"));
        assert!(path.contains("2026-12-01T08"));

        let html = std::fs::read_to_string(&outcome.path).unwrap();
        assert!(html.contains("08:00"));
        assert!(html.contains("09:00"));
        assert!(html.contains("Hourly report"));
        let size = std::fs::metadata(&outcome.path).unwrap().len();
        assert!(
            size < 500 * 1024,
            "hourly report should stay compact, got {size} bytes"
        );
    }

    #[test]
    fn hourly_samples_are_limited_to_the_window() {
        let (_dir, cfg, store) = setup();
        let tz = cfg.tz().unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        for hour in [7, 8, 9] {
            let mut sample = Sample {
                ts: local_datetime(
                    date,
                    chrono::NaiveTime::from_hms_opt(hour, 30, 0).unwrap(),
                    &tz,
                )
                .unwrap()
                .timestamp(),
                interval_ms: 10_000,
                ..Default::default()
            };
            sample.cpu.usage_pct = hour as f32;
            store.append_sample(&sample).unwrap();
        }
        let period = ReportKind::Hourly.period_for(at(2026, 12, 1, 9, 0), Language::En);
        let samples = samples_for_period(&store, &period).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].cpu.usage_pct, 8.0);
    }

    #[test]
    fn empty_period_is_an_error() {
        let (_dir, cfg, store) = setup();
        let now = at(2026, 12, 1, 9, 0);
        let period = ReportKind::Daily.period_for(at(2026, 12, 1, 0, 0), Language::En);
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
