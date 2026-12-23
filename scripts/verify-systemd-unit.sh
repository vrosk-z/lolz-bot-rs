#!/usr/bin/env bash
# Verify the systemd unit syntax with a placeholder ExecStart.
set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"

if ! command -v -- systemd-analyze >/dev/null 2>&1; then
    printf 'verify-systemd-unit: missing required command: systemd-analyze\n' >&2
    exit 1
fi

verify_dir="$(mktemp -d)"
cleanup() {
    rm -rf -- "$verify_dir"
}
trap cleanup EXIT

awk '
    /^ExecStart(Pre|Stop)?=/ {
        skip = ($0 ~ /\\$/)
        if ($0 ~ /^ExecStart=/) print "ExecStart=/bin/true"
        next
    }
    skip {
        skip = ($0 ~ /\\$/)
        next
    }
    /^ExecStop=/ { next }
    /^EnvironmentFile=/ { next }
    { print }
' "$REPO_ROOT/deploy/lolz-bot.service" > "$verify_dir/lolz-bot.service"
systemd-analyze verify "$verify_dir/lolz-bot.service"
