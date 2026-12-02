# 运维

## 安装

使用 README 中的一键脚本或手动步骤。安装器会：

1. 询问界面语言。
2. 安装静态二进制与 systemd 单元。
3. 按安装语言生成 `/etc/argus.conf`。
4. 可选配置 SMTP 与七牛云 Kodo。
5. 启用并启动 `argus.service`。

默认数据目录 `/var/lib/argus`，默认日志 `/var/log/argus.log`。

## 服务管理

```bash
systemctl status argus
systemctl restart argus
systemctl stop argus
journalctl -u argus -n 100 --no-pager
tail -f /var/log/argus.log
```

守护进程以 root 运行以读取全部指标；systemd 单元已做文件系统与权限加固，
没有具体理由不要削弱。

## 安装后验证

```bash
argus check
argus collect-once
argus status
argus report --kind hourly --no-email
argus test-email
```

`argus status` 会显示有效报告语言及其来源（`config` 或 `system`）、存储占用、
计划与最近发送记录。`argus report` 支持 `--period KEY`；时报还支持
`--hour 0-23`。

## 升级

```bash
# 替换二进制后
sudo systemctl restart argus
argus check
argus status
```

`config_version = 1` 内保持向后兼容：新增配置项都有默认值，旧配置可继续使用。
需要新注释时手动合并模板。

## 备份

```bash
sudo tar -czf argus-backup-$(date +%F).tar.gz /etc/argus.conf /var/lib/argus
```

备份包含 SMTP/七牛凭据，必须妥善保管。每日汇总足以重新生成长期报告；
原始采样只用于重建每日汇总。

## 故障排查

### 服务无法启动

```bash
systemctl status argus
journalctl -u argus -n 100 --no-pager
argus check
```

常见原因：TOML 非法、路径不是绝对路径、数据目录不可写、另一个实例持有
`argus.lock`，或启用邮件后 SMTP 配置无效。

### 收不到邮件

- 运行 `argus test-email` 查看 SMTP 错误。
- 检查 `email.enabled`、`smtp_host`、`smtp_port`、`smtp_security` 与授权码。
- 确认发件地址被服务商允许。
- 查看日志中的 `report delivery failed; will retry`。

### 计划时间没有报告

- 确认对应 `[reports.*]` 已启用。
- 时报覆盖上一个完整小时。
- 周期开始时间早于安装时间的报告会被跳过。
- `catch_up_hours` 限制停机后最近一期错过报告的补发；更早的遗漏周期不回填；`0` 只允许 5 分钟。
- `argus status` 会显示每种报告的下次发送时间。

### 图表有缺口

缺口表示该时段没有采样（服务停止、主机休眠，或周期早于安装时间）。
Argus 不会用 0 填充缺失数据。

### 磁盘占用持续增长

查看 `argus status`。配额统计原始采样、汇总、报告与轮转日志。回收顺序是
旧时报 → 其他旧报告 → 旧原始采样 → 旧汇总；启用报告所需历史窗口内的每日汇总
不会被容量清理删除。可降低 `storage.report_retention_days` 或
`storage.max_size_mb`。

### 上行流量额度

上行统计默认关闭。需要使用阿里云 CDT 免费流量预警时：

```bash
argus geo detect                    # 只检测，不写配置
sudo argus geo detect --write       # 检测成功时写入位置与额度
sudo systemctl restart argus
```

如果自动识别失败，编辑 `/etc/argus.conf` 的 `[uplink]`，设置
`enabled = true`、`alert_enabled = true` 与 `free_quota_gb`。安装程序会以短超时
静默执行同样的检测，失败不会影响安装。额度使用十进制 GB，与云计费一致；
识别不完整时建议清空位置字段，不要保留半成品数据。

### 报告语言不符合预期

`argus status` 会显示语言来源。设置 `general.language = "zh"` 或 `"en"` 可强制；
不设置时只有简体中文 locale 才会生成中文报告。

### 七牛上传失败

- 检查 AK/SK、bucket、domain。
- 域名必须以 `https://` 开头并可公开读取。
- 401 `bad token` 通常表示凭据无效或已轮换。
- `email.fallback_to_full_email = true` 时邮件仍会发送完整报告。

## 安全

- `/etc/argus.conf` 保持 `0640`，不要提交到仓库。
- SMTP 与七牛凭据一旦出现在日志、聊天、issue 或 git 历史中，立即轮换。
- 清理 git 历史后，过时的 tag/Release 直接删除（保留当前版本）；如必须保留旧版本，
  再重建资产并确认归档不含敏感内容。GitHub 仍可能通过旧 SHA 保留不可达对象，
  必要时联系 GitHub Support 清理。
- 仓库中只使用 `example.com` 占位邮箱。
- 贡献前阅读 `AGENTS.md`。
