#!/bin/bash
# Disposable native CI runner only. Never touch an installed panel.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $EUID == 0 ]]
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-xray ]]
case $(dpkg --print-architecture) in
    amd64) cpu=x86_64; sum=edd86ddce1071aa0dcd9aa2da827f5851987ca77dc62f3d3fd24527e2e7b9729 ;;
    arm64) cpu=aarch64; sum=0d73bb200c71298df0d62dc90f1664ca2af447a10516f7ebd7afc2526494826d ;;
    *) exit 1 ;;
esac
arch=$(dpkg --print-architecture)
old=$(mktemp)
trap 'rm -f "$old"' EXIT
curl -qfsSL --retry 2 --proto '=https' --proto-redir '=https' --max-time 90 \
    "https://github.com/IKUNHEIHIE/MintPanel/releases/download/v1.4.0/armguard-v1.4.0-xray-$arch" -o "$old"
install -d -m0755 /opt/armguard-v1
worker=/opt/armguard-v1/plugins/armguard-xray
bash deploy/install-plugin.sh install "$old" "$sum"
[[ $("$worker" --plugin-info) == "armguard-xray 1 $cpu 1.4.0" ]]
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
