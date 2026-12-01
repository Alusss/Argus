//! Durable sample storage, daily summaries, state and retention cleanup.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::sample::Sample;
use crate::summary::DailySummary;

const SAMPLE_MAGIC: &[u8; 8] = b"ARGUS1\n\0";
const MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;

struct SampleWriter {
    date: NaiveDate,
    file: File,
}

pub struct Store {
    root: PathBuf,
    samples_dir: PathBuf,
    summaries_dir: PathBuf,
    reports_dir: PathBuf,
    state_path: PathBuf,
    tz: Tz,
    writer: Mutex<Option<SampleWriter>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    #[serde(default)]
    pub installed_at: Option<i64>,
    #[serde(default)]
    pub sent: BTreeMap<String, SentRecord>,
    #[serde(default)]
    pub last_summary: Option<String>,
    #[serde(default)]
    pub last_cleanup: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SentRecord {
    pub period: String,
    pub sent_at: i64,
    pub status: String,
}

#[derive(Debug, Clone, Default)]
pub struct StorageUsage {
    pub samples_bytes: u64,
    pub summaries_bytes: u64,
    pub reports_bytes: u64,
    pub logs_bytes: u64,
}

impl StorageUsage {
    pub fn data_bytes(&self) -> u64 {
        self.samples_bytes + self.summaries_bytes
    }

    pub fn total_bytes(&self) -> u64 {
        self.samples_bytes + self.summaries_bytes + self.reports_bytes + self.logs_bytes
    }
}

#[derive(Debug, Clone, Default)]
pub struct CleanupReport {
    pub samples_deleted: usize,
    pub summaries_deleted: usize,
    pub reports_deleted: usize,
    pub freed_bytes: u64,
    pub reasons: Vec<String>,
    pub skipped_missing_summary: usize,
}

impl CleanupReport {
    pub fn anything(&self) -> bool {
        self.samples_deleted > 0 || self.summaries_deleted > 0 || self.reports_deleted > 0
    }
}

impl Store {
    pub fn new(cfg: &Config) -> Result<Self> {
        let root = cfg.data_dir().to_path_buf();
        let samples_dir = cfg.samples_dir();
        let summaries_dir = cfg.summaries_dir();
        let reports_dir = cfg.reports_dir();
        for dir in [
            &root,
            &samples_dir,
            &summaries_dir,
            &reports_dir,
            &cfg.logs_dir(),
        ] {
            fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
        }
        Ok(Self {
            root,
            samples_dir,
            summaries_dir,
            reports_dir,
            state_path: cfg.state_path(),
            tz: cfg.tz()?,
            writer: Mutex::new(None),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn samples_dir(&self) -> &Path {
        &self.samples_dir
    }

    pub fn summaries_dir(&self) -> &Path {
        &self.summaries_dir
    }

    pub fn reports_dir(&self) -> &Path {
        &self.reports_dir
    }

    pub fn date_of(&self, ts: i64) -> NaiveDate {
        DateTime::<Utc>::from_timestamp(ts, 0)
            .unwrap_or_else(|| DateTime::<Utc>::from_timestamp(0, 0).unwrap())
            .with_timezone(&self.tz)
            .date_naive()
    }

    fn sample_path(&self, date: NaiveDate) -> PathBuf {
        self.samples_dir.join(format!("{date}.bin"))
    }

    fn summary_path(&self, date: NaiveDate) -> PathBuf {
        self.summaries_dir.join(format!("{date}.json"))
    }

    fn open_sample_file(&self, date: NaiveDate) -> Result<SampleWriter> {
        let path = self.sample_path(date);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o640)
            .open(&path)
            .with_context(|| format!("cannot open sample file {}", path.display()))?;
        let len = file.metadata()?.len();
        if len == 0 {
            let mut f = &file;
            f.write_all(SAMPLE_MAGIC)?;
        }
        Ok(SampleWriter { date, file })
    }

    pub fn append_sample(&self, sample: &Sample) -> Result<()> {
        let date = self.date_of(sample.ts);
        let encoded = rmp_serde::to_vec(sample).context("encode sample")?;
        if encoded.len() > MAX_RECORD_BYTES {
            bail!("sample record too large ({} bytes)", encoded.len());
        }
        let mut guard = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let reopen = match guard.as_ref() {
            Some(w) => w.date != date,
            None => true,
        };
        if reopen {
            *guard = Some(self.open_sample_file(date)?);
        }
        let writer = guard.as_mut().expect("writer just opened");
        writer
            .file
            .write_all(&(encoded.len() as u32).to_le_bytes())?;
        writer.file.write_all(&encoded)?;
        writer.file.flush()?;
        Ok(())
    }

    pub fn read_day(&self, date: NaiveDate) -> Result<Vec<Sample>> {
        let path = self.sample_path(date);
        let mut file = match File::open(&path) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err).with_context(|| format!("open {}", path.display())),
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        if bytes.len() < SAMPLE_MAGIC.len() {
            if !bytes.is_empty() {
                tracing::warn!(path = %path.display(), "sample file is truncated");
            }
            return Ok(Vec::new());
        }
        if &bytes[..SAMPLE_MAGIC.len()] != SAMPLE_MAGIC {
            bail!("bad sample file magic in {}", path.display());
        }
        let mut offset = SAMPLE_MAGIC.len();
        let mut out = Vec::new();
        while offset + 4 <= bytes.len() {
            let len = u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
            offset += 4;
            if len > MAX_RECORD_BYTES || offset + len > bytes.len() {
                tracing::warn!(path = %path.display(), offset, "ignoring truncated sample record");
                break;
            }
            match rmp_serde::from_slice::<Sample>(&bytes[offset..offset + len]) {
                Ok(sample) => out.push(sample),
                Err(err) => {
                    tracing::warn!(path = %path.display(), offset, error = %err, "ignoring corrupt sample record");
                    break;
                }
            }
            offset += len;
        }
        Ok(out)
    }

    pub fn sample_days(&self) -> Vec<NaiveDate> {
        list_dated_files(&self.samples_dir, ".bin")
    }

    pub fn summary_days(&self) -> Vec<NaiveDate> {
        list_dated_files(&self.summaries_dir, ".json")
    }

    pub fn last_sample(&self) -> Result<Option<Sample>> {
        for date in self.sample_days().into_iter().rev() {
            let samples = self.read_day(date)?;
            if let Some(last) = samples.into_iter().last() {
                return Ok(Some(last));
            }
        }
        Ok(None)
    }

    pub fn save_summary(&self, summary: &DailySummary) -> Result<()> {
        let date = NaiveDate::parse_from_str(&summary.date, "%Y-%m-%d")
            .with_context(|| format!("invalid summary date {}", summary.date))?;
        let path = self.summary_path(date);
        let data = serde_json::to_vec(summary).context("encode summary")?;
        atomic_write(&path, &data, 0o640)
            .with_context(|| format!("cannot write summary {}", path.display()))
    }

    pub fn load_summary(&self, date: NaiveDate) -> Result<Option<DailySummary>> {
        let path = self.summary_path(date);
        let data = match fs::read(&path) {
            Ok(d) => d,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
        };
        let summary: DailySummary = serde_json::from_slice(&data)
            .with_context(|| format!("parse summary {}", path.display()))?;
        Ok(Some(summary))
    }

    pub fn has_summary(&self, date: NaiveDate) -> bool {
        self.summary_path(date).exists()
    }

    pub fn save_report(&self, kind: &str, key: &str, html: &str) -> Result<PathBuf> {
        let dir = self.reports_dir.join(kind);
        fs::create_dir_all(&dir)?;
        let path = dir.join(format!("{key}.html"));
        atomic_write(&path, html.as_bytes(), 0o640)
            .with_context(|| format!("cannot write report {}", path.display()))?;
        Ok(path)
    }

    pub fn report_path(&self, kind: &str, key: &str) -> PathBuf {
        self.reports_dir.join(kind).join(format!("{key}.html"))
    }

    pub fn usage(&self) -> StorageUsage {
        StorageUsage {
            samples_bytes: dir_size(&self.samples_dir),
            summaries_bytes: dir_size(&self.summaries_dir),
            reports_bytes: dir_size(&self.reports_dir),
            logs_bytes: dir_size(&self.root.join("logs")),
        }
    }

    pub fn load_state(&self) -> State {
        let Ok(data) = fs::read(&self.state_path) else {
            return State {
                version: 1,
                ..State::default()
            };
        };
        match serde_json::from_slice::<State>(&data) {
            Ok(mut state) => {
                if state.version == 0 {
                    state.version = 1;
                }
                state
            }
            Err(err) => {
                tracing::warn!(path = %self.state_path.display(), error = %err, "state file is corrupt; starting fresh");
                State {
                    version: 1,
                    ..State::default()
                }
            }
        }
    }

    pub fn save_state(&self, state: &State) -> Result<()> {
        let data = serde_json::to_vec_pretty(state)?;
        atomic_write(&self.state_path, &data, 0o640)
            .with_context(|| format!("cannot write state {}", self.state_path.display()))
    }

    /// Apply retention and quota rules. Samples are only deleted after a
    /// daily summary exists, so long-term reports never lose data.
    pub fn cleanup(&self, now: DateTime<Tz>, cfg: &Config) -> Result<CleanupReport> {
        let today = now.date_naive();
        let mut report = CleanupReport::default();
        let sample_cutoff = today - chrono::Duration::days(cfg.storage.retention_days as i64 - 1);
        let summary_cutoff =
            today - chrono::Duration::days(cfg.storage.summary_retention_days as i64 - 1);

        for date in self.sample_days() {
            if date >= sample_cutoff {
                continue;
            }
            if !self.has_summary(date) {
                report.skipped_missing_summary += 1;
                continue;
            }
            let path = self.sample_path(date);
            let size = file_size(&path);
            if fs::remove_file(&path).is_ok() {
                report.samples_deleted += 1;
                report.freed_bytes += size;
                report.reasons.push("retention".into());
            }
        }

        for date in self.summary_days() {
            if date >= summary_cutoff || date >= today {
                continue;
            }
            let path = self.summary_path(date);
            let size = file_size(&path);
            if fs::remove_file(&path).is_ok() {
                report.summaries_deleted += 1;
                report.freed_bytes += size;
                report.reasons.push("retention".into());
            }
        }

        report.reports_deleted = self.cleanup_reports(now, cfg.storage.report_retention_days);

        if cfg.storage.max_size_mb > 0 {
            let limit = cfg.storage.max_size_mb.saturating_mul(1024 * 1024);
            // Reports dominate the data directory once hourly delivery is on.
            let mut used = dir_size(&self.samples_dir)
                + dir_size(&self.summaries_dir)
                + dir_size(&self.reports_dir)
                + dir_size(&self.root.join("logs"));
            if used > limit {
                let mut files = self.report_files();
                files.sort_by_key(|(mtime, _, _)| *mtime);
                for hourly_only in [true, false] {
                    for (_, path, size) in &files {
                        if used <= limit {
                            break;
                        }
                        if hourly_only && !is_hourly_report(path) {
                            continue;
                        }
                        if !path.exists() {
                            continue;
                        }
                        if fs::remove_file(path).is_ok() {
                            used = used.saturating_sub(*size);
                            report.reports_deleted += 1;
                            report.freed_bytes += *size;
                            report.reasons.push("quota".into());
                        }
                    }
                }
            }
            while used > limit {
                let oldest_sample = self
                    .sample_days()
                    .into_iter()
                    .find(|d| *d < today && self.has_summary(*d));
                if let Some(date) = oldest_sample {
                    let path = self.sample_path(date);
                    let size = file_size(&path);
                    if fs::remove_file(&path).is_ok() {
                        used = used.saturating_sub(size);
                        report.samples_deleted += 1;
                        report.freed_bytes += size;
                        report.reasons.push("quota".into());
                    } else {
                        tracing::warn!(
                            path = %path.display(),
                            "cannot delete sample while enforcing quota"
                        );
                        break;
                    }
                    continue;
                }
                let oldest_summary = self.summary_days().into_iter().find(|d| *d < today);
                if let Some(date) = oldest_summary {
                    let path = self.summary_path(date);
                    let size = file_size(&path);
                    if fs::remove_file(&path).is_ok() {
                        used = used.saturating_sub(size);
                        report.summaries_deleted += 1;
                        report.freed_bytes += size;
                        report.reasons.push("quota".into());
                    } else {
                        tracing::warn!(
                            path = %path.display(),
                            "cannot delete summary while enforcing quota"
                        );
                        break;
                    }
                    continue;
                }
                tracing::warn!(
                    limit_mb = cfg.storage.max_size_mb,
                    used_bytes = used,
                    "storage quota exceeded but only current-day data remains"
                );
                break;
            }
        }

        if report.anything() || report.skipped_missing_summary > 0 {
            report.reasons.sort();
            report.reasons.dedup();
            tracing::info!(
                samples_deleted = report.samples_deleted,
                summaries_deleted = report.summaries_deleted,
                reports_deleted = report.reports_deleted,
                freed_bytes = report.freed_bytes,
                skipped_missing_summary = report.skipped_missing_summary,
                reasons = ?report.reasons,
                "storage cleanup completed"
            );
        }
        Ok(report)
    }

    fn cleanup_reports(&self, now: DateTime<Tz>, retention_days: u64) -> usize {
        let cutoff = now.timestamp() - (retention_days as i64 * 86_400);
        let mut removed = 0;
        for (mtime, path, _) in self.report_files() {
            if mtime < cutoff && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// Existing HTML reports with their modification time and size.
    fn report_files(&self) -> Vec<(i64, PathBuf, u64)> {
        let mut files = Vec::new();
        let mut stack = vec![self.reports_dir.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !path.extension().map(|e| e == "html").unwrap_or(false) {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                let mtime = metadata
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                files.push((mtime, path, metadata.len()));
            }
        }
        files
    }
}

fn is_hourly_report(path: &Path) -> bool {
    path.parent()
        .and_then(|parent| parent.file_name())
        .map(|name| name == "hourly")
        .unwrap_or(false)
}

fn list_dated_files(dir: &Path, extension: &str) -> Vec<NaiveDate> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dates: Vec<NaiveDate> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let stem = name.strip_suffix(extension)?;
            NaiveDate::parse_from_str(stem, "%Y-%m-%d").ok()
        })
        .collect();
    dates.sort();
    dates
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += dir_size(&path);
        } else if let Ok(meta) = entry.metadata() {
            total += meta.len();
        }
    }
    total
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn atomic_write(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("argus"),
        std::process::id()
    ));
    {
        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(mode)
            .open(&tmp)?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all().ok();
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).ok();
    fs::rename(&tmp, path)?;
    Ok(())
}

/// Update the sent-report record in state. Returns true if the state changed.
pub fn mark_sent(state: &mut State, kind: &str, period: &str, status: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    state.sent.insert(
        kind.to_string(),
        SentRecord {
            period: period.to_string(),
            sent_at: now,
            status: status.to_string(),
        },
    );
}

/// Check whether a report period has already been delivered.
pub fn already_sent(state: &State, kind: &str, period: &str) -> bool {
    state
        .sent
        .get(kind)
        .map(|r| r.period == period)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::sample::Sample;

    fn store() -> (tempfile::TempDir, Store, Config) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.general.data_dir = dir.path().join("data");
        cfg.storage.retention_days = 30;
        cfg.storage.max_size_mb = 1024;
        let store = Store::new(&cfg).unwrap();
        (dir, store, cfg)
    }

    #[test]
    fn sample_roundtrip_and_partial_tail() {
        let (_dir, store, _cfg) = store();
        let mut s = Sample {
            ts: 1_700_000_000,
            interval_ms: 10_000,
            ..Default::default()
        };
        s.cpu.usage_pct = 12.5;
        s.nets.push(crate::sample::NetIface {
            name: "eth0".into(),
            ..Default::default()
        });
        store.append_sample(&s).unwrap();
        let date = store.date_of(s.ts);
        let samples = store.read_day(date).unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].cpu.usage_pct, 12.5);
        assert_eq!(samples[0].nets[0].name, "eth0");

        // Append a truncated record and ensure the reader ignores it.
        let path = store.sample_path(date);
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&[10, 0, 0, 0, 1, 2]).unwrap();
        let samples = store.read_day(date).unwrap();
        assert_eq!(samples.len(), 1);
    }

    #[test]
    fn summary_roundtrip() {
        let (_dir, store, _cfg) = store();
        let summary = DailySummary::empty("2026-12-01");
        store.save_summary(&summary).unwrap();
        let loaded = store
            .load_summary(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(loaded.date, "2026-12-01");
        assert_eq!(loaded.samples, 0);
    }

    #[test]
    fn cleanup_keeps_samples_without_summary() {
        let (_dir, store, cfg) = store();
        let old = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let sample = Sample {
            ts: crate::util::midnight(old, &cfg.tz().unwrap()).timestamp(),
            ..Default::default()
        };
        store.append_sample(&sample).unwrap();
        let now = chrono::Utc::now().with_timezone(&cfg.tz().unwrap());
        let report = store.cleanup(now, &cfg).unwrap();
        assert_eq!(report.samples_deleted, 0);
        assert_eq!(report.skipped_missing_summary, 1);
        assert!(store.sample_path(old).exists());
    }

    #[test]
    fn cleanup_deletes_old_samples_after_summary() {
        let (_dir, store, cfg) = store();
        let old = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap();
        let sample = Sample {
            ts: crate::util::midnight(old, &cfg.tz().unwrap()).timestamp(),
            ..Default::default()
        };
        store.append_sample(&sample).unwrap();
        store
            .save_summary(&DailySummary::empty("2020-01-01"))
            .unwrap();
        let now = chrono::Utc::now().with_timezone(&cfg.tz().unwrap());
        let report = store.cleanup(now, &cfg).unwrap();
        assert_eq!(report.samples_deleted, 1);
        assert!(!store.sample_path(old).exists());
    }

    #[test]
    fn state_roundtrip() {
        let (_dir, store, _cfg) = store();
        let mut state = store.load_state();
        mark_sent(&mut state, "daily", "2026-12-01", "sent");
        store.save_state(&state).unwrap();
        let loaded = store.load_state();
        assert!(already_sent(&loaded, "daily", "2026-12-01"));
        assert!(!already_sent(&loaded, "daily", "2026-12-02"));
    }
}
