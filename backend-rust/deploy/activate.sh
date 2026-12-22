#!/bin/bash
# Activate a trusted local release after its build and integration tests.
set -euo pipefail
[ "$(id -u)" -eq 0 ] || { echo "run as root" >&2; exit 1; }
candidate="${1:?usage: activate.sh /path/to/armguard}"
test -s "$candidate"
base=/opt/armguard-v1
state=/var/lib/armguard-v1
unit=armguard-v1.service
exec 9>/run/armguard-v1-activate.lock
flock -n 9 || { echo "another deployment is active" >&2; exit 1; }
test -x "$base/nginx"
test -f "/etc/systemd/system/$unit"
stage="$(mktemp "$base/.candidate-XXXXXXXX")"
trap 'rm -f "$stage"' EXIT
install -m 0755 "$candidate" "$stage"
# Debian 13 maps a DynamicUser state tree to nobody outside the service.
# Fix ownership while the old tree is still private and the service stopped.
start_panel() {
    local resolved
    if [ -d "$state" ] && [ "$(systemctl show -p User --value "$unit")" = ag-panel ]; then
        resolved="$(realpath -e "$state")" || return 1
        case "$resolved" in
            /var/lib/private/armguard-v1|/var/lib/armguard-v1) ;;
            *) echo "unexpected state path" >&2; return 1 ;;
        esac
        find "$resolved" -xdev -uid 65534 -exec chown -h ag-panel:ag-panel {} + || return 1
    fi
    systemctl start "$unit"
}
backup=""
if [ -x "$base/armguard" ]; then
    install -d -m 0700 /var/backups/armguard-v1
    backup="$(mktemp -d /var/backups/armguard-v1/upgrade-XXXXXXXX)"
    cp -p "$base/armguard" "$backup/armguard"
    systemctl stop "$unit"
    if ! tar -cf "$backup/state.tar" -C "$state" . || ! tar -tf "$backup/state.tar" >/dev/null; then
        echo "backup failed; previous binary retained" >&2
        start_panel
        exit 1
    fi
    printf 'Snapshot %s\n' "$backup"
fi
healthy() {
    local attempt
    for attempt in {1..10}; do
        sleep 1
        if systemctl is-active --quiet "$unit" &&
           curl -fs --max-time 2 http://127.0.0.1:18089/healthz >/dev/null &&
           curl -fs --max-time 2 http://127.0.0.1:18089/ | grep -q 'ag-console' &&
           [ "$(curl -s --max-time 2 -o /dev/null -w '%{http_code}' http://127.0.0.1:18089/api/v1/system/info)" = 401 ] &&
           [ "$(curl -s --max-time 2 -o /dev/null -w '%{http_code}' http://127.0.0.1:18090/)" = 404 ]; then
            return 0
        fi
    done
    return 1
}
if mv -f "$stage" "$base/armguard" && start_panel && healthy; then
    echo "ArmGuard active"
    exit 0
fi
systemctl stop "$unit"
if [ -n "$backup" ]; then
    install -m 0755 "$backup/armguard" "$base/armguard"
    # Keep a copy of the failed candidate's state for diagnosis.
    tar -cf "$backup/failed-state.tar" -C "$state" .
    tar -xf "$backup/state.tar" -C "$state" .
    systemctl reset-failed "$unit" || true
    start_panel
    healthy || { echo "previous service needs investigation" >&2; exit 2; }
    echo "activation failed; previous service restored" >&2
else
    echo "initial activation failed" >&2
fi
exit 1
