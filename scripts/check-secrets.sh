#!/usr/bin/env bash
# Scan staged changes (default) or the worktree plus all reachable commits
# (--all) for credential patterns. This is a guardrail, not a replacement for
# reviewing the diff.
set -euo pipefail

mode="${1:-staged}"
paths=(. ':!Cargo.lock' ':!scripts/check-secrets.sh' ':!*LICENSE*' ':!*.ttf')

scan_current() {
    local pattern="$1"
    if [[ "$mode" == "--all" ]]; then
        # No revision means the worktree; history is handled separately.
        git grep -n -I -E "$pattern" -- "${paths[@]}" 2>/dev/null || true
    else
        git diff --cached -U0 -- "${paths[@]}" 2>/dev/null \
            | grep -E '^\+' | grep -v '^+++' | grep -nE "$pattern" || true
    fi
}

scan_history() {
    local pattern="$1"
    local rev
    # Search every reachable commit snapshot, not just the current worktree.
    # The repository is small; this is intentionally exhaustive.
    for rev in $(git rev-list --all); do
        git grep -n -I -E "$pattern" "$rev" -- "${paths[@]}" 2>/dev/null || true
    done
}

scan_messages() {
    local pattern="$1"
    git log --all --format='%H%n%s%n%b' 2>/dev/null | grep -nE "$pattern" || true
}

status=0

check() {
    local label="$1" pattern="$2" filter="${3:-cat}"
    local hits historical
    hits="$(scan_current "$pattern" | eval "$filter" || true)"
    if [[ "$mode" == "--all" ]]; then
        historical="$(scan_history "$pattern" | eval "$filter" || true)"
        hits="$(printf '%s\n%s\n' "$hits" "$historical" | sed '/^$/d' | sort -u | head -100)"
    fi
    if [[ -n "$hits" ]]; then
        printf 'ERROR: %s\n%s\n' "$label" "$hits" >&2
        status=1
    fi
}

# Non-empty credentials. Cover generic key names as well as project-specific
# ones, excluding obvious placeholders used by templates/tests.
PLACEHOLDER_FILTER='grep -vE "\"\"|\"\\.\\.\\.\"|\"AK\"|\"SK\"|\"your-app-password\"|\"your[-_]?[a-z]*\"|\"<[^>]+>\"|\"CHANGEME\"|\"replace[-_]?me\"|\"REDACTED\"|\"example(\.com|\.org)?\"|\"YOUR[_A-Z]*\"|vX\\.Y\\.Z"'
check "possible credential value" \
    '([a-z_]*(password|passwd|secret|token|api_key|access_key|secret_key|auth_code|授权码)[a-z_]*)[[:space:]]*=[[:space:]]*"[^"]+"' \
    "$PLACEHOLDER_FILTER"

check "private key block" 'BEGIN (RSA |OPENSSH |EC |DSA |PGP )?PRIVATE KEY'
check "ssh root login" 'root@[0-9A-Za-z]'

# Known credential prefixes (GitHub PAT, Qiniu AK, OpenAI-style keys, AWS AKID).
check "known API key prefix" '(ghp_[A-Za-z0-9]{20,}|sk-[A-Za-z0-9]{20,}|sk_[A-Za-z0-9]{20,}|AKID[A-Za-z0-9]{12,}|AKIA[A-Z0-9]{16})'

# Concrete IPv4 addresses (exclude common documentation/loopback ranges).
check "hard-coded IPv4 address" \
    '([0-9]{1,3}\.){3}[0-9]{1,3}' \
    "grep -vE '0\\.0\\.0\\.0|127\\.0\\.0\\.1|255\\.255\\.255\\.255|10\\.0\\.0\\.1|192\\.168\\.|203\\.0\\.113\\.|198\\.51\\.100\\.|192\\.0\\.2\\.|[0-9]+\\.[0-9]+\\.[0-9]+\\.[0-9]+[0-9]'"

# Real-looking email addresses outside the reserved example domains.
check "non-placeholder email address" \
    '[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}' \
    "grep -vE '@(example\.(com|org|net)|example|users\.noreply|localhost)|[a-z]@[a-z]\.com|@test\.(com|local)|@invalid'"

if [[ "$mode" == "--all" ]]; then
    messages="$(scan_messages '([a-z_]*(password|passwd|secret|token|api_key|access_key|secret_key|auth_code)[a-z_]*)[[:space:]]*=[[:space:]]*"[^"]+"' \
        | grep -vE '""|"\.\.\."|"AK"|"SK"|"your-app-password"|"example(\.com|\.org)?"' || true)"
    if [[ -n "$messages" ]]; then
        printf 'ERROR: credential in commit message\n%s\n' "$(printf '%s\n' "$messages" | head -20)" >&2
        status=1
    fi
fi

if [[ "$status" -eq 0 ]]; then
    echo "secret scan: clean"
fi
exit "$status"
