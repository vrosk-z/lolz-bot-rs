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

require_tool() {
    local tool="$1"
    if ! command -v -- "$tool" >/dev/null 2>&1; then
        printf 'verify-local: missing required command: %s\n' "$tool" >&2
        exit 1
    fi
}

require_tool cargo
require_tool cargo-machete
require_tool cargo-deny
require_tool shellcheck
require_tool systemd-analyze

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

printf 'verify-local: unused dependencies\n'
cargo machete

printf 'verify-local: dependency policy\n'
cargo deny check

printf 'verify-local: shell syntax and lint\n'
bash -n scripts/*.sh
shellcheck -x scripts/*.sh

printf 'verify-local: systemd unit\n'
./scripts/verify-systemd-unit.sh

printf 'verify-local: ok\n'
