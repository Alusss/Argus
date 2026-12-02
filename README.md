# Argus

**Lightweight Linux server monitoring with scheduled HTML reports.**

Argus is a single-binary, self-hosted monitoring daemon for Linux servers. It samples
CPU, memory, disks, network and system health from `/proc` and `/sys`, stores compact
daily summaries, renders charts, and delivers bilingual HTML reports by email. Reports
can also be uploaded to Qiniu Kodo and delivered as a link; `auto` mode chooses full
email or link delivery based on the HTML size.

[中文文档](README.zh-CN.md)

Project documentation: [architecture](docs/architecture.md) ·
[configuration](docs/configuration.md) · [operations](docs/operations.md) ·
[development](docs/development.md)

## Why Argus

- **One static binary.** No database, no agent, no runtime dependencies.
- **Low overhead.** Direct `/proc` and `/sys` parsing, one collector thread and one
  scheduler thread. A 10-second interval typically costs a few megabytes of RAM.
- **Reports that people read.** Charts, tables, alerts, analysis and a conclusion,
  in English or Chinese. Hourly reports stay compact; daily reports add an
  hourly profile; weekly and longer reports add a daily/monthly overview table.
- **Production metrics.** Per-core CPU peaks, PSI stall time, memory
  available/cache/dirty details, inode usage, disk utilization/latency, and
  network errors/drops, alongside CPU, memory, disk and traffic.
- **CDT-aware uplink quota.** Optional monthly public-uplink accounting with
  free-quota progress, configurable 60/80/90/100% warnings and install-time
  mainland/overseas region detection.
- **Eight report periods.** Hourly, daily, weekly, semi-monthly, monthly,
  quarterly, semi-annual and annual reports, each independently scheduled.
- **Email first, smart delivery.** Full HTML email with inline charts. Optional
  Qiniu Kodo upload; `auto` mode uses a link for large reports and falls back to a
  full email plus HTML attachment when upload is unavailable.
- **Designed for small servers.** Works on Debian, Ubuntu, CentOS/RHEL, Rocky,
  AlmaLinux and other systemd distributions on x86_64 and aarch64.

## Requirements

- Linux with `/proc` and `/sys` (any modern distribution).
- systemd for the provided service unit.
- 64-bit x86_64 or aarch64. 32-bit x86 is intentionally not built: modern
  systemd distributions and monitoring workloads are 64-bit, and a separate
  signed artifact would add maintenance risk without practical benefit.
- Root access for installation. The daemon runs as root so it can read all metrics;
  the systemd unit applies additional hardening.

## Install

### One-click (global)

```bash
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/install.sh | sudo bash
```

### One-click (China, ghproxy.net)

```bash
curl -fsSL --retry 3 -o /tmp/argus-install.sh \
  https://ghproxy.net/https://raw.githubusercontent.com/Alusss/Argus/main/install-cn.sh
sudo bash /tmp/argus-install.sh
```

The installer asks for the language first, then whether to configure email now.
If you skip email, the daemon still runs and stores reports under
`/var/lib/argus/reports`; configure the `[email]` section later in `/etc/argus.conf`.

During installation Argus silently attempts to detect the server's public IP and
region (ipinfo.io, Cloudflare trace and ident.me, with short timeouts). If the
lookup identifies a region, it fills the location metadata and the CDT free
uplink quota (20 GB mainland China, 200 GB overseas including Hong Kong, Macao
and Taiwan). The lookup never blocks or fails the installation; if it is
inconclusive those fields stay empty for manual configuration.

Non-interactive examples:

```bash
# English defaults, no prompts
curl -fsSL .../install.sh | sudo bash -s -- --lang en
# Chinese defaults, no prompts
curl -fsSL .../install.sh | sudo bash -s -- --lang zh
# Pin a release
curl -fsSL .../install.sh | sudo bash -s -- --version vX.Y.Z
```

### Manual

Download the archive for your architecture from
[Releases](https://github.com/Alusss/Argus/releases), then:

```bash
# Verify the checksum before extracting (fail closed on mismatch).
sha256sum -c SHA256SUMS --ignore-missing
# Release archives and SHA256SUMS are also cosign-signed (keyless). To verify
# authenticity with cosign installed:
#   cosign verify-blob <archive>.tar.gz --signature <archive>.tar.gz.sig \
#     --certificate <archive>.tar.gz.pem \
#     --certificate-identity-regexp 'https://github.com/Alusss/Argus/.github/workflows/release.yml@refs/tags/v.*' \
#     --certificate-oidc-issuer https://token.actions.githubusercontent.com
tar -xzf argus-<version>-x86_64-linux-musl.tar.gz
cd argus-<version>-x86_64-linux-musl
sudo install -m 0755 argus /usr/local/bin/argus
sudo install -m 0644 argus.service /etc/systemd/system/argus.service
sudo systemctl daemon-reload
sudo argus setup
sudo systemctl enable --now argus
```

### From source

```bash
git clone https://github.com/Alusss/Argus.git
cd Argus
cargo build --release
sudo install -m 0755 target/release/argus /usr/local/bin/argus
sudo install -m 0644 packaging/argus.service /etc/systemd/system/argus.service
sudo systemctl daemon-reload
sudo argus setup
sudo systemctl enable --now argus
```

## Quick start

```bash
argus setup                 # interactive wizard, writes /etc/argus.conf
argus check                 # validate config, directories and mailboxes
argus collect-once          # print one live sample
argus summary --all         # build missing daily summaries
argus report --kind daily --no-email
argus test-email            # send a test message
argus status                # storage, schedules and last deliveries
systemctl status argus
```

A newly installed daemon waits for the first full reporting period before sending
a scheduled report, so you never receive a report full of empty days. Use
`argus report` to generate one immediately.

## Reports

Each report contains:

- A status banner with an overall conclusion.
- KPI cards: CPU, memory, disk peak, public traffic and data coverage.
- Rule-based analysis and alerts (CPU, memory, swap, disk, load, temperature,
  bandwidth, coverage and threshold durations).
- Period-aware layout: compact hourly reports, a 24-hour profile for daily
  reports, and a daily/monthly overview table for weekly and longer periods.
- PNG charts rendered with pure-Rust `plotters`: CPU and memory average/peak,
  load, temperature, public network throughput, per-mount disk usage, a
  disk-usage trend for weekly and longer reports, and a period-granularity
  uplink traffic chart when `[uplink] enabled = true`.
- Tables: system information, per-core CPU peak, CPU breakdown, memory detail,
  PSI, disk usage/inodes, disk utilization/latency, network errors/drops,
  monthly uplink quota status and alert thresholds.
- A plain-text alternative for email clients that reject HTML.

| Report | Period covered | Default |
|---|---|---|
| Hourly | Previous clock hour | Enabled, every hour |
| Daily | Previous day | Enabled, 08:00 |
| Weekly | Previous ISO week | Enabled, 08:00 |
| Semi-monthly | 1st–15th or 16th–end | Disabled |
| Monthly | Previous calendar month | Enabled, 08:00 |
| Quarterly | Previous quarter | Disabled |
| Semi-annual | Previous half-year | Disabled |
| Annual | Previous calendar year | Disabled |

The hourly report uses only the minute part of `send_time`, so `"00:05"` means
every hour at minute 5. All schedules use the configured timezone. `reports.catch_up_hours` controls how
late the most recent missed report may still be delivered after a restart (default 24 hours).
On recovery only the single latest period per report kind is sent; older missed periods are not
backfilled. Reports whose period began before the daemon was first installed are skipped.

## Configuration

All options live in one TOML file: `/etc/argus.conf`. The installed file is fully
commented in the language chosen during setup. The repository templates are the
complete reference:

- [English template](assets/config/argus.conf.en.toml)
- [Chinese template](assets/config/argus.conf.zh.toml)

The main sections are:

| Section | Purpose |
|---|---|
| `[general]` | Hostname, timezone, report language, data directory |
| `[logging]` | Log path, level, rotation size and backup count |
| `[storage]` | Base sampling interval, sync policy, granularity, retention, quota |
| `[collect]` | Optional collectors and mount/interface exclusions |
| `[network]` | Public/private bandwidth caps and interface overrides |
| `[uplink]` | Monthly public uplink accounting, free quota and location metadata |
| `[delivery]` | Delivery mode: full, link, both, or auto |
| `[email]` | SMTP credentials, sender, recipients, fallback policy |
| `[kodo]` | Qiniu Kodo credentials, bucket, domain, key prefix |
| `[alerts]` | Warning and critical thresholds |
| `[reports]` | Catch-up window and per-kind schedules |

### Sampling granularity

One base tick (`storage.sample_interval_secs`, default 10 seconds) drives the
fast-changing metrics. Expensive or slow metrics refresh on their own cadence
and reuse the last value in between, so reports stay accurate without scanning
`/proc` and `/sys` on every tick:

| Group | Default | Rationale |
|---|---|---|
| CPU, memory, load, PSI, disk I/O, network | 10s | peaks and rates need fine resolution |
| Connections | 30s | socket counts change slowly |
| Disk usage, processes, health, temperature | 60s | statvfs and full `/proc` scans are expensive |

Every group is configurable under `[storage.granularity]`. Values below the base
tick are clamped to it; `0` follows the base tick.

Raw samples default to `sample_sync = "batch"`, which fsyncs at most every
`sample_sync_secs` (300 seconds) instead of once per sample. This trades a small
power-loss window for much lower write amplification; set `"always"` for
per-sample fsync or `"never"` to rely on kernel writeback.

Charts always span the full reporting window. Missing hours or days are drawn as
gaps, and hourly charts label the exact end of the hour (for example
`07:00–08:00`), so partial data cannot make a chart look shorter than the period.
Charts render at 1200 px and are displayed at 100% width, filling the report
card on desktop and scaling cleanly on mobile. Configured public bandwidth is
drawn as a dashed reference line when it is close to the observed traffic.

### Report language

`general.language` is commented out by default. When it is absent, Argus checks
`LC_ALL`, `LC_MESSAGES`, `LANG`, then `/etc/locale.conf` and `/etc/default/locale`.
Simplified Chinese locales (`zh_CN`, `zh_SG`, `zh-Hans`) produce Chinese reports;
every other locale produces English. Setting `language = "zh"` or `"en"` in
`/etc/argus.conf` always overrides auto-detection.

Validate and apply changes:

```bash
argus check
sudo systemctl restart argus
```

### Uplink quota (Aliyun CDT)

The monthly uplink feature is **disabled by default**. Enable it only when you
want CDT-style free-traffic accounting:

```toml
[uplink]
enabled = true
alert_enabled = true
free_quota_gb = 20.0          # mainland China; overseas commonly 200.0
warning_thresholds = [60, 80, 90, 100]
```

- Reports show the uplink in the report period, month-to-date from the first day
  of the cutoff calendar month, remaining quota and a quota progress bar.
- A fourth chart (hourly/daily) or additional chart (longer periods) shows
  period uplink by 5-minute, hourly, daily, weekly or monthly buckets.
- `alert_enabled` is effective only when `enabled = true`; quota warnings also
  require `free_quota_gb > 0`.
- Location fields (`public_ip`, `country`, `region`, `city`, `location_source`)
  are written by `argus geo detect --write` or by the installer and appear in
  the report's system information only when present.
- Limits are decimal GB (10^9 bytes), matching cloud billing. The monthly total
  starts at local midnight on the first day of the cutoff month.
- Counting is interface-level, like the rest of Argus. On a cloud VM whose
  public and VPC traffic share one NIC, the counter can include private traffic;
  use the result as a conservative quota warning, not an EIP billing statement.

### Email

Example for QQ Mail (use an app-specific password, not your account password):

```toml
[email]
enabled = true
smtp_host = "smtp.qq.com"
smtp_port = 465
smtp_security = "tls"
smtp_username = "user@example.com"
smtp_password = "your-app-password"
from = "user@example.com"
from_name = "Argus"
recipients = ["ops@example.com", "oncall@example.com"]
subject_prefix = "[Argus]"
```

`argus test-email` sends a small message to every configured recipient.
`argus test-email --to someone@example.com` overrides the recipient list for one test.

### Qiniu Kodo

```toml
[delivery]
mode = "auto"          # full | link | both | auto

[kodo]
access_key = "..."
secret_key = "..."
bucket = "my-argus-reports"
domain = "https://reports.example.com"
upload_host = "https://upload.qiniup.com"
key_prefix = "argus/reports/"
```

Delivery modes:

| Mode | Behavior |
|---|---|
| `full` | Full HTML email; no Kodo upload. Default. |
| `link` | Upload full HTML to Kodo; email a compact preview + link. |
| `both` | Upload full HTML to Kodo and email the full HTML. |
| `auto` | Small email HTML goes as a full email; larger HTML uses a Kodo link. If Kodo is unavailable or upload fails, send full HTML plus the self-contained HTML report as an attachment. |

`auto` measures the email HTML body (without image attachments) against
`[delivery] auto_max_html_kb`, default 90 KB, which stays below the common
100-102 KB client clipping limit. In `link` mode,
`email.fallback_to_full_email = true` sends the full report if the upload
fails. In `both` mode the full email is still sent when the upload fails.
Uploaded HTML embeds charts as data URIs and is fully self-contained.
Older configs using `kodo.enabled` and `email.link_only_with_kodo` keep working;
new configs should use `[delivery] mode`.

Object keys are deterministic, for example:

```
argus/reports/web-01/daily/2026-11-30.html
argus/reports/web-01/monthly/2026-11.html
```

### Storage and retention

Default data directory: `/var/lib/argus`.

```
/var/lib/argus/
├── samples/      # raw samples, one MessagePack file per day
├── summaries/    # daily JSON summaries (small, long-lived)
├── reports/      # generated HTML reports
├── logs/         # rotated log backups
├── state.json    # delivery state and installed_at
└── argus.lock    # single-instance lock
```

Defaults:

- Raw samples: 30 days **or** 1 GB, whichever is reached first.
- Daily summaries: 400 days by default (enough for an annual report). If a
  longer report is enabled, `auto_summary_retention` automatically extends
  this to the required history: weekly 30, monthly 70, quarterly 130,
  semi-annual 220, annual 400 days.
- Generated HTML reports: 90 days.
- Logs: 10 MB per file, 5 backups.

Cleanup always runs oldest-first. Raw samples are deleted only after a daily
summary exists, so long-term reports keep working after raw data expires.
Quota cleanup never removes summaries inside the window required by enabled
reports. Set `storage.max_size_mb = 0` to disable the size quota.

### Logging

Default log: `/var/log/argus.log`. Format:

```
2026-11-30T08:00:01.234+08:00  INFO argus::scheduler: report generated kind="daily" period="2026-11-29" ...
```

Levels: `trace`, `debug`, `info`, `warn`, `error`. Rotation is size-based;
backups are stored under `<data_dir>/logs`.

### Public and private bandwidth

Interfaces are classified automatically by address scope: global unicast addresses
count as public, RFC1918/link-local/loopback count as private. On cloud VMs where the
NIC only has a private address and the public IP is mapped by the provider, list the
interface explicitly:

```toml
[network]
public_interfaces = ["eth0"]
private_interfaces = ["eth1"]
```

Set uplink/downlink caps in Mbit/s to enable utilization percentages and bandwidth
alerts. Traffic totals are integrated from per-second rates, so interface resets and
the first sample do not produce bogus totals.

## CLI

```
argus run                     Run the daemon (used by systemd)
argus init [--lang en|zh]     Write a new commented config
argus setup                   Interactive wizard
argus check                   Validate config and environment
argus collect-once [--json]   Print one live sample
argus summary [--all]         Build daily summaries
argus report --kind daily     Generate a report now
argus test-email [--to ADDR]  Send a test email
argus status [--json]         Show storage, schedules and deliveries
argus geo detect [--write]    Detect public IP/region and optionally write config
argus version                 Print version
```

`report` accepts `--date YYYY-MM-DD` (a day inside the period) or `--period KEY`
(for example `2026-11`, `2026-W48`, `2026-Q3`, `2026-12-01T07`). For hourly
reports, `--hour 0-23` selects a clock hour (default: the previous full hour).
`--no-email` stores the report without sending it.

## Service management

```bash
systemctl status argus
systemctl restart argus
journalctl -u argus -n 100 --no-pager
tail -f /var/log/argus.log
```

The unit uses `ProtectSystem=strict` and only allows writes to `/var/lib/argus`
and `/var/log`. If you change `general.data_dir` or `logging.file`, update
`ReadWritePaths` in `/etc/systemd/system/argus.service`.

## Troubleshooting

**The service exits immediately**

```bash
journalctl -u argus -n 50 --no-pager
argus check
```

Common causes: another instance holds `/var/lib/argus/argus.lock`, the data
directory is not writable, or the configuration is invalid.

**No email arrives**

```bash
argus check
argus test-email
```

Check the SMTP host, port and security mode. Port 465 usually needs `tls`;
port 587 usually needs `starttls`. QQ Mail and Gmail require app-specific
passwords when two-factor authentication is enabled. Check spam folders.

**Kodo upload fails**

Verify the bucket, access key, secret key and domain. The default upload host
`https://upload.qiniup.com` works for most regions; use the regional endpoint if
your bucket requires it. A 401 `BadToken` means the AK/SK pair or bucket
ownership is wrong. A 404 on the domain root is expected until the first object
is uploaded.

**Reports contain gaps**

`argus status` shows sample and summary coverage. Gaps usually mean the daemon
was stopped or the host was offline. Daily summaries are rebuilt automatically
from raw samples when possible.

**A metric is missing**

Some metrics depend on kernel features: PSI requires Linux 4.20+, temperature
requires hwmon sensors, conntrack requires the `nf_conntrack` module. Missing
metrics are omitted rather than reported as zero.

## Uninstall

```bash
# Keep configuration and data
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/uninstall.sh | sudo bash

# Remove everything
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/uninstall.sh | sudo bash -s -- --purge --yes
```

## Security

- The configuration file is written with mode `0640`; it contains SMTP and Kodo
  credentials. Keep it readable only by root.
- Argus sends data only to the SMTP server and Kodo endpoint you configure.
  There is no telemetry and no third-party service.
- The systemd unit enables `NoNewPrivileges`, `ProtectSystem=strict`,
  `ProtectHome`, `PrivateTmp`, `MemoryDenyWriteExecute` and a restricted address
  family list.
- Report HTML is generated locally and escaped; hostnames and labels cannot inject
  markup.

## Development

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
./scripts/check-secrets.sh
```

See [docs/development.md](docs/development.md) for the source layout, extension
guide and release process. The full documentation set starts at
[docs/README.md](docs/README.md).

The codebase is organized as:

```
src/collector/   /proc and /sys parsers
src/summary.rs   daily aggregation
src/report/      periods, aggregation, charts, HTML, insights
src/delivery/    SMTP and Qiniu Kodo
src/scheduler.rs scheduling, retries, cleanup
src/storage.rs   samples, summaries, reports, state
src/setup.rs     interactive wizard
src/cli.rs       command-line interface
```

## License

MIT. See [LICENSE](LICENSE).
