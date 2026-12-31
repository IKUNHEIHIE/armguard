#!/bin/bash
# Restore a locally generated panel DB. Only explicit filenames from backups/ are accepted.
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
unit=armguard-v1
port=18089
if [[ ${1:-} == --trial ]]; then unit=armguard-trial; port=18489; shift; fi
[[ $EUID == 0 && ${1:-} =~ ^(panel-[0-9]+|recovered)-[a-f0-9]{64}\.sqlite3$ ]] || { echo 'Run as root with a panel backup filename' >&2; exit 1; }
state=/var/lib/$unit
exec 9>"/run/$unit-activate.lock"
flock -n 9
cd "$state"
[[ -d backups && ! -L backups && -f backups/$1 && ! -L backups/$1 && -f panel.sqlite3 && ! -L panel.sqlite3 ]]
systemctl is-active --quiet "$unit"
install -d -m0700 "/var/backups/$unit"
saved=$(mktemp -d "/var/backups/$unit/restore-XXXXXXXX")
echo "Recovery directory: $saved"
systemctl stop "$unit"
trap 'systemctl start "$unit"' ERR
tar -cf "$saved/old.tar" panel.sqlite3*
tar -tf "$saved/old.tar" >/dev/null
runuser -u ag-panel -- python3 -I - "$1" <<'PY'
import pathlib,sqlite3,sys
from contextlib import closing
def check(db):
    db.execute('PRAGMA trusted_schema=OFF')
    if db.execute('PRAGMA quick_check').fetchone()!=('ok',):sys.exit('Database check failed')
with closing(sqlite3.connect('panel.sqlite3')) as dest:
    check(dest)
    if dest.execute("select count(*) from jobs where stage in ('queued','running')").fetchone()[0]: sys.exit('Wait for running tasks')
    if dest.execute('PRAGMA user_version').fetchone()[0]>=8 and dest.execute('SELECT count(*) FROM schedules WHERE manual=1').fetchone()[0]:sys.exit('Wait for pending manual schedules')
    with closing(sqlite3.connect('file:backups/'+sys.argv[1]+'?mode=ro',uri=True)) as src, closing(sqlite3.connect('')) as staged:
        check(src)
        version=src.execute('PRAGMA user_version').fetchone()[0]
        if not 4<=version<=11: sys.exit('Unsupported backup schema')
        if src.execute("select count(*) from users where role='admin' and enabled=1").fetchone()[0]<1:sys.exit('Administrator missing')
        src.backup(staged)
        staged.execute('PRAGMA trusted_schema=OFF')
        staged.execute('DELETE FROM sessions')
        staged.execute("UPDATE jobs SET stage='interrupted',finished_at=unixepoch(),detail=detail||' · 已恢复历史备份，请核对当前版本' WHERE kind='panel_update' AND stage='running'")
        if version>=7:staged.execute('DELETE FROM deliveries')
        if version>=5:staged.execute('DELETE FROM factors WHERE pending_session IS NOT NULL')
        if version>=8:staged.execute('UPDATE schedules SET manual=0')
        if version>=9:staged.execute('UPDATE schedules SET retry_job=NULL')
        if version>=11:
            staged.execute('DELETE FROM login_sources')
            staged.execute('DELETE FROM login_trusted')
        staged.execute('UPDATE schedules SET enabled=0,running=0,attempt=0')
        staged.execute('DELETE FROM schedule_copies')
        staged.execute("INSERT INTO audit(username,action,target,status) VALUES('root','panel_restore',?,'success')",(sys.argv[1],))
        staged.commit()
        check(staged)
        staged.backup(dest)
PY
recover() {
    trap - ERR
    systemctl stop "$unit"
    mkdir "$saved/failed"
    mv panel.sqlite3* "$saved/failed/"
    tar -xf "$saved/old.tar"
    systemctl reset-failed "$unit" || true
    systemctl start "$unit"
    echo "Restored previous database after activation failure" >&2
    exit 1
}
trap recover ERR
systemctl start "$unit"
for i in {1..12}; do
    sleep 1
    if curl -fs --max-time 3 "http://127.0.0.1:$port/healthz" >/dev/null; then
        echo 'Panel database restored. Sign in again and review paused schedules.'
        exit 0
    fi
done
recover
