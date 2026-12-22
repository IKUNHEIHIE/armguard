#!/bin/bash
# Local Linux development instance only. Never reuse the installed panel state.
set -euo pipefail
cd "$(dirname "$0")/.."
export ARMGUARD_WEB_DIR="$PWD/../frontend/dist-v1"
export ARMGUARD_STATE_DIR="${ARMGUARD_DEV_STATE:-$PWD/target/dev-panel}"
export ARMGUARD_PORT="${ARMGUARD_DEV_PORT:-18089}"
test -s "$ARMGUARD_WEB_DIR/index.html"
printf 'Local panel http://127.0.0.1:%s/ · state %s\n' "$ARMGUARD_PORT" "$ARMGUARD_STATE_DIR"
exec cargo run --locked --bin armguard
