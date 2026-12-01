//! Report delivery: SMTP email and Qiniu Kodo object storage.

pub mod email;
pub mod kodo;

use crate::config::Config;
use crate::report::aggregate::ReportData;
use crate::report::charts::Chart;
use crate::report::html::{cid_for, render, render_link, render_text, Embed};

/// Build email content for a report. When Kodo is enabled and the upload
/// succeeded, the default is a short link-only email.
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
    if let Some(url) = hosted_url {
        if cfg.email.link_only_with_kodo {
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
            days: vec![],
            daily_points: vec![],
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
            hourly: vec![],
        }
    }

    #[test]
    fn link_only_email_has_no_images() {
        let cfg = Config::default();
        let prepared = prepare_email(&cfg, &data(), &[], Some("https://example.com/r.html"));
        assert!(prepared.html.contains("https://example.com/r.html"));
        assert!(prepared.images.is_empty());
        assert!(prepared.subject.contains("host"));
    }

    #[test]
    fn full_email_embeds_images() {
        let mut cfg = Config::default();
        cfg.email.link_only_with_kodo = false;
        let chart = Chart {
            key: "cpu",
            title: "CPU".into(),
            png: vec![1, 2, 3],
        };
        let prepared = prepare_email(&cfg, &data(), &[chart], Some("https://example.com"));
        assert!(prepared.html.contains("cid:argus-cpu"));
        assert_eq!(prepared.images.len(), 1);
        assert_eq!(prepared.images[0].cid, "argus-cpu");
    }
}
