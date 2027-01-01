#!/bin/bash
# Use only on a new, disposable systemd runner. Keep the public baseline pinned.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $EUID == 0 ]]
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-v1 ]]
cd "$(dirname "$0")/.."
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
baseline=${1:-1.0.0}
case $baseline in
    1.0.0) sha=96b22d8b0de510a94192291cc5ac5e1b2d18f5a903eef284214cba018464ccbb ;;
    1.3.0) sha=2c4399727588231175964a7980a252e23add3db702c50dc362d5ccb265f74bf0 ;;
    1.4.0) sha=1fb5b0a22bb860de0c6daad2dd71e345c4fdfee47a183d2eaa37afd99903df12 ;;
    *) exit 2 ;;
esac
name=armguard-v$baseline-linux
curl -qfsSL --proto '=https' --proto-redir '=https' --retry 2 --max-time 180 \
    "https://github.com/IKUNHEIHIE/MintPanel/releases/download/v$baseline/$name.tar.gz" -o "$stage/baseline.tar.gz"
echo "$sha  $stage/baseline.tar.gz" | sha256sum --strict -c -
tar -xzf "$stage/baseline.tar.gz" -C "$stage"
# Keep the initial login details off the CI log even on failure.
bash "$stage/$name/install.sh" install > "$stage/install.log"
export AG_TEST_PASSWORD
AG_TEST_PASSWORD=$(</var/lib/armguard-v1/initial_admin_password)
python3 -B tests/installed.py "$baseline" --seed-plan
if [[ $baseline == 1.4.0 ]]; then armguard plugin xray install; fi
touch /root/.armguard-install-test
bash tests/upgrade-smoke.sh
