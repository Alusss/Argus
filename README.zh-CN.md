# Argus

**轻量级 Linux 服务器监控与定时 HTML 报告。**

Argus 是一个单文件、自托管的 Linux 服务器监控守护进程。它从 `/proc` 和 `/sys`
采集 CPU、内存、磁盘、网络与系统健康指标，保存紧凑的每日汇总，绘制图表，并通过
邮件发送中英双语 HTML 报告。报告也可以上传到七牛云 Kodo，以链接形式发送；
`auto` 模式会根据 HTML 体积自动选择完整邮件或链接投递。

[English](README.md)

项目文档：[架构](docs/zh-CN/architecture.md) ·
[配置](docs/zh-CN/configuration.md) · [运维](docs/zh-CN/operations.md) ·
[开发](docs/zh-CN/development.md)

## 为什么选择 Argus

- **一个静态二进制文件。** 不需要数据库、Agent 或运行时依赖。
- **资源占用低。** 直接解析 `/proc` 与 `/sys`，只有一个采集线程和一个调度线程。
  10 秒采样间隔通常只占用几 MB 内存。
- **报告易读。** 图表、表格、告警、分析与结论，支持中文和英文。时报保持紧凑，
  日报增加小时画像，周报及更长周期增加逐日/逐月概览表。
- **生产级指标。** 除 CPU、内存、磁盘与流量外，还包含各核心 CPU 峰值、PSI
  停顿、可用内存/缓存/脏页、inode 使用率、磁盘利用率/延迟、网卡错误与丢包。
- **CDT 上行额度。** 可选月度公网上行统计，带免费额度进度、60/80/90/100%
  可配置预警，以及安装期中国大陆/海外机房识别。
- **八种报告周期。** 时报、日报、周报、半月报、月报、季报、半年报、年报，均可独立开关。
- **邮件优先、智能投递。** 完整 HTML 邮件内嵌图表；可选七牛云 Kodo；`auto`
  模式对大报告使用链接，Kodo 不可用时回退为完整邮件 + HTML 附件。
- **面向小服务器。** 适用于 Debian、Ubuntu、CentOS/RHEL、Rocky、AlmaLinux 等
  使用 systemd 的发行版，支持 x86_64 与 aarch64。

## 环境要求

- Linux，提供 `/proc` 与 `/sys`（任何现代发行版）。
- 使用随附的服务单元时需要 systemd。
- 64 位 x86_64 或 aarch64。不提供 32 位 x86：现代 systemd 发行版与监控负载
  已以 64 位为主，单独维护签名的 32 位产物只会增加风险，没有实际收益。
- 安装需要 root 权限。守护进程以 root 运行以便读取全部指标；systemd 单元已附加
  安全加固。

## 安装

### 一键安装（全球）

```bash
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/install.sh | sudo bash
```

### 一键安装（中国，ghproxy.net）

```bash
curl -fsSL --retry 3 -o /tmp/argus-install.sh \
  https://ghproxy.net/https://raw.githubusercontent.com/Alusss/Argus/main/install-cn.sh
sudo bash /tmp/argus-install.sh
```

安装程序会先询问语言，再询问是否现在配置邮件。如果跳过邮件，守护进程仍会运行，
报告保存在 `/var/lib/argus/reports`；之后可在 `/etc/argus.conf` 的 `[email]` 段配置。

非交互示例：

```bash
# 英文默认值，无提示
curl -fsSL .../install.sh | sudo bash -s -- --lang en
# 中文默认值，无提示
curl -fsSL .../install.sh | sudo bash -s -- --lang zh
# 固定版本
curl -fsSL .../install.sh | sudo bash -s -- --version vX.Y.Z
```

### 手动安装

从 [Releases](https://github.com/Alusss/Argus/releases) 下载对应架构的压缩包，然后：

```bash
# 解压前先校验和（不匹配即中止）。
sha256sum -c SHA256SUMS --ignore-missing
# Release 归档与 SHA256SUMS 另附 cosign 无密钥签名。如需验证来源真实性，
# 安装 cosign 后可执行：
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

### 从源码构建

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

## 快速开始

```bash
argus setup                 # 交互式向导，写入 /etc/argus.conf
argus check                 # 校验配置、目录与邮箱地址
argus collect-once          # 打印一次实时采样
argus summary --all         # 生成缺失的每日汇总
argus report --kind daily --no-email
argus test-email            # 发送测试邮件
argus status                # 查看存储、计划与最近发送记录
systemctl status argus
```

新安装的守护进程会等待第一个完整报告周期后再发送定时报告，避免收到大量空数据。
如需立即生成，请使用 `argus report`。

## 报告内容

每份报告包含：

- 顶部状态横幅与总体结论。
- KPI 卡片：CPU、内存、磁盘峰值、公网流量、数据覆盖率。
- 基于规则的分析与告警（CPU、内存、Swap、磁盘、负载、温度、带宽、覆盖率、
  阈值持续时间）。
- 按周期区分版式：时报紧凑、日报增加 24 小时画像、周报及更长周期增加
  逐日/逐月概览表。
- 纯 Rust `plotters` 绘制的 PNG 图表：CPU/内存平均与峰值、负载、温度、
  公网吞吐、各挂载点磁盘使用率、周报及以上周期的磁盘使用率趋势，以及启用
  `[uplink]` 时按周期粒度的上行流量图。
- 表格：系统信息、各核心 CPU 峰值、CPU 细分、内存明细、PSI、磁盘使用/inode、
  磁盘利用率/延迟、网卡错误/丢包、月度上行额度状态与告警阈值。
- 纯文本备选内容，兼容拒绝 HTML 的邮件客户端。

| 报告 | 覆盖周期 | 默认 |
|---|---|---|
| 时报 | 上一个整点小时 | 启用，每小时 |
| 日报 | 前一天 | 启用，08:00 |
| 周报 | 上一个 ISO 周 | 启用，08:00 |
| 半月报 | 1–15 日或 16 日–月末 | 禁用 |
| 月报 | 上一个自然月 | 启用，08:00 |
| 季报 | 上一个季度 | 禁用 |
| 半年报 | 上一个半年 | 禁用 |
| 年报 | 上一个自然年 | 禁用 |

时报仅使用 `send_time` 的分钟部分，例如 `"00:05"` 表示每小时第 5 分钟发送。
所有计划使用配置的时区。`reports.catch_up_hours` 控制服务重启后最近一期错过的报告
迟到多久仍可补发（默认 24 小时）。恢复时每种报告只补发最近一期，更早的遗漏周期不回填。
周期开始时间早于首次安装时间的报告会被跳过。

## 配置

全部选项位于一个 TOML 文件：`/etc/argus.conf`。安装后的文件按安装时选择的语言
完整注释。仓库中的模板是完整参考：

- [英文模板](assets/config/argus.conf.en.toml)
- [中文模板](assets/config/argus.conf.zh.toml)

主要配置段：

| 配置段 | 用途 |
|---|---|
| `[general]` | 主机名、时区、报告语言、数据目录 |
| `[logging]` | 日志路径、级别、轮转大小与备份数 |
| `[storage]` | 基础采样间隔、落盘策略、分组采集粒度、保留天数、容量上限 |
| `[collect]` | 可选采集器、挂载点与网卡排除 |
| `[network]` | 公网/内网带宽上限与网卡覆盖 |
| `[uplink]` | 公网上行流量月度统计、免费额度与位置元数据 |
| `[delivery]` | 投递模式：full、link、both 或 auto |
| `[email]` | SMTP 凭据、发件人、收件人、失败回退策略 |
| `[kodo]` | 七牛云 Kodo 凭据、存储空间、域名、对象前缀 |
| `[alerts]` | 警告与严重阈值 |
| `[reports]` | 补发窗口与各报告计划 |

### 采集粒度

一个基础节拍（`storage.sample_interval_secs`，默认 10 秒）负责变化快的指标。
高开销或慢变量按各自周期刷新，两次刷新之间复用上一次的值，因此报告精度不受影响，
又不必每个节拍都扫描 `/proc` 与 `/sys`：

| 分组 | 默认 | 依据 |
|---|---|---|
| CPU、内存、负载、PSI、磁盘吞吐、网络 | 10 秒 | 峰值与速率需要足够细的采样 |
| 连接数 | 30 秒 | socket 数量变化较慢 |
| 磁盘用量、进程数、健康项、温度 | 60 秒 | statvfs 与全量 `/proc` 扫描开销较高 |

每组都可在 `[storage.granularity]` 中配置。低于基础节拍的值会按基础节拍生效；
`0` 表示跟随基础节拍。

原始采样默认 `sample_sync = "batch"`，最多每 `sample_sync_secs`（默认 300 秒）
执行一次 fsync，而不是每条采样都 fsync。这样以很小的断电丢失窗口换取显著更低的
写入放大；需要逐条持久化可设为 `"always"`，完全交给内核回写可设为 `"never"`。

图表始终覆盖完整报告窗口。缺失的小时或日期会显示为空白，时报横轴会明确标出小时
终点（例如 `07:00–08:00`），因此部分数据不会让图表看起来比报告周期更短。
图表按 1200 px 渲染并以 100% 宽度显示，桌面端填满报告卡片，移动端自动缩放；
配置的公网带宽在接近实际流量时以虚线参考线绘制。

### 报告语言

`general.language` 默认被注释掉。未配置时，Argus 依次读取 `LC_ALL`、
`LC_MESSAGES`、`LANG`，再读取 `/etc/locale.conf` 与 `/etc/default/locale`。
简体中文 locale（`zh_CN`、`zh_SG`、`zh-Hans`）使用中文报告，其他语言一律使用英文。
在 `/etc/argus.conf` 中显式设置 `language = "zh"` 或 `"en"` 时，始终以配置为准。

校验并应用修改：

```bash
argus check
sudo systemctl restart argus
```

### 上行流量额度（阿里云 CDT）

月度上行流量功能**默认关闭**，需要 CDT 免费流量统计时再开启：

```toml
[uplink]
enabled = true
alert_enabled = true
free_quota_gb = 20.0          # 中国大陆；海外通常为 200.0
warning_thresholds = [60, 80, 90, 100]
```

- 报告展示本周期上行流量、从截止月月初到截止时间的累计、剩余额度与额度进度条。
- 时报/日报增加第 4 张图，长周期增加对应图表，按 5 分钟、小时、天、周或月聚合。
- `alert_enabled` 仅在 `enabled = true` 时生效；额度预警还要求 `free_quota_gb > 0`。
- 位置字段（`public_ip`、`country`、`region`、`city`、`location_source`）由
  `argus geo detect --write` 或安装程序写入；存在时才显示在报告系统信息中。
- 额度单位为十进制 GB（10^9 字节），与云计费一致；月累计从截止月份本地时间
  月初开始。
- 与 Argus 其他网络指标一样按网卡统计。云主机若公网与 VPC 流量共用一张网卡，
  计数可能包含内网流量；请把它当作保守的额度预警，而不是 EIP 账单级统计。

### 邮件

QQ 邮箱示例（请使用独立授权码，不要使用账号密码）：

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

`argus test-email` 会向所有配置的收件人发送一封测试邮件。
`argus test-email --to someone@example.com` 可临时覆盖收件人。

### 七牛云 Kodo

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

四种投递模式：

| 模式 | 行为 |
|---|---|
| `full` | 仅邮件发送完整 HTML，不上传 Kodo（默认）。 |
| `link` | 完整 HTML 上传 Kodo，邮件发送摘要预览 + 查看链接。 |
| `both` | 完整 HTML 上传 Kodo，同时邮件发送完整 HTML。 |
| `auto` | HTML 体积小时直接发送完整邮件；体积大时发送 Kodo 链接。Kodo 未配置或上传失败时，发送完整 HTML 邮件，并附带自包含 HTML 报告作为附件。 |

`auto` 以邮件正文 HTML（不含图片附件）对比 `[delivery] auto_max_html_kb`
（默认 90 KB，低于常见的 100-102 KB 客户端截断阈值）。`link` 模式下，
`email.fallback_to_full_email = true` 会在上传失败时改为发送完整报告；
`both` 模式即使上传失败也仍发送完整邮件。上传的 HTML 以 data URI 内嵌图表，完全自包含。
旧配置中的 `kodo.enabled` 与 `email.link_only_with_kodo` 仍兼容，新配置请使用
`[delivery] mode`。

对象键是确定性的，例如：

```
argus/reports/web-01/daily/2026-11-30.html
argus/reports/web-01/monthly/2026-11.html
```

### 存储与保留

默认数据目录：`/var/lib/argus`。

```
/var/lib/argus/
├── samples/      # 原始采样，每天一个 MessagePack 文件
├── summaries/    # 每日 JSON 汇总（体积小，长期保留）
├── reports/      # 生成的 HTML 报告
├── logs/         # 轮转日志备份
├── state.json    # 发送状态与首次安装时间
└── argus.lock    # 单实例锁
```

默认值：

- 原始采样：30 天 **或** 1 GB，先到先清理。
- 每日汇总：默认 400 天，足够生成年报。若启用了更长周期报告，
  `auto_summary_retention` 会自动延长到所需历史：周报 30、月报 70、
  季报 130、半年报 220、年报 400 天。
- 生成的 HTML 报告：90 天。
- 日志：单文件 10 MB，保留 5 个备份。

清理总是从最旧的数据开始。只有在每日汇总存在后才会删除对应原始采样，因此长期报告
不会因原始数据过期而失效。容量清理不会删除启用报告所需历史窗口内的每日汇总。
设置 `storage.max_size_mb = 0` 可关闭容量上限。

### 日志

默认日志：`/var/log/argus.log`。格式：

```
2026-11-30T08:00:01.234+08:00  INFO argus::scheduler: report generated kind="daily" period="2026-11-29" ...
```

级别：`trace`、`debug`、`info`、`warn`、`error`。按大小轮转，备份位于
`<data_dir>/logs`。

### 公网与内网带宽

网卡默认按地址作用域分类：全局单播视为公网，RFC1918/链路本地/回环视为内网。
在云主机上，如果网卡只有内网地址而公网 IP 由服务商映射，请显式指定：

```toml
[network]
public_interfaces = ["eth0"]
private_interfaces = ["eth1"]
```

以 Mbit/s 设置上下行带宽上限后，即可计算利用率并触发带宽告警。流量总量由每秒速率
积分得到，因此网卡计数重置和首次采样不会产生异常总量。

## 命令行

```
argus run                     运行守护进程（systemd 使用）
argus init [--lang en|zh]     写入新的带注释配置
argus setup                   交互式向导
argus check                   校验配置与环境
argus collect-once [--json]   打印一次实时采样
argus summary [--all]         生成每日汇总
argus report --kind daily     立即生成报告
argus test-email [--to ADDR]  发送测试邮件
argus status [--json]         查看存储、计划与发送记录
argus geo detect [--write]    识别公网 IP/位置，可选写入配置
argus version                 打印版本
```

`report` 支持 `--date YYYY-MM-DD`（周期内任意一天）或 `--period KEY`
（例如 `2026-11`、`2026-W48`、`2026-Q3`、`2026-12-01T07`）。时报可用
`--hour 0-23` 指定整点小时（默认上一个完整小时）。`--no-email` 只保存报告，不发送邮件。

## 服务管理

```bash
systemctl status argus
systemctl restart argus
journalctl -u argus -n 100 --no-pager
tail -f /var/log/argus.log
```

服务单元使用 `ProtectSystem=strict`，仅允许写入 `/var/lib/argus` 与 `/var/log`。
如果修改 `general.data_dir` 或 `logging.file`，请同步修改
`/etc/systemd/system/argus.service` 中的 `ReadWritePaths`。

## 故障排查

**服务启动后立即退出**

```bash
journalctl -u argus -n 50 --no-pager
argus check
```

常见原因：另一个实例持有 `/var/lib/argus/argus.lock`、数据目录不可写、配置无效。

**收不到邮件**

```bash
argus check
argus test-email
```

检查 SMTP 主机、端口与加密方式。465 端口通常使用 `tls`，587 端口通常使用
`starttls`。QQ 邮箱与 Gmail 开启两步验证后需要使用独立授权码。也请检查垃圾邮件箱。

**Kodo 上传失败**

检查存储空间、Access Key、Secret Key 与域名。默认上传地址
`https://upload.qiniup.com` 适用于大多数区域；如存储空间要求区域端点，请替换。
401 `BadToken` 表示 AK/SK 不匹配或 bucket 不属于该账号；首次上传前访问域名根路径
返回 404 属于正常现象。

**报告有数据缺口**

`argus status` 会显示采样与汇总覆盖情况。缺口通常意味着服务停止或主机离线。
每日汇总会在可能时从原始采样自动重建。

**缺少某项指标**

部分指标依赖内核特性：PSI 需要 Linux 4.20+，温度需要 hwmon 传感器，conntrack
需要 `nf_conntrack` 模块。缺失的指标会被省略，而不是记为 0。

## 卸载

```bash
# 保留配置与数据
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/uninstall.sh | sudo bash

# 删除全部内容
curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/uninstall.sh | sudo bash -s -- --purge --yes
```

## 安全

- 配置文件权限为 `0640`，其中包含 SMTP 与 Kodo 凭据，请确保仅 root 可读。
- Argus 只向你配置的 SMTP 服务器与 Kodo 端点发送数据，没有遥测，也不依赖第三方服务。
- systemd 单元启用 `NoNewPrivileges`、`ProtectSystem=strict`、`ProtectHome`、
  `PrivateTmp`、`MemoryDenyWriteExecute` 与受限地址族。
- 报告 HTML 在本地生成并转义，主机名与标签无法注入标记。

## 开发

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
./scripts/check-secrets.sh
```

源码结构、扩展方式与发布流程见 [docs/zh-CN/development.md](docs/zh-CN/development.md)，
完整文档索引见 [docs/zh-CN/README.md](docs/zh-CN/README.md)。

代码结构：

```
src/collector/   /proc 与 /sys 解析
src/summary.rs   每日聚合
src/report/      周期、聚合、图表、HTML、分析
src/delivery/    SMTP 与七牛云 Kodo
src/scheduler.rs 调度、重试、清理
src/storage.rs   采样、汇总、报告、状态
src/setup.rs     交互式向导
src/cli.rs       命令行接口
```

## 许可证

MIT，详见 [LICENSE](LICENSE)。
