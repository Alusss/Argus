# 开发

## 工具链

- 稳定版 Rust，不使用 nightly 特性。
- 普通构建不需要 C 工具链：图表使用纯 Rust 的 `plotters`/`ab_glyph`，
  TLS 使用 `rustls`，`/proc` 与 `/sys` 直接解析。
- 这是纯 Cargo 项目，不涉及 Node 或 Go 工具链。

## 构建与测试

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

测试自带临时目录、合成样本与内置字体，不依赖网络、真实 SMTP 或七牛账号。

常用定向测试：

```bash
cargo test report::tests
cargo test scheduler::tests
cargo test storage::tests
cargo test -- --nocapture
```

## 源码结构

| 路径 | 职责 |
|---|---|
| `src/config.rs` | 配置结构、默认值、校验、模板与安全 TOML 修改 |
| `src/collector/` | `/proc` 与 `/sys` 读取及采集循环支持 |
| `src/sample.rs` | 可序列化的单条样本 |
| `src/summary.rs` | 样本到汇总、小时画像、告警 |
| `src/storage.rs` | 每日文件、汇总、报告、状态、保留与配额 |
| `src/report/` | 周期、聚合、图表、HTML、分析 |
| `src/uplink.rs` | 月度上行统计、额度阈值与图表序列 |
| `src/geo.rs` | 安装期公网 IP/位置尽力检测 |
| `src/delivery/` | SMTP 与七牛 Kodo |
| `src/scheduler.rs` | 到期判断、重试、汇总刷新、清理 |
| `src/setup.rs` | 交互式配置向导 |
| `src/cli.rs` | 命令行接口 |
| `src/daemon.rs` | 进程模型、线程、信号、锁 |
| `assets/config/` | 中英文配置模板 |
| `assets/fonts/` | 图表内置 `DejaVuSans.ttf` |

## 新增指标

1. 在 `src/sample.rs` 增加字段，并使用 `#[serde(default)]` 兼容旧文件。
2. 在 `src/collector/` 读取；慢变量或高开销项放入 `[storage.granularity]`
   并在 `Collector` 中缓存。
3. 在 `src/summary.rs` 与 `src/report/aggregate.rs` 聚合。
4. 仅在确有信息量时加入图表/HTML/分析；时报保持紧凑。
5. 同步更新两个模板、默认值、校验与文档。

## 新增报告类型

需要触及所有层：`ReportKind`（枚举、`ALL`、解析、标签）、调度
（`latest_due`、`next_due`、`period_for`、`period_containing`）、聚合、
图表、HTML、CLI、状态输出、配置模板、README 与测试。至少补一个周期边界测试
和一个端到端生成测试。

## 报告数据流

- 时报：窗口内原始采样 → `summarize_window` → `aggregate::build_hourly`
  → 紧凑图表 → HTML。
- 日报：每日汇总 + 24 小时画像 → 完整图表 → HTML。
- 周报及更长：合并每日汇总 → 逐日时间线 → 完整图表。

报告先落盘再发送；发送失败不能丢 HTML，调度器按指数退避重试并记录状态。

## 密钥卫生

每次提交前运行：

```bash
./scripts/check-secrets.sh          # 暂存区
./scripts/check-secrets.sh --all    # 全部已跟踪文件
```

禁止在代码、测试、夹具、文档、提交信息或 tag 中出现真实测试邮箱、SMTP 密码、
七牛 AK/SK、服务器地址或 SSH 信息。使用 `example.com` 占位。若密钥已进入历史，
按 `AGENTS.md` 处理：用 `git filter-repo` 重写全部历史与 tag，强制推送并轮换凭据。

## 发布

1. 确认 `cargo fmt --all --check`、Clippy、测试全绿。
2. 行为或默认值变更时更新 README 与 `docs/`。
3. 使用 `type(scope): 摘要` 提交。
4. 打 `vX.Y.Z` tag，推送提交与 tag。
5. `Release` 工作流构建 x86_64/aarch64 musl 归档与 `SHA256SUMS`。
   下载归档使用 `x86_64-linux-musl` 这类面向用户的名称；内部 Rust target 仍是
   `x86_64-unknown-linux-musl`，只是省略了空的 vendor 字段 `unknown`。
   不构建 32 位 x86。
6. 校验 Release 资产，并在测试主机完成安装验证。

CI 在 push 与 PR 上执行格式、Clippy 与完整测试；失败时以注解输出失败用例。
