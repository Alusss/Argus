# Development

## Toolchain

- Stable Rust; the code avoids nightly features.
- No C toolchain is required for the normal build: charts use pure-Rust
  `plotters`/`ab_glyph`, TLS uses `rustls`, and `/proc`/`/sys` are parsed
  directly.
- `GOPROXY`/Node settings are irrelevant; this is a pure Cargo project.

## Build and test

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

The test suite is self-contained: it uses temporary directories, synthetic
samples and the bundled font. Tests must not require network access, real SMTP
credentials or a Qiniu account.

Useful focused runs:

```bash
cargo test report::tests
cargo test scheduler::tests
cargo test storage::tests
cargo test -- --nocapture
```

## Source layout

| Path | Responsibility |
|---|---|
| `src/config.rs` | Schema, defaults, validation, templates, safe TOML edits |
| `src/collector/` | `/proc` and `/sys` readers plus the sampling loop support |
| `src/sample.rs` | Serialized sample structure |
| `src/summary.rs` | Sample-to-summary aggregation, hourly profile, alerts |
| `src/storage.rs` | Daily files, summaries, reports, state, retention/quota |
| `src/report/` | Periods, aggregation, charts, HTML, insights |
| `src/uplink.rs` | Monthly uplink accounting, quota thresholds, chart series |
| `src/geo.rs` | Best-effort install-time public IP/region detection |
| `src/delivery/` | SMTP and Qiniu Kodo delivery |
| `src/scheduler.rs` | Due-period logic, retries, summary refresh, cleanup |
| `src/setup.rs` | Interactive configuration wizard |
| `src/cli.rs` | Command-line interface |
| `src/daemon.rs` | Process model, threads, signals, lock |
| `assets/config/` | Bilingual configuration templates |
| `assets/fonts/` | Bundled `DejaVuSans.ttf` for charts |

## Adding a metric

1. Add fields to `src/sample.rs` and, if needed, a collector reader under
   `src/collector/`.
2. Decide its cadence: fast metrics use the base tick; expensive or slow groups
   go under `[storage.granularity]` and are cached in `Collector`.
3. Aggregate it in `src/summary.rs` and `src/report/aggregate.rs`.
4. Add it to charts/HTML/insights only when it adds signal; keep hourly reports
   compact.
5. Update both config templates, defaults, validation and documentation.

## Adding a report kind

Touch every layer: `ReportKind` (enum, `ALL`, parsing, labels), schedule math
(`latest_due`, `next_due`, `period_for`, `period_containing`), aggregation,
charts, HTML, CLI, status output, config templates, README and tests. Add a
period-boundary test and an end-to-end generation test.

## Report data flow

- Hourly: raw samples inside the exact hour window -> `summarize_window` ->
  `aggregate::build_hourly` -> compact charts -> HTML.
- Daily: daily summary + 24-hour profile -> full charts -> HTML.
- Weekly and longer: merged daily summaries -> daily timeline -> full charts.

Reports are stored before delivery. A delivery failure must not lose the HTML;
the scheduler retries with exponential backoff and records state.

## Secret hygiene

Run the scanner before every commit:

```bash
./scripts/check-secrets.sh          # staged changes
./scripts/check-secrets.sh --all    # every tracked file
```

Never put real test mailboxes, SMTP passwords, Qiniu AK/SK, server addresses or
SSH details in code, tests, fixtures, docs, commit messages or tags. Use
`example.com` placeholders. If a secret reaches history, follow `AGENTS.md`:
rewrite all history and tags with `git filter-repo`, force-push, and rotate the
credential.

## Release

1. Ensure `cargo fmt --all --check`, Clippy and tests are green.
2. Update README/docs for any behavior or default change.
3. Commit with `type(scope): summary`.
4. Tag `vX.Y.Z` and push the commit and tag.
5. The `Release` workflow builds x86_64/aarch64 musl archives and `SHA256SUMS`.
   Archives use user-facing names such as `x86_64-linux-musl`; the internal
   Rust target remains `x86_64-unknown-linux-musl` (the `unknown` vendor field
   is omitted from the download name). 32-bit x86 is intentionally not built.
6. Verify the release assets and install on a test host before announcing.

The CI workflow runs formatting, Clippy and the full test suite on pushes and
pull requests. Test failures are annotated with the failing test output.
