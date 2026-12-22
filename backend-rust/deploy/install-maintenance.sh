#!/bin/bash
# Fixed APT operations for system Nginx and Docker. Run with bash as root.
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C DEBIAN_FRONTEND=noninteractive
umask 022
kind=${1:-}
action=${2:-}
installed() {
    dpkg-query -W -f='${db:Status-Status} ${Version}\n' "$1" 2>/dev/null |
        awk '$1=="installed" {print $2}' || true
}
case "$kind" in
    web) package=nginx ;;
    docker) package=docker.io; if [[ -n $(installed docker-ce) ]]; then package=docker-ce; fi ;;
    *) exit 2 ;;
esac
# Include only binary packages from configured sources, never the dpkg status entry.
versions() {
    apt-cache madison "$package" | awk '$NF=="Packages" && !seen[$3]++ {print $3}'
}
candidate() {
    apt-cache policy "$package" | awk '$1=="Candidate:" {print $2}'
}
if [[ $action == info ]]; then
    current=$(installed "$package")
    if [[ -z $current ]]; then echo unmanaged; exit 0; fi
    printf '%s %s\n' "$package" "$current"
    latest=$(candidate)
    while read -r ver; do
        [[ -n $ver && $ver != "$current" ]] || continue
        if dpkg --compare-versions "$ver" lt "$current"; then
            if [[ $kind == web ]]; then echo "older $ver"; fi
        elif [[ $ver == "$latest" ]]; then echo "update $ver"
        elif [[ $kind == web ]]; then echo "other $ver"
        fi
    done <<< "$(versions)"
    exit 0
fi
[[ $EUID == 0 && ( $action == check || $action == apply ) ]]
exec 8>/run/armguard-v1-activate.lock
flock -n 8 || exit 1
result=/run/armguard-init.result
phase=packages
trap 'printf "%s %s\n" "$kind" "$phase" > "$result"' EXIT
echo "$kind running" > "$result"
if [[ $action == check ]]; then
    apt-get -o Acquire::Retries=1 -o APT::Update::Error-Mode=any update
    phase=checked
    exit 0
fi
phase=version
current=$(installed "$package")
target=${3:-}
[[ -n $current && $current == "${4:-}" && $target != "$current" ]]
[[ $target =~ ^[0-9][a-zA-Z0-9.+:~-]*$ ]]
versions | grep -Fx -- "$target" >/dev/null
parts=("$package")
if [[ $kind == web ]]; then
    exec 9</etc/armguard-v1/web.json
    phase=locked
    flock -n 9
    phase=nginx
    nginx -t
    for part in nginx-common nginx-core nginx-full nginx-light nginx-extras; do
        if [[ $(installed "$part") == "$current" ]]; then parts+=("$part"); fi
    done
else
    [[ $target == "$(candidate)" ]]
    dpkg --compare-versions "$target" gt "$current"
fi
opts=(--no-remove --no-install-recommends -o DPkg::Lock::Timeout=60 -o Dpkg::Options::=--force-confold)
apply_version() {
    local version=$1 part
    local args=()
    for part in "${parts[@]}"; do args+=("$part=$version"); done
    if [[ $kind == web ]] && dpkg --compare-versions "$version" lt "$(installed nginx)"; then
        args+=(--allow-downgrades)
    fi
    apt-get "${opts[@]}" -y install "${args[@]}" || return 1
    [[ $(installed "$package") == "$version" ]] || return 1
    if [[ $kind == web ]]; then
        nginx -t && systemctl restart nginx.service && systemctl is-active --quiet nginx.service
    else
        systemctl is-active --quiet docker.service && docker info >/dev/null
    fi
}
phase=upgrade
if apply_version "$target"; then
    phase=updated
else
    # The previous package may no longer be present on the configured mirrors.
    if [[ $kind == web && $(installed nginx) != "$current" ]]; then
        phase=rollback_failed
        if apply_version "$current"; then phase=rolled_back; fi
    fi
    exit 1
fi
