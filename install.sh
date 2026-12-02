#!/usr/bin/env bash
# Argus one-click installer for Linux.
# Usage: curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/install.sh | sudo bash
#        curl -fsSL .../install.sh | sudo bash -s -- --lang zh
set -euo pipefail

REPO="Alusss/Argus"
MIRROR="${ARGUS_MIRROR:-https://github.com}"
VERSION="${ARGUS_VERSION:-}"
UI_LANG="${ARGUS_LANG:-}"
INTERACTIVE=0
TTY=""
# A readable /dev/tty node does not guarantee a controlling terminal (for
# example, `ssh host 'bash install.sh'`). Probe by actually opening it; if
# that fails, stay non-interactive instead of aborting under `set -e`.
if (exec 3<>/dev/tty) 2>/dev/null; then
    TTY=/dev/tty
    INTERACTIVE=1
fi

usage() {
    cat <<'EOF'
Argus installer

Options:
  --lang en|zh       Interface and report language (asked when interactive)
  --version vX.Y.Z   Install a specific release (default: latest)
  --mirror URL       Download mirror prefix (default: https://github.com)
  --help             Show this help

Environment:
  ARGUS_VERSION, ARGUS_MIRROR, ARGUS_LANG
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --lang) UI_LANG="${2:-}"; shift 2 ;;
        --lang=*) UI_LANG="${1#*=}"; shift ;;
        --version) VERSION="${2:-}"; shift 2 ;;
        --version=*) VERSION="${1#*=}"; shift ;;
        --mirror) MIRROR="${2:-}"; shift 2 ;;
        --mirror=*) MIRROR="${1#*=}"; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Unknown option: $1" >&2; usage; exit 2 ;;
    esac
done

say() {
    if [ "$UI_LANG" = "zh" ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}
die() {
    say "Error: $1" "错误：$2" >&2
    exit 1
}

if [ "$(id -u)" -ne 0 ]; then
    die "Run this installer as root (sudo)." "请使用 root 运行安装脚本（sudo）。"
fi

if [ -z "$UI_LANG" ] && [ "$INTERACTIVE" -eq 1 ]; then
    printf 'Select language / 选择语言\n  1) English\n  2) 中文\n[1/2]: ' >"$TTY"
    read -r answer <"$TTY" || true
    case "${answer:-1}" in
        2|zh|cn|中文) UI_LANG=zh ;;
        *) UI_LANG=en ;;
    esac
fi
case "$UI_LANG" in
    zh|cn|中文) UI_LANG=zh ;;
    *) UI_LANG=en ;;
esac

say "Argus installer" "Argus 安装程序"
say "Repository: https://github.com/$REPO" "仓库：https://github.com/$REPO"
say "Mirror:     $MIRROR" "镜像：$MIRROR"

# --- platform detection -----------------------------------------------------
case "$(uname -m)" in
    x86_64|amd64) TARGET="x86_64-linux-musl" ;;
    aarch64|arm64) TARGET="aarch64-linux-musl" ;;
    *) die "Unsupported architecture: $(uname -m)" "不支持的架构：$(uname -m)" ;;
esac
say "Architecture: $TARGET" "架构：$TARGET"

if ! command -v systemctl >/dev/null 2>&1; then
    die "systemd is required (systemctl not found)." "需要 systemd（未找到 systemctl）。"
fi

# --- download helpers -------------------------------------------------------
fetch() {
    url="$1"
    out="$2"
    attempt=1
    while [ "$attempt" -le 5 ]; do
        if command -v curl >/dev/null 2>&1; then
            if curl -fL --retry 2 --connect-timeout 15 -o "$out" "$url"; then
                return 0
            fi
        elif command -v wget >/dev/null 2>&1; then
            if wget -q --tries=3 --timeout=30 -O "$out" "$url"; then
                return 0
            fi
        else
            die "curl or wget is required." "需要 curl 或 wget。"
        fi
        say "Download failed, retrying ($attempt/5) ..." "下载失败，正在重试（$attempt/5）..."
        sleep $((attempt * 3))
        attempt=$((attempt + 1))
    done
    return 1
}

fetch_optional() {
    url="$1"
    out="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --connect-timeout 10 -o "$out" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -q --tries=1 --timeout=20 -O "$out" "$url"
    else
        return 1
    fi
}

latest_version() {
    if [ -n "$VERSION" ]; then
        printf '%s\n' "${VERSION#v}"
        return 0
    fi
    api="https://api.github.com/repos/$REPO/releases/latest"
    if command -v curl >/dev/null 2>&1; then
        json="$(curl -fsSL --connect-timeout 10 --max-time 20 "$api" 2>/dev/null || true)"
        tag="$(printf '%s' "$json" | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
        if [ -n "$tag" ]; then printf '%s\n' "${tag#v}"; return 0; fi
        effective="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" 2>/dev/null || true)"
        tag="${effective##*/}"
        if [ -n "$tag" ] && [ "$tag" != "latest" ]; then printf '%s\n' "${tag#v}"; return 0; fi
    fi
    return 1
}

VERSION="$(latest_version || true)"
if [ -z "$VERSION" ]; then
    die "Cannot determine the latest release. Set ARGUS_VERSION=vX.Y.Z and retry." \
        "无法获取最新版本。请设置 ARGUS_VERSION=vX.Y.Z 后重试。"
fi
say "Version: $VERSION" "版本：$VERSION"

TARBALL="argus-$VERSION-$TARGET.tar.gz"
BASE="$MIRROR/$REPO/releases/download/v$VERSION"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

say "Downloading $TARBALL ..." "正在下载 $TARBALL ..."
fetch "$BASE/$TARBALL" "$TMP/$TARBALL" || die \
    "Download failed: $BASE/$TARBALL" \
    "下载失败：$BASE/$TARBALL"

# A release binary holds SMTP/Kodo credentials, so checksum verification is
# mandatory: never install a binary whose checksum cannot be verified.
if ! command -v sha256sum >/dev/null 2>&1; then
    die "sha256sum is required to verify the download." "需要 sha256sum 来验证下载文件。"
fi
if ! fetch_optional "$BASE/SHA256SUMS" "$TMP/SHA256SUMS"; then
    die "Cannot download SHA256SUMS from $BASE/SHA256SUMS; refusing to install an unverified binary." \
        "无法从 $BASE/SHA256SUMS 下载校验和；拒绝安装未经验证的二进制文件。"
fi
if ! grep -Fq "  $TARBALL" "$TMP/SHA256SUMS"; then
    die "SHA256SUMS has no entry for $TARBALL." "SHA256SUMS 中没有 $TARBALL 的条目。"
fi
(cd "$TMP" && grep -F "  $TARBALL" SHA256SUMS | sha256sum -c - >/dev/null) || die \
    "Checksum verification failed; refusing to install." "校验和验证失败；拒绝安装。"
say "Checksum verified." "校验和已验证。"

tar -xzf "$TMP/$TARBALL" -C "$TMP"
SRC="$TMP/argus-$VERSION-$TARGET"
[ -x "$SRC/argus" ] || die "Archive is missing the argus binary." "压缩包中缺少 argus 可执行文件。"

# --- install ----------------------------------------------------------------
say "Installing files ..." "正在安装文件 ..."
install -d /usr/local/bin /etc/systemd/system /usr/share/doc/argus
if systemctl is-active --quiet argus 2>/dev/null; then
    systemctl stop argus || true
fi
install -m 0755 "$SRC/argus" /usr/local/bin/argus
install -m 0644 "$SRC/argus.service" /etc/systemd/system/argus.service
for doc in README.md README.zh-CN.md LICENSE; do
    if [ -f "$SRC/$doc" ]; then
        install -m 0644 "$SRC/$doc" "/usr/share/doc/argus/$doc"
    fi
done
if [ -d "$SRC/config" ]; then
    install -d /usr/share/doc/argus/config
    install -m 0644 "$SRC"/config/*.toml /usr/share/doc/argus/config/ 2>/dev/null || true
fi
systemctl daemon-reload

# --- configuration ----------------------------------------------------------
if [ ! -f /etc/argus.conf ]; then
    if [ "$INTERACTIVE" -eq 1 ]; then
        /usr/local/bin/argus setup --lang "$UI_LANG" <"$TTY"
    else
        /usr/local/bin/argus init --lang "$UI_LANG"
        say "Non-interactive install: edit /etc/argus.conf to configure email." \
            "非交互安装：请编辑 /etc/argus.conf 配置邮件。"
    fi
elif [ "$INTERACTIVE" -eq 1 ]; then
    say "Existing configuration found at /etc/argus.conf." "已存在配置文件 /etc/argus.conf。"
    printf '%s' "$(say 'Update it now? [Y/n]: ' '现在更新配置？[是/否]: ')" >"$TTY"
    read -r answer <"$TTY" || true
    case "${answer:-y}" in
        n|N|no|No|否) say "Keeping the existing configuration." "保留现有配置。" ;;
        *) /usr/local/bin/argus setup --lang "$UI_LANG" <"$TTY" ;;
    esac
else
    say "Keeping the existing configuration." "保留现有配置。"
fi

# Best-effort location discovery for the CDT free-traffic quota. It is silent,
# time-bounded and never changes the installation result. A failed request
# leaves the location fields empty and the quota at 0 for manual configuration.
if command -v timeout >/dev/null 2>&1; then
    timeout 8 /usr/local/bin/argus --config /etc/argus.conf geo detect --write \
        >/dev/null 2>&1 || true
else
    /usr/local/bin/argus --config /etc/argus.conf geo detect --write \
        >/dev/null 2>&1 || true
fi

# Validate the generated/edited configuration and create its data and log
# directories before systemd starts. With ProtectSystem=strict, a missing
# /var/lib/argus cannot be created by the hardened service itself.
if ! /usr/local/bin/argus check >/dev/null 2>&1; then
    say "Configuration or directory validation failed. Run: argus check" \
        "配置或目录校验失败。请运行：argus check" >&2
    exit 1
fi

# --- start ------------------------------------------------------------------
say "Enabling and starting the argus service ..." "正在启用并启动 argus 服务 ..."
systemctl enable argus >/dev/null 2>&1 || true
if systemctl restart argus; then
    sleep 2
    if systemctl is-active --quiet argus; then
        say "Argus is running." "Argus 已运行。"
    else
        say "The service failed to start. Recent logs:" "服务启动失败。最近的日志："
        journalctl -u argus -n 30 --no-pager || true
        exit 1
    fi
else
    say "The service failed to start. Recent logs:" "服务启动失败。最近的日志："
    journalctl -u argus -n 30 --no-pager || true
    exit 1
fi

echo
say "Installation complete." "安装完成。"
say "  Config:  /etc/argus.conf" "  配置：  /etc/argus.conf"
say "  Data:    /var/lib/argus" "  数据：  /var/lib/argus"
say "  Log:     /var/log/argus.log" "  日志：  /var/log/argus.log"
say "  Status:  argus status" "  状态：  argus status"
say "  Report:  argus report --kind daily --no-email" "  报告：  argus report --kind daily --no-email"
say "  Service: systemctl status argus" "  服务：  systemctl status argus"
