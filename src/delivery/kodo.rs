//! Qiniu Kodo upload using the form upload API.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha1::Sha1;

use crate::config::Config;
use crate::report::aggregate::ReportData;
use crate::util::sanitize_key_segment;

type HmacSha1 = Hmac<Sha1>;

fn urlsafe_b64(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE.encode(data)
}

/// Build the upload token:
/// `access_key:urlsafe_base64(hmac_sha1(secret, policy)):urlsafe_base64(policy)`.
pub fn upload_token(
    access_key: &str,
    secret_key: &str,
    bucket: &str,
    key: &str,
    deadline: u64,
) -> String {
    let policy = serde_json::json!({
        "scope": format!("{bucket}:{key}"),
        "deadline": deadline,
    });
    let encoded_policy = urlsafe_b64(policy.to_string().as_bytes());
    let mut mac = HmacSha1::new_from_slice(secret_key.as_bytes()).expect("HMAC accepts any key");
    mac.update(encoded_policy.as_bytes());
    let signature = mac.finalize().into_bytes();
    format!("{access_key}:{}:{encoded_policy}", urlsafe_b64(&signature))
}

/// Deterministic object key for a report.
pub fn object_key(cfg: &Config, data: &ReportData) -> String {
    // Sanitize every configured prefix segment, not just trim slashes: a
    // crafted prefix could otherwise inject quotes/CRLF into the key and into
    // the multipart Content-Disposition filename.
    let raw_prefix = cfg.kodo.key_prefix.trim().trim_matches('/');
    let prefix = if raw_prefix.is_empty() {
        String::new()
    } else {
        raw_prefix
            .split('/')
            .filter(|seg| !seg.is_empty())
            .map(sanitize_key_segment)
            .collect::<Vec<_>>()
            .join("/")
    };
    let host = sanitize_key_segment(&data.hostname);
    let kind = data.kind.config_name();
    let period = sanitize_key_segment(&data.period.key);
    if prefix.is_empty() {
        format!("{host}/{kind}/{period}.html")
    } else {
        format!("{prefix}/{host}/{kind}/{period}.html")
    }
}

/// Public URL for an uploaded object, with a cache-busting version.
pub fn public_url(cfg: &Config, key: &str, version: i64) -> String {
    let base = cfg.kodo.domain.trim_end_matches('/');
    format!("{base}/{key}?v={version}")
}

fn boundary() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("----ArgusBoundary{:x}{:x}", std::process::id(), nanos)
}

fn multipart_body(boundary: &str, token: &str, key: &str, filename: &str, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(data.len() + 1024);
    let mut field = |name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
        );
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    };
    field("token", token);
    field("key", key);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: text/html; charset=utf-8\r\n\r\n");
    body.extend_from_slice(data);
    body.extend_from_slice(b"\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

/// Upload an HTML report and return its public URL.
pub fn upload(cfg: &Config, key: &str, html: &[u8], version: i64) -> Result<String> {
    if !cfg.delivery_mode().uses_kodo() {
        bail!("Kodo upload is not enabled by the current delivery mode");
    }
    let host = cfg.kodo.upload_host.trim();
    if host.is_empty() {
        bail!("kodo.upload_host is empty");
    }
    let deadline = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        + 3600;
    let token = upload_token(
        &cfg.kodo.access_key,
        &cfg.kodo.secret_key,
        &cfg.kodo.bucket,
        key,
        deadline,
    );
    let boundary = boundary();
    let filename = key.rsplit('/').next().unwrap_or("report.html");
    let body = multipart_body(&boundary, &token, key, filename, html);

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(cfg.kodo.timeout_secs.max(5))))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut response = agent
        .post(host)
        .content_type(format!("multipart/form-data; boundary={boundary}"))
        .send(body.as_slice())
        .with_context(|| format!("Qiniu upload request to {host} failed"))?;
    let status = response.status().as_u16();
    let text = response.body_mut().read_to_string().unwrap_or_default();
    if !(200..300).contains(&status) {
        bail!("Qiniu upload failed with HTTP {status}: {text}");
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("invalid Qiniu response: {text}"))?;
    if parsed.get("key").and_then(|v| v.as_str()).is_none() {
        bail!("Qiniu response did not contain an object key: {text}");
    }
    let url = public_url(cfg, key, version);
    tracing::info!(key = %key, bytes = html.len(), status, "report uploaded to Qiniu Kodo");
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{DeliveryMode, Language};
    use crate::report::aggregate::Timeline;
    use crate::report::{Period, ReportKind};
    use chrono::NaiveDate;

    fn cfg() -> Config {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Link);
        cfg.kodo.access_key = "AK".into();
        cfg.kodo.secret_key = "SK".into();
        cfg.kodo.bucket = "bucket".into();
        cfg.kodo.domain = "https://cdn.example.com".into();
        cfg.kodo.key_prefix = "argus/reports/".into();
        cfg
    }

    fn data() -> ReportData {
        let cfg = Config::default();
        let tz = cfg.tz().unwrap();
        ReportData {
            kind: ReportKind::Daily,
            period: Period {
                kind: ReportKind::Daily,
                key: "2026-12-01".into(),
                start: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                end: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(),
                label: "Dec 1".into(),
                window: None,
            },
            hostname: "web 01".into(),
            distro: String::new(),
            kernel: String::new(),
            cpu_model: String::new(),
            cores: 1,
            mem_total_bytes: 1,
            timezone: "UTC".into(),
            generated_at: chrono::Utc::now().with_timezone(&tz),
            language: Language::En,
            timeline: Timeline::default(),
            expected_days: 1,
            data_days: 0,
            coverage_pct: 0.0,
            downtime_secs: 0,
            total_samples: 0,
            cpu: Default::default(),
            cpu_breakdown: Default::default(),
            mem: Default::default(),
            swap: Default::default(),
            load: Default::default(),
            mounts: vec![],
            disks: vec![],
            nets: vec![],
            public: Default::default(),
            private: Default::default(),
            tcp: None,
            procs: None,
            temp: None,
            alerts: Default::default(),
            peaks: Default::default(),
            core_peak: 0.0,
            core_peak_index: 0,
            daily: vec![],
            pressure: None,
            mem_detail: Default::default(),
            uplink: None,
        }
    }

    #[test]
    fn token_has_expected_shape() {
        let token = upload_token("AK", "SK", "bucket", "key", 1_800_000_000);
        let parts: Vec<&str> = token.split(':').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "AK");
        assert!(!parts[1].is_empty());
        let policy = base64::engine::general_purpose::URL_SAFE
            .decode(parts[2])
            .unwrap();
        let policy: serde_json::Value = serde_json::from_slice(&policy).unwrap();
        assert_eq!(policy["scope"], "bucket:key");
        assert_eq!(policy["deadline"], 1_800_000_000u64);
    }

    #[test]
    fn object_key_is_deterministic_and_sanitized() {
        let cfg = cfg();
        let data = data();
        let key = object_key(&cfg, &data);
        assert_eq!(key, "argus/reports/web_01/daily/2026-12-01.html");
        assert_eq!(
            public_url(&cfg, &key, 123),
            "https://cdn.example.com/argus/reports/web_01/daily/2026-12-01.html?v=123"
        );
    }

    #[test]
    fn multipart_contains_fields_and_payload() {
        let body = multipart_body("BOUND", "TOKEN", "key.html", "key.html", b"<html>x</html>");
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("name=\"token\""));
        assert!(text.contains("TOKEN"));
        assert!(text.contains("name=\"key\""));
        assert!(text.contains("name=\"file\""));
        assert!(text.contains("<html>x</html>"));
        assert!(text.ends_with("--BOUND--\r\n"));
    }
}
