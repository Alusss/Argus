# 架构

Argus 是单二进制 Linux 监控守护进程：同步线程、直接解析 `/proc` 与 `/sys`、
紧凑的磁盘格式；没有数据库、异步运行时或 C 依赖。

## 进程模型

一个进程，两个长期执行单元：

| 线程 | 职责 |
|---|---|
| `collector` | 按 `storage.sample_interval_secs` 休眠，采集一条样本并追加到当天文件。 |
| 主线程 | 处理信号，每 30 秒执行一次调度，退出时刷新汇总。 |

守护进程对 `<data_dir>/argus.lock` 加排他 `flock`，防止两个实例写同一目录。
SIGTERM/SIGINT 会干净地停止两个线程。

## 采集

每个基础节拍读取的核心指标：

- CPU 时间计数与各核心忙碌率（`/proc/stat`）、内存（含 available/缓存/
  buffers/脏页/回写，`/proc/meminfo`）、负载（`/proc/loadavg`）、运行时间、
  PSI（`/proc/pressure/*`）。
- 磁盘吞吐、利用率和平均延迟（`/proc/diskstats`）。
- 网卡计数、包速率、错误与丢包（`/proc/net/dev`）。

慢变量或高开销指标按独立周期刷新，期间复用上一次的值：

| 分组 | 默认 | 来源 |
|---|---|---|
| 磁盘用量 | 60 秒 | 各挂载点 `statvfs` 与 inode |
| 连接数 | 30 秒 | `/proc/net/sockstat` |
| 进程数 | 60 秒 | 遍历 `/proc/<pid>/stat` |
| 健康项 | 60 秒 | 文件描述符、熵池、conntrack |
| 温度 | 60 秒 | hwmon 与 thermal zone |

这样峰值与速率仍然准确，同时避免每 10 秒全量扫描 `/proc`。配置见
`storage.granularity`。

网卡按地址判断公网/内网，`[network]` 的显式覆盖优先。速率用计数器差除以两次
采样的墙钟窗口，虚拟机暂停或时钟跳变不会产生虚假吞吐峰值。每日总量使用相邻
样本的累计计数器差值（首个样本或计数器重置时回退到速率积分），因此守护进程重启
或调度间隙不会丢失流量。

## 上行流量额度

`[uplink] enabled = true` 时，报告流水线对截止自然月的每日汇总
`public.tx_total` 求和；当前未结束的一天按截止时间从原始采样现场汇总，因此
在次日汇总生成前，时报/日报的月累计也是准确的。图表按报告周期使用
5 分钟（时报）、小时（日报）、天（周报/月报）、周（季报）或月（半年报/年报）
粒度；结果作为独立模型附加到报告，采集线程与调度器保持解耦。

## 存储布局

```
<data_dir>/
├── argus.lock             # 守护进程排他锁
├── state.json             # 安装时间、已发送报告、最近清理
├── samples/
│   └── YYYY-MM-DD.bin     # 魔数 + 长度前缀 MessagePack 记录
├── summaries/
│   └── YYYY-MM-DD.json    # 紧凑每日汇总
├── reports/
│   ├── hourly/YYYY-MM-DDTHH.html
│   ├── daily/YYYY-MM-DD.html
│   ├── weekly/YYYY-Www.html
│   └── ...
└── logs/                  # 日志不在默认路径时的轮转目录
```

样本每个节拍追加并 flush；汇总、报告与状态使用临时文件加 rename 原子写入。
读取时忽略截断的尾部记录，崩溃不会破坏之前的样本。

每日汇总约 3-6 KB，包含日报使用的 24 小时画像；原始采样过期后，周报及更长周期
仍依赖这些汇总。

## 报告流水线

1. 调度器计算每种已启用报告最近一次应发送时间。
2. 按配置时区构造周期。时报覆盖上一个完整小时，保留精确的
   `(start, end)` 时间戳窗口；更长周期覆盖已结束的本地自然日。
3. 加载数据：
   - 时报：窗口内原始采样，现场汇总。
   - 日报及更长：每日汇总（日报额外使用 24 小时画像）。
4. `aggregate` 合并指标、峰值、告警、挂载点、网卡与流量。
5. `charts` 渲染 PNG。时报使用 4 张 1200×300 紧凑图表（CPU、内存、网络、
   上行流量）；其他报告使用 1200×400 的完整图表集。上行流量图仅在
   `[uplink] enabled = true` 时生成。HTML 以 100% 宽度显示，桌面与移动端都填满
   可用卡片，不留下固定宽度造成的右侧空白。所有图表覆盖完整窗口：时报 12 个 5 分钟桶，
   日报 24 个小时点，更长周期每个自然日一个点；缺失数据画成空白，不压缩时间轴。
6. `html` 生成自包含文档。邮件使用 CID 内嵌图片；托管副本使用 data URI。
7. 报告保存到 `reports/<kind>/<key>.html`。
8. 投递模式决定后续行为：
   - `full`：仅邮件发送完整 HTML，不上传；
   - `link`：上传 HTML 到 Kodo，邮件发送摘要预览 + 链接；
   - `both`：上传 HTML 到 Kodo，同时邮件发送完整 HTML。
   - `auto`：HTML 体积小发完整邮件，体积大发 Kodo 链接；Kodo 未配置或上传失败时，
     发送完整 HTML 并附带自包含 HTML 附件。
   `link` 模式下上传失败且 `email.fallback_to_full_email = true` 时，回退为完整邮件。
9. 发送成功记录到 `state.json`。失败按指数退避重试，上限 1 小时；
   周期内没有样本则标记 `empty`，不重试。

周期开始时间早于 `installed_at` 的报告会被跳过。`catch_up_hours` 控制重启后
最近一期错过的报告迟到多久仍可补发；每种报告只发送最近一期，更早的遗漏周期不回填。

## 语言

`general.language` 可选。显式 `zh` 或 `en` 始终优先。未配置时依次检查
`LC_ALL`、`LC_MESSAGES`、`LANG`、`/etc/locale.conf` 与 `/etc/default/locale`。
简体中文 locale（`zh_CN`、`zh_SG`、`zh-Hans`）使用中文，其余一律英文。

## 保留与配额

启动时及每 6 小时清理一次：

1. 删除超过 `retention_days` 的原始采样，但仅在对应汇总存在时删除。
2. 删除超过 `summary_retention_days` 的每日汇总。
3. 删除超过 `report_retention_days` 的报告。
4. 数据目录超过 `max_size_mb` 时，先删最旧时报，再删其他报告，
   再删旧样本，最后删旧汇总。

日志按 `logging.max_size_mb` 轮转，最多保留 `logging.backups` 份。

## 设计取舍

- 直接解析避免引入指标库及其依赖面。
- 10 秒级采集用同步线程足够，内存占用低。
- 长度前缀 MessagePack 紧凑，且能容忍尾部截断。
- 每日汇总把长期报告与原始数据保留解耦。
- HTML 自包含，邮件与托管都不需要额外资源。
