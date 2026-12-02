# Operations

## Install

Use the one-click installer or the manual steps in the README. The installer:

1. Asks for the interface language.
2. Installs the static binary and systemd unit.
3. Writes `/etc/argus.conf` from the matching template.
4. Optionally configures SMTP and Qiniu Kodo.
5. Enables and starts `argus.service`.

Required directories are created automatically. The default data directory is
`/var/lib/argus`; the default log is `/var/log/argus.log`.

## Service management

```bash
systemctl status argus
systemctl restart argus
systemctl stop argus
journalctl -u argus -n 100 --no-pager
tail -f /var/log/argus.log
```

The daemon runs as root so it can read all metrics. The unit applies filesystem
and privilege hardening; do not weaken it without a concrete reason.

## Verify an installation

```bash
argus check
argus collect-once
argus status
argus report --kind hourly --no-email
argus test-email
```

`argus status` shows the effective report language and its source (`config` or
`system`), storage usage, schedules and recent deliveries. `argus report`
accepts `--period KEY` for any completed period, and `--hour 0-23` for hourly
reports.

## Upgrade

```bash
# Replace the binary, then:
sudo systemctl restart argus
argus check
argus status
```

Configuration is backward compatible within `config_version = 1`: new keys have
defaults, so an old file keeps working. New options are commented in the
templates; merge them manually if you want the comments.

## Backup

Back up the configuration and data directory:

```bash
sudo tar -czf argus-backup-$(date +%F).tar.gz /etc/argus.conf /var/lib/argus
```

Keep backups private: `/etc/argus.conf` may contain SMTP and Qiniu credentials.
Daily summaries are sufficient for regenerating long-term reports; raw samples
are only needed to rebuild daily summaries.

## Troubleshooting

### Service does not start

```bash
systemctl status argus
journalctl -u argus -n 100 --no-pager
argus check
```

Common causes: invalid TOML, non-absolute paths, unwritable data directory,
another instance holding `argus.lock`, or invalid SMTP settings when email is
enabled.

### No email

- `argus test-email` prints the SMTP error.
- Check `email.enabled`, `smtp_host`, `smtp_port`, `smtp_security` and the
  app-specific password.
- Confirm the sender address is allowed by the provider.
- Check the log for `report delivery failed; will retry`.

### No report at the expected time

- Confirm the kind is enabled in `[reports.*]`.
- Remember that hourly reports cover the previous full hour.
- Reports whose period began before installation are skipped by design.
- `catch_up_hours` limits late delivery of the most recent missed report after
  downtime; older missed periods are not backfilled. `0` allows only five minutes.
- `argus status` shows the next due time for every kind.

### Gaps in charts

Gaps mean no samples were collected (daemon stopped, host suspended, or the
period predates installation). Argus does not invent zero values.

### Disk usage grows

Check `argus status`. The quota counts samples, summaries, reports and rotated
logs. Old hourly reports are removed first, then other reports, then samples and
summaries. Summaries inside the window required by enabled reports are protected
from quota cleanup. Lower `storage.report_retention_days` or
`storage.max_size_mb` if needed.

### Uplink quota

Uplink accounting is off by default. To use Aliyun CDT free-traffic warnings:

```bash
argus geo detect                    # inspect detection without writing
sudo argus geo detect --write       # write location and quota if detected
sudo systemctl restart argus
```

Edit `[uplink]` in `/etc/argus.conf` to set `enabled = true`,
`alert_enabled = true` and `free_quota_gb` when the automatic lookup is
inconclusive. The installer performs the same lookup silently with short
timeouts and never fails the installation. Decimal GB is used, matching cloud
billing. If the lookup is inconclusive, clear the location fields rather than
leaving partial data.

### Unexpected report language

`argus status` shows whether the language came from config or system locale.
Set `general.language = "zh"` or `"en"` to force it. Without that key, only
Simplified Chinese locales produce Chinese reports.

### Qiniu upload fails

- Verify AK/SK, bucket and domain.
- The domain must start with `https://` and be publicly readable.
- A 401 `bad token` usually means the credentials are invalid or rotated.
- With `email.fallback_to_full_email = true`, email still delivers the report.

## Security

- Keep `/etc/argus.conf` at mode `0640`; never commit it.
- Rotate SMTP and Qiniu credentials if they were exposed in logs, chat, issues or
  git history. After rewriting history, delete outdated tags and releases (keep
  only the current version); if an old version must remain, rebuild its assets
  and verify the archives are clean. GitHub may still retain unreachable objects
  by SHA, so contact GitHub Support when a full purge is required.
- Do not put real test mailboxes in the repository; use `example.com`
  placeholders.
- Review `AGENTS.md` before contributing.
