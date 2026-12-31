#!/bin/bash
# Source checkout shortcut for MintPanel 1.x.
set -euo pipefail
if [[ ! -x /usr/local/bin/armguard ]]; then
    echo "MintPanel 1.x is not installed. See README.md." >&2
    exit 1
fi
exec /usr/local/bin/armguard "$@"
