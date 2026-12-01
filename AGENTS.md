# Argus 项目规范

> 本文件约束 `Alusss/Argus` 仓库内的开发、提交、发布与文档维护。
> 与全局规范冲突时，密钥、隐私与生产安全要求以更严格者为准。

## 1. 项目定位与架构不变量

- 纯 Rust、单静态二进制、无数据库、无运行时依赖；仅面向 Linux `/proc` 与 `/sys`。
- 两个执行单元：一个采集线程 + 主线程调度循环。不要引入 tokio、sysinfo 或 C 依赖。
- 原始采样按天追加写入 `samples/YYYY-MM-DD.bin`（长度前缀 MessagePack）；
  每日汇总写入 `summaries/YYYY-MM-DD.json`；报告写入 `reports/<kind>/<key>.html`。
- 报告周期：时报、日报、周报、半月报、月报、季报、半年报、年报。
  时报覆盖上一个完整小时，使用 12 个 5 分钟桶和 3 张紧凑图表。
- 默认开启：时报、日报、周报、月报；其余默认关闭。
- 采集粒度：`storage.sample_interval_secs` 为基础节拍；
  `storage.granularity` 控制磁盘用量、连接数、进程数、健康项、温度的独立周期。
  慢指标在两次刷新之间复用缓存值，禁止每个节拍全量扫描 `/proc`。
- 报告语言：`general.language` 显式配置优先；未配置时按系统 locale 自动判断，
  仅简体中文 locale 使用中文，其余一律英文。
- 配置只有一个文件 `/etc/argus.conf`；模板在 `assets/config/argus.conf.{en,zh}.toml`，
  任何新增配置项必须同时更新两个模板、`Config::default()`、校验逻辑与文档。

## 2. 构建、测试与提交前检查

```bash
export PATH="$HOME/.cargo/bin:$PATH"
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

- 提交前必须三项全绿；CI 使用 stable 工具链，本地版本不作为唯一依据。
- 只提交本任务涉及的文件，禁止 `git add -A` / `git add .`。
- 提交信息使用 `type(scope): 摘要`，写清改了什么、为什么；禁止在提交信息中写密钥、
  测试邮箱、服务器地址或账号。
- 推送、打 tag、触发 Release 前必须确认；Release 由 `v*` tag 触发。

## 3. 隐私与密钥红线（最高优先级）

以下内容**永远不得**出现在工作树、提交、tag、Release 资产、CI 日志、文档或提交历史中：

- SMTP 用户名、密码、应用授权码、发件人/收件人真实邮箱；
- 七牛云 AK/SK、bucket 私有信息、绑定域名；
- 测试服务器 IP、SSH 端口、root 账号、私钥；
- 任何真实账号、令牌、Cookie、私钥、证书私钥。

规则：

1. 配置模板、示例、测试夹具只能使用空字符串或 `example.com` / `example.org` 占位。
2. 本机验证配置放在仓库外（如 `/etc/argus.conf`、`/tmp/argus-test.conf`），
   并确保权限 `0600`；不得复制进仓库。
3. 发现历史中曾出现真实密钥或账号时，视为安全事件：
   - 立即停止推送并评估影响范围；
   - 使用 `git filter-repo --replace-text` 清理全部历史（含 tag）；
   - 强制推送 `main` 与所有受影响 tag；
   - 删除过时的 tag 与 Release（保留当前版本即可）；如必须保留旧版本，
     则删除并重建旧 tag 触发 Release，确认归档内不再包含敏感内容；
   - 通知用户轮换已暴露的凭据；GitHub 仍可能保留不可达对象，必要时联系支持清理；
   - 在清理完成前不得继续发布。
4. 禁止为了“方便复现”把真实凭据写入 issue、PR、README、测试或提交信息。
5. 提交前运行 `scripts/check-secrets.sh`（或等价的暂存区扫描）；
   命中即阻断提交，先清理再继续。

## 4. 代码与性能约定

- 先读后改，最小改动；不顺手重构无关文件，不批量格式化。
- 采集与汇总路径避免每 tick 重建全量数据；慢指标按 `storage.granularity` 缓存。
- 报告生成只为当前报告类型构建所需数据：时报不计算 24 小时画像，
  日报才计算 `hourly_profile`，其他周期不构造逐日点。
- 容量回收顺序：旧时报 → 其他旧报告 → 旧原始采样 → 旧每日汇总；
  原始采样只有在对应每日汇总存在后才可删除。
- 图表使用纯 Rust `plotters` + 内置 `DejaVuSans.ttf`；字体注册只执行一次。
- 新增报告类型必须覆盖：枚举/解析/标签、调度、周期、聚合、图表、HTML、CLI、
  状态输出、配置模板、README、测试。

## 5. 文档与发布

- `README.md` 与 `README.zh-CN.md` 必须保持板块、命令、默认值、配置项一致；
  任何行为变更同步更新两份 README 与 `docs/`。
- 文档中的版本号使用占位符 `vX.Y.Z`，不写未发布的真实版本。
- 发布流程：测试全绿 → 提交 → 打 `vX.Y.Z` tag → 推送 main 与 tag →
  确认 CI 与 Release 资产（x86_64/aarch64 musl + `SHA256SUMS`）→ 部署验证。
- 发布后验证至少包括：`argus check`、`argus status`、一次报告生成、
  一次邮件发送（使用仓库外配置）、服务重启后调度正常。
