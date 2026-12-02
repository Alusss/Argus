//! Interactive first-run setup wizard.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use chrono_tz::Tz;

use crate::config::{
    detect_timezone, ensure_dirs, init_config, set_config_value, Config, Language, SmtpSecurity,
};

fn tr(lang: Language, en: &'static str, zh: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Zh => zh,
    }
}

fn format_number(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        value.to_string()
    }
}

struct Prompter {
    lang: Language,
    interactive: bool,
}

impl Prompter {
    fn line(&self, prompt: &str) -> Result<String> {
        print!("{prompt}");
        io::stdout().flush().ok();
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .context("cannot read from stdin")?;
        Ok(line.trim().to_string())
    }

    fn defaulted(&self, label: &str, default: &str) -> Result<String> {
        if !self.interactive {
            return Ok(default.to_string());
        }
        let prompt = if default.is_empty() {
            format!("{label}: ")
        } else {
            format!("{label} [{default}]: ")
        };
        let value = self.line(&prompt)?;
        if value.is_empty() {
            Ok(default.to_string())
        } else {
            Ok(value)
        }
    }

    fn required(&self, label: &str, default: &str) -> Result<String> {
        loop {
            let value = self.defaulted(label, default)?;
            if !value.trim().is_empty() {
                return Ok(value.trim().to_string());
            }
            if !self.interactive {
                bail!("{label} is required");
            }
            println!(
                "{}",
                tr(self.lang, "This value is required.", "该项不能为空。")
            );
        }
    }

    fn yes_no(&self, label: &str, default: bool) -> Result<bool> {
        if !self.interactive {
            return Ok(default);
        }
        let hint = if default {
            tr(self.lang, "[Y/n]", "[是/否]")
        } else {
            tr(self.lang, "[y/N]", "[是/否]")
        };
        loop {
            let value = self.line(&format!("{label} {hint}: "))?;
            if value.is_empty() {
                return Ok(default);
            }
            match value.to_ascii_lowercase().as_str() {
                "y" | "yes" | "是" => return Ok(true),
                "n" | "no" | "否" => return Ok(false),
                _ => println!(
                    "{}",
                    tr(self.lang, "Please answer yes or no.", "请输入是或否。")
                ),
            }
        }
    }

    fn number(&self, label: &str, default: f64, min: f64, max: f64) -> Result<f64> {
        if !self.interactive {
            return Ok(default);
        }
        loop {
            let value = self.defaulted(label, &format_number(default))?;
            match value.trim().parse::<f64>() {
                Ok(number) if number >= min && number <= max => return Ok(number),
                _ => println!(
                    "{}",
                    match self.lang {
                        Language::En => format!(
                            "Enter a number between {} and {}.",
                            format_number(min),
                            format_number(max)
                        ),
                        Language::Zh => format!(
                            "请输入 {} 到 {} 之间的数字。",
                            format_number(min),
                            format_number(max)
                        ),
                    }
                ),
            }
        }
    }

    fn integer(&self, label: &str, default: u64, min: u64, max: u64) -> Result<u64> {
        if !self.interactive {
            return Ok(default);
        }
        loop {
            let value = self.defaulted(label, &default.to_string())?;
            match value.trim().parse::<u64>() {
                Ok(number) if number >= min && number <= max => return Ok(number),
                _ => println!(
                    "{}",
                    match self.lang {
                        Language::En => format!("Enter a number between {min} and {max}."),
                        Language::Zh => format!("请输入 {min} 到 {max} 之间的数字。"),
                    }
                ),
            }
        }
    }

    /// Read a sensitive value without echoing it. Unlike `secret`, this keeps
    /// the existing value when the user presses Enter, so it can be used for
    /// fields that must be non-empty (e.g. the Kodo Access Key).
    fn secret_or_existing(&self, label: &str, existing: &str) -> Result<String> {
        let has_existing = !existing.is_empty();
        let entered = self.secret(label, has_existing)?;
        if entered.is_empty() {
            if !has_existing && self.interactive {
                println!(
                    "{}",
                    tr(self.lang, "This value is required.", "该项不能为空。")
                );
                return self.secret_or_existing(label, existing);
            }
            Ok(existing.to_string())
        } else {
            Ok(entered)
        }
    }

    fn secret(&self, label: &str, has_existing: bool) -> Result<String> {
        if !self.interactive {
            return Ok(String::new());
        }
        let prompt = if has_existing {
            format!(
                "{label} [{}]: ",
                tr(self.lang, "leave empty to keep current", "留空保持当前值")
            )
        } else {
            format!("{label}: ")
        };
        print!("{prompt}");
        io::stdout().flush().ok();
        let _guard = EchoGuard::disable()?;
        let mut line = String::new();
        io::stdin()
            .lock()
            .read_line(&mut line)
            .context("cannot read from stdin")?;
        drop(_guard);
        println!();
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    }
}

/// Restore terminal echo even if reading the password fails.
struct EchoGuard {
    original: Option<nix::sys::termios::Termios>,
}

impl EchoGuard {
    fn disable() -> Result<Self> {
        use nix::sys::termios::{tcgetattr, tcsetattr, LocalFlags, SetArg};
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return Ok(Self { original: None });
        }
        let original = tcgetattr(&stdin).context("cannot read terminal settings")?;
        let mut quiet = original.clone();
        quiet.local_flags.remove(LocalFlags::ECHO);
        tcsetattr(&stdin, SetArg::TCSANOW, &quiet).context("cannot disable terminal echo")?;
        Ok(Self {
            original: Some(original),
        })
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        use nix::sys::termios::{tcsetattr, SetArg};
        if let Some(original) = &self.original {
            let _ = tcsetattr(io::stdin(), SetArg::TCSANOW, original);
        }
    }
}

fn choose_language() -> Result<Language> {
    println!("Select language / 选择语言");
    println!("  1) English");
    println!("  2) 中文");
    loop {
        print!("[1/2]: ");
        io::stdout().flush().ok();
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        match line.trim() {
            "" | "1" | "en" => return Ok(Language::En),
            "2" | "zh" | "cn" => return Ok(Language::Zh),
            _ => println!("Please enter 1 or 2. / 请输入 1 或 2。"),
        }
    }
}

fn toml_string(value: &str) -> String {
    toml::Value::String(value.to_string()).to_string()
}

fn toml_array(values: &[String]) -> String {
    toml::Value::Array(
        values
            .iter()
            .map(|v| toml::Value::String(v.clone()))
            .collect(),
    )
    .to_string()
}

fn set(path: &Path, key: &str, value: &str) -> Result<()> {
    set_config_value(path, key, value).with_context(|| format!("cannot set {key}"))
}

fn set_string(path: &Path, key: &str, value: &str) -> Result<()> {
    set(path, key, &toml_string(value))
}

fn split_recipients(value: &str) -> Vec<String> {
    value
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn configure_email(p: &Prompter, path: &Path, cfg: &mut Config) -> Result<()> {
    let lang = p.lang;
    println!();
    println!("{}", tr(lang, "SMTP email settings", "SMTP 邮件设置"));
    println!(
        "{}",
        tr(
            lang,
            "The password is stored in /etc/argus.conf with mode 0640.",
            "密码将保存在 /etc/argus.conf 中，文件权限为 0640。"
        )
    );

    let host = p.required(
        tr(lang, "SMTP server", "SMTP 服务器"),
        if cfg.email.smtp_host.is_empty() {
            "smtp.example.com"
        } else {
            &cfg.email.smtp_host
        },
    )?;
    let port = p.integer(
        tr(lang, "SMTP port", "SMTP 端口"),
        cfg.email.smtp_port as u64,
        1,
        65535,
    )? as u16;
    let security_default = match cfg.email.smtp_security {
        SmtpSecurity::Tls => "tls",
        SmtpSecurity::Starttls => "starttls",
        SmtpSecurity::None => "none",
    };
    let security = loop {
        let value = p.defaulted(
            tr(
                lang,
                "Security (tls/starttls/none)",
                "加密方式（tls/starttls/none）",
            ),
            security_default,
        )?;
        match SmtpSecurity::parse(&value) {
            Ok(security) => break security,
            Err(_) => println!(
                "{}",
                tr(
                    lang,
                    "Invalid security mode. Use tls, starttls or none.",
                    "加密方式无效，请输入 tls、starttls 或 none。"
                )
            ),
        }
    };

    let username = p.defaulted(
        tr(lang, "SMTP username", "SMTP 用户名"),
        if cfg.email.smtp_username.is_empty() {
            ""
        } else {
            &cfg.email.smtp_username
        },
    )?;
    let has_password = !cfg.email.smtp_password.is_empty();
    let password = p.secret(tr(lang, "SMTP password", "SMTP 密码"), has_password)?;
    let from = p.required(
        tr(lang, "Sender address", "发件人地址"),
        if cfg.email.from.is_empty() {
            &username
        } else {
            &cfg.email.from
        },
    )?;
    let from_name = p.defaulted(
        tr(lang, "Sender name", "发件人名称"),
        if cfg.email.from_name.is_empty() {
            "Argus"
        } else {
            &cfg.email.from_name
        },
    )?;
    let recipients_default = cfg.email.recipients.join(", ");
    let recipients_raw = p.required(
        tr(lang, "Recipients (comma separated)", "收件人（用逗号分隔）"),
        &recipients_default,
    )?;
    let recipients = split_recipients(&recipients_raw);
    if recipients.is_empty() {
        bail!("at least one recipient is required");
    }
    let subject_prefix = p.defaulted(
        tr(lang, "Subject prefix", "邮件主题前缀"),
        if cfg.email.subject_prefix.is_empty() {
            "[Argus]"
        } else {
            &cfg.email.subject_prefix
        },
    )?;

    // Validate the complete staged configuration in memory before writing any
    // key to disk. Otherwise a bad `from`/recipient would be caught only by the
    // final Config::load, after earlier fields were already persisted, leaving
    // a half-written configuration.
    {
        let mut staged = cfg.clone();
        staged.email.enabled = true;
        staged.email.smtp_host = host.clone();
        staged.email.smtp_port = port;
        staged.email.smtp_security = security;
        staged.email.smtp_username = username.clone();
        if !password.is_empty() {
            staged.email.smtp_password = password.clone();
        }
        staged.email.from = from.clone();
        staged.email.from_name = from_name.clone();
        staged.email.recipients = recipients.clone();
        staged.email.subject_prefix = subject_prefix.clone();
        if let Err(err) = staged.validate() {
            let msg = match lang {
                Language::En => format!("Invalid email settings: {err}. Nothing was written."),
                Language::Zh => format!("邮件设置无效：{err}。未写入任何内容。"),
            };
            bail!("{msg}");
        }
    }

    set_string(path, "email.smtp_host", &host)?;
    set(path, "email.smtp_port", &port.to_string())?;
    set_string(
        path,
        "email.smtp_security",
        match security {
            SmtpSecurity::Tls => "tls",
            SmtpSecurity::Starttls => "starttls",
            SmtpSecurity::None => "none",
        },
    )?;
    set_string(path, "email.smtp_username", &username)?;
    if !password.is_empty() {
        set_string(path, "email.smtp_password", &password)?;
    }
    set_string(path, "email.from", &from)?;
    set_string(path, "email.from_name", &from_name)?;
    set(path, "email.recipients", &toml_array(&recipients))?;
    set_string(path, "email.subject_prefix", &subject_prefix)?;
    set(path, "email.enabled", "true")?;

    *cfg = Config::load(path)?;
    println!("{}", tr(lang, "Email settings saved.", "邮件设置已保存。"));

    if p.yes_no(
        tr(lang, "Send a test email now?", "现在发送一封测试邮件？"),
        true,
    )? {
        match crate::delivery::email::send_test(cfg) {
            Ok(()) => println!(
                "{}",
                tr(lang, "Test email sent successfully.", "测试邮件发送成功。")
            ),
            Err(err) => {
                eprintln!(
                    "{}: {err:#}",
                    tr(lang, "Test email failed", "测试邮件发送失败")
                );
                println!(
                    "{}",
                    tr(
                        lang,
                        "Check the SMTP settings in /etc/argus.conf, then run: argus test-email",
                        "请检查 /etc/argus.conf 中的 SMTP 配置，然后运行：argus test-email"
                    )
                );
            }
        }
    }
    Ok(())
}

fn configure_kodo(p: &Prompter, path: &Path, cfg: &mut Config) -> Result<()> {
    let lang = p.lang;
    println!();
    println!(
        "{}",
        tr(
            lang,
            "Qiniu Kodo (optional, uploads HTML reports and emails a link)",
            "七牛云 Kodo（可选，上传 HTML 报告并邮件发送链接）"
        )
    );
    // The Access Key is a credential: read it without terminal echo and never
    // display the stored value as a prompt default (it would leak into scrollback).
    let access_key =
        p.secret_or_existing(tr(lang, "Access Key", "Access Key"), &cfg.kodo.access_key)?;
    let has_secret = !cfg.kodo.secret_key.is_empty();
    let secret_key = p.secret(tr(lang, "Secret Key", "Secret Key"), has_secret)?;
    let bucket = p.required(tr(lang, "Bucket", "存储空间"), &cfg.kodo.bucket)?;
    let domain = p.required(
        tr(
            lang,
            "Public domain (https://...)",
            "公开访问域名（https://...）",
        ),
        &cfg.kodo.domain,
    )?;
    let upload_host = p.defaulted(
        tr(lang, "Upload endpoint", "上传地址"),
        if cfg.kodo.upload_host.is_empty() {
            "https://upload.qiniup.com"
        } else {
            &cfg.kodo.upload_host
        },
    )?;
    let key_prefix = p.defaulted(
        tr(lang, "Object key prefix", "对象键前缀"),
        if cfg.kodo.key_prefix.is_empty() {
            "argus/reports/"
        } else {
            &cfg.kodo.key_prefix
        },
    )?;

    set_string(path, "kodo.access_key", &access_key)?;
    if !secret_key.is_empty() {
        set_string(path, "kodo.secret_key", &secret_key)?;
    }
    set_string(path, "kodo.bucket", &bucket)?;
    set_string(path, "kodo.domain", &domain)?;
    set_string(path, "kodo.upload_host", &upload_host)?;
    set_string(path, "kodo.key_prefix", &key_prefix)?;
    set_string(path, "delivery.mode", "link")?;
    *cfg = Config::load(path)?;
    println!(
        "{}",
        tr(
            lang,
            "Qiniu Kodo settings saved.",
            "七牛云 Kodo 设置已保存。"
        )
    );
    Ok(())
}

/// Run the setup wizard. Creates the config when missing and updates values
/// in place (preserving comments) when it already exists.
pub fn run(
    config_path: &Path,
    language: Option<Language>,
    force: bool,
    non_interactive: bool,
) -> Result<()> {
    let interactive = !non_interactive && io::stdin().is_terminal();
    let language = match language {
        Some(lang) => lang,
        None if interactive => choose_language()?,
        None => Language::En,
    };
    let exists = config_path.exists();

    if exists && !force {
        let cfg = Config::load(config_path)?;
        if interactive {
            let p = Prompter {
                lang: language,
                interactive,
            };
            println!(
                "{} {}",
                tr(language, "Configuration found:", "已找到配置文件："),
                config_path.display()
            );
            if !p.yes_no(
                tr(
                    language,
                    "Update it in place (comments and custom values are kept)?",
                    "是否在原文件上更新（保留注释与自定义值）？",
                ),
                true,
            )? {
                println!(
                    "{}",
                    tr(
                        language,
                        "Nothing changed. Edit /etc/argus.conf manually.",
                        "未做修改。可手动编辑 /etc/argus.conf。"
                    )
                );
                return Ok(());
            }
            if cfg
                .general
                .language
                .is_some_and(|configured| configured != language)
            {
                println!(
                    "{}",
                    tr(
                        language,
                        "The file uses a different comment language. Regenerating would reset custom thresholds.",
                        "该文件使用另一种注释语言。重新生成会重置自定义阈值。"
                    )
                );
                if p.yes_no(
                    tr(
                        language,
                        "Regenerate the file from the template?",
                        "是否从模板重新生成配置文件？",
                    ),
                    false,
                )? {
                    init_config(config_path, language, true)?;
                }
            }
        }
    } else {
        init_config(config_path, language, force)?;
    }

    let mut cfg = Config::load(config_path)?;
    if !interactive {
        ensure_dirs(&cfg)?;
        println!(
            "{} {}",
            tr(language, "Configuration written to", "配置文件已写入"),
            config_path.display()
        );
        println!(
            "{}",
            tr(
                language,
                "Edit /etc/argus.conf to configure email and storage, then run: systemctl enable --now argus",
                "请编辑 /etc/argus.conf 配置邮件与存储，然后运行：systemctl enable --now argus"
            )
        );
        return Ok(());
    }

    let p = Prompter {
        lang: language,
        interactive,
    };

    println!();
    println!("{}", tr(language, "General settings", "常规设置"));
    let hostname_default = cfg.general.hostname.clone();
    let detected = cfg.display_hostname();
    let hostname_label = match language {
        Language::En => format!("Hostname (auto: {detected})"),
        Language::Zh => format!("主机名（自动：{detected}）"),
    };
    let hostname = p.defaulted(&hostname_label, &hostname_default)?;
    let timezone_default = if cfg.general.timezone.is_empty() {
        detect_timezone()
    } else {
        cfg.general.timezone.clone()
    };
    let timezone = loop {
        let value = p.required(tr(language, "Timezone", "时区"), &timezone_default)?;
        if value.parse::<Tz>().is_ok() {
            break value;
        }
        println!(
            "{}",
            tr(
                language,
                "Invalid timezone. Use an IANA name such as Asia/Shanghai.",
                "时区无效，请使用 IANA 名称，例如 Asia/Shanghai。"
            )
        );
    };

    println!();
    println!(
        "{}",
        tr(
            language,
            "Bandwidth caps in Mbps (0 = not configured)",
            "带宽上限，单位 Mbps（0 表示不配置）"
        )
    );
    let public_up = p.number(
        tr(language, "Public uplink Mbps", "公网上行 Mbps"),
        cfg.network.public_uplink_mbps,
        0.0,
        1_000_000.0,
    )?;
    let public_down = p.number(
        tr(language, "Public downlink Mbps", "公网下行 Mbps"),
        cfg.network.public_downlink_mbps,
        0.0,
        1_000_000.0,
    )?;
    let private_up = p.number(
        tr(language, "Private uplink Mbps", "内网上行 Mbps"),
        cfg.network.private_uplink_mbps,
        0.0,
        1_000_000.0,
    )?;
    let private_down = p.number(
        tr(language, "Private downlink Mbps", "内网下行 Mbps"),
        cfg.network.private_downlink_mbps,
        0.0,
        1_000_000.0,
    )?;

    set_string(config_path, "general.hostname", &hostname)?;
    set_string(config_path, "general.timezone", &timezone)?;
    set(
        config_path,
        "network.public_uplink_mbps",
        &format_number(public_up),
    )?;
    set(
        config_path,
        "network.public_downlink_mbps",
        &format_number(public_down),
    )?;
    set(
        config_path,
        "network.private_uplink_mbps",
        &format_number(private_up),
    )?;
    set(
        config_path,
        "network.private_downlink_mbps",
        &format_number(private_down),
    )?;
    cfg = Config::load(config_path)?;

    println!();
    if p.yes_no(
        tr(
            language,
            "Configure sender and recipient email now?",
            "现在配置发件人与收件人邮箱？",
        ),
        true,
    )? {
        configure_email(&p, config_path, &mut cfg)?;
    } else {
        println!(
            "{}",
            tr(
                language,
                "Email skipped. Later edit the [email] section in /etc/argus.conf and set enabled = true.",
                "已跳过邮件配置。之后请编辑 /etc/argus.conf 的 [email] 段，并将 enabled 设为 true。"
            )
        );
    }

    if p.yes_no(
        tr(
            language,
            "Upload reports to Qiniu Kodo now?",
            "现在配置七牛云 Kodo 报告上传？",
        ),
        false,
    )? {
        configure_kodo(&p, config_path, &mut cfg)?;
    }

    let cfg = Config::load(config_path)?;
    ensure_dirs(&cfg)?;
    println!();
    println!("{}", tr(language, "Setup complete.", "配置完成。"));
    println!(
        "  {}: {}",
        tr(language, "Config", "配置文件"),
        config_path.display()
    );
    println!(
        "  {}: {}",
        tr(language, "Data directory", "数据目录"),
        cfg.data_dir().display()
    );
    println!(
        "  {}: {}",
        tr(language, "Email", "邮件"),
        if cfg.email.enabled {
            tr(language, "enabled", "已启用")
        } else {
            tr(language, "disabled", "未启用")
        }
    );
    println!(
        "  {}: {}",
        tr(language, "Delivery", "投递模式"),
        cfg.delivery_mode().label(language)
    );
    println!(
        "  {}: {}",
        tr(language, "Kodo", "七牛 Kodo"),
        if cfg.kodo_ready() {
            tr(language, "configured", "已配置")
        } else if cfg.delivery_mode() == crate::config::DeliveryMode::Auto {
            tr(language, "auto fallback", "自动回退")
        } else {
            tr(language, "disabled", "未启用")
        }
    );
    println!();
    println!(
        "{}",
        tr(
            language,
            "Start the service with: systemctl enable --now argus",
            "启动服务：systemctl enable --now argus"
        )
    );
    println!(
        "{}",
        tr(
            language,
            "Generate a report immediately with: argus report --kind daily",
            "立即生成报告：argus report --kind daily"
        )
    );
    Ok(())
}

/// Small helper used by `argus init` to print the next steps.
pub fn init_hint(config_path: &Path, lang: Language) {
    println!(
        "{} {}",
        tr(lang, "Configuration written to", "配置文件已写入"),
        config_path.display()
    );
    println!(
        "{}",
        tr(
            lang,
            "Review it, then start the service: systemctl enable --now argus",
            "请检查配置，然后启动服务：systemctl enable --now argus"
        )
    );
    println!(
        "{}",
        tr(
            lang,
            "Or run the interactive wizard: argus setup",
            "或运行交互式向导：argus setup"
        )
    );
}

/// Validate the configuration file and report common environment problems.
pub fn check(config_path: &Path) -> Result<bool> {
    let cfg = Config::load(config_path)?;
    let mut ok = true;
    println!("Argus {}", env!("CARGO_PKG_VERSION"));
    println!("Config: {}", config_path.display());
    println!("Host: {}", cfg.display_hostname());
    println!("Timezone: {}", cfg.general.timezone);
    println!("Data: {}", cfg.data_dir().display());
    println!("Log: {}", cfg.logging.file.display());
    println!(
        "Email: {}",
        if cfg.email.enabled {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!(
        "Delivery: {} ({})",
        cfg.delivery_mode().as_str(),
        cfg.delivery_mode().label(cfg.language())
    );
    println!(
        "Kodo: {}",
        if cfg.delivery_mode().uses_kodo() {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!();
    if let Err(err) = ensure_dirs(&cfg) {
        println!("[FAIL] directories: {err:#}");
        ok = false;
    } else {
        println!("[ OK ] data and log directories");
    }
    if std::path::Path::new("/proc/stat").exists() {
        println!("[ OK ] /proc is available");
    } else {
        println!("[FAIL] /proc/stat is missing; this is not a Linux system");
        ok = false;
    }
    if cfg.email.enabled {
        match crate::delivery::email::validate_mailbox(&cfg.email.from) {
            Ok(()) => println!("[ OK ] sender address {}", cfg.email.from),
            Err(err) => {
                println!("[FAIL] sender address: {err:#}");
                ok = false;
            }
        }
        for addr in &cfg.email.recipients {
            match crate::delivery::email::validate_mailbox(addr) {
                Ok(()) => println!("[ OK ] recipient {addr}"),
                Err(err) => {
                    println!("[FAIL] recipient: {err:#}");
                    ok = false;
                }
            }
        }
    }
    println!("[ OK ] delivery mode {}", cfg.delivery_mode().as_str());
    println!(
        "[ OK ] uplink {} (free quota {})",
        if cfg.uplink.enabled {
            "enabled"
        } else {
            "disabled"
        },
        if cfg.uplink.quota_bytes() > 0 {
            format!("{:.1} GB", cfg.uplink.free_quota_gb)
        } else {
            "not configured".to_string()
        }
    );
    if cfg.kodo_ready() {
        // Bucket name and bound domain are private; do not print them in
        // check/status output. Report only that Kodo is configured.
        println!("[ OK ] Kodo configured");
    } else if cfg.delivery_mode() == crate::config::DeliveryMode::Auto {
        println!("[ OK ] auto delivery will use full email + attachment fallback");
    }
    for kind in crate::report::ReportKind::ALL {
        let schedule = cfg.report_schedule(kind);
        if schedule.enabled {
            println!(
                "[ OK ] {} report at {}",
                kind.config_name(),
                schedule.send_time
            );
        }
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_recipients() {
        assert_eq!(
            split_recipients("a@example.com, b@example.com;c@example.com"),
            vec![
                "a@example.com".to_string(),
                "b@example.com".to_string(),
                "c@example.com".to_string()
            ]
        );
        assert!(split_recipients(" , ; ").is_empty());
    }

    #[test]
    fn toml_helpers_quote_and_array() {
        assert_eq!(toml_string("a@b.com"), "\"a@b.com\"");
        assert_eq!(
            toml_array(&["a@b.com".into(), "c@d.com".into()]),
            "[\"a@b.com\", \"c@d.com\"]"
        );
    }

    #[test]
    fn numbers_are_rendered_without_noise() {
        assert_eq!(format_number(0.0), "0");
        assert_eq!(format_number(8.0), "8");
        assert_eq!(format_number(8.5), "8.5");
    }
}
