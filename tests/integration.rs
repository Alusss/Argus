//! End-to-end integration tests exercising the config → storage → summary →
//! report → state pipeline across module boundaries.

use std::path::PathBuf;

use argus::config::{Config, Language};
use argus::report::ReportKind;
use argus::sample::Sample;
use argus::scheduler::generate_report;
use argus::storage::{already_sent, mark_sent, State, Store};
use argus::summary::summarize_day;
use argus::util::midnight;
use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::Tz;

fn at(y: i32, m: u32, d: u32, h: u32, min: u32, tz: &Tz) -> DateTime<Tz> {
    let naive = NaiveDate::from_ymd_opt(y, m, d)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(h, min, 0).unwrap());
    tz.from_local_datetime(&naive).earliest().unwrap()
}

fn setup() -> (tempfile::TempDir, Config, Store) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.general.data_dir = dir.path().join("data");
    cfg.general.language = Some(Language::En);
    cfg.storage.sample_interval_secs = 10;
    cfg.email.enabled = false;
    cfg.kodo.enabled = false;
    cfg.uplink.enabled = true;
    cfg.uplink.free_quota_gb = 20.0;
    let store = Store::new(&cfg).unwrap();
    (dir, cfg, store)
}

#[test]
fn config_to_report_pipeline_writes_html_and_marks_state() {
    let (_dir, cfg, store) = setup();
    let tz = cfg.tz().unwrap();

    // A full day of samples for the previous day.
    let day = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let base = midnight(day, &tz).timestamp();
    for hour in 0..24 {
        let mut s = Sample {
            ts: base + (hour * 3600) as i64,
            interval_ms: 10_000,
            ..Default::default()
        };
        s.cpu.usage_pct = 20.0 + hour as f32 * 0.5;
        s.cpu.cores = 2;
        s.mem.total_bytes = 1000;
        s.mem.used_bytes = 400;
        store.append_sample(&s).unwrap();
    }

    // Summarize from stored samples.
    let samples = store.read_day(day).unwrap();
    assert_eq!(samples.len(), 24);
    let summary = summarize_day(&cfg, day, &samples);
    store.save_summary(&summary).unwrap();
    assert!(store.has_summary(day));

    // Generate a daily report covering that day (no email).
    let now = at(2026, 12, 1, 9, 0, &tz);
    let due = at(2026, 12, 1, 0, 5, &tz);
    let period = ReportKind::Daily.period_for(due, Language::En);
    let outcome = generate_report(&cfg, &store, ReportKind::Daily, period, now, false).unwrap();

    assert_eq!(outcome.status, "stored");
    assert!(!outcome.emailed);
    assert!(outcome.path.exists());
    let html = std::fs::read_to_string(&outcome.path).unwrap();
    assert!(html.contains("<!doctype html>"));
    assert!(html.contains("2026-11-30"));
    assert!(html.contains("<svg") || html.contains("data:image/png") || html.contains("cid:"));

    // Sent-state round trip via the public helpers.
    let mut state = State::default();
    mark_sent(&mut state, "daily", &outcome.period.key, "sent");
    assert!(already_sent(&state, "daily", &outcome.period.key));
    assert!(!already_sent(&state, "daily", "other-period"));
    store.save_state(&state).unwrap();
    let reloaded = store.load_state();
    assert!(already_sent(&reloaded, "daily", &outcome.period.key));
}

#[test]
fn every_report_kind_renders_html_and_lands_on_disk() {
    for kind in ReportKind::ALL {
        let (_dir, cfg, store) = setup();
        let tz = cfg.tz().unwrap();
        let now = at(2026, 12, 1, 9, 0, &tz);
        let period = kind.period_for(now, Language::En);

        if kind == ReportKind::Hourly {
            let (start, _end) = period.window.expect("hourly window");
            for minute in (0..60).step_by(5) {
                append_sample(&store, start + minute * 60, 10.0 + minute as f32);
            }
        } else {
            for day in period.days() {
                let base = midnight(day, &tz).timestamp();
                for hour in [0, 12] {
                    append_sample(&store, base + hour * 3600, 20.0 + hour as f32);
                }
                let samples = store.read_day(day).unwrap();
                store
                    .save_summary(&summarize_day(&cfg, day, &samples))
                    .unwrap();
            }
        }

        let outcome = generate_report(&cfg, &store, kind, period.clone(), now, false).unwrap();
        assert_eq!(outcome.status, "stored", "{kind:?}");
        assert!(outcome.path.exists(), "{kind:?} report missing");
        assert!(
            outcome.path.starts_with(cfg.reports_dir()),
            "{kind:?} path outside reports dir"
        );
        assert_eq!(
            outcome.path.extension().and_then(|e| e.to_str()),
            Some("html"),
            "{kind:?} extension"
        );
        let html = std::fs::read_to_string(&outcome.path).unwrap();
        assert!(html.contains("<!doctype html>"), "{kind:?} doctype");
        assert!(
            html.contains(kind.label(Language::En)),
            "{kind:?} label missing"
        );
        assert!(
            html.contains("data:image/png"),
            "{kind:?} has no embedded chart"
        );
        if kind == ReportKind::Hourly {
            assert!(
                !html.contains("System information"),
                "hourly report should omit static host details"
            );
            assert_eq!(
                html.matches("data:image/png").count(),
                4,
                "hourly report should have four compact charts"
            );
            assert!(
                html.contains("5-minute buckets"),
                "hourly report should state the 12-bucket window"
            );
        } else {
            assert!(
                html.contains("System information"),
                "{kind:?} should include system information"
            );
        }
        if matches!(
            kind,
            ReportKind::Weekly
                | ReportKind::Semimonthly
                | ReportKind::Monthly
                | ReportKind::Quarterly
                | ReportKind::Semiannual
                | ReportKind::Annual
        ) {
            assert!(
                html.contains("Period overview"),
                "{kind:?} should include the period overview"
            );
        }
    }
}

fn append_sample(store: &Store, ts: i64, cpu: f32) {
    let mut sample = Sample {
        ts,
        interval_ms: 10_000,
        ..Default::default()
    };
    sample.cpu.usage_pct = cpu;
    sample.cpu.cores = 2;
    sample.mem.total_bytes = 1000;
    sample.mem.used_bytes = 400;
    store.append_sample(&sample).unwrap();
}

#[test]
fn generated_report_path_is_under_configured_reports_dir() {
    let (_dir, cfg, store) = setup();
    let tz = cfg.tz().unwrap();
    let day = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    let base = midnight(day, &tz).timestamp();
    let mut s = Sample {
        ts: base + 3600,
        interval_ms: 10_000,
        ..Default::default()
    };
    s.cpu.usage_pct = 15.0;
    s.cpu.cores = 1;
    s.mem.total_bytes = 1000;
    s.mem.used_bytes = 200;
    store.append_sample(&s).unwrap();
    let samples = store.read_day(day).unwrap();
    store
        .save_summary(&summarize_day(&cfg, day, &samples))
        .unwrap();

    let now = at(2026, 12, 1, 9, 0, &tz);
    let period = ReportKind::Daily.period_for(at(2026, 12, 1, 0, 5, &tz), Language::En);
    let outcome = generate_report(&cfg, &store, ReportKind::Daily, period, now, false).unwrap();

    let reports_dir: PathBuf = cfg.reports_dir();
    assert!(outcome.path.starts_with(&reports_dir));
    assert!(outcome
        .path
        .extension()
        .map(|e| e == "html")
        .unwrap_or(false));
}

#[test]
fn cli_parses_all_report_kinds() {
    use argus::cli::{Cli, Command};
    use clap::Parser;

    for kind in [
        "hourly",
        "daily",
        "weekly",
        "semimonthly",
        "monthly",
        "quarterly",
        "semiannual",
        "annual",
    ] {
        let cli = Cli::try_parse_from(["argus", "report", "--kind", kind, "--no-email"]).unwrap();
        match cli.command {
            Command::Report {
                kind: k, no_email, ..
            } => {
                assert_eq!(argus::report::ReportKind::from(k).config_name(), kind);
                assert!(no_email);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    // Shorthand aliases remain accepted even though --kind is a ValueEnum.
    for (alias, kind) in [
        ("hour", "hourly"),
        ("day", "daily"),
        ("week", "weekly"),
        ("half-month", "semimonthly"),
        ("month", "monthly"),
        ("quarter", "quarterly"),
        ("half-year", "semiannual"),
        ("year", "annual"),
    ] {
        let cli = Cli::try_parse_from(["argus", "report", "--kind", alias, "--no-email"]).unwrap();
        match cli.command {
            Command::Report { kind: k, .. } => {
                assert_eq!(argus::report::ReportKind::from(k).config_name(), kind);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}

#[test]
fn cli_report_period_and_date_are_accepted() {
    use argus::cli::{Cli, Command};
    use clap::Parser;

    let cli = Cli::try_parse_from([
        "argus",
        "report",
        "--kind",
        "hourly",
        "--period",
        "2026-12-01T07",
        "--no-email",
    ])
    .unwrap();
    match cli.command {
        Command::Report { period, .. } => assert_eq!(period.as_deref(), Some("2026-12-01T07")),
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn cli_help_and_bad_subcommand() {
    use argus::cli::Cli;
    use clap::Parser;

    assert!(Cli::try_parse_from(["argus", "--help"]).is_err());
    assert!(Cli::try_parse_from(["argus", "no-such-command"]).is_err());
}
