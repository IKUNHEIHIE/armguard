#!/bin/sh
# Run from a privileged system service. Never takes input from a web request.
set -eu
umask 022
dir=/run/armguard-inventory
install -d -m 0755 "$dir"
tmp=$(mktemp "$dir/containers.XXXXXX")
trap 'rm -f "$tmp"' EXIT
timeout 5 /usr/bin/docker ps -a --no-trunc --format '{"id":{{json .ID}},"name":{{json .Names}},"image":{{json .Image}},"status":{{json .State}}}' > "$tmp"
chmod 0644 "$tmp"
mv -f "$tmp" "$dir/containers.jsonl"
