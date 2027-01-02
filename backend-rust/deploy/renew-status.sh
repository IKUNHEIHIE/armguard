#!/bin/bash
# Certbot may also call post hooks for issuance or dry runs. Only collect
# real renewals. The panel records its own requests in the broker.
set -eu
[[ -z ${MINTPANEL_CERTBOT:-} && -n ${FAILED_DOMAINS:-}${RENEWED_DOMAINS:-} ]] || exit 0
[[ -x /opt/armguard-v1/armguard-web ]] || exit 0
pid=$PPID
for depth in 1 2 3; do
    [[ $pid -gt 1 && -r /proc/$pid/cmdline ]] || exit 0
    mapfile -d '' -t args < "/proc/$pid/cmdline"
    renew=no
    for arg in "${args[@]}"; do
        case "$arg" in
            --dry-run|--dry-run=*|--staging|--test-cert) exit 0 ;;
            renew) renew=yes ;;
        esac
    done
    if [[ $renew == yes ]]; then
        exec /opt/armguard-v1/armguard-web --renewal-hook
    fi
    pid=$(awk '/^PPid:/ {print $2}' "/proc/$pid/status")
done
