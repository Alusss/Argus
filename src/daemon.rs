//! Daemon process: collector thread plus scheduler loop.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use crate::collector::Collector;
use crate::config::{ensure_dirs, Config};
use crate::logging;
use crate::scheduler::Scheduler;
use crate::storage::Store;

/// Acquire an exclusive lock so two daemons cannot write the same data.
fn acquire_lock(cfg: &Config) -> Result<nix::fcntl::Flock<fs::File>> {
    use nix::fcntl::{Flock, FlockArg};
    let path = cfg.data_dir().join("argus.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("cannot open lock file {}", path.display()))?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, errno)| {
        anyhow::anyhow!(
            "another Argus instance is already running (lock {}: {})",
            path.display(),
            errno
        )
    })
}

fn interruptible_sleep(duration: Duration, stop: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(remaining.min(Duration::from_millis(500)));
    }
    stop.load(Ordering::Relaxed)
}

fn collector_loop(cfg: Config, store: Store, stop: Arc<AtomicBool>) {
    let interval = Duration::from_secs(cfg.storage.sample_interval_secs.max(1));
    let mut collector = Collector::new(cfg);
    if let Err(err) = collector.baseline() {
        tracing::error!(error = %err, "initial collector baseline failed");
    }
    while !stop.load(Ordering::Relaxed) {
        if interruptible_sleep(interval, &stop) {
            break;
        }
        match collector.collect() {
            Ok(sample) => {
                if let Err(err) = store.append_sample(&sample) {
                    tracing::error!(error = %err, "cannot store sample");
                } else {
                    tracing::trace!(
                        cpu = sample.cpu.usage_pct,
                        mem = sample.mem_usage_pct(),
                        "sample stored"
                    );
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "metric collection failed");
            }
        }
    }
    tracing::info!("collector stopped");
}

fn now_in(tz: &Tz) -> DateTime<Tz> {
    Utc::now().with_timezone(tz)
}

/// Run the daemon until SIGTERM or SIGINT.
pub fn run(config_path: &Path) -> Result<()> {
    let cfg = Config::load(config_path)?;
    ensure_dirs(&cfg)?;
    logging::init_file(&cfg)?;
    let _lock = acquire_lock(&cfg)?;

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %config_path.display(),
        summary = %cfg.safe_summary(),
        "Argus starting"
    );

    let tz = cfg.tz()?;
    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, stop.clone())
        .context("cannot install SIGTERM handler")?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, stop.clone())
        .context("cannot install SIGINT handler")?;

    let collector_store = Store::new(&cfg)?;
    let collector_cfg = cfg.clone();
    let collector_stop = stop.clone();
    let collector = thread::Builder::new()
        .name("collector".into())
        .spawn(move || collector_loop(collector_cfg, collector_store, collector_stop))
        .context("cannot spawn collector thread")?;

    let scheduler_store = Store::new(&cfg)?;
    let mut scheduler = Scheduler::new(cfg.clone(), scheduler_store);

    // Run one pass immediately so a restarted daemon catches up right away.
    if let Err(err) = scheduler.tick(now_in(&tz)) {
        tracing::error!(error = %err, "scheduler pass failed");
    }

    while !stop.load(Ordering::Relaxed) {
        if interruptible_sleep(Duration::from_secs(30), &stop) {
            break;
        }
        let now = now_in(&tz);
        if let Err(err) = scheduler.tick(now) {
            tracing::error!(error = %err, "scheduler pass failed");
        }
    }

    tracing::info!("shutdown requested");
    stop.store(true, Ordering::Relaxed);
    scheduler.shutdown(now_in(&tz));
    if let Err(err) = collector.join() {
        tracing::warn!(error = ?err, "collector thread panicked");
    }
    tracing::info!("Argus stopped");
    Ok(())
}

/// Run a single collection for diagnostics and print a compact summary.
pub fn collect_once(config_path: &Path, json: bool) -> Result<()> {
    let cfg = Config::load(config_path)?;
    let mut collector = Collector::new(cfg.clone());
    collector.baseline()?;
    thread::sleep(Duration::from_secs(1));
    let sample = collector.collect()?;
    if json {
        println!("{}", serde_json::to_string_pretty(&sample)?);
        return Ok(());
    }
    println!("time:       {}", sample.ts);
    println!("cpu:        {:.1}%", sample.cpu.usage_pct);
    println!(
        "memory:     {:.1}% ({} / {})",
        sample.mem_usage_pct(),
        crate::util::format_bytes(sample.mem.used_bytes as f64),
        crate::util::format_bytes(sample.mem.total_bytes as f64)
    );
    println!("swap:       {:.1}%", sample.swap_usage_pct());
    println!(
        "load:       {:.2} {:.2} {:.2}",
        sample.load.load1, sample.load.load5, sample.load.load15
    );
    if let Some(mount) = sample.disks.iter().max_by(|a, b| {
        a.usage_pct
            .partial_cmp(&b.usage_pct)
            .unwrap_or(std::cmp::Ordering::Equal)
    }) {
        println!("disk:       {:.1}% on {}", mount.usage_pct, mount.mount);
    }
    println!(
        "network:    ↓ {}  ↑ {}",
        crate::util::format_bitrate(sample.net_totals.public_rx_bps),
        crate::util::format_bitrate(sample.net_totals.public_tx_bps)
    );
    if let Some(temp) = sample.temp_max_c {
        println!("temperature:{:.1}°C", temp);
    }
    println!("interfaces: {}", sample.nets.len());
    Ok(())
}

/// Check that the daemon can start: config, directories and lock file.
pub fn preflight(config_path: &Path) -> Result<()> {
    let cfg = Config::load(config_path)?;
    ensure_dirs(&cfg)?;
    let _lock = acquire_lock(&cfg)?;
    if !cfg.email.enabled && !cfg.delivery_mode().uses_kodo() {
        bail!("neither email nor Kodo is enabled; reports will only be stored locally");
    }
    Ok(())
}
