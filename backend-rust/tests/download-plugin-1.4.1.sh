#!/bin/bash
# Fetch and verify the previous independent release for disposable CI hosts.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $# == 1 ]]
arch=$(dpkg --print-architecture)
case $arch in
    amd64) sum=085bf6154b05c738bbe0e2ce4bbae81d989b2d78cd39ba7363ae3f91342463d3 ;;
    arm64) sum=3963787d382bfcd73995428f6ccee18e05348d0867185c91a52dce3cbe484155 ;;
    *) exit 1 ;;
esac
curl -qfsSL --retry 2 --proto '=https' --proto-redir '=https' --max-time 90 \
    "https://github.com/IKUNHEIHIE/MintPanel/releases/download/xray-v1.4.1/mintpanel-xray-v1.4.1-$arch" -o "$1"
echo "$sum  $1" | sha256sum --strict -c -
