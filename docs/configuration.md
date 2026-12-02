# Configuration reference

Argus reads one TOML file, `/etc/argus.conf`. The installed file is fully
commented in the language chosen during setup. The authoritative examples are
the two templates:

- [English template](../assets/config/argus.conf.en.toml)
- [Chinese template](../assets/config/argus.conf.zh.toml)

Validate before restarting:

```bash
argus check
sudo systemctl restart argus
```

Unknown keys, invalid ranges and contradictory settings are rejected. The file
should be owned by root and readable by the `argus` group (mode 0640) because it
may contain SMTP and Kodo credentials.

## `[general]`

| Key | Default | Notes |
|---|---|---|
| `hostname` | `""` | Empty uses the system hostname; otherwise a short display name. |
| `timezone` | `"Asia/Shanghai"` | IANA name used for periods, schedules and logs. |
| `language` | commented out | `"zh"` or `"en"`. When absent, auto-detect from the system locale. |
| `data_dir` | `"/var/lib/argus"` | Absolute path; must be writable by the service user. |

Language auto-detection checks `LC_ALL`, `LC_MESSAGES`, `LANG`, then
`/etc/locale.conf` and `/etc/default/locale`. Simplified Chinese locales
(`zh_CN`, `zh_SG`, `zh-Hans`) select Chinese; everything else selects English.
An explicit value always wins.

## `[logging]`

| Key | Default | Notes |
|---|---|---|
| `file` | `"/var/log/argus.log"` | Absolute path. |
| `level` | `"info"` | `trace`, `debug`, `info`, `warn` or `error`. |
| `max_size_mb` | `10` | Rotate at this size, 1-1024 MB. |
| `backups` | `5` | Rotated files kept, 1-100. |

Rotated files are stored in `<data_dir>/logs`.

## `[storage]`

| Key | Default | Notes |
|---|---|---|
| `sample_interval_secs` | `10` | Base tick for fast metrics, 5-300 seconds. |
| `sample_sync` | `"batch"` | Raw sample durability: `batch`, `always` or `never`. |
| `sample_sync_secs` | `300` | Maximum fsync interval in `batch` mode, 5-3600 seconds. |
| `retention_days` | `30` | Raw sample retention, 1-3650 days. |
| `max_size_mb` | `1024` | Data directory quota; `0` disables the limit. |
| `summary_retention_days` | `400` | Daily summary retention, 30-36500 days. |
| `auto_summary_retention` | `true` | Extend summary retention to cover the longest enabled report. |
| `report_retention_days` | `90` | Generated HTML report retention, 1-3650 days. |

### Sample durability

`sample_sync` controls how often raw samples are fsynced:

- `batch` (default) fsyncs at most once per `sample_sync_secs`. It keeps write
  amplification low on SSDs and SD cards while bounding worst-case loss to that
  window if the host loses power.
- `always` fsyncs every sample for the strongest durability, at one fsync per
  sampling tick.
- `never` skips periodic fsync and relies on kernel writeback. A clean shutdown
  still flushes, but a crash can lose more data.

Before a daily summary is committed, Argus forces a sample sync so a summary can
never outlive the samples it was built from.

### Key-data retention

Raw samples are short-lived working data: once a daily summary exists, the
summary is enough to build weekly through annual reports. The default keeps raw
samples for 30 days and daily summaries for 400 days, roughly a full year plus
margin. `auto_summary_retention = true` raises the summary retention to the
longest enabled report requirement (weekly 30, monthly 70, quarterly 130,
semi-annual 220, annual 400 days). Capacity cleanup will not delete summaries
inside that required window.

### `[storage.granularity]`

Slow or expensive metrics refresh on their own cadence and reuse the last value
between refreshes. Values below `sample_interval_secs` are clamped to it; `0`
follows the base tick.

| Key | Default | Covers |
|---|---|---|
| `disk_usage_secs` | `60` | Filesystem usage and inode scan |
| `connections_secs` | `30` | TCP/UDP connection counts |
| `processes_secs` | `60` | Process scan across `/proc` |
| `health_secs` | `60` | File descriptors, entropy, conntrack |
| `temperature_secs` | `60` | hwmon and thermal sensors |

CPU, memory, load, PSI, disk throughput and network rates always use the base
tick. The defaults are balanced: peaks and bandwidth stay accurate while the
expensive scans stay off the hot path.

## `[collect]`

| Key | Default | Covers |
|---|---|---|
| `pressure` | `true` | PSI pressure (`/proc/pressure`) |
| `temperature` | `true` | Temperature sensors |
| `network_connections` | `true` | TCP/UDP socket counts |
| `processes` | `true` | Process counts |
| `file_descriptors` | `true` | System file descriptor usage |
| `entropy` | `true` | Kernel entropy pool |
| `conntrack` | `true` | Conntrack entries |
| `disk_io` | `true` | Per-disk throughput |
| `mount_exclude` | virtual/container mounts | Shell wildcards `*` and `?` |
| `interface_exclude` | virtual/container NICs | Loopback is always excluded |

Disabling a group removes it from reports; it does not change the refresh
cadence of other groups.

## `[network]`

| Key | Default | Notes |
|---|---|---|
| `public_uplink_mbps` | `0` | Contracted public upload; 0 = unknown |
| `public_downlink_mbps` | `0` | Contracted public download |
| `private_uplink_mbps` | `0` | Contracted private upload |
| `private_downlink_mbps` | `0` | Contracted private download |
| `public_interfaces` | `[]` | Empty = classify by interface address |
| `private_interfaces` | `[]` | Explicit private overrides |

An interface cannot be listed in both public and private overrides. On cloud VMs
with a private IP plus an elastic public IP, list the interface explicitly under
`public_interfaces`.

## `[uplink]`

Monthly public-uplink accounting for Aliyun CDT-style free traffic. The feature
is disabled by default; the installer still runs a silent, best-effort location
lookup and fills the quota only when it can identify the region.

| Key | Default | Notes |
|---|---|---|
| `enabled` | `false` | Master switch for accounting, charts and alerts. |
| `alert_enabled` | `false` | Quota warnings; effective only when `enabled = true` and `free_quota_gb > 0`. |
| `free_quota_gb` | `0.0` | Decimal GB (10^9 bytes). Installer fills 20 for mainland China, 200 overseas. |
| `warning_thresholds` | `[60, 80, 90, 100]` | Percent-of-quota thresholds; duplicates ignored, values sorted. |
| `public_ip` | `""` | Written by `argus geo detect --write`; shown in reports when present. |
| `country` | `""` | ISO country code from the location lookup. |
| `region` | `""` | Region/state from the lookup. |
| `city` | `""` | City from the lookup. |
| `location_source` | `""` | Source service name. |

The monthly total starts at local midnight on the first day of the month that
contains the report cutoff. Reports show the period total, month-to-date total,
remaining quota, utilization and configured thresholds. See
[operations](operations.md#uplink-quota) for manual detection.

## `[delivery]`

| Key | Default | Notes |
|---|---|---|
| `mode` | `"full"` | `full` = full HTML email only; `link` = preview + Kodo link; `both` = Kodo upload + full email; `auto` = full email for small HTML, Kodo link for large HTML. |
| `auto_max_html_kb` | `90` | Auto-mode email HTML threshold, 16-1024 KB. |

`link` and `both` require `[kodo]` credentials, bucket and domain. `auto` uses
Kodo when configured; if it is missing or an upload fails, Argus sends the full
HTML email and attaches the self-contained HTML report. Older configs
without `[delivery]` keep their behavior via `kodo.enabled` and
`email.link_only_with_kodo`.

## `[email]`

| Key | Default | Notes |
|---|---|---|
| `enabled` | `false` | Reports are stored locally when disabled. |
| `smtp_host` | `""` | Hostname only, for example `smtp.qq.com`. |
| `smtp_port` | `465` | 465 implicit TLS, 587 STARTTLS, 25 plain. |
| `smtp_security` | `"tls"` | `tls`, `starttls` or `none`. |
| `smtp_username` | `""` | Full mailbox address for most providers. |
| `smtp_password` | `""` | App-specific token, never the login password. |
| `from` | `""` | Must be allowed by the SMTP server. |
| `from_name` | `"Argus"` | Display name. |
| `recipients` | `[]` | One or more addresses. |
| `subject_prefix` | `"[Argus]"` | Prefix for every subject. |
| `timeout_secs` | `30` | 5-300 seconds. |
| `fallback_to_full_email` | `true` | In `link` mode, send full HTML when upload fails. |

When `enabled = true`, `smtp_host`, `from` and at least one recipient are
required.

## `[kodo]`

| Key | Default | Notes |
|---|---|---|
| `access_key` | `""` | Qiniu API credential. |
| `secret_key` | `""` | Qiniu API credential. |
| `bucket` | `""` | Bucket name. |
| `domain` | `""` | Public/CDN domain, must start with `https://`. |
| `upload_host` | `"https://upload.qiniup.com"` | Regional endpoint if required. |
| `key_prefix` | `"argus/reports/"` | Object key prefix. |
| `timeout_secs` | `30` | 5-300 seconds. |

Kodo is used when `[delivery] mode` is `link`, `both`, or `auto`. The legacy
`kodo.enabled` key is still accepted for older configs.

Uploaded objects use `<key_prefix><hostname>/<kind>/<period-key>.html`.

## `[alerts]`

| Key | Default | Suggested |
|---|---|---|
| `cpu_warn_pct` | `85.0` | 85 |
| `cpu_critical_pct` | `95.0` | 95 |
| `memory_warn_pct` | `85.0` | 85 |
| `memory_critical_pct` | `95.0` | 95 |
| `disk_warn_pct` | `80.0` | 80 |
| `disk_critical_pct` | `90.0` | 90 |
| `bandwidth_warn_pct` | `80.0` | 80 (needs `[network]` caps) |
| `bandwidth_critical_pct` | `95.0` | 95 |
| `load_warn_per_core` | `1.5` | 1.5 |
| `temperature_warn_c` | `80.0` | 80 |
| `temperature_critical_c` | `90.0` | 90 |

Warning values must not exceed critical values, and percentage thresholds must
not exceed 100.

## `[reports]`

| Key | Default | Notes |
|---|---|---|
| `catch_up_hours` | `24` | Deliver missed reports after restart; 0 = within 5 minutes. |
| `[reports.hourly]` | enabled, `"00:00"` | Previous full hour; only the minute part is used. |
| `[reports.daily]` | enabled, `"08:00"` | Previous day. |
| `[reports.weekly]` | enabled, `"08:00"` | Previous ISO week. |
| `[reports.semimonthly]` | disabled, `"08:00"` | 1st-15th or 16th-end. |
| `[reports.monthly]` | enabled, `"08:00"` | Previous calendar month. |
| `[reports.quarterly]` | disabled, `"08:00"` | Previous quarter. |
| `[reports.semiannual]` | disabled, `"08:00"` | Previous half-year. |
| `[reports.annual]` | disabled, `"08:00"` | Previous calendar year. |

Each report section has `enabled` and `send_time`. `send_time` is local time on
the first day after the period ends; hourly reports use only its minute part.
Reports whose period began before the daemon was first installed are skipped.
