//! Report delivery: SMTP email and Qiniu Kodo object storage.

pub mod email;
pub mod kodo;

use crate::config::{Config, DeliveryMode};
use crate::report::aggregate::ReportData;
use crate::report::charts::Chart;
use crate::report::html::{cid_for, render, render_link, render_text, Embed};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoPlan {
    FullEmail,
    LinkPreview,
    FullEmailWithAttachment,
}

/// Decide auto delivery before attempting an upload.
pub fn auto_plan(html_bytes: usize, max_html_kb: u64, kodo_ready: bool) -> AutoPlan {
    if html_bytes <= max_html_kb.saturating_mul(1024) as usize {
        AutoPlan::FullEmail
    } else if kodo_ready {
        AutoPlan::LinkPreview
    } else {
        AutoPlan::FullEmailWithAttachment
    }
}

/// Build email content for a report. Link mode uses a compact preview when the
/// upload succeeded; every other case sends the full HTML.
pub struct PreparedEmail {
    pub subject: String,
    pub html: String,
    pub text: String,
    pub images: Vec<email::InlineImage>,
}

pub fn prepare_email(
    cfg: &Config,
    data: &ReportData,
    charts: &[Chart],
    hosted_url: Option<&str>,
) -> PreparedEmail {
    let prefix = cfg.email.subject_prefix.trim();
    let subject = if prefix.is_empty() {
        format!(
            "{} {} · {}",
            data.hostname,
            data.kind.label(data.language),
            data.period.label
        )
    } else {
        format!(
            "{} {} {} · {}",
            prefix,
            data.hostname,
            data.kind.label(data.language),
            data.period.label
        )
    };
    let text = render_text(data, cfg);
    if cfg.delivery_mode() == DeliveryMode::Link
        || (cfg.delivery_mode() == DeliveryMode::Auto && hosted_url.is_some())
    {
        if let Some(url) = hosted_url {
            return PreparedEmail {
                subject,
                html: render_link(data, url, cfg),
                text: format!("{text}\n{url}\n"),
                images: Vec::new(),
            };
        }
    }
    let html = render(data, charts, Embed::Cid, cfg);
    let images = charts
        .iter()
        .map(|chart| email::InlineImage {
            cid: cid_for(chart.key),
            filename: format!("{}.png", chart.key),
            data: chart.png.clone(),
        })
        .collect();
    PreparedEmail {
        subject,
        html,
        text,
        images,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Language;
    use crate::report::aggregate::Timeline;
    use crate::report::{Period, ReportKind};
    use chrono::NaiveDate;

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
            hostname: "host".into(),
            distro: "Debian".into(),
            kernel: "6.1".into(),
            cpu_model: "CPU".into(),
            cores: 2,
            mem_total_bytes: 1000,
            timezone: "UTC".into(),
            generated_at: chrono::Utc::now().with_timezone(&tz),
            language: Language::En,
            timeline: Timeline::default(),
            expected_days: 1,
            data_days: 1,
            coverage_pct: 100.0,
            downtime_secs: 0,
            total_samples: 10,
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
    fn link_mode_uses_preview_without_images() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Link);
        let prepared = prepare_email(&cfg, &data(), &[], Some("https://example.com/r.html"));
        assert!(prepared.html.contains("https://example.com/r.html"));
        assert!(prepared.images.is_empty());
        assert!(prepared.subject.contains("host"));
    }

    #[test]
    fn link_mode_without_url_falls_back_to_full_email() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Link);
        let chart = Chart {
            key: "cpu",
            title: "CPU".into(),
            png: vec![1, 2, 3],
            px_width: 960,
        };
        let prepared = prepare_email(&cfg, &data(), &[chart], None);
        assert!(prepared.html.contains("cid:argus-cpu"));
        assert_eq!(prepared.images.len(), 1);
    }

    #[test]
    fn both_mode_uploads_but_sends_full_email() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Both);
        let chart = Chart {
            key: "cpu",
            title: "CPU".into(),
            png: vec![1, 2, 3],
            px_width: 960,
        };
        let prepared = prepare_email(&cfg, &data(), &[chart], Some("https://example.com/r.html"));
        assert!(prepared.html.contains("cid:argus-cpu"));
        assert!(!prepared.html.contains("https://example.com/r.html"));
        assert_eq!(prepared.images.len(), 1);
    }

    #[test]
    fn auto_plan_uses_size_and_kodo_availability() {
        assert_eq!(auto_plan(90 * 1024, 90, true), AutoPlan::FullEmail);
        assert_eq!(auto_plan(91 * 1024, 90, true), AutoPlan::LinkPreview);
        assert_eq!(
            auto_plan(91 * 1024, 90, false),
            AutoPlan::FullEmailWithAttachment
        );
    }

    #[test]
    fn auto_mode_with_url_sends_preview() {
        let mut cfg = Config::default();
        cfg.delivery.mode = Some(DeliveryMode::Auto);
        let prepared = prepare_email(&cfg, &data(), &[], Some("https://example.com/r.html"));
        assert!(prepared.html.contains("https://example.com/r.html"));
    }

    #[test]
    fn full_mode_never_uses_a_link() {
        let cfg = Config::default();
        assert_eq!(cfg.delivery_mode(), DeliveryMode::Full);
        let prepared = prepare_email(&cfg, &data(), &[], Some("https://example.com/r.html"));
        assert!(!prepared.html.contains("https://example.com/r.html"));
    }
}
