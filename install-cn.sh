#!/usr/bin/env bash
# Argus one-click installer for networks where GitHub is slow, using ghproxy.net.
# Usage: curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/install-cn.sh | sudo bash
#        curl -fsSL .../install-cn.sh | sudo bash -s -- --lang zh
set -euo pipefail

REPO="Alusss/Argus"
# Two distinct proxy prefixes are required:
#   - RELEASE_MIRROR is passed through to install.sh for release tarballs
#     (it appends "$REPO/releases/download/v$VERSION" itself).
#   - RAW_BASE fetches plain files such as install.sh from raw.githubusercontent.com.
# Concatenating the github.com mirror with a raw.githubusercontent.com path
# produces a nested URL that ghproxy rejects with HTTP 403.
RELEASE_MIRROR="${ARGUS_MIRROR:-https://ghproxy.net/https://github.com}"
RAW_BASE="${ARGUS_RAW_BASE:-https://ghproxy.net/https://raw.githubusercontent.com}"

# Pinned SHA-256 of install.sh. The bootstrap script is downloaded through a
# third-party proxy and then executed as root, so it must be verified against a
# value published here. When install.sh changes, update this value in the same
# commit. Override with ARGUS_INSTALLER_SHA256 only if you fetched install.sh
# from an official source and verified it yourself.
INSTALLER_SHA256="${ARGUS_INSTALLER_SHA256:-c0a0c3fde8efe40fe77ee4fc12ec7473c750782bcc99eeef74c22a07954ac509}"

say() {
    if [ "${ARGUS_LANG:-}" = "zh" ]; then printf '%s\n' "$2"; else printf '%s\n' "$1"; fi
}
die() {
    say "Error: $1" "错误：$2" >&2
    exit 1
}

if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    die "curl or wget is required." "需要 curl 或 wget。"
fi
if ! command -v sha256sum >/dev/null 2>&1; then
    die "sha256sum is required to verify the installer." "需要 sha256sum 来验证安装脚本。"
fi

TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT
URL="$RAW_BASE/$REPO/main/install.sh"

say "Fetching installer via $RAW_BASE ..." "正在通过 $RAW_BASE 获取安装脚本 ..."
ok=0
attempt=1
while [ "$attempt" -le 5 ]; do
    if command -v curl >/dev/null 2>&1; then
        if curl -fL --retry 2 --connect-timeout 15 -o "$TMP" "$URL"; then
            ok=1
            break
        fi
    else
        if wget -q --tries=3 --timeout=30 -O "$TMP" "$URL"; then
            ok=1
            break
        fi
    fi
    say "Download failed, retrying ($attempt/5) ..." "下载失败，正在重试（$attempt/5）..."
    sleep $((attempt * 3))
    attempt=$((attempt + 1))
done

if [ "$ok" -ne 1 ]; then
    die "Cannot download the installer from $URL" "无法从 $URL 下载安装脚本"
fi

# Fail-closed verification: never execute an unverified installer as root.
case "$INSTALLER_SHA256" in
    __INSTALLER_SHA256__|"")
        die "Installer checksum is not configured in this script; refusing to execute." \
            "本脚本未配置安装脚本校验和；拒绝执行。"
        ;;
esac
actual="$(sha256sum "$TMP" | awk '{print $1}')"
if [ "$actual" != "$INSTALLER_SHA256" ]; then
    die "Installer checksum mismatch (expected $INSTALLER_SHA256, got $actual); refusing to execute." \
        "安装脚本校验和不匹配（期望 $INSTALLER_SHA256，实际 $actual）；拒绝执行。"
fi
say "Installer checksum verified." "安装脚本校验和已验证。"

# Pass the release mirror prefix through to install.sh; it is intentionally a
# different base from RAW_BASE and must not be reused for raw file downloads.
ARGUS_MIRROR="$RELEASE_MIRROR" bash "$TMP" "$@"
status=$?
exit "$status"
