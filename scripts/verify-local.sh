#!/usr/bin/env bash
# Offline verification gate for lolz-bot-rs.
set -euo pipefail
set +x

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

WITH_RELEASE=0
for arg in "$@"; do
    case "$arg" in
        --release) WITH_RELEASE=1 ;;
        --help|-h)
            printf 'Usage: verify-local.sh [--release]\n'
            exit 0
            ;;
        *)
            printf 'verify-local: unknown argument: %s\n' "$arg" >&2
            exit 2
            ;;
    esac
done

if ! command -v -- cargo >/dev/null 2>&1; then
    printf 'verify-local: missing required command: cargo\n' >&2
    exit 1
fi

printf 'verify-local: format\n'
cargo fmt --check

printf 'verify-local: clippy\n'
cargo clippy --workspace --all-targets --locked -- -D warnings

printf 'verify-local: tests\n'
if command -v cargo-nextest >/dev/null 2>&1; then
    cargo nextest run --workspace --locked
    cargo test --workspace --doc --locked
else
    cargo test --workspace --locked
fi

if (( WITH_RELEASE )); then
    printf 'verify-local: release build\n'
    cargo build --workspace --locked --release
fi

if command -v cargo-machete >/dev/null 2>&1; then
    printf 'verify-local: unused dependencies\n'
    cargo machete
else
    printf 'verify-local: cargo-machete not installed, skipped\n' >&2
fi

if command -v cargo-deny >/dev/null 2>&1; then
    printf 'verify-local: dependency policy\n'
    cargo deny check
else
    printf 'verify-local: cargo-deny not installed, skipped\n' >&2
fi

printf 'verify-local: shell syntax and lint\n'
bash -n scripts/*.sh
if command -v shellcheck >/dev/null 2>&1; then
    shellcheck -x scripts/*.sh
else
    printf 'verify-local: shellcheck not installed, skipped\n' >&2
fi

if command -v systemd-analyze >/dev/null 2>&1; then
    printf 'verify-local: systemd unit\n'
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
    ' deploy/lolz-bot.service > "$verify_dir/lolz-bot.service"
    systemd-analyze verify "$verify_dir/lolz-bot.service"
else
    printf 'verify-local: systemd-analyze not installed, skipped\n' >&2
fi

printf 'verify-local: ok\n'
