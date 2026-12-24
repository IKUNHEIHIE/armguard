#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
test "$(id -u)" = 0
binary="${1:?absolute path to trusted armguard-ops}"
[[ "$binary" = /* && -x "$binary" ]]
id ag-panel >/dev/null
if [[ ${2:-} != native ]];then
    getent group docker >/dev/null
    docker compose version
fi
systemd-sysusers "$PWD/armguard-ops-sysusers.conf"
install -d -m 0755 /opt/armguard-v1
if [ ! -f /etc/armguard-ops.json ]; then
    install -m 0644 ops-policy.example.json /etc/armguard-ops.json
fi
install -m 0755 "$binary" /opt/armguard-v1/armguard-ops.next
mv -f /opt/armguard-v1/armguard-ops.next /opt/armguard-v1/armguard-ops
install -m 0644 armguard-ops.socket armguard-ops@.service /etc/systemd/system/
if [[ ${2:-} == native && ! -f /etc/systemd/system/armguard-inventory.service ]]; then
    sed -i '/^SupplementaryGroups=docker[[:space:]]*$/d' /etc/systemd/system/armguard-ops@.service
fi
systemctl daemon-reload
systemctl enable --now armguard-ops.socket
systemctl is-active armguard-ops.socket
