#!/bin/bash
# Source checkout entry. Release archives use deploy/setup.sh directly.
set -euo pipefail
root=$(cd "$(dirname "$0")" && pwd)
if [[ $# != 3 || ! $1 =~ ^(check|install|upgrade)$ ]]; then
    cat <<'HELP'
ArmGuard 1.x · Rust
  sudo bash install.sh check FILE_OR_HTTPS SHA256
  sudo bash install.sh install FILE_OR_HTTPS SHA256
  sudo bash install.sh upgrade FILE_OR_HTTPS SHA256
For a one-line install, copy the command for the desired 1.x release:
  https://github.com/IKUNHEIHIE/armguard/releases
For offline install, put the matching setup script and archive together:
  bash armguard-vVERSION-setup.sh install
Use a trusted release bundle and an independently obtained checksum.
For Node.js 0.x maintenance see README.legacy.md.
HELP
    if [[ ${1:-} == --help || ${1:-} == -h ]]; then exit 0; fi
    exit 2
fi
exec /bin/bash "$root/backend-rust/deploy/setup.sh" "$@"
