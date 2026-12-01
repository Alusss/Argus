#!/usr/bin/env bash
# Argus uninstaller.
# Usage: curl -fsSL .../uninstall.sh | sudo bash
#        sudo bash uninstall.sh --purge --yes
set -euo pipefail

UI_LANG="${ARGUS_LANG:-en}"
PURGE=0
ASSUME_YES=0
INTERACTIVE=0
if [ -t 0 ] && [ -t 1 ]; then INTERACTIVE=1; fi

while [ $# -gt 0 ]; do
    case "$1" in
        --purge) PURGE=1; shift ;;
        --yes|-y) ASSUME_YES=1; shift ;;
        --lang) UI_LANG="${2:-en}"; shift 2 ;;
        --lang=*) UI_LANG="${1#*=}"; shift ;;
        -h|--help)
            echo "Usage: uninstall.sh [--purge] [--yes] [--lang en|zh]"
            exit 0
            ;;
        *) echo "Unknown option: $1" >&2; exit 2 ;;
    esac
done

say() {
    if [ "$UI_LANG" = "zh" ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}

if [ "$(id -u)" -ne 0 ]; then
    say "Run this uninstaller as root." "请使用 root 运行卸载脚本。" >&2
    exit 1
fi

if [ "$ASSUME_YES" -eq 0 ] && [ "$INTERACTIVE" -eq 1 ]; then
    if [ "$PURGE" -eq 1 ]; then
        say "This removes Argus, its configuration and all collected data." \
            "这将删除 Argus、配置文件以及全部采集数据。"
    else
        say "This removes the Argus binary and service. Data is kept." \
            "这将删除 Argus 可执行文件与服务，数据会保留。"
    fi
    printf '%s' "$(say 'Continue? [y/N]: ' '继续？[是/否]: ')"
    read -r answer || true
    case "${answer:-n}" in
        y|Y|yes|Yes|是) ;;
        *) say "Cancelled." "已取消。"; exit 0 ;;
    esac
fi

if command -v systemctl >/dev/null 2>&1; then
    systemctl stop argus 2>/dev/null || true
    systemctl disable argus 2>/dev/null || true
fi

rm -f /etc/systemd/system/argus.service
if command -v systemctl >/dev/null 2>&1; then
    systemctl daemon-reload || true
fi
rm -f /usr/local/bin/argus
rm -rf /usr/share/doc/argus

if [ "$PURGE" -eq 1 ]; then
    rm -f /etc/argus.conf
    rm -rf /var/lib/argus
    rm -f /var/log/argus.log
    rm -rf /var/log/argus
    say "Configuration and data removed." "配置与数据已删除。"
else
    say "Configuration (/etc/argus.conf) and data (/var/lib/argus) were kept." \
        "配置（/etc/argus.conf）与数据（/var/lib/argus）已保留。"
    say "Use --purge to remove them as well." "使用 --purge 可一并删除。"
fi

say "Argus uninstalled." "Argus 已卸载。"
