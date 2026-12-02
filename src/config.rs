//! Configuration schema, validation, template generation and safe editing.

use std::fmt;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use chrono::NaiveTime;
use chrono_tz::Tz;
use serde::{Deserialize, Serialize};

pub const CONFIG_VERSION: u32 = 1;
pub const DEFAULT_CONFIG_PATH: &str = "/etc/argus.conf";

const TEMPLATE_EN: &str = include_str!("../assets/config/argus.conf.en.toml");
const TEMPLATE_ZH: &str = include_str!("../assets/config/argus.conf.zh.toml");

/// Report/content language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    En,
    Zh,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Zh => "zh",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Zh => "中文",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "en" | "en-us" | "en_us" | "english" => Ok(Language::En),
            "zh" | "zh-cn" | "zh_cn" | "chinese" | "cn" => Ok(Language::Zh),
            other => bail!("unsupported language '{other}' (expected zh or en)"),
        }
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// Report delivery mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryMode {
    /// Full HTML by email only. Kodo is not used.
    #[default]
    Full,
    /// Upload full HTML to Kodo; email a compact preview with a link.
    Link,
    /// Upload full HTML to Kodo and also email the full HTML.
    Both,
    /// Small reports go by full HTML email; large reports use a Kodo link.
    /// If Kodo is unavailable, send full HTML plus the report as an attachment.
    Auto,
}

impl DeliveryMode {
    pub fn as_str(self) -> &'static str {
        match self {
            DeliveryMode::Full => "full",
            DeliveryMode::Link => "link",
            DeliveryMode::Both => "both",
            DeliveryMode::Auto => "auto",
        }
    }

    pub fn label(self, lang: Language) -> &'static str {
        match (self, lang) {
            (DeliveryMode::Full, Language::En) => "full HTML email",
            (DeliveryMode::Full, Language::Zh) => "完整 HTML 邮件",
            (DeliveryMode::Link, Language::En) => "preview + Kodo link",
            (DeliveryMode::Link, Language::Zh) => "预览 + Kodo 链接",
            (DeliveryMode::Both, Language::En) => "full HTML + Kodo upload",
            (DeliveryMode::Both, Language::Zh) => "完整 HTML + Kodo 上传",
            (DeliveryMode::Auto, Language::En) => "auto: full email or Kodo link",
            (DeliveryMode::Auto, Language::Zh) => "自动：完整邮件或 Kodo 链接",
        }
    }

    pub fn uses_kodo(self) -> bool {
        matches!(
            self,
            DeliveryMode::Link | DeliveryMode::Both | DeliveryMode::Auto
        )
    }

    /// Link and Both cannot work without complete Kodo credentials. Auto can:
    /// it falls back to a full email with an HTML attachment.
    pub fn requires_kodo(self) -> bool {
        matches!(self, DeliveryMode::Link | DeliveryMode::Both)
    }
}

/// Monthly public-uplink accounting for Aliyun CDT-style free traffic.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UplinkConfig {
    /// Master switch. When false, no uplink statistics, chart or alert is produced.
    pub enabled: bool,
    /// Quota warnings. Ignored when `enabled` is false or free_quota_gb is zero.
    pub alert_enabled: bool,
    /// Monthly free egress quota in decimal GB (Aliyun CDT uses 10^9 bytes).
    /// 0 means "not configured"; the installer may fill 20 or 200 after
    /// detecting the server region.
    pub free_quota_gb: f64,
    /// Percent-of-quota thresholds. Duplicates are ignored and values are sorted.
    pub warning_thresholds: Vec<u64>,
    /// Metadata written by `argus geo detect --write` (best effort).
    pub public_ip: String,
    pub country: String,
    pub region: String,
    pub city: String,
    pub location_source: String,
}

impl Default for UplinkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            alert_enabled: false,
            free_quota_gb: 0.0,
            warning_thresholds: vec![60, 80, 90, 100],
            public_ip: String::new(),
            country: String::new(),
            region: String::new(),
            city: String::new(),
            location_source: String::new(),
        }
    }
}

impl UplinkConfig {
    pub fn quota_bytes(&self) -> u64 {
        if self.free_quota_gb <= 0.0 {
            0
        } else {
            (self.free_quota_gb * 1_000_000_000.0).round() as u64
        }
    }

    pub fn sorted_thresholds(&self) -> Vec<u64> {
        let mut values: Vec<u64> = self
            .warning_thresholds
            .iter()
            .copied()
            .filter(|value| (1..=100).contains(value))
            .collect();
        values.sort_unstable();
        values.dedup();
        values
    }

    pub fn has_location(&self) -> bool {
        !self.public_ip.is_empty()
            || !self.country.is_empty()
            || !self.region.is_empty()
            || !self.city.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeliveryConfig {
    /// `None` keeps compatibility with older configs that only had
    /// `kodo.enabled` and `email.link_only_with_kodo`.
    pub mode: Option<DeliveryMode>,
    /// In auto mode, email HTML up to this size; larger reports use Kodo.
    /// 90 KB leaves headroom below the common 100-102 KB client clipping limit.
    pub auto_max_html_kb: u64,
}

impl Default for DeliveryConfig {
    fn default() -> Self {
        Self {
            mode: None,
            auto_max_html_kb: 90,
        }
    }
}

/// SMTP connection security.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    #[default]
    Tls,
    Starttls,
    None,
}

impl SmtpSecurity {
    pub fn parse(value: &str) -> Result<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "tls" | "ssl" | "smtps" => Ok(SmtpSecurity::Tls),
            "starttls" | "start-tls" => Ok(SmtpSecurity::Starttls),
            "none" | "plain" | "insecure" => Ok(SmtpSecurity::None),
            other => bail!("unsupported smtp_security '{other}' (expected tls, starttls or none)"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub config_version: u32,
    pub general: GeneralConfig,
    pub logging: LoggingConfig,
    pub storage: StorageConfig,
    pub collect: CollectConfig,
    pub network: NetworkConfig,
    pub uplink: UplinkConfig,
    pub delivery: DeliveryConfig,
    pub email: EmailConfig,
    pub kodo: KodoConfig,
    pub alerts: AlertsConfig,
    pub reports: ReportsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            general: GeneralConfig::default(),
            logging: LoggingConfig::default(),
            storage: StorageConfig::default(),
            collect: CollectConfig::default(),
            network: NetworkConfig::default(),
            uplink: UplinkConfig::default(),
            delivery: DeliveryConfig::default(),
            email: EmailConfig::default(),
            kodo: KodoConfig::default(),
            alerts: AlertsConfig::default(),
            reports: ReportsConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    pub hostname: String,
    pub timezone: String,
    /// `None` means "auto": Simplified Chinese system locales use Chinese,
    /// every other locale uses English.
    pub language: Option<Language>,
    pub data_dir: PathBuf,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            hostname: String::new(),
            timezone: "Asia/Shanghai".to_string(),
            language: None,
            data_dir: PathBuf::from("/var/lib/argus"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingConfig {
    pub file: PathBuf,
    pub level: String,
    pub max_size_mb: u64,
    pub backups: u32,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            file: PathBuf::from("/var/log/argus.log"),
            level: "info".to_string(),
            max_size_mb: 10,
            backups: 5,
        }
    }
}

/// Durability policy for raw sample appends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SampleSync {
    /// fsync at most once per `sample_sync_secs`. Lowest IO while bounding
    /// worst-case loss to that window on a sudden power cut.
    #[default]
    Batch,
    /// fsync after every sample. Strongest durability, one fsync per tick.
    Always,
    /// Never call fsync on the sample file; rely on kernel writeback.
    Never,
}

impl SampleSync {
    pub fn as_str(self) -> &'static str {
        match self {
            SampleSync::Batch => "batch",
            SampleSync::Always => "always",
            SampleSync::Never => "never",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub sample_interval_secs: u64,
    pub sample_sync: SampleSync,
    pub sample_sync_secs: u64,
    pub retention_days: u64,
    pub max_size_mb: u64,
    pub summary_retention_days: u64,
    /// Automatically keep daily summaries long enough for the longest enabled
    /// report, even when summary_retention_days is lower.
    pub auto_summary_retention: bool,
    pub report_retention_days: u64,
    pub granularity: GranularityConfig,
}

/// Refresh cadence for metrics that are expensive or change slowly.
///
/// CPU, memory, load, pressure, disk I/O and network rates always use
/// `storage.sample_interval_secs`. Values here are clamped to at least that
/// base tick; 0 means "follow the base tick".
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GranularityConfig {
    /// statvfs/inode scan for every mount.
    pub disk_usage_secs: u64,
    /// TCP/UDP socket counts from /proc/net/sockstat.
    pub connections_secs: u64,
    /// Process scan across /proc.
    pub processes_secs: u64,
    /// File descriptors, entropy and conntrack counters.
    pub health_secs: u64,
    /// hwmon/thermal temperature scan.
    pub temperature_secs: u64,
}

impl Default for GranularityConfig {
    fn default() -> Self {
        Self {
            disk_usage_secs: 60,
            connections_secs: 30,
            processes_secs: 60,
            health_secs: 60,
            temperature_secs: 60,
        }
    }
}

impl StorageConfig {
    /// Effective refresh interval for a grouped metric.
    pub fn effective_secs(&self, configured: u64) -> u64 {
        if configured == 0 {
            self.sample_interval_secs
        } else {
            configured.max(self.sample_interval_secs)
        }
    }
}

impl StorageConfig {
    /// Minimum daily-summary history required by the enabled report kinds.
    /// Extra days leave room for late catch-up and calendar boundaries.
    pub fn required_summary_days(reports: &ReportsConfig) -> u64 {
        let mut days = 30u64;
        let mut need = |enabled: bool, required: u64| {
            if enabled {
                days = days.max(required);
            }
        };
        need(reports.hourly.enabled, 2);
        need(reports.daily.enabled, 2);
        need(reports.weekly.enabled, 30);
        need(reports.semimonthly.enabled, 45);
        need(reports.monthly.enabled, 70);
        need(reports.quarterly.enabled, 130);
        need(reports.semiannual.enabled, 220);
        need(reports.annual.enabled, 400);
        days
    }

    /// Effective key-data retention. With auto mode on, it is never shorter
    /// than the longest enabled report needs.
    pub fn effective_summary_retention_days(&self, reports: &ReportsConfig) -> u64 {
        if self.auto_summary_retention {
            self.summary_retention_days
                .max(Self::required_summary_days(reports))
        } else {
            self.summary_retention_days
        }
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            sample_interval_secs: 10,
            sample_sync: SampleSync::Batch,
            sample_sync_secs: 300,
            retention_days: 30,
            max_size_mb: 1024,
            summary_retention_days: 400,
            auto_summary_retention: true,
            report_retention_days: 90,
            granularity: GranularityConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CollectConfig {
    pub pressure: bool,
    pub temperature: bool,
    pub network_connections: bool,
    pub processes: bool,
    pub file_descriptors: bool,
    pub entropy: bool,
    pub conntrack: bool,
    pub disk_io: bool,
    pub mount_exclude: Vec<String>,
    pub interface_exclude: Vec<String>,
}

impl Default for CollectConfig {
    fn default() -> Self {
        Self {
            pressure: true,
            temperature: true,
            network_connections: true,
            processes: true,
            file_descriptors: true,
            entropy: true,
            conntrack: true,
            disk_io: true,
            mount_exclude: vec![
                "/snap/*".into(),
                "/var/lib/docker/*".into(),
                "/var/lib/containers/*".into(),
                "/run/*".into(),
                "/sys/*".into(),
                "/proc/*".into(),
                "/dev/*".into(),
            ],
            interface_exclude: vec![
                "lo".into(),
                "docker*".into(),
                "veth*".into(),
                "br-*".into(),
                "virbr*".into(),
                "cni*".into(),
                "flannel*".into(),
                "cali*".into(),
                "tun*".into(),
                "tap*".into(),
            ],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    pub public_uplink_mbps: f64,
    pub public_downlink_mbps: f64,
    pub private_uplink_mbps: f64,
    pub private_downlink_mbps: f64,
    pub public_interfaces: Vec<String>,
    pub private_interfaces: Vec<String>,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            public_uplink_mbps: 0.0,
            public_downlink_mbps: 0.0,
            private_uplink_mbps: 0.0,
            private_downlink_mbps: 0.0,
            public_interfaces: Vec::new(),
            private_interfaces: Vec::new(),
        }
    }
}

impl NetworkConfig {
    pub fn public_cap_up_bps(&self) -> Option<f64> {
        mbps_to_bps(self.public_uplink_mbps)
    }

    pub fn public_cap_down_bps(&self) -> Option<f64> {
        mbps_to_bps(self.public_downlink_mbps)
    }

    pub fn private_cap_up_bps(&self) -> Option<f64> {
        mbps_to_bps(self.private_uplink_mbps)
    }

    pub fn private_cap_down_bps(&self) -> Option<f64> {
        mbps_to_bps(self.private_downlink_mbps)
    }
}

/// A URL is safe for transmitting credentials or publishing report links only
/// over HTTPS. Loopback HTTP is allowed for local development/debugging.
fn is_secure_url(url: &str) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    if !url.starts_with("http://") {
        return false;
    }
    let rest = &url["http://".len()..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}

fn mbps_to_bps(mbps: f64) -> Option<f64> {
    if mbps > 0.0 {
        Some(mbps * 1_000_000.0 / 8.0)
    } else {
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EmailConfig {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_security: SmtpSecurity,
    pub smtp_username: String,
    pub smtp_password: String,
    pub from: String,
    pub from_name: String,
    pub recipients: Vec<String>,
    pub subject_prefix: String,
    pub timeout_secs: u64,
    /// Legacy switch used only when `[delivery] mode` is absent.
    pub link_only_with_kodo: bool,
    /// In link mode, fall back to full HTML when the upload fails.
    pub fallback_to_full_email: bool,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            smtp_host: String::new(),
            smtp_port: 465,
            smtp_security: SmtpSecurity::Tls,
            smtp_username: String::new(),
            smtp_password: String::new(),
            from: String::new(),
            from_name: "Argus".to_string(),
            recipients: Vec::new(),
            subject_prefix: "[Argus]".to_string(),
            timeout_secs: 30,
            link_only_with_kodo: true,
            fallback_to_full_email: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KodoConfig {
    /// Legacy switch used only when `[delivery] mode` is absent.
    pub enabled: bool,
    pub access_key: String,
    pub secret_key: String,
    pub bucket: String,
    pub domain: String,
    pub upload_host: String,
    pub key_prefix: String,
    pub timeout_secs: u64,
}

impl Default for KodoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            access_key: String::new(),
            secret_key: String::new(),
            bucket: String::new(),
            domain: String::new(),
            upload_host: "https://upload.qiniup.com".to_string(),
            key_prefix: "argus/reports/".to_string(),
            timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AlertsConfig {
    pub cpu_warn_pct: f64,
    pub cpu_critical_pct: f64,
    pub memory_warn_pct: f64,
    pub memory_critical_pct: f64,
    pub disk_warn_pct: f64,
    pub disk_critical_pct: f64,
    pub bandwidth_warn_pct: f64,
    pub bandwidth_critical_pct: f64,
    pub load_warn_per_core: f64,
    pub temperature_warn_c: f64,
    pub temperature_critical_c: f64,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            cpu_warn_pct: 85.0,
            cpu_critical_pct: 95.0,
            memory_warn_pct: 85.0,
            memory_critical_pct: 95.0,
            disk_warn_pct: 80.0,
            disk_critical_pct: 90.0,
            bandwidth_warn_pct: 80.0,
            bandwidth_critical_pct: 95.0,
            load_warn_per_core: 1.5,
            temperature_warn_c: 80.0,
            temperature_critical_c: 90.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReportsConfig {
    pub catch_up_hours: u64,
    pub hourly: ReportSchedule,
    pub daily: ReportSchedule,
    pub weekly: ReportSchedule,
    pub semimonthly: ReportSchedule,
    pub monthly: ReportSchedule,
    pub quarterly: ReportSchedule,
    pub semiannual: ReportSchedule,
    pub annual: ReportSchedule,
}

impl Default for ReportsConfig {
    fn default() -> Self {
        Self {
            catch_up_hours: 24,
            hourly: ReportSchedule {
                enabled: true,
                send_time: "00:00".into(),
            },
            daily: ReportSchedule {
                enabled: true,
                send_time: "08:00".into(),
            },
            weekly: ReportSchedule {
                enabled: true,
                send_time: "08:00".into(),
            },
            semimonthly: ReportSchedule {
                enabled: false,
                send_time: "08:00".into(),
            },
            monthly: ReportSchedule {
                enabled: true,
                send_time: "08:00".into(),
            },
            quarterly: ReportSchedule {
                enabled: false,
                send_time: "08:00".into(),
            },
            semiannual: ReportSchedule {
                enabled: false,
                send_time: "08:00".into(),
            },
            annual: ReportSchedule {
                enabled: false,
                send_time: "08:00".into(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReportSchedule {
    pub enabled: bool,
    pub send_time: String,
}

impl Default for ReportSchedule {
    fn default() -> Self {
        Self {
            enabled: false,
            send_time: "08:00".into(),
        }
    }
}

impl ReportSchedule {
    pub fn time(&self) -> Result<NaiveTime> {
        parse_send_time(&self.send_time)
    }
}

fn parse_send_time(value: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(value.trim(), "%H:%M")
        .or_else(|_| NaiveTime::parse_from_str(value.trim(), "%H:%M:%S"))
        .with_context(|| format!("invalid send_time '{value}' (expected HH:MM)"))
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        // The config holds SMTP credentials and Kodo AK/SK. Refuse to load a
        // world-readable or world-writable file: an editor created under umask
        // 022 silently yields 0644, exposing secrets to every local user.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(path) {
                let mode = meta.permissions().mode() & 0o777;
                // Reject only world-accessible files (the "other" bits). 0640
                // is the intended mode and is group-readable by design, so it
                // must pass; 0644 (world-readable) must fail.
                if mode & 0o006 != 0 {
                    anyhow::bail!(
                        "insecure permissions 0o{:o} on {}; expected 0o640 (run: chmod 640 {})",
                        mode,
                        path.display(),
                        path.display()
                    );
                }
            }
        }
        let text = fs::read_to_string(path)
            .with_context(|| format!("cannot read configuration file {}", path.display()))?;
        let cfg: Config =
            toml::from_str(&text).with_context(|| format!("invalid TOML in {}", path.display()))?;
        cfg.validate()
            .with_context(|| format!("invalid configuration in {}", path.display()))?;
        Ok(cfg)
    }

    pub fn from_toml(text: &str) -> Result<Self> {
        let cfg: Config = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn template(language: Language) -> &'static str {
        match language {
            Language::En => TEMPLATE_EN,
            Language::Zh => TEMPLATE_ZH,
        }
    }

    pub fn tz(&self) -> Result<Tz> {
        self.general
            .timezone
            .parse::<Tz>()
            .with_context(|| format!("invalid timezone '{}'", self.general.timezone))
    }

    /// Report language: an explicit config value always wins; otherwise the
    /// system locale decides, with English as the safe default.
    pub fn language(&self) -> Language {
        self.general.language.unwrap_or_else(system_language)
    }

    /// Where the effective report language comes from, for status output.
    pub fn language_source(&self) -> &'static str {
        if self.general.language.is_some() {
            "config"
        } else {
            "system"
        }
    }

    pub fn required_summary_days(&self) -> u64 {
        StorageConfig::required_summary_days(&self.reports)
    }

    pub fn effective_summary_retention_days(&self) -> u64 {
        self.storage.effective_summary_retention_days(&self.reports)
    }

    /// True when all fields needed for an upload are present.
    pub fn kodo_ready(&self) -> bool {
        !self.kodo.access_key.trim().is_empty()
            && !self.kodo.secret_key.trim().is_empty()
            && !self.kodo.bucket.trim().is_empty()
            && !self.kodo.domain.trim().is_empty()
    }

    /// Effective report delivery mode.
    ///
    /// New configs set `[delivery] mode` explicitly. Older configs without
    /// that key keep their previous behavior via `kodo.enabled` and
    /// `email.link_only_with_kodo`.
    pub fn delivery_mode(&self) -> DeliveryMode {
        self.delivery.mode.unwrap_or(if self.kodo.enabled {
            if self.email.link_only_with_kodo {
                DeliveryMode::Link
            } else {
                DeliveryMode::Both
            }
        } else {
            DeliveryMode::Full
        })
    }

    pub fn display_hostname(&self) -> String {
        let configured = self.general.hostname.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        nix::unistd::gethostname()
            .ok()
            .and_then(|s| s.into_string().ok())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "unknown-host".to_string())
    }

    pub fn data_dir(&self) -> &Path {
        &self.general.data_dir
    }

    pub fn samples_dir(&self) -> PathBuf {
        self.general.data_dir.join("samples")
    }

    pub fn summaries_dir(&self) -> PathBuf {
        self.general.data_dir.join("summaries")
    }

    pub fn reports_dir(&self) -> PathBuf {
        self.general.data_dir.join("reports")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.general.data_dir.join("logs")
    }

    pub fn state_path(&self) -> PathBuf {
        self.general.data_dir.join("state.json")
    }

    pub fn report_schedule(&self, kind: crate::report::ReportKind) -> &ReportSchedule {
        match kind {
            crate::report::ReportKind::Hourly => &self.reports.hourly,
            crate::report::ReportKind::Daily => &self.reports.daily,
            crate::report::ReportKind::Weekly => &self.reports.weekly,
            crate::report::ReportKind::Semimonthly => &self.reports.semimonthly,
            crate::report::ReportKind::Monthly => &self.reports.monthly,
            crate::report::ReportKind::Quarterly => &self.reports.quarterly,
            crate::report::ReportKind::Semiannual => &self.reports.semiannual,
            crate::report::ReportKind::Annual => &self.reports.annual,
        }
    }

    pub fn report_schedule_mut(&mut self, kind: crate::report::ReportKind) -> &mut ReportSchedule {
        match kind {
            crate::report::ReportKind::Hourly => &mut self.reports.hourly,
            crate::report::ReportKind::Daily => &mut self.reports.daily,
            crate::report::ReportKind::Weekly => &mut self.reports.weekly,
            crate::report::ReportKind::Semimonthly => &mut self.reports.semimonthly,
            crate::report::ReportKind::Monthly => &mut self.reports.monthly,
            crate::report::ReportKind::Quarterly => &mut self.reports.quarterly,
            crate::report::ReportKind::Semiannual => &mut self.reports.semiannual,
            crate::report::ReportKind::Annual => &mut self.reports.annual,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.config_version != CONFIG_VERSION {
            bail!(
                "unsupported config_version {} (this build supports {})",
                self.config_version,
                CONFIG_VERSION
            );
        }
        if !self.general.data_dir.is_absolute() {
            bail!("general.data_dir must be an absolute path");
        }
        if self.general.data_dir == Path::new("/") {
            bail!("general.data_dir must not be the filesystem root");
        }
        let _ = self.tz()?;
        if !self.logging.file.is_absolute() {
            bail!("logging.file must be an absolute path");
        }
        match self.logging.level.trim().to_ascii_lowercase().as_str() {
            "trace" | "debug" | "info" | "warn" | "error" => {}
            other => bail!("logging.level '{other}' is invalid (trace|debug|info|warn|error)"),
        }
        if self.logging.max_size_mb == 0 || self.logging.max_size_mb > 1024 {
            bail!("logging.max_size_mb must be between 1 and 1024");
        }
        if self.logging.backups == 0 || self.logging.backups > 100 {
            bail!("logging.backups must be between 1 and 100");
        }
        if !(5..=300).contains(&self.storage.sample_interval_secs) {
            bail!("storage.sample_interval_secs must be between 5 and 300");
        }
        if !(5..=3600).contains(&self.storage.sample_sync_secs) {
            bail!("storage.sample_sync_secs must be between 5 and 3600");
        }
        if !(1..=3650).contains(&self.storage.retention_days) {
            bail!("storage.retention_days must be between 1 and 3650");
        }
        if self.storage.max_size_mb != 0 && self.storage.max_size_mb < 16 {
            bail!("storage.max_size_mb must be 0 or at least 16");
        }
        if self.storage.max_size_mb > 1_048_576 {
            bail!("storage.max_size_mb must not exceed 1048576 (1 TiB)");
        }
        if !(30..=36_500).contains(&self.storage.summary_retention_days) {
            bail!("storage.summary_retention_days must be between 30 and 36500");
        }
        if !(1..=3650).contains(&self.storage.report_retention_days) {
            bail!("storage.report_retention_days must be between 1 and 3650");
        }
        let g = &self.storage.granularity;
        for (name, value) in [
            ("storage.granularity.disk_usage_secs", g.disk_usage_secs),
            ("storage.granularity.connections_secs", g.connections_secs),
            ("storage.granularity.processes_secs", g.processes_secs),
            ("storage.granularity.health_secs", g.health_secs),
            ("storage.granularity.temperature_secs", g.temperature_secs),
        ] {
            if value > 86_400 {
                bail!("{name} must not exceed 86400 (24 hours)");
            }
        }
        for (name, value) in [
            (
                "network.public_uplink_mbps",
                self.network.public_uplink_mbps,
            ),
            (
                "network.public_downlink_mbps",
                self.network.public_downlink_mbps,
            ),
            (
                "network.private_uplink_mbps",
                self.network.private_uplink_mbps,
            ),
            (
                "network.private_downlink_mbps",
                self.network.private_downlink_mbps,
            ),
        ] {
            if !value.is_finite() || value < 0.0 {
                bail!("{name} must be a non-negative number");
            }
        }
        for name in self
            .network
            .public_interfaces
            .iter()
            .chain(self.network.private_interfaces.iter())
        {
            if name.trim().is_empty() {
                bail!("network interface names must not be empty");
            }
        }
        for name in &self.network.public_interfaces {
            if self.network.private_interfaces.iter().any(|p| p == name) {
                bail!("network interface '{name}' cannot be both public and private");
            }
        }
        if self.email.enabled {
            if self.email.smtp_host.trim().is_empty() {
                bail!("email.smtp_host is required when email.enabled = true");
            }
            if self.email.smtp_port == 0 {
                bail!("email.smtp_port must not be 0");
            }
            if self.email.from.trim().is_empty() {
                bail!("email.from is required when email.enabled = true");
            }
            validate_email("email.from", &self.email.from)?;
            if self.email.recipients.is_empty() {
                bail!("email.recipients must contain at least one address");
            }
            for addr in &self.email.recipients {
                validate_email("email.recipients", addr)?;
            }
            if !(5..=300).contains(&self.email.timeout_secs) {
                bail!("email.timeout_secs must be between 5 and 300");
            }
            // smtp_security = "none" uses a dangerous, unencrypted transport.
            // Sending AUTH credentials over it would leak the password or
            // app-specific authorization code in clear text.
            if self.email.smtp_security == SmtpSecurity::None
                && !self.email.smtp_password.is_empty()
            {
                bail!("email.smtp_password is set while smtp_security = \"none\"; refusing to send credentials over an unencrypted connection");
            }
        }
        if !self.uplink.free_quota_gb.is_finite()
            || self.uplink.free_quota_gb < 0.0
            || self.uplink.free_quota_gb > 1_000_000.0
        {
            bail!("uplink.free_quota_gb must be between 0 and 1000000");
        }
        if self.uplink.warning_thresholds.len() > 32 {
            bail!("uplink.warning_thresholds must contain at most 32 values");
        }
        for value in &self.uplink.warning_thresholds {
            if !(1..=100).contains(value) {
                bail!("uplink.warning_thresholds values must be between 1 and 100");
            }
        }
        if !(16..=1024).contains(&self.delivery.auto_max_html_kb) {
            bail!("delivery.auto_max_html_kb must be between 16 and 1024");
        }
        let delivery_mode = self.delivery_mode();
        if delivery_mode.requires_kodo()
            || (delivery_mode == DeliveryMode::Auto && self.kodo_ready())
        {
            if self.kodo.access_key.trim().is_empty()
                || self.kodo.secret_key.trim().is_empty()
                || self.kodo.bucket.trim().is_empty()
                || self.kodo.domain.trim().is_empty()
            {
                bail!("kodo.access_key, secret_key, bucket and domain are required when delivery.mode is link or both");
            }
            if !self.kodo.domain.starts_with("http://") && !self.kodo.domain.starts_with("https://")
            {
                bail!("kodo.domain must start with http:// or https://");
            }
            if !is_secure_url(&self.kodo.domain) {
                bail!("kodo.domain must use https:// (plain http:// is only allowed for localhost/127.0.0.1)");
            }
            if self.kodo.upload_host.trim().is_empty() {
                bail!("kodo.upload_host must not be empty");
            }
            // The upload token carries the AK and an HMAC signature; sending it
            // over plain HTTP would expose valid upload credentials.
            if !is_secure_url(&self.kodo.upload_host) {
                bail!("kodo.upload_host must use https:// (plain http:// is only allowed for localhost/127.0.0.1)");
            }
            if !(5..=300).contains(&self.kodo.timeout_secs) {
                bail!("kodo.timeout_secs must be between 5 and 300");
            }
        }
        let a = &self.alerts;
        for (name, value) in [
            ("alerts.cpu_warn_pct", a.cpu_warn_pct),
            ("alerts.cpu_critical_pct", a.cpu_critical_pct),
            ("alerts.memory_warn_pct", a.memory_warn_pct),
            ("alerts.memory_critical_pct", a.memory_critical_pct),
            ("alerts.disk_warn_pct", a.disk_warn_pct),
            ("alerts.disk_critical_pct", a.disk_critical_pct),
            ("alerts.bandwidth_warn_pct", a.bandwidth_warn_pct),
            ("alerts.bandwidth_critical_pct", a.bandwidth_critical_pct),
            ("alerts.load_warn_per_core", a.load_warn_per_core),
            ("alerts.temperature_warn_c", a.temperature_warn_c),
            ("alerts.temperature_critical_c", a.temperature_critical_c),
        ] {
            if !value.is_finite() || value < 0.0 {
                bail!("{name} must be a non-negative number");
            }
        }
        for (warn, critical, name) in [
            (a.cpu_warn_pct, a.cpu_critical_pct, "cpu"),
            (a.memory_warn_pct, a.memory_critical_pct, "memory"),
            (a.disk_warn_pct, a.disk_critical_pct, "disk"),
            (a.bandwidth_warn_pct, a.bandwidth_critical_pct, "bandwidth"),
            (
                a.temperature_warn_c,
                a.temperature_critical_c,
                "temperature",
            ),
        ] {
            if warn > critical {
                bail!("alerts.{name}_warn threshold must not exceed the critical threshold");
            }
        }
        if a.cpu_warn_pct > 100.0
            || a.cpu_critical_pct > 100.0
            || a.memory_warn_pct > 100.0
            || a.memory_critical_pct > 100.0
            || a.disk_warn_pct > 100.0
            || a.disk_critical_pct > 100.0
            || a.bandwidth_warn_pct > 100.0
            || a.bandwidth_critical_pct > 100.0
        {
            bail!("percentage alert thresholds must not exceed 100");
        }
        if !(0..=168).contains(&self.reports.catch_up_hours) {
            bail!("reports.catch_up_hours must be between 0 and 168");
        }
        for kind in crate::report::ReportKind::ALL {
            self.report_schedule(kind)
                .time()
                .with_context(|| format!("invalid send_time for reports.{}", kind.config_name()))?;
        }
        Ok(())
    }

    /// A safe one-line summary for logs. Never includes credentials.
    pub fn safe_summary(&self) -> String {
        format!(
            "host={} tz={} data_dir={} interval={}s retention={}d quota={}MB email={} delivery={} kodo={}",
            self.display_hostname(),
            self.general.timezone,
            self.general.data_dir.display(),
            self.storage.sample_interval_secs,
            self.storage.retention_days,
            self.storage.max_size_mb,
            if self.email.enabled { "on" } else { "off" },
            self.delivery_mode().as_str(),
            if self.kodo_ready() {
                "on"
            } else if self.delivery_mode().uses_kodo() {
                "fallback"
            } else {
                "off"
            },
        )
    }
}

/// Report language inferred from the environment when `general.language` is
/// not set. Only Simplified Chinese locales map to Chinese; everything else
/// maps to English.
pub fn system_language() -> Language {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            // systemd and minimal shells commonly set LC_ALL=C, which must not
            // short-circuit a real LANG=zh_CN or the system locale file.
            if trimmed.is_empty() || trimmed == "C" || trimmed == "POSIX" {
                continue;
            }
            return language_from_locale(trimmed);
        }
    }
    // systemd services often run without the interactive environment; the
    // system locale is still recorded here.
    for path in ["/etc/locale.conf", "/etc/default/locale"] {
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        for line in text.lines() {
            if let Some(value) = line.trim().strip_prefix("LANG=") {
                return language_from_locale(value);
            }
        }
    }
    Language::En
}

fn language_from_locale(locale: &str) -> Language {
    let lower = locale.trim().to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("zh") else {
        return Language::En;
    };
    let rest = rest.trim_start_matches(['_', '-', '.']);
    if rest.starts_with("cn") || rest.starts_with("sg") || rest.starts_with("hans") {
        Language::Zh
    } else {
        Language::En
    }
}

fn validate_email(field: &str, value: &str) -> Result<()> {
    use std::str::FromStr as _;
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        bail!("{field} contains an invalid email address '{value}'");
    }
    lettre::Address::from_str(trimmed)
        .map(|_| ())
        .with_context(|| format!("{field} contains an invalid email address '{value}'"))
}

/// Detect the host IANA timezone from common Linux sources. Falls back to UTC,
/// which is neutral and correct for servers in any region.
pub fn detect_timezone() -> String {
    if let Ok(text) = fs::read_to_string("/etc/timezone") {
        let name = text.trim();
        if name.parse::<Tz>().is_ok() {
            return name.to_string();
        }
    }
    if let Ok(name) = fs::read_link("/etc/localtime") {
        let s = name.to_string_lossy();
        if let Some(pos) = s.find("zoneinfo/") {
            let candidate = &s[pos + "zoneinfo/".len()..];
            if candidate.parse::<Tz>().is_ok() {
                return candidate.to_string();
            }
        }
    }
    if let Ok(name) = std::env::var("TZ") {
        if name.parse::<Tz>().is_ok() {
            return name;
        }
    }
    "UTC".to_string()
}

/// Write a fresh, fully commented configuration file.
pub fn init_config(path: &Path, language: Language, force: bool) -> Result<()> {
    if path.exists() && !force {
        bail!(
            "{} already exists; use --force to overwrite it",
            path.display()
        );
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    // Templates ship with a placeholder timezone; replace it with the detected
    // host timezone so non-interactive installs ("argus init") never schedule
    // reports in a region the operator never chose.
    let detected = detect_timezone();
    let body = Config::template(language).replacen(
        "timezone = \"Asia/Shanghai\"",
        &format!("timezone = \"{detected}\""),
        1,
    );
    // Validate before writing so a broken template can never be installed.
    Config::from_toml(&body).context("generated configuration template is invalid")?;
    atomic_write(path, body.as_bytes(), 0o640)
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// Update multiple dotted keys atomically while preserving comments and
/// formatting. Values are parsed as TOML when possible, otherwise treated as
/// strings. The whole file is validated once before the atomic write, so a
/// multi-field update cannot leave a partially valid configuration.
pub fn set_config_values(path: &Path, values: &[(&str, &str)]) -> Result<()> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("invalid TOML in {}", path.display()))?;

    for (dotted_key, raw_value) in values {
        let value = parse_toml_value(raw_value)?;
        let parts: Vec<&str> = dotted_key.split('.').filter(|p| !p.is_empty()).collect();
        if parts.is_empty() {
            bail!("configuration key must not be empty");
        }
        let mut table = doc.as_table_mut();
        for part in &parts[..parts.len() - 1] {
            if !table.contains_key(part) {
                table.insert(part, toml_edit::Item::Table(toml_edit::Table::new()));
            }
            table = table
                .get_mut(part)
                .and_then(|item| item.as_table_mut())
                .with_context(|| format!("'{part}' in '{dotted_key}' is not a table"))?;
        }
        let leaf = parts[parts.len() - 1];
        match table.get_mut(leaf).and_then(|item| item.as_value_mut()) {
            Some(existing) => {
                // Keep the key and its comment decoration, replace only the value.
                *existing = value;
            }
            None => {
                table.insert(leaf, toml_edit::Item::Value(value));
            }
        }
    }

    let updated = doc.to_string();
    Config::from_toml(&updated).context("refusing to write invalid configuration after update")?;
    atomic_write_preserving_owner(path, updated.as_bytes(), 0o640)
        .with_context(|| format!("cannot update {}", path.display()))?;
    Ok(())
}

/// Update one dotted key while preserving comments and formatting.
/// Values are parsed as TOML when possible, otherwise treated as a string.
pub fn set_config_value(path: &Path, dotted_key: &str, raw_value: &str) -> Result<()> {
    set_config_values(path, &[(dotted_key, raw_value)])
}

fn parse_toml_value(raw: &str) -> Result<toml_edit::Value> {
    let trimmed = raw.trim();
    let value = if trimmed.is_empty() {
        toml::Value::String(String::new())
    } else {
        match toml::from_str::<toml::Value>(&format!("value = {trimmed}")) {
            Ok(toml::Value::Table(mut t)) => t
                .remove("value")
                .unwrap_or_else(|| toml::Value::String(trimmed.to_string())),
            _ => toml::Value::String(raw.to_string()),
        }
    };
    let serialized = match &value {
        toml::Value::String(s) => toml::Value::String(s.clone()).to_string(),
        other => other.to_string(),
    };
    let doc: toml_edit::DocumentMut = format!("value = {serialized}")
        .parse()
        .context("cannot convert value to TOML")?;
    doc["value"]
        .as_value()
        .cloned()
        .context("cannot convert value to TOML")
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
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(mode)
            .open(&tmp)
            .with_context(|| format!("cannot create {}", tmp.display()))?;
        file.write_all(data)?;
        file.flush()?;
        file.sync_all().ok();
    }
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).ok();
    fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

fn atomic_write_preserving_owner(path: &Path, data: &[u8], mode: u32) -> Result<()> {
    let existing = fs::metadata(path).ok();
    atomic_write(path, data, mode)?;
    if let Some(meta) = existing {
        let uid = nix::unistd::Uid::from_raw(meta.uid());
        let gid = nix::unistd::Gid::from_raw(meta.gid());
        let _ = nix::unistd::chown(path, Some(uid), Some(gid));
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    Ok(())
}

/// Ensure data directories exist with restrictive permissions.
pub fn ensure_dirs(cfg: &Config) -> Result<()> {
    for dir in [
        cfg.data_dir().to_path_buf(),
        cfg.samples_dir(),
        cfg.summaries_dir(),
        cfg.reports_dir(),
        cfg.logs_dir(),
    ] {
        fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create directory {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // create_dir_all honours umask (often 022 -> 0755); reports contain
            // host metrics and must not be listable by other local users.
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
    }
    if let Some(parent) = cfg.logging.file.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create log directory {}", parent.display()))?;
        // Never chmod a shared system directory such as /var/log; only the
        // data directories owned by Argus are tightened.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn keys(value: &toml::Value, prefix: &str, out: &mut BTreeSet<String>) {
        if let toml::Value::Table(table) = value {
            for (k, v) in table {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                out.insert(next.clone());
                keys(v, &next, out);
            }
        }
    }

    #[test]
    fn both_templates_parse_and_have_identical_keys() {
        let en = Config::from_toml(TEMPLATE_EN).expect("en template");
        let zh = Config::from_toml(TEMPLATE_ZH).expect("zh template");
        assert!(en.general.language.is_none());
        assert!(zh.general.language.is_none());
        assert_eq!(en.delivery.mode, Some(DeliveryMode::Full));
        assert_eq!(zh.delivery.mode, Some(DeliveryMode::Full));
        assert_eq!(en.delivery.auto_max_html_kb, 90);
        assert_eq!(en.storage.summary_retention_days, 400);
        assert!(en.storage.auto_summary_retention);
        assert!(!en.uplink.enabled);
        assert!(!en.uplink.alert_enabled);
        assert!(TEMPLATE_EN.contains("Configuration file"));
        assert!(TEMPLATE_ZH.contains("配置文件"));
        assert!(!en.email.enabled);
        let mut en_keys = BTreeSet::new();
        let mut zh_keys = BTreeSet::new();
        keys(&toml::from_str(TEMPLATE_EN).unwrap(), "", &mut en_keys);
        keys(&toml::from_str(TEMPLATE_ZH).unwrap(), "", &mut zh_keys);
        assert_eq!(en_keys, zh_keys);
    }

    #[test]
    fn template_comments_are_present() {
        for template in [TEMPLATE_EN, TEMPLATE_ZH] {
            assert!(
                template
                    .lines()
                    .filter(|l| l.trim_start().starts_with('#'))
                    .count()
                    > 80
            );
            assert!(template.contains("sample_interval_secs"));
            assert!(template.contains("smtp_password"));
            assert!(template.contains("max_size_mb"));
        }
    }

    #[test]
    fn simplified_chinese_locales_map_to_chinese() {
        for locale in ["zh_CN.UTF-8", "zh-CN", "zh_Hans_CN.UTF-8", "zh_SG.utf8"] {
            assert_eq!(language_from_locale(locale), Language::Zh, "{locale}");
        }
        for locale in [
            "en_US.UTF-8",
            "zh_TW.UTF-8",
            "zh_HK",
            "zh_Hant_TW",
            "C",
            "POSIX",
            "de_DE.UTF-8",
            "",
        ] {
            assert_eq!(language_from_locale(locale), Language::En, "{locale}");
        }
    }

    #[test]
    fn configured_language_wins_over_locale() {
        let mut cfg = Config::default();
        assert_eq!(cfg.language_source(), "system");
        cfg.general.language = Some(Language::Zh);
        assert_eq!(cfg.language(), Language::Zh);
        assert_eq!(cfg.language_source(), "config");
    }

    #[test]
    fn sample_sync_defaults_parse_and_validate() {
        let cfg = Config::default();
        assert_eq!(cfg.storage.sample_sync, SampleSync::Batch);
        assert_eq!(cfg.storage.sample_sync_secs, 300);
        assert_eq!(cfg.storage.sample_sync.as_str(), "batch");

        let parsed =
            Config::from_toml("[storage]\nsample_sync = \"always\"\nsample_sync_secs = 30\n")
                .expect("parse sync policy");
        assert_eq!(parsed.storage.sample_sync, SampleSync::Always);
        assert_eq!(parsed.storage.sample_sync_secs, 30);

        let mut invalid = Config::default();
        invalid.storage.sample_sync_secs = 1;
        assert!(invalid.validate().is_err());
        invalid.storage.sample_sync_secs = 3601;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn uplink_defaults_and_threshold_validation() {
        let cfg = Config::default();
        assert!(!cfg.uplink.enabled);
        assert!(!cfg.uplink.alert_enabled);
        assert_eq!(cfg.uplink.quota_bytes(), 0);
        assert_eq!(cfg.uplink.sorted_thresholds(), vec![60, 80, 90, 100]);

        let parsed = Config::from_toml(
            "[uplink]\nfree_quota_gb = 20.0\nwarning_thresholds = [80, 60, 80]\n",
        )
        .expect("uplink config");
        assert_eq!(parsed.uplink.quota_bytes(), 20_000_000_000);
        assert_eq!(parsed.uplink.sorted_thresholds(), vec![60, 80]);

        let mut invalid = Config::default();
        invalid.uplink.warning_thresholds = vec![0];
        assert!(invalid.validate().is_err());
        invalid.uplink.warning_thresholds = vec![101];
        assert!(invalid.validate().is_err());
        invalid.uplink.warning_thresholds = vec![60];
        invalid.uplink.free_quota_gb = -1.0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn auto_delivery_is_valid_without_kodo_credentials() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Auto);
        cfg.delivery.auto_max_html_kb = 90;
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Auto);
        assert_eq!(cfg.delivery_mode().as_str(), "auto");
        assert!(cfg.validate().is_ok());

        cfg.delivery.auto_max_html_kb = 8;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn summary_retention_covers_enabled_reports() {
        let mut cfg = Config::default();
        assert_eq!(cfg.storage.summary_retention_days, 400);
        assert_eq!(cfg.required_summary_days(), 70); // monthly is on by default
        assert_eq!(cfg.effective_summary_retention_days(), 400);

        cfg.storage.summary_retention_days = 60;
        assert_eq!(cfg.effective_summary_retention_days(), 70);

        cfg.reports.annual.enabled = true;
        assert_eq!(cfg.required_summary_days(), 400);
        assert_eq!(cfg.effective_summary_retention_days(), 400);

        cfg.storage.auto_summary_retention = false;
        assert_eq!(cfg.effective_summary_retention_days(), 60);
    }

    #[test]
    fn delivery_mode_defaults_and_legacy_mapping() {
        let mut cfg = Config::default();
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Full);

        cfg.kodo.enabled = true;
        cfg.email.link_only_with_kodo = true;
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Link);

        cfg.email.link_only_with_kodo = false;
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Both);

        cfg.delivery.mode = Some(DeliveryMode::Full);
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Full);
    }

    #[test]
    fn delivery_mode_requires_kodo_fields_for_link_and_both() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Link);
        assert!(cfg.validate().is_err());

        cfg.kodo.access_key = "AK".into();
        cfg.kodo.secret_key = "SK".into();
        cfg.kodo.bucket = "bucket".into();
        cfg.kodo.domain = "https://cdn.example.com".into();
        assert!(cfg.validate().is_ok());

        cfg.delivery.mode = Some(DeliveryMode::Both);
        assert!(cfg.validate().is_ok());

        cfg.delivery.mode = Some(DeliveryMode::Full);
        cfg.kodo.access_key.clear();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn rejects_unknown_keys() {
        let mut text = TEMPLATE_EN.to_string();
        text.push_str("\n[unknown]\nfoo = 1\n");
        assert!(Config::from_toml(&text).is_err());
    }

    #[test]
    fn validates_bad_values() {
        let mut cfg = Config::default();
        cfg.storage.sample_interval_secs = 1;
        assert!(cfg.validate().is_err());
        cfg.storage.sample_interval_secs = 10;
        cfg.alerts.cpu_warn_pct = 99.0;
        cfg.alerts.cpu_critical_pct = 90.0;
        assert!(cfg.validate().is_err());
        cfg.alerts.cpu_warn_pct = 85.0;
        cfg.alerts.cpu_critical_pct = 95.0;
        cfg.email.enabled = true;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn email_validation_works() {
        let mut cfg = Config::default();
        cfg.email.enabled = true;
        cfg.email.smtp_host = "smtp.example.com".into();
        cfg.email.from = "argus@example.com".into();
        cfg.email.recipients = vec!["ops@example.com".into()];
        assert!(cfg.validate().is_ok());
        cfg.email.recipients = vec!["not-an-address".into()];
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn config_set_preserves_comments_and_updates_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("argus.conf");
        init_config(&path, Language::En, false).unwrap();
        set_config_value(&path, "email.smtp_host", "smtp.qq.com").unwrap();
        set_config_value(
            &path,
            "email.recipients",
            "[\"a@example.com\", \"b@example.com\"]",
        )
        .unwrap();
        set_config_value(&path, "email.from", "argus@example.com").unwrap();
        set_config_value(&path, "email.enabled", "true").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# SMTP server hostname"));
        let cfg = Config::from_toml(&text).unwrap();
        assert_eq!(cfg.email.smtp_host, "smtp.qq.com");
        assert_eq!(cfg.email.recipients.len(), 2);
        assert!(cfg.email.enabled);
    }

    #[test]
    fn config_set_refuses_invalid_result() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("argus.conf");
        init_config(&path, Language::En, false).unwrap();
        assert!(set_config_value(&path, "storage.sample_interval_secs", "1").is_err());
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.storage.sample_interval_secs, 10);
    }

    #[test]
    fn secure_url_policy() {
        assert!(is_secure_url("https://cdn.example.com/reports"));
        assert!(is_secure_url("http://localhost:8080/report"));
        assert!(is_secure_url("http://127.0.0.1:8080/report"));
        assert!(is_secure_url("http://[::1]:8080/report"));
        assert!(!is_secure_url("http://cdn.example.com/report"));
        assert!(!is_secure_url("ftp://cdn.example.com/report"));
        assert!(!is_secure_url("cdn.example.com/report"));
    }

    #[test]
    fn init_config_uses_detected_timezone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("argus.conf");
        init_config(&path, Language::En, false).unwrap();
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.general.timezone, detect_timezone());
    }

    #[cfg(unix)]
    #[test]
    fn world_readable_config_is_rejected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("argus.conf");
        fs::write(&path, TEMPLATE_EN).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Config::load(&path).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(Config::load(&path).is_ok());
    }

    #[test]
    fn language_parse() {
        assert_eq!(Language::parse("zh-CN").unwrap(), Language::Zh);
        assert_eq!(Language::parse("EN").unwrap(), Language::En);
        assert!(Language::parse("fr").is_err());
    }

    #[test]
    fn bandwidth_caps_convert_mbps_to_bytes() {
        let cfg = NetworkConfig {
            public_uplink_mbps: 8.0,
            ..Default::default()
        };
        assert_eq!(cfg.public_cap_up_bps(), Some(1_000_000.0));
        let cfg = NetworkConfig::default();
        assert_eq!(cfg.public_cap_up_bps(), None);
    }
}
