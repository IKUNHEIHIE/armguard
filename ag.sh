#!/bin/bash
# Source checkout shortcut for ArmGuard 1.0.
set -euo pipefail
if [[ ! -x /usr/local/bin/armguard ]]; then
    echo "ArmGuard 1.0 is not installed. See README.md or README.legacy.md for 0.x." >&2
    exit 1
fi
exec /usr/local/bin/armguard "$@"
