#!/usr/bin/env bash
# Argus one-click installer for networks where GitHub is slow, using ghproxy.net.
# Usage: curl -fsSL https://raw.githubusercontent.com/Alusss/Argus/main/install-cn.sh | sudo bash
set -euo pipefail

REPO="Alusss/Argus"
MIRROR="${ARGUS_MIRROR:-https://ghproxy.net/https://github.com}"
export ARGUS_MIRROR="$MIRROR"

if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
    echo "curl or wget is required / 需要 curl 或 wget" >&2
    exit 1
fi

TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT
URL="$MIRROR/https://raw.githubusercontent.com/$REPO/main/install.sh"

echo "Fetching installer via $MIRROR ..."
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
    echo "Download failed, retrying ($attempt/5) ..."
    sleep $((attempt * 3))
    attempt=$((attempt + 1))
done

if [ "$ok" -ne 1 ]; then
    echo "Cannot download the installer from $URL" >&2
    exit 1
fi

bash "$TMP" "$@"
status=$?
exit "$status"
