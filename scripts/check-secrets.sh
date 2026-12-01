#!/usr/bin/env bash
# Scan staged changes (default) or all tracked files for credential patterns.
# This is a guardrail, not a replacement for reviewing the diff.
set -euo pipefail

mode="${1:-staged}"

scan() {
    local pattern="$1"
    if [[ "$mode" == "--all" ]]; then
        git grep -n -I -E "$pattern" -- . ':!Cargo.lock' ':!scripts/check-secrets.sh' 2>/dev/null || true
    else
        git diff --cached -U0 -- . ':!Cargo.lock' ':!scripts/check-secrets.sh' 2>/dev/null \
            | grep -E '^\+' | grep -v '^+++' | grep -nE "$pattern" || true
    fi
}

status=0

check() {
    local label="$1" pattern="$2" filter="${3:-cat}"
    local hits
    hits="$(scan "$pattern" | eval "$filter" || true)"
    if [[ -n "$hits" ]]; then
        printf 'ERROR: %s\n%s\n' "$label" "$hits" >&2
        status=1
    fi
}

# Non-empty credentials, excluding obvious placeholders used by templates/tests.
check "possible credential value" \
    '(smtp_password|access_key|secret_key)[[:space:]]*=[[:space:]]*"[^"]+"' \
    "grep -vE '\"\"|\"\\.\\.\\.\"|\"AK\"|\"SK\"|\"your-app-password\"|\"<[^>]+>\"'"

check "private key block" 'BEGIN (RSA |OPENSSH |EC |DSA |PGP )?PRIVATE KEY'
check "ssh root login" 'root@[0-9A-Za-z]'
check "personal mail domain" '@(qq|gmail|163|126|outlook)\.com' \
    "grep -vE 'example|users\\.noreply'"

if [[ "$status" -eq 0 ]]; then
    echo "secret scan: clean"
fi
exit "$status"
