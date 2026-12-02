# Architecture

Argus is a single-binary Linux monitoring daemon. It uses synchronous threads,
direct `/proc` and `/sys` parsing, and compact on-disk formats. There is no
database, no async runtime and no C dependency.

## Process model

One process, two long-lived threads:

| Thread | Responsibility |
|---|---|
| `collector` | Sleeps for `storage.sample_interval_secs`, collects one sample and appends it to the daily file. |
| main | Handles signals, runs the scheduler every 30 seconds, flushes summaries on shutdown. |

The daemon takes an exclusive `flock` on `<data_dir>/argus.lock`, so a second
instance cannot write the same data directory. SIGTERM/SIGINT stop both threads
cleanly.

## Collection

Core metrics are read from `/proc` and `/sys` on every base tick:

- CPU time counters and per-core busy percentages (`/proc/stat`), memory
  including available/cache/buffers/dirty/writeback (`/proc/meminfo`), load
  (`/proc/loadavg`), uptime, PSI (`/proc/pressure/*`).
- Disk throughput, utilization and average latency (`/proc/diskstats`).
- Interface counters, packet rates, errors and drops (`/proc/net/dev`).

Slow or expensive groups refresh on their own cadence and keep the last value
between refreshes:

| Group | Default | Source |
|---|---|---|
| Disk usage | 60s | `statvfs` + inode counters for each mount |
| Connections | 30s | `/proc/net/sockstat` |
| Processes | 60s | walk of `/proc/<pid>/stat` |
| Health | 60s | file descriptors, entropy, conntrack |
| Temperature | 60s | hwmon and thermal zones |

This keeps peaks and rates accurate while avoiding a full `/proc` scan every
10 seconds. See `storage.granularity` in the configuration reference.

Network interfaces are classified as public or private from their addresses;
explicit overrides in `[network]` always win. Rates divide counter deltas by the
wall-clock window between samples, so a paused VM or clock gap cannot create a
false throughput spike. Daily totals use cumulative counter deltas between
samples (falling back to the rate on the first sample or a reset), which keeps
traffic exact across daemon restarts and scheduler gaps.

## Uplink quota

When `[uplink] enabled` is true, the report pipeline sums `public.tx_total` from
daily summaries for the cutoff calendar month. The current partial day is
summarized from raw samples up to the report cutoff, so hourly/daily reports are
exact before the next daily summary exists. The chart is built from the report
period at 5-minute (hourly), hourly (daily), daily (weekly/monthly), weekly
(quarterly) or monthly (semi-annual/annual) granularity. The result is attached
to the report as a separate model so the collector and scheduler stay
independent.

## Storage layout

```
<data_dir>/
├── argus.lock             # exclusive daemon lock
├── state.json             # install time, sent reports, last cleanup
├── samples/
│   └── YYYY-MM-DD.bin     # magic + length-prefixed MessagePack records
├── summaries/
│   └── YYYY-MM-DD.json    # compact daily summary
├── reports/
│   ├── hourly/YYYY-MM-DDTHH.html
│   ├── daily/YYYY-MM-DD.html
│   ├── weekly/YYYY-Www.html
│   └── ...
└── logs/                  # rotated logs when logging.file is elsewhere
```

Samples are appended and flushed once per tick. Writes use a temporary file plus
rename for summaries, reports and state. A truncated tail record is ignored when
reading, so a crash cannot corrupt earlier samples.

Daily summaries are small (about 3-6 KB). They carry the 24-hour profile used by
daily reports and survive raw-sample expiry; weekly and longer reports depend on
them.

## Report pipeline

1. The scheduler computes the latest due time for each enabled report.
2. A period is built in the configured timezone. Hourly reports cover the
   previous full clock hour and keep an exact `(start, end)` timestamp window;
   longer reports cover completed local days.
3. Data is loaded:
   - Hourly: raw samples inside the window, summarized on the fly.
   - Daily and longer: daily summaries (daily additionally uses the 24-hour
     profile).
4. `aggregate` merges metrics, peaks, alerts, mounts, interfaces and traffic.
5. `charts` renders compact PNGs. Hourly reports use four compact charts
   (CPU, memory, network, uplink) at 1200×300; other reports use the full set
   at 1200×400. The uplink chart is present only when `[uplink] enabled` is true. HTML displays them at 100% width so desktop and mobile clients
   fill the available card without a fixed-width blank strip.
   Every chart spans the whole window: 12 five-minute buckets for hourly,
   24 hourly points for daily, and one point per day for longer periods.
   Missing buckets are drawn as gaps, never compressed away.
6. `html` renders a self-contained document. Email attachments use CID images;
   the hosted copy embeds data URIs.
7. The report is stored under `reports/<kind>/<key>.html`.
8. The delivery mode decides what happens next:
   - `full`: email the full HTML, no upload.
   - `link`: upload the HTML to Kodo, then email a compact preview + link.
   - `both`: upload the HTML to Kodo and email the full HTML.
   - `auto`: full email for small HTML, Kodo link for large HTML; on a missing
     or failed upload, send full HTML plus the self-contained HTML attachment.
   A failed upload in `link` mode falls back to the full email when
   `email.fallback_to_full_email = true`.
9. Delivery success is recorded in `state.json`. Failures retry with exponential
   backoff capped at one hour; periods with no samples are marked `empty` and
   are not retried.

Reports whose period began before `installed_at` are skipped. `catch_up_hours`
controls how late the most recent missed report may still be delivered after a
restart; only the latest period per kind is sent, older missed periods are not
backfilled.

## Language

`general.language` is optional. An explicit `zh` or `en` always wins. When it is
absent, the daemon checks `LC_ALL`, `LC_MESSAGES`, `LANG`, `/etc/locale.conf` and
`/etc/default/locale`. Simplified Chinese locales (`zh_CN`, `zh_SG`, `zh-Hans`)
use Chinese; every other locale uses English.

## Retention and quota

Cleanup runs at startup and every six hours:

1. Delete samples older than `retention_days` only when a summary exists.
2. Delete summaries older than `summary_retention_days`.
3. Delete reports older than `report_retention_days`.
4. If the data directory exceeds `max_size_mb`, delete the oldest hourly reports
   first, then other reports, then old samples, then old summaries.

Logs are rotated at `logging.max_size_mb` and limited to `logging.backups`.

## Why these choices

- Direct parsing avoids a metric library and its dependency surface.
- Synchronous threads are enough for a 10-second cadence and keep memory low.
- Length-prefixed MessagePack is compact and tolerant of partial tails.
- Daily summaries decouple long-term reports from raw-sample retention.
- Rendered HTML is self-contained, so email and hosting need no side assets.
