#!/bin/bash
# Disposable native CI runner only. Never touch an installed panel.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $EUID == 0 ]]
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-xray ]]
cpu=$(uname -m)
old=$(mktemp)
trap 'rm -f "$old"' EXIT
bash tests/download-plugin-1.4.1.sh "$old"
sum=$(sha256sum "$old" | cut -d' ' -f1)
install -d -m0755 /opt/armguard-v1
worker=/opt/armguard-v1/plugins/armguard-xray
bash deploy/install-plugin.sh install "$old" "$sum"
[[ $("$worker" --plugin-info) == "armguard-xray 1 $cpu 1.4.1" ]]
if bash deploy/install-plugin.sh update "$1" "$(printf '%064d' 0)"; then exit 1; fi
cmp "$worker" "$old"
bash deploy/install-plugin.sh update "$1" "$(sha256sum "$1" | cut -d' ' -f1)"
cmp "$worker" "$1"
"$worker" --plugin-ui | python3 -c '
import base64, gzip, hashlib, json, pathlib, sys
page = json.load(sys.stdin)
contents = base64.b64decode(page["gzip"], validate=True)
assert page["api"] == 1 and page["sha256"] == hashlib.sha256(contents).hexdigest()
assert gzip.decompress(contents) == pathlib.Path("../frontend/dist-xray/main.js").read_bytes()
'
[[ $("$worker" --plugin-info) == "armguard-xray 1 $cpu $2" ]]
bash deploy/install-plugin.sh update "$old" "$sum"
cmp "$worker" "$old"
[[ $("$worker" --plugin-info) == "armguard-xray 1 $cpu 1.4.1" ]]
