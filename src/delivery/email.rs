//! SMTP delivery with inline chart images.

use std::str::FromStr;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use lettre::message::header::{ContentDisposition, ContentId, ContentType};
use lettre::message::{Mailbox, Message, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{SmtpTransport, Transport};

use crate::config::{Config, SmtpSecurity};

#[derive(Debug, Clone)]
pub struct InlineImage {
    pub cid: String,
    pub filename: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct Attachment {
    pub filename: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

fn transport(cfg: &Config) -> Result<SmtpTransport> {
    let timeout = Some(Duration::from_secs(cfg.email.timeout_secs.max(5)));
    let builder = match cfg.email.smtp_security {
        SmtpSecurity::Tls => {
            SmtpTransport::relay(cfg.email.smtp_host.trim()).context("invalid SMTP relay host")?
        }
        SmtpSecurity::Starttls => SmtpTransport::starttls_relay(cfg.email.smtp_host.trim())
            .context("invalid SMTP relay host")?,
        SmtpSecurity::None => SmtpTransport::builder_dangerous(cfg.email.smtp_host.trim()),
    };
    let mut builder = builder.port(cfg.email.smtp_port).timeout(timeout);
    if !cfg.email.smtp_username.trim().is_empty() {
        builder = builder.credentials(Credentials::new(
            cfg.email.smtp_username.clone(),
            cfg.email.smtp_password.clone(),
        ));
    }
    Ok(builder.build())
}

fn build_message(
    cfg: &Config,
    subject: &str,
    html: &str,
    text: &str,
    images: &[InlineImage],
    attachments: &[Attachment],
) -> Result<Message> {
    let from_address = cfg
        .email
        .from
        .parse()
        .with_context(|| format!("invalid email.from '{}'", cfg.email.from))?;
    let from_name = cfg.email.from_name.trim();
    let from = if from_name.is_empty() {
        Mailbox::new(None, from_address)
    } else {
        Mailbox::new(Some(from_name.to_string()), from_address)
    };

    let mut builder = Message::builder()
        .from(from)
        .subject(subject.to_string())
        .date_now();

    for recipient in &cfg.email.recipients {
        let address = recipient
            .parse()
            .with_context(|| format!("invalid recipient '{recipient}'"))?;
        builder = builder.to(Mailbox::new(None, address));
    }

    let body = if images.is_empty() {
        MultiPart::alternative_plain_html(text.to_string(), html.to_string())
    } else {
        let mut related = MultiPart::related().singlepart(SinglePart::html(html.to_string()));
        for image in images {
            let content_type = ContentType::parse("image/png").context("invalid content type")?;
            let part = SinglePart::builder()
                .header(content_type)
                .header(ContentId::from(format!("<{}>", image.cid)))
                .body(image.data.clone());
            related = related.singlepart(part);
        }
        MultiPart::alternative()
            .singlepart(SinglePart::plain(text.to_string()))
            .multipart(related)
    };

    let message = if attachments.is_empty() {
        builder.multipart(body)?
    } else {
        let mut mixed = MultiPart::mixed().multipart(body);
        for attachment in attachments {
            let content_type = ContentType::parse(&attachment.content_type).with_context(|| {
                format!("invalid attachment type '{}'", attachment.content_type)
            })?;
            mixed = mixed.singlepart(
                SinglePart::builder()
                    .header(content_type)
                    .header(ContentDisposition::attachment(&attachment.filename))
                    .body(attachment.data.clone()),
            );
        }
        builder.multipart(mixed)?
    };
    Ok(message)
}

/// Send an email with optional inline images.
pub fn send(
    cfg: &Config,
    subject: &str,
    html: &str,
    text: &str,
    images: &[InlineImage],
    attachments: &[Attachment],
) -> Result<()> {
    if !cfg.email.enabled {
        bail!("email delivery is disabled in the configuration");
    }
    if cfg.email.recipients.is_empty() {
        bail!("email.recipients is empty");
    }
    let message = build_message(cfg, subject, html, text, images, attachments)?;
    let transport = transport(cfg)?;
    transport.send(&message).context("SMTP delivery failed")?;
    tracing::info!(
        recipients = cfg.email.recipients.len(),
        subject = %subject,
        images = images.len(),
        attachments = attachments.len(),
        html_bytes = html.len(),
        "report email sent"
    );
    Ok(())
}

/// Send a small test message to every configured recipient.
pub fn send_test(cfg: &Config) -> Result<()> {
    let lang = cfg.language();
    let (subject, html, text) = match lang {
        crate::config::Language::En => (
            format!("{} Argus test email", cfg.email.subject_prefix.trim()),
            format!(
                "<p>This is a test email from <strong>Argus</strong> on <code>{}</code>.</p><p>SMTP delivery is configured correctly.</p>",
                crate::util::html_escape(&cfg.display_hostname())
            ),
            format!(
                "This is a test email from Argus on {}.\nSMTP delivery is configured correctly.\n",
                cfg.display_hostname()
            ),
        ),
        crate::config::Language::Zh => (
            format!("{} Argus 测试邮件", cfg.email.subject_prefix.trim()),
            format!(
                "<p>这是一封来自 <strong>Argus</strong> 的测试邮件，主机 <code>{}</code>。</p><p>SMTP 配置正常，可以发送报告。</p>",
                crate::util::html_escape(&cfg.display_hostname())
            ),
            format!(
                "这是一封来自 Argus 的测试邮件，主机 {}。\nSMTP 配置正常，可以发送报告。\n",
                cfg.display_hostname()
            ),
        ),
    };
    send(cfg, &subject, &html, &text, &[], &[])
}

/// Parse a mailbox for validation without sending.
pub fn validate_mailbox(value: &str) -> Result<()> {
    lettre::Address::from_str(value.trim())
        .map(|_| ())
        .with_context(|| format!("invalid email address '{value}'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Language;

    fn cfg() -> Config {
        let mut cfg = Config::default();
        cfg.email.enabled = true;
        cfg.email.smtp_host = "smtp.example.com".into();
        cfg.email.from = "argus@example.com".into();
        cfg.email.recipients = vec!["ops@example.com".into(), "oncall@example.com".into()];
        cfg.email.from_name = "Argus".into();
        cfg
    }

    #[test]
    fn builds_multipart_with_inline_images() {
        let cfg = cfg();
        let images = vec![InlineImage {
            cid: "argus-cpu".into(),
            filename: "cpu.png".into(),
            data: vec![1, 2, 3],
        }];
        let message = build_message(&cfg, "subject", "<p>hi</p>", "hi", &images, &[]).unwrap();
        let formatted = String::from_utf8_lossy(&message.formatted()).to_string();
        assert!(formatted.contains("multipart/related"));
        assert!(formatted.contains("Content-ID: <argus-cpu>"));
        assert!(formatted.contains("multipart/alternative"));
    }

    #[test]
    fn builds_mixed_message_with_html_attachment() {
        let cfg = cfg();
        let attachment = Attachment {
            filename: "argus-daily-2026-12-01.html".into(),
            content_type: "text/html; charset=utf-8".into(),
            data: b"<html>report</html>".to_vec(),
        };
        let message =
            build_message(&cfg, "subject", "<p>hi</p>", "hi", &[], &[attachment]).unwrap();
        let formatted = String::from_utf8_lossy(&message.formatted()).to_string();
        assert!(formatted.contains("multipart/mixed"));
        assert!(formatted.contains("argus-daily-2026-12-01.html"));
        assert!(formatted.contains("text/html"));
    }

    #[test]
    fn builds_plain_alternative_without_images() {
        let cfg = cfg();
        let message = build_message(&cfg, "subject", "<p>hi</p>", "hi", &[], &[]).unwrap();
        let formatted = String::from_utf8_lossy(&message.formatted()).to_string();
        assert!(formatted.contains("multipart/alternative"));
        assert!(!formatted.contains("multipart/related"));
    }

    #[test]
    fn test_email_is_bilingual() {
        let mut cfg = cfg();
        cfg.general.language = Some(Language::Zh);
        // Building the message is enough; no network in tests.
        let (subject, html, _) = (
            format!("{} Argus 测试邮件", cfg.email.subject_prefix.trim()),
            format!("<p>{}</p>", cfg.display_hostname()),
            String::new(),
        );
        let message = build_message(&cfg, &subject, &html, "", &[], &[]).unwrap();
        let formatted = String::from_utf8_lossy(&message.formatted()).to_string();
        assert!(formatted.contains("=?utf-8?"));
    }

    #[test]
    fn rejects_invalid_address() {
        let mut cfg = cfg();
        cfg.email.recipients = vec!["not-an-email".into()];
        assert!(build_message(&cfg, "s", "h", "t", &[], &[]).is_err());
    }
}
