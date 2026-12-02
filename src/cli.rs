//! Command-line interface.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, NaiveDate, Timelike, Utc};
use clap::{Parser, Subcommand, ValueEnum};

use crate::config::{self, ensure_dirs, init_config, Config, Language};
use crate::daemon;
use crate::report::{Period, ReportKind};
use crate::scheduler;
use crate::setup;
use crate::storage::Store;
use crate::summary::summarize_day;
use crate::util::format_bytes;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum LangArg {
    En,
    Zh,
}

/// Typed `--kind` argument. Aliases keep the shorthand forms accepted by
/// `ReportKind::from_str` (for example `--kind week`) working.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ReportKindArg {
    #[value(alias = "hour")]
    Hourly,
    #[value(alias = "day")]
    Daily,
    #[value(alias = "week")]
    Weekly,
    #[value(alias = "half-month", alias = "halfmonth")]
    Semimonthly,
    #[value(alias = "month")]
    Monthly,
    #[value(alias = "quarter")]
    Quarterly,
    #[value(alias = "half-year", alias = "halfyear")]
    Semiannual,
    #[value(alias = "yearly", alias = "year")]
    Annual,
}

impl From<ReportKindArg> for ReportKind {
    fn from(value: ReportKindArg) -> Self {
        match value {
            ReportKindArg::Hourly => ReportKind::Hourly,
            ReportKindArg::Daily => ReportKind::Daily,
            ReportKindArg::Weekly => ReportKind::Weekly,
            ReportKindArg::Semimonthly => ReportKind::Semimonthly,
            ReportKindArg::Monthly => ReportKind::Monthly,
            ReportKindArg::Quarterly => ReportKind::Quarterly,
            ReportKindArg::Semiannual => ReportKind::Semiannual,
            ReportKindArg::Annual => ReportKind::Annual,
        }
    }
}

impl From<LangArg> for Language {
    fn from(value: LangArg) -> Self {
        match value {
            LangArg::En => Language::En,
            LangArg::Zh => Language::Zh,
        }
    }
}

#[derive(Debug, Clone, Subcommand)]
pub enum GeoCommand {
    /// Detect this server's public IP and region (best effort)
    Detect {
        /// Write detected location and free quota into the configuration
        #[arg(long)]
        write: bool,
    },
}

#[derive(Debug, Parser)]
#[command(
    name = "argus",
    version,
    about = "Lightweight Linux server monitoring with scheduled HTML reports",
    long_about = None
)]
pub struct Cli {
    /// Configuration file
    #[arg(
        short,
        long,
        global = true,
        default_value = config::DEFAULT_CONFIG_PATH,
        env = "ARGUS_CONFIG"
    )]
    pub config: PathBuf,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the monitoring daemon (collector + scheduler)
    Run,
    /// Write a new commented configuration file
    Init {
        /// Template language
        #[arg(long, value_enum)]
        lang: Option<LangArg>,
        /// Overwrite an existing configuration
        #[arg(long)]
        force: bool,
    },
    /// Interactive first-run setup wizard
    Setup {
        /// Template and prompt language
        #[arg(long, value_enum)]
        lang: Option<LangArg>,
        /// Overwrite an existing configuration from the template
        #[arg(long)]
        force: bool,
        /// Do not prompt; write a default configuration
        #[arg(long)]
        non_interactive: bool,
    },
    /// Validate the configuration and environment
    Check,
    /// Collect one sample and print it (diagnostics)
    CollectOnce {
        /// Print the raw sample as JSON
        #[arg(long)]
        json: bool,
    },
    /// Build daily summaries from stored samples
    Summary {
        /// Day to summarize (YYYY-MM-DD, default: yesterday)
        #[arg(long)]
        date: Option<String>,
        /// Summarize every day that has samples
        #[arg(long)]
        all: bool,
        /// Rebuild summaries that already exist
        #[arg(long)]
        force: bool,
    },
    /// Generate a report now
    Report {
        /// Report period to generate
        #[arg(long, value_enum, default_value = "daily")]
        kind: ReportKindArg,
        /// Day inside the reporting period (YYYY-MM-DD, default: yesterday)
        #[arg(long)]
        date: Option<String>,
        /// Clock hour for hourly reports (0-23, default: the previous full hour)
        #[arg(long)]
        hour: Option<u32>,
        /// Exact period key (for example 2026-11, 2026-W48 or 2026-12-01T07)
        #[arg(long)]
        period: Option<String>,
        /// Generate and store the report without sending email
        #[arg(long)]
        no_email: bool,
    },
    /// Send a test email using the configured SMTP settings
    TestEmail {
        /// Override recipients (repeatable)
        #[arg(long = "to")]
        to: Vec<String>,
    },
    /// Show configuration, storage and schedule status
    Status {
        /// Print machine-readable JSON
        #[arg(long)]
        json: bool,
    },
    /// Detect public IP and region for uplink quota setup
    Geo {
        #[command(subcommand)]
        command: GeoCommand,
    },
    /// Print version information
    Version,
}

pub fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Run => daemon::run(&cli.config),
        Command::Init { lang, force } => {
            let lang = lang.map(Language::from).unwrap_or(Language::En);
            init_config(&cli.config, lang, force)?;
            setup::init_hint(&cli.config, lang);
            Ok(())
        }
        Command::Setup {
            lang,
            force,
            non_interactive,
        } => setup::run(
            &cli.config,
            lang.map(Language::from),
            force,
            non_interactive,
        ),
        Command::Check => {
            let ok = setup::check(&cli.config)?;
            if !ok {
                std::process::exit(2);
            }
            Ok(())
        }
        Command::CollectOnce { json } => {
            crate::logging::init_stderr(tracing::Level::WARN)?;
            daemon::collect_once(&cli.config, json)
        }
        Command::Summary { date, all, force } => run_summary(&cli.config, date, all, force),
        Command::Report {
            kind,
            date,
            hour,
            period,
            no_email,
        } => run_report(&cli.config, kind.into(), date, hour, period, no_email),
        Command::TestEmail { to } => run_test_email(&cli.config, to),
        Command::Status { json } => run_status(&cli.config, json),
        Command::Geo { command } => run_geo(&cli.config, command),
        Command::Version => {
            println!("argus {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    }
}

fn load_store(config_path: &Path) -> Result<(Config, Store)> {
    let cfg = Config::load(config_path)?;
    ensure_dirs(&cfg)?;
    let store = Store::new(&cfg)?;
    Ok((cfg, store))
}

fn parse_date(value: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .with_context(|| format!("invalid date '{value}' (expected YYYY-MM-DD)"))
}

fn local_now(cfg: &Config) -> Result<DateTime<chrono_tz::Tz>> {
    Ok(Utc::now().with_timezone(&cfg.tz()?))
}

fn run_summary(config_path: &Path, date: Option<String>, all: bool, force: bool) -> Result<()> {
    let (cfg, store) = load_store(config_path)?;
    let tz = cfg.tz()?;
    let today = Utc::now().with_timezone(&tz).date_naive();
    let days = if all {
        store.sample_days()
    } else {
        vec![match date {
            Some(value) => parse_date(&value)?,
            None => today - Duration::days(1),
        }]
    };
    if days.is_empty() {
        println!("No samples found under {}", cfg.data_dir().display());
        return Ok(());
    }
    let mut built = 0usize;
    for day in days {
        if !force && store.has_summary(day) {
            println!("{day}: summary exists (use --force to rebuild)");
            continue;
        }
        let samples = store.read_day(day)?;
        if samples.is_empty() {
            println!("{day}: no samples");
            continue;
        }
        let summary = summarize_day(&cfg, day, &samples);
        store.save_summary(&summary)?;
        built += 1;
        println!(
            "{day}: {} samples, coverage {:.1}%, peak CPU {:.1}%, peak memory {:.1}%",
            summary.samples, summary.coverage_pct, summary.cpu.max, summary.mem.max
        );
    }
    println!("Summaries written: {built}");
    Ok(())
}

fn resolve_period(
    kind: ReportKind,
    key: &str,
    lang: Language,
    today: NaiveDate,
    tz: &chrono_tz::Tz,
) -> Result<Period> {
    if kind == ReportKind::Hourly {
        let (date, hour) = ReportKind::parse_hourly_key(key).with_context(|| {
            format!("invalid hourly period key '{key}' (expected YYYY-MM-DDTHH)")
        })?;
        return ReportKind::period_at_hour(date, hour, tz, lang)
            .with_context(|| format!("invalid hourly period key '{key}'"));
    }
    for offset in 0..=1100 {
        let date = today - Duration::days(offset);
        let period = kind.period_containing(date, lang, tz);
        if period.key == key {
            return Ok(period);
        }
    }
    bail!(
        "no {} period with key '{}' in the last three years",
        kind.config_name(),
        key
    )
}

fn run_report(
    config_path: &Path,
    kind: ReportKind,
    date: Option<String>,
    hour: Option<u32>,
    period_key: Option<String>,
    no_email: bool,
) -> Result<()> {
    crate::logging::init_stderr(tracing::Level::WARN)?;
    let (cfg, store) = load_store(config_path)?;
    let lang = cfg.language();
    let tz = cfg.tz()?;
    let now = local_now(&cfg)?;
    let period = if let Some(key) = period_key {
        if hour.is_some() {
            bail!("--hour cannot be combined with --period");
        }
        resolve_period(kind, &key, lang, now.date_naive(), &tz)?
    } else if kind == ReportKind::Hourly {
        let previous = now - Duration::hours(1);
        let (date, hour) = match (date, hour) {
            (Some(value), Some(hour)) => (parse_date(&value)?, hour),
            (Some(_), None) => bail!("--date requires --hour for hourly reports"),
            (None, Some(hour)) => (previous.date_naive(), hour),
            (None, None) => (previous.date_naive(), previous.hour()),
        };
        ReportKind::period_at_hour(date, hour, &tz, lang)
            .with_context(|| format!("invalid hour {hour} for {date}"))?
    } else {
        if hour.is_some() {
            bail!("--hour is only valid for hourly reports");
        }
        let date = match date {
            Some(value) => parse_date(&value)?,
            None => now.date_naive() - Duration::days(1),
        };
        kind.period_containing(date, lang, &tz)
    };
    let outcome = scheduler::generate_report(&cfg, &store, kind, period, now, !no_email)?;
    println!("Report:   {}", outcome.period.label);
    println!("Key:      {}", outcome.period.key);
    println!("Stored:   {}", outcome.path.display());
    if let Some(url) = &outcome.url {
        println!("URL:      {url}");
    }
    println!(
        "Email:    {}",
        if outcome.emailed {
            "sent"
        } else if cfg.email.enabled && no_email {
            "skipped (--no-email)"
        } else {
            "not sent"
        }
    );
    Ok(())
}

fn run_test_email(config_path: &Path, to: Vec<String>) -> Result<()> {
    let mut cfg = Config::load(config_path)?;
    if !cfg.email.enabled {
        bail!("email is disabled; set email.enabled = true in the configuration first");
    }
    if !to.is_empty() {
        cfg.email.recipients = to;
    }
    crate::delivery::email::send_test(&cfg)?;
    // Recipient addresses are private; report only how many were used.
    println!(
        "Test email sent to {} recipient(s)",
        cfg.email.recipients.len()
    );
    Ok(())
}

fn format_ts(ts: i64, tz: &chrono_tz::Tz) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|dt| {
            dt.with_timezone(tz)
                .format("%Y-%m-%d %H:%M:%S %Z")
                .to_string()
        })
        .unwrap_or_else(|| "-".to_string())
}

fn run_geo(config_path: &Path, command: GeoCommand) -> Result<()> {
    match command {
        GeoCommand::Detect { write } => {
            let Some(info) = crate::geo::detect() else {
                println!("No reliable location detected; configuration unchanged.");
                return Ok(());
            };
            if write {
                let cfg = Config::load(config_path)?;
                let mut updates: Vec<(&str, &str)> = Vec::new();
                for (key, value) in [
                    ("uplink.public_ip", info.public_ip.as_str()),
                    ("uplink.country", info.country.as_str()),
                    ("uplink.region", info.region.as_str()),
                    ("uplink.city", info.city.as_str()),
                    ("uplink.location_source", info.source.as_str()),
                ] {
                    if !value.is_empty() {
                        updates.push((key, value));
                    }
                }
                let quota_text;
                if cfg.uplink.free_quota_gb <= 0.0 {
                    if let Some(quota) = info.free_quota_gb() {
                        quota_text = format!("{quota:.1}");
                        updates.push(("uplink.free_quota_gb", quota_text.as_str()));
                    }
                }
                if !updates.is_empty() {
                    config::set_config_values(config_path, &updates)?;
                }
            }
            println!("{}", serde_json::to_string_pretty(&info)?);
        }
    }
    Ok(())
}

fn run_status(config_path: &Path, json: bool) -> Result<()> {
    let (cfg, store) = load_store(config_path)?;
    let tz = cfg.tz()?;
    let now = Utc::now().with_timezone(&tz);
    let state = store.load_state();
    let usage = store.usage();
    let sample_days = store.sample_days();
    let summary_days = store.summary_days();
    let last_sample = store.last_sample()?;
    let schedules: Vec<(ReportKind, bool, String, Option<String>)> = ReportKind::ALL
        .iter()
        .map(|kind| {
            let schedule = cfg.report_schedule(*kind);
            let next = kind
                .next_due(now, schedule)
                .map(|dt| dt.format("%Y-%m-%d %H:%M %Z").to_string());
            (*kind, schedule.enabled, schedule.send_time.clone(), next)
        })
        .collect();

    if json {
        let schedules_json: Vec<serde_json::Value> = schedules
            .iter()
            .map(|(kind, enabled, send_time, next)| {
                serde_json::json!({
                    "kind": kind.config_name(),
                    "enabled": enabled,
                    "send_time": send_time,
                    "next_due": next,
                })
            })
            .collect();
        let sent: Vec<serde_json::Value> = state
            .sent
            .iter()
            .map(|(kind, record)| {
                serde_json::json!({
                    "kind": kind,
                    "period": record.period,
                    "status": record.status,
                    "sent_at": format_ts(record.sent_at, &tz),
                })
            })
            .collect();
        let value = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "config": config_path,
            "hostname": cfg.display_hostname(),
            "timezone": cfg.general.timezone,
            "language": cfg.language().code(),
            "language_source": cfg.language_source(),
            "data_dir": cfg.data_dir(),
            "sample_interval_secs": cfg.storage.sample_interval_secs,
            "sample_sync": cfg.storage.sample_sync.as_str(),
            "sample_sync_secs": cfg.storage.sample_sync_secs,
            "granularity": {
                "disk_usage_secs": cfg.storage.effective_secs(cfg.storage.granularity.disk_usage_secs),
                "connections_secs": cfg.storage.effective_secs(cfg.storage.granularity.connections_secs),
                "processes_secs": cfg.storage.effective_secs(cfg.storage.granularity.processes_secs),
                "health_secs": cfg.storage.effective_secs(cfg.storage.granularity.health_secs),
                "temperature_secs": cfg.storage.effective_secs(cfg.storage.granularity.temperature_secs),
            },
            "retention_days": cfg.storage.retention_days,
            "summary_retention_days": cfg.effective_summary_retention_days(),
            "summary_retention_configured": cfg.storage.summary_retention_days,
            "required_summary_days": cfg.required_summary_days(),
            "auto_summary_retention": cfg.storage.auto_summary_retention,
            "quota_mb": cfg.storage.max_size_mb,
            "samples_bytes": usage.samples_bytes,
            "summaries_bytes": usage.summaries_bytes,
            "reports_bytes": usage.reports_bytes,
            "logs_bytes": usage.logs_bytes,
            "sample_days": sample_days.len(),
            "summary_days": summary_days.len(),
            "last_sample": last_sample.as_ref().map(|s| format_ts(s.ts, &tz)),
            "email_enabled": cfg.email.enabled,
            "delivery_mode": cfg.delivery_mode().as_str(),
            "kodo_enabled": cfg.kodo_ready(),
            "uplink_enabled": cfg.uplink.enabled,
            "uplink_alert_enabled": cfg.uplink.enabled && cfg.uplink.alert_enabled,
            "uplink_free_quota_gb": cfg.uplink.free_quota_gb,
            "uplink_warning_thresholds": cfg.uplink.sorted_thresholds(),
            "installed_at": state.installed_at.map(|ts| format_ts(ts, &tz)),
            "schedules": schedules_json,
            "sent": sent,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }

    println!("Argus {}", env!("CARGO_PKG_VERSION"));
    println!("Config:     {}", config_path.display());
    println!("Host:       {}", cfg.display_hostname());
    println!("Timezone:   {}", cfg.general.timezone);
    println!(
        "Language:   {} ({})",
        cfg.language().label(),
        cfg.language_source()
    );
    println!("Data:       {}", cfg.data_dir().display());
    println!(
        "Storage:    {} samples / {} summaries / {} reports / {} logs",
        format_bytes(usage.samples_bytes as f64),
        format_bytes(usage.summaries_bytes as f64),
        format_bytes(usage.reports_bytes as f64),
        format_bytes(usage.logs_bytes as f64)
    );
    println!(
        "Sampling:   {}s base; disk {}s / conn {}s / proc {}s / health {}s / temp {}s",
        cfg.storage.sample_interval_secs,
        cfg.storage
            .effective_secs(cfg.storage.granularity.disk_usage_secs),
        cfg.storage
            .effective_secs(cfg.storage.granularity.connections_secs),
        cfg.storage
            .effective_secs(cfg.storage.granularity.processes_secs),
        cfg.storage
            .effective_secs(cfg.storage.granularity.health_secs),
        cfg.storage
            .effective_secs(cfg.storage.granularity.temperature_secs)
    );
    println!(
        "Quota:      {} (raw samples {} days)",
        if cfg.storage.max_size_mb == 0 {
            "unlimited".to_string()
        } else {
            format!("{} MB", cfg.storage.max_size_mb)
        },
        cfg.storage.retention_days
    );
    println!(
        "Key data:   {} days of summaries (configured {}, required {})",
        cfg.effective_summary_retention_days(),
        cfg.storage.summary_retention_days,
        cfg.required_summary_days()
    );
    println!(
        "Durability: {} ({})",
        cfg.storage.sample_sync.as_str(),
        match cfg.storage.sample_sync {
            crate::config::SampleSync::Batch => {
                format!("fsync every {}s", cfg.storage.sample_sync_secs)
            }
            crate::config::SampleSync::Always => "fsync every sample".to_string(),
            crate::config::SampleSync::Never => "no periodic fsync".to_string(),
        }
    );
    println!(
        "Samples:    {} days, last {}",
        sample_days.len(),
        last_sample
            .as_ref()
            .map(|s| format_ts(s.ts, &tz))
            .unwrap_or_else(|| "never".to_string())
    );
    println!(
        "Summaries:  {} days, last {}",
        summary_days.len(),
        state.last_summary.as_deref().unwrap_or("-")
    );
    println!(
        "Installed:  {}",
        state
            .installed_at
            .map(|ts| format_ts(ts, &tz))
            .unwrap_or_else(|| "-".to_string())
    );
    println!(
        "Email:      {}",
        if cfg.email.enabled {
            format!("enabled ({} recipients)", cfg.email.recipients.len())
        } else {
            "disabled".to_string()
        }
    );
    println!("Delivery:   {}", cfg.delivery_mode().label(cfg.language()));
    println!(
        "Uplink:     {}",
        if !cfg.uplink.enabled {
            "disabled".to_string()
        } else {
            format!(
                "enabled, free quota {}",
                if cfg.uplink.quota_bytes() > 0 {
                    crate::util::format_si_bytes(cfg.uplink.quota_bytes() as f64)
                } else {
                    "not configured".to_string()
                }
            )
        }
    );
    println!(
        "Kodo:       {}",
        if cfg.kodo_ready() {
            // Bucket name is private information; status shows only on/off.
            "configured".to_string()
        } else if cfg.delivery_mode().uses_kodo() {
            "not configured (auto falls back to full email + attachment)".to_string()
        } else {
            "disabled".to_string()
        }
    );
    println!();
    println!("Reports:");
    for (kind, enabled, send_time, next) in schedules {
        if enabled {
            println!(
                "  {:<12} {:>5}  next {}",
                kind.config_name(),
                send_time,
                next.unwrap_or_else(|| "-".to_string())
            );
        } else {
            println!("  {:<12} disabled", kind.config_name());
        }
    }
    if !state.sent.is_empty() {
        println!();
        println!("Last delivered:");
        for (kind, record) in &state.sent {
            println!(
                "  {:<12} {} ({}, {})",
                kind,
                record.period,
                record.status,
                format_ts(record.sent_at, &tz)
            );
        }
    }
    Ok(())
}
