#!/bin/bash
# Deliberately simulate a broken unit only in a disposable installation.
set -euo pipefail
[[ $EUID == 0 && ${AG_DISPOSABLE:-} == yes && -f /root/.armguard-install-test ]]
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)
old=$(cat /opt/armguard-v1/VERSION)
case "$old" in
    "$version"|1.4.3|1.4.2|1.4.1|1.4.0|1.3.0|1.3.0-beta.1|1.3.0-alpha.[23]|1.2.[01]|1.1.0|1.0.0|1.0.0-alpha.12|1.0.0-beta.[1-3]|1.0.0-rc.[1-5]) ;;
    *) [[ $old =~ ^1\.1\.0-rc\.[1-9][0-9]*$ ]] ;;
esac
checks=(--upgrade)
if [[ $old == 1.0.0-alpha.12 ]]; then checks+=(--legacy); fi
cd release
file=armguard-v$version-linux.tar.gz
sha256sum --quiet -c "$file.sha256"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
tar -xzf "$file" -C "$stage"
candidate="$stage/armguard-v$version-linux"
test -s "$candidate/VERSION"
state=/var/lib/armguard-v1
access_state() {
    # Compare locally without logging the private entry path or key material.
    for path in entry_path tls/panel.crt tls/panel.key; do
        if [[ -f $state/$path ]]; then sha256sum "$state/$path"; fi
    done
    systemctl show armguard-v1 -p Environment --value | tr ' ' '\n' | sed -n '/^ARMGUARD_HTTPS_PORT=/p'
}
original_access=$(access_state)
# Preserve independently installed plugins even if the new bundle carries
# an identical version. Comparing the inode catches an unintended reinstall.
worker=/opt/armguard-v1/plugins/armguard-xray
marker=/var/lib/armguard-xray/enabled
plugin_state() {
    if [[ -f $worker ]]; then
        stat -c '%d:%i' "$worker"
        sha256sum "$worker" "$marker"
    fi
}
original_plugin=$(plugin_state)
legacy_enabled=false
if [[ -z $original_plugin && -f $marker ]]; then legacy_enabled=true; fi
verify_plugin() {
    if [[ -n $original_plugin ]]; then
        [[ $(plugin_state) == "$original_plugin" ]]
        "$worker" --plugin-info
    elif [[ $legacy_enabled == true ]]; then
        # 1.2 shipped the management code inside the panel. The first
        # successful upgrade should provision the bundled worker.
        test -f "$marker"
        if [[ $1 == upgraded ]]; then
            cmp "$worker" /opt/armguard-v1/modules/armguard-xray
            "$worker" --plugin-info
        fi
    else
        [[ ! -e $worker && ! -e $marker ]]
    fi
}
if [[ -z ${AG_TEST_PASSWORD:-} ]]; then
    AG_TEST_PASSWORD=$(<"$state/initial_admin_password")
fi
runuser -u ag-panel -- mkdir -p "$state/files"
runuser -u ag-panel -- bash -c 'set -C; if [[ ! -f $1 ]]; then echo keep-12 > "$1"; fi; grep -qx keep-12 "$1"' _ "$state/files/upgrade.txt"
armguard backup
verify_old() {
    [[ $(access_state) == "$original_access" ]]
    verify_plugin original
    armguard doctor
    AG_TEST_PASSWORD="$AG_TEST_PASSWORD" python3 -B ../tests/installed.py "$old" "${checks[@]}"
}
verify_old
pid=$(systemctl show -p MainPID --value armguard-v1)
bash "$candidate/install.sh" check
test "$pid" = "$(systemctl show -p MainPID --value armguard-v1)"
# A self-consistent but incomplete archive must fail without stopping the old panel.
(
    cd "$candidate"
    mv deploy/initialize.sh "$stage/initialize.sh"
    sha256sum armguard-* VERSION install.sh README.md TESTING.md GUIDE.md deploy/* > SHA256SUMS
    if bash install.sh check > "$stage/incomplete.log" 2>&1; then exit 1; fi
    grep -F 'deploy/initialize.sh' "$stage/incomplete.log"
    mv "$stage/initialize.sh" deploy/initialize.sh
)
test "$pid" = "$(systemctl show -p MainPID --value armguard-v1)"
# Recalculate only the internal manifest of the isolated failure fixture.
(
    cd "$candidate"
    sed -i 's|^ExecStart=.*|ExecStart=/usr/bin/false|' deploy/armguard-v1.service
    sha256sum armguard-* VERSION install.sh README.md TESTING.md GUIDE.md deploy/* > SHA256SUMS
    if bash install.sh upgrade > "$stage/attempt.log" 2>&1; then exit 1; fi
    grep 'Activation failed' "$stage/attempt.log"
)
verify_old
if [[ $old == 1.3.0 ]]; then
    [[ ! -e /usr/local/bin/mintpanel && ! -L /usr/local/bin/mintpanel ]]
elif [[ $old == 1.4.[0-3] ]]; then
    [[ $(mintpanel --version) == "MintPanel $old" ]]
fi
if [[ $old == 1.3.0 || $old == 1.4.[0-3] ]]; then
    armguard check-update "$file" "$(cut -d ' ' -f1 "$file.sha256")"
fi
armguard update "$file" "$(cut -d ' ' -f1 "$file.sha256")"
[[ $(access_state) == "$original_access" ]]
verify_plugin upgraded
[[ $(mintpanel --version) == "MintPanel $version" ]]
[[ $(readlink /usr/local/bin/mintpanel) == /opt/armguard-v1/control.sh ]]
[[ $(armguard --version) == "$(mintpanel --version)" ]]
mintpanel doctor
AG_TEST_PASSWORD="$AG_TEST_PASSWORD" python3 -B ../tests/installed.py "$version" --upgrade
python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3, sys
with sqlite3.connect("file:" + sys.argv[1] + "?mode=ro", uri=True) as db:
    assert db.execute("PRAGMA user_version").fetchone() == (12,)
    assert not db.execute("SELECT count(*) FROM login_sources").fetchone()[0]
    assert "retry_job" in {col[1] for col in db.execute("PRAGMA table_info(schedules)")}
print("PASS schema 12 and schedule retry field")
PY
