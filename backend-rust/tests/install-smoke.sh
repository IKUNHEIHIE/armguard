#!/bin/bash
# Run only on a clean ephemeral systemd runner.
set -euo pipefail
[[ ${AG_DISPOSABLE:-} == yes && $EUID == 0 ]]
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-v1 ]]
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)
cd release
file="armguard-v$version-linux.tar.gz"
sha256sum -c "$file.sha256"
sha256sum -c "armguard-v$version-setup.sh.sha256"
bash "armguard-v$version-setup.sh" check
for internal in 18089 18090 18091; do
    if result=$(ARMGUARD_HTTPS_PORT=$internal bash "armguard-v$version-setup.sh" check 2>&1); then
        echo "Preflight accepted internal port $internal" >&2
        exit 1
    fi
    grep -F "HTTPS 端口 $internal 与面板内部端口冲突" <<<"$result"
done
[[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-v1 ]]
# Exercise the exact release command with local fixtures before publishing.
# Only the two expected GitHub downloads are intercepted. Health checks use real curl.
bash ../deploy/release-notes.sh "v$version" > release-notes.md
line=$(grep -F '(d=$(mktemp -d)' release-notes.md)
[[ $line != *$'\n'* ]]
export fixture="$PWD" base="https://github.com/${GITHUB_REPOSITORY:-IKUNHEIHIE/MintPanel}/releases/download/v$version"
export archive="$file" setup="armguard-v$version-setup.sh"
curl() {
    local src= out=
    if [[ $* != *https://github.com/* ]]; then command curl "$@"; return; fi
    while (($#)); do
        case "$1" in
            "$base/$archive"|"$base/$setup") src=${1##*/} ;;
            -o) shift; out=$1 ;;
        esac
        shift
    done
    [[ -n $src && -n $out ]] || return 22
    if [[ $src == "${corrupt:-}" ]]; then echo bad > "$out"; else cp "$fixture/$src" "$out"; fi
}
export -f curl
for bad in "$setup" "$archive"; do
    if corrupt="$bad" bash -c "$line"; then echo 'Corruption was not detected'; exit 1; fi
    [[ ! -e /opt/armguard-v1 && ! -e /var/lib/armguard-v1 ]]
done
# Never print install credentials or the private entry path to the public CI log.
summary=$(bash -c "$line")
unset -f curl
state=/var/lib/armguard-v1
password=$(<"$state/initial_admin_password")
entry=$(<"$state/entry_path")
[[ -n $password && -n $entry && $summary == *"本机面板：https://127.0.0.1:"*"/$entry"* ]]
[[ $summary == *"用户名：admin"* && $summary == *"初始密码：$password"* ]]
[[ $summary == *"MintPanel $version"* ]]
unset summary entry
[[ $(mintpanel --version) == "MintPanel $version" ]]
[[ $(mintpanel --help) == "$(armguard --help)" ]]
[[ $(mintpanel --help) == "$(/usr/local/bin/ag --help)" ]]
mintpanel doctor
python3 -B ../tests/installed.py "$version" --seed-plan --first-login
AG_TEST_PASSWORD="$password" python3 -B ../tests/host-transfer.py
# Exercise the separately shipped worker without installing Xray-core.
plugin=/opt/armguard-v1/modules/armguard-xray
[[ $("$plugin" --plugin-info | cut -d " " -f4) == "$(cat ../src/xray/VERSION)" ]]
worker=/opt/armguard-v1/plugins/armguard-xray
[[ ! -e $worker ]]
sha256sum --strict -c "$plugin.sha256"
pid=$(systemctl show -p MainPID --value armguard-v1)
armguard plugin xray install
cmp "$worker" "$plugin"
if armguard plugin xray update "$plugin" "$(printf '%064d' 0)"; then exit 1; fi
cmp "$worker" "$plugin"
armguard plugin xray update "$plugin" "$(cut -d ' ' -f1 "$plugin.sha256")"
cmp "$worker" "$plugin"
AG_TEST_PASSWORD="$password" python3 -B ../tests/plugin-page.py
[[ $pid == "$(systemctl show -p MainPID --value armguard-v1)" ]]
armguard backup
if [[ ${1:-} == --upgrade ]]; then
    touch /root/.armguard-install-test
    AG_TEST_PASSWORD="$password" bash ../tests/upgrade-smoke.sh
fi
pid=$(systemctl show -p MainPID --value armguard-v1)
armguard plugin xray remove
[[ ! -e $worker && ! -e /var/lib/armguard-xray/enabled && $pid == "$(systemctl show -p MainPID --value armguard-v1)" ]]
