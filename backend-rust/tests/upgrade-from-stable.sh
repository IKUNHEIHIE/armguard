#!/bin/bash
# Use only on a new, disposable systemd runner. Keep the public baseline pinned.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $EUID == 0 ]]
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-v1 ]]
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
name=armguard-v1.0.0-linux
curl -qfsSL --proto '=https' --proto-redir '=https' --retry 2 --max-time 180 \
    "https://github.com/IKUNHEIHIE/armguard/releases/download/v1.0.0/$name.tar.gz" -o "$stage/baseline.tar.gz"
echo "96b22d8b0de510a94192291cc5ac5e1b2d18f5a903eef284214cba018464ccbb  $stage/baseline.tar.gz" | sha256sum --strict -c -
tar -xzf "$stage/baseline.tar.gz" -C "$stage"
bash "$stage/$name/install.sh" install
python3 -B tests/installed.py 1.0.0 --seed-plan
touch /root/.armguard-install-test
bash tests/upgrade-smoke.sh
