# 配置参考

Argus 只读取一个 TOML 文件：`/etc/argus.conf`。安装后的文件按安装语言完整注释。
权威示例是两份模板：

- [中文模板](../../assets/config/argus.conf.zh.toml)
- [英文模板](../../assets/config/argus.conf.en.toml)

修改后先校验再重启：

```bash
argus check
sudo systemctl restart argus
```

未知键、非法范围与互相矛盾的设置会被拒绝。文件可能包含 SMTP 与 Kodo 凭据，
应归 root 所有、`argus` 组可读（权限 0640）。

## `[general]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `hostname` | `""` | 留空使用系统主机名，否则作为报告显示名。 |
| `timezone` | `"Asia/Shanghai"` | 周期、计划与日志使用的 IANA 时区。 |
| `language` | 注释掉 | `"zh"` 或 `"en"`；未配置时按系统 locale 自动判断。 |
| `data_dir` | `"/var/lib/argus"` | 绝对路径，服务用户必须可写。 |

语言自动判断依次检查 `LC_ALL`、`LC_MESSAGES`、`LANG`，再读
`/etc/locale.conf` 与 `/etc/default/locale`。简体中文 locale（`zh_CN`、`zh_SG`、
`zh-Hans`）使用中文，其余一律英文。显式配置始终优先。

## `[logging]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `file` | `"/var/log/argus.log"` | 绝对路径。 |
| `level` | `"info"` | `trace`、`debug`、`info`、`warn`、`error`。 |
| `max_size_mb` | `10` | 达到该大小轮转，1-1024 MB。 |
| `backups` | `5` | 保留的轮转文件数，1-100。 |

轮转文件位于 `<data_dir>/logs`。

## `[storage]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `sample_interval_secs` | `10` | 快速指标的基础节拍，5-300 秒。 |
| `sample_sync` | `"batch"` | 原始采样落盘策略：`batch`、`always` 或 `never`。 |
| `sample_sync_secs` | `300` | `batch` 模式下两次 fsync 的最大间隔，5-3600 秒。 |
| `retention_days` | `30` | 原始采样保留天数，1-3650。 |
| `max_size_mb` | `1024` | 数据目录配额；`0` 表示不限制。 |
| `summary_retention_days` | `400` | 每日汇总保留天数，30-36500。 |
| `auto_summary_retention` | `true` | 自动延长汇总保留期以覆盖最长启用报告。 |
| `report_retention_days` | `90` | HTML 报告保留天数，1-3650。 |

### 采样落盘策略

`sample_sync` 控制原始采样的 fsync 频率：

- `batch`（默认）最多每 `sample_sync_secs` 执行一次 fsync。显著降低 SSD/SD 卡
  写入放大，同时把断电最坏丢失窗口限制在该时间内。
- `always` 每条采样都 fsync，持久性最强，但每个采样周期都会产生一次 fsync。
- `never` 不做周期性 fsync，交给内核回写。正常退出仍会 flush，但崩溃时可能
  丢失更多数据。

写入每日汇总前，Argus 会强制同步一次采样，保证汇总不会早于其原始数据落盘。

### 关键数据保留

原始采样是短期工作数据：每日汇总一旦生成，周报到年报都只需汇总即可重建。
默认原始采样保留 30 天，每日汇总保留 400 天，约覆盖完整一年并留有余量。
`auto_summary_retention = true` 会把汇总保留期自动提升到最长启用报告所需的历史
（周报 30、月报 70、季报 130、半年报 220、年报 400 天）。容量清理不会删除
该必要窗口内的每日汇总。

### `[storage.granularity]`

慢变量与高开销指标独立刷新，两次刷新之间复用上一次的值。低于基础节拍的值按基础
节拍生效；`0` 表示跟随基础节拍。

| 配置项 | 默认值 | 覆盖指标 |
|---|---|---|
| `disk_usage_secs` | `60` | 文件系统用量与 inode |
| `connections_secs` | `30` | TCP/UDP 连接数 |
| `processes_secs` | `60` | 遍历 `/proc` 的进程数 |
| `health_secs` | `60` | 文件描述符、熵池、conntrack |
| `temperature_secs` | `60` | hwmon 与 thermal 温度 |

CPU、内存、负载、PSI、磁盘吞吐与网络速率始终使用基础节拍。默认值兼顾峰值精度
与扫描开销。

## `[collect]`

`pressure`、`temperature`、`network_connections`、`processes`、
`file_descriptors`、`entropy`、`conntrack`、`disk_io` 默认全部为 `true`。
`mount_exclude` 与 `interface_exclude` 支持 Shell 通配符，回环接口始终排除。
关闭某项只会让报告缺少对应指标，不改变其他分组的刷新周期。

## `[network]`

`public_uplink_mbps`、`public_downlink_mbps`、`private_uplink_mbps`、
`private_downlink_mbps` 为带宽上限（Mbit/s），未知填 `0`。网卡默认按地址判断
公网/内网；`public_interfaces` 与 `private_interfaces` 可显式覆盖，同一网卡不能
同时出现在两边。

## `[uplink]`

面向阿里云 CDT 免费流量场景的月度公网上行统计。功能默认关闭；安装程序仍会
静默尝试识别机房位置，仅在成功时写入额度。

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `enabled` | `false` | 统计、图表与预警总开关。 |
| `alert_enabled` | `false` | 额度预警；仅在 `enabled = true` 且 `free_quota_gb > 0` 时生效。 |
| `free_quota_gb` | `0.0` | 十进制 GB（10^9 字节）。安装程序对中国大陆填 20，海外填 200。 |
| `warning_thresholds` | `[60, 80, 90, 100]` | 占额度百分比阈值；重复值忽略并排序。 |
| `public_ip` | `""` | 由 `argus geo detect --write` 写入；存在时显示在报告中。 |
| `country` | `""` | 位置服务返回的国家代码。 |
| `region` | `""` | 省/州/地区。 |
| `city` | `""` | 城市。 |
| `location_source` | `""` | 位置来源服务。 |

月累计从报告截止时间所在月份的本地时间月初开始。报告展示周期总量、月累计、
剩余额度、使用率与配置阈值。手动检测见[运维文档](operations.md#上行流量额度)。

## `[delivery]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `mode` | `"full"` | `full` = 仅邮件完整 HTML；`link` = 预览 + Kodo 链接；`both` = Kodo 上传 + 完整邮件；`auto` = 小 HTML 发完整邮件，大 HTML 发 Kodo 链接。 |
| `auto_max_html_kb` | `90` | auto 模式邮件 HTML 阈值，16-1024 KB。 |

`link` 与 `both` 需要 `[kodo]` 凭据、bucket 与域名。`auto` 在配置了 Kodo 时使用
Kodo；未配置或上传失败时，发送完整 HTML 邮件并附带自包含 HTML 报告。旧配置没有 `[delivery]` 时，
仍按 `kodo.enabled` 与 `email.link_only_with_kodo` 推导。

## `[email]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `enabled` | `false` | 关闭时报告仍保存在本地。 |
| `smtp_host` | `""` | 只填主机名，例如 `smtp.qq.com`。 |
| `smtp_port` | `465` | 465 隐式 TLS，587 STARTTLS，25 明文。 |
| `smtp_security` | `"tls"` | `tls`、`starttls` 或 `none`。 |
| `smtp_username` | `""` | 多数服务商要求完整邮箱地址。 |
| `smtp_password` | `""` | 应用专用授权码，不要使用登录密码。 |
| `from` | `""` | SMTP 服务器允许的发件地址。 |
| `from_name` | `"Argus"` | 发件人显示名。 |
| `recipients` | `[]` | 一个或多个收件人。 |
| `subject_prefix` | `"[Argus]"` | 主题前缀。 |
| `timeout_secs` | `30` | 5-300 秒。 |
| `fallback_to_full_email` | `true` | `link` 模式下上传失败时发送完整 HTML。 |

启用邮件时，`smtp_host`、`from` 与至少一个收件人为必填。

## `[kodo]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `access_key` | `""` | 七牛 API 凭证。 |
| `secret_key` | `""` | 七牛 API 凭证。 |
| `bucket` | `""` | 存储空间名称。 |
| `domain` | `""` | 公开/CDN 域名，必须以 `https://` 开头。 |
| `upload_host` | `"https://upload.qiniup.com"` | 特殊区域可替换。 |
| `key_prefix` | `"argus/reports/"` | 对象键前缀。 |
| `timeout_secs` | `30` | 5-300 秒。 |

`[delivery] mode` 为 `link`、`both` 或 `auto` 时使用 Kodo。旧配置的
`kodo.enabled` 仍兼容。

对象键格式：`<key_prefix><hostname>/<kind>/<period-key>.html`。

## `[alerts]`

| 配置项 | 默认值 | 建议 |
|---|---|---|
| `cpu_warn_pct` | `85.0` | 85 |
| `cpu_critical_pct` | `95.0` | 95 |
| `memory_warn_pct` | `85.0` | 85 |
| `memory_critical_pct` | `95.0` | 95 |
| `disk_warn_pct` | `80.0` | 80 |
| `disk_critical_pct` | `90.0` | 90 |
| `bandwidth_warn_pct` | `80.0` | 80（需配置带宽上限） |
| `bandwidth_critical_pct` | `95.0` | 95 |
| `load_warn_per_core` | `1.5` | 1.5 |
| `temperature_warn_c` | `80.0` | 80 |
| `temperature_critical_c` | `90.0` | 90 |

警告值不得高于严重值，百分比阈值不得超过 100。

## `[reports]`

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `catch_up_hours` | `24` | 重启后补发窗口；0 表示仅在计划时间后 5 分钟内发送。 |
| `[reports.hourly]` | 启用，`"00:00"` | 上一个完整小时，仅使用分钟部分。 |
| `[reports.daily]` | 启用，`"08:00"` | 前一天。 |
| `[reports.weekly]` | 启用，`"08:00"` | 上一个 ISO 周。 |
| `[reports.semimonthly]` | 禁用，`"08:00"` | 1-15 日或 16 日-月末。 |
| `[reports.monthly]` | 启用，`"08:00"` | 上一个自然月。 |
| `[reports.quarterly]` | 禁用，`"08:00"` | 上一个季度。 |
| `[reports.semiannual]` | 禁用，`"08:00"` | 上一个半年。 |
| `[reports.annual]` | 禁用，`"08:00"` | 上一个自然年。 |

每个报告段都有 `enabled` 与 `send_time`。`send_time` 为周期结束后的第一天本地时间；
时报只使用其分钟部分。周期开始时间早于首次安装时间的报告会被跳过。
