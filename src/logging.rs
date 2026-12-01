//! Standardized logging with size-based rotation.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use chrono::{Local, Utc};
use chrono_tz::Tz;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::fmt::writer::MakeWriter;
use tracing_subscriber::prelude::*;

use crate::config::Config;

struct Inner {
    path: PathBuf,
    file: File,
    size: u64,
    max_bytes: u64,
    backups: u32,
    backup_dir: PathBuf,
}

#[derive(Clone)]
pub struct RotatingWriter {
    inner: Arc<Mutex<Inner>>,
}

impl RotatingWriter {
    pub fn new(path: &Path, max_bytes: u64, backups: u32, backup_dir: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("cannot create log directory {}", parent.display()))?;
        }
        fs::create_dir_all(backup_dir)
            .with_context(|| format!("cannot create {}", backup_dir.display()))?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o640)
            .open(path)
            .with_context(|| format!("cannot open log file {}", path.display()))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                path: path.to_path_buf(),
                file,
                size,
                max_bytes: max_bytes.max(1024),
                backups,
                backup_dir: backup_dir.to_path_buf(),
            })),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl RotatingWriter {
    fn write_bytes(&self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut inner = self.lock();
        if inner.size > 0 && inner.size.saturating_add(buf.len() as u64) > inner.max_bytes {
            rotate(&mut inner);
        }
        inner.file.write_all(buf)?;
        inner.size = inner.size.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }

    fn flush_bytes(&self) -> io::Result<()> {
        self.lock().file.flush()
    }
}

impl Write for RotatingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_bytes()
    }
}

/// Borrowed writer returned by `MakeWriter`.
pub struct RotatingGuard<'a> {
    writer: &'a RotatingWriter,
}

impl Write for RotatingGuard<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writer.write_bytes(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush_bytes()
    }
}

impl<'a> MakeWriter<'a> for RotatingWriter {
    type Writer = RotatingGuard<'a>;

    fn make_writer(&'a self) -> Self::Writer {
        RotatingGuard { writer: self }
    }
}

fn rotate(inner: &mut Inner) {
    let _ = inner.file.flush();
    let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
    let mut backup = inner.backup_dir.join(format!("argus-{stamp}.log"));
    let mut counter = 1;
    while backup.exists() {
        backup = inner
            .backup_dir
            .join(format!("argus-{stamp}-{counter}.log"));
        counter += 1;
    }
    if let Err(err) = fs::copy(&inner.path, &backup) {
        eprintln!(
            "argus: log rotation copy failed ({}): {err}",
            inner.path.display()
        );
    }
    if let Err(err) = inner.file.set_len(0) {
        eprintln!("argus: log truncate failed: {err}");
    }
    let _ = inner.file.seek(SeekFrom::Start(0));
    inner.size = 0;
    prune_backups(&inner.backup_dir, inner.backups);
    eprintln!("argus: rotated log to {}", backup.display());
}

fn prune_backups(dir: &Path, keep: u32) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("argus-") && n.ends_with(".log"))
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    while files.len() > keep as usize {
        let oldest = files.remove(0);
        let _ = fs::remove_file(oldest);
    }
}

pub fn parse_level(value: &str) -> Result<tracing::Level> {
    match value.trim().to_ascii_lowercase().as_str() {
        "trace" => Ok(tracing::Level::TRACE),
        "debug" => Ok(tracing::Level::DEBUG),
        "info" => Ok(tracing::Level::INFO),
        "warn" | "warning" => Ok(tracing::Level::WARN),
        "error" => Ok(tracing::Level::ERROR),
        other => anyhow::bail!("invalid log level '{other}'"),
    }
}

/// Log timestamps use the same configured timezone as reports and schedules,
/// so log lines line up with report time axes on container/cross-region hosts.
struct ConfigTimer(Tz);

impl FormatTime for ConfigTimer {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        let now = Utc::now().with_timezone(&self.0);
        write!(w, "{}", now.format("%Y-%m-%dT%H:%M:%S%.3f%:z"))
    }
}

struct LocalTimer;

impl FormatTime for LocalTimer {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", Local::now().format("%Y-%m-%dT%H:%M:%S%.3f%:z"))
    }
}

/// Initialize the daemon log file.
pub fn init_file(cfg: &Config) -> Result<()> {
    let level = parse_level(&cfg.logging.level)?;
    let tz = cfg.tz()?;
    let max_bytes = cfg.logging.max_size_mb.saturating_mul(1024 * 1024);
    let writer = RotatingWriter::new(
        &cfg.logging.file,
        max_bytes,
        cfg.logging.backups,
        &cfg.logs_dir(),
    )?;
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_target(true)
                .with_thread_names(false)
                .with_timer(ConfigTimer(tz))
                .compact(),
        )
        .with(tracing_subscriber::filter::LevelFilter::from_level(level))
        .try_init()
        .map_err(|err| anyhow::anyhow!("cannot initialize logging: {err}"))?;
    Ok(())
}

/// Initialize a concise stderr logger for CLI commands.
pub fn init_stderr(level: tracing::Level) -> Result<()> {
    let ansi = std::io::IsTerminal::is_terminal(&std::io::stderr());
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(ansi)
                .with_target(false)
                .with_timer(LocalTimer)
                .compact(),
        )
        .with(tracing_subscriber::filter::LevelFilter::from_level(level))
        .try_init()
        .map_err(|err| anyhow::anyhow!("cannot initialize logging: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_prunes() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("argus.log");
        let backups = dir.path().join("backups");
        let mut writer = RotatingWriter::new(&log, 1024, 2, &backups).unwrap();
        for _ in 0..200 {
            writer.write_all(b"0123456789abcdef\n").unwrap();
            writer.flush().unwrap();
        }
        let current = fs::read_to_string(&log).unwrap();
        assert!(
            current.len() <= 1024 + 17,
            "current log was {} bytes",
            current.len()
        );
        let count = fs::read_dir(&backups)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .count();
        assert!(count <= 2, "backup count was {count}");
    }

    #[test]
    fn parses_levels() {
        assert_eq!(parse_level("INFO").unwrap(), tracing::Level::INFO);
        assert!(parse_level("verbose").is_err());
    }
}
