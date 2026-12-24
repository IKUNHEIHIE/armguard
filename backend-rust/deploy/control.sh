#!/bin/bash
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
die() { echo "$*" >&2; exit 1; }
base=$(dirname "$(readlink -f "$0")")
flags=()
case $base in
    /opt/armguard-v1) unit=armguard-v1; port=18089; cli=/usr/local/bin/armguard ;;
    /opt/armguard-trial) unit=armguard-trial; port=18489; flags=(--trial); cli=/usr/local/bin/armguard-trial ;;
    *) die 'Use the installed armguard command' ;;
esac
settings=$(systemctl show "$unit" -p Environment --value 2>/dev/null || true)
https_port=''
if [[ $settings =~ (^|[[:space:]])ARMGUARD_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
    port=$((10#${BASH_REMATCH[2]}))
fi
if [[ $settings =~ (^|[[:space:]])ARMGUARD_HTTPS_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
    https_port=$((10#${BASH_REMATCH[2]}))
fi
state=/var/lib/$unit
config=/etc/$unit-notify.json
snapshots=/var/backups/$unit
usage() {
    cat <<'HELP'
ArmGuard · 管理命令
  status | doctor | start | stop | restart
  init web DOMAIN | docker | mariadb | pgsql   单独初始化模块
  vault FILE                  接入加密存储
  observe [1-168]             后台观察资源用量及健康状态，默认 24 小时
  report                      查看最近一次观察报告
  backup                      在线备份面板数据库
  restore FILE                离线恢复面板数据库，暂停备份计划
  reset-password              重置 admin 密码，保留已启用的二次验证
  notify-test CHANNEL         测试 smtp / webhook / telegram
  check-update FILE_OR_HTTPS SHA256  升级前检查，不停服
  update FILE_OR_HTTPS SHA256 校验并升级
  snapshots                   查看可回退的快照
  rollback upgrade-XXXXXXXX   回退程序和面板状态
  uninstall                   归档并卸载核心面板，保留业务数据
HELP
}
lock() {
    exec 9>"/run/$unit-activate.lock"
    flock -n 9 || die 'Maintenance in progress'
}
as_panel() {
    runuser -u ag-panel -- env -i PATH="$PATH" ARMGUARD_STATE_DIR="$state" "$@"
}
confirm() {
    [[ -t 0 ]] || die 'Interactive confirmation required'
    read -r -p "$1 输入 $2 继续 > " answer
    [[ $answer == "$2" ]] || die '已取消'
}
if [[ $# == 0 ]]; then
    usage
    [[ -t 0 ]] || exit 0
    read -r -p '请输入命令及参数 > ' -a args
    set -- "${args[@]}"
fi
case ${1:-} in help|--help|-h) usage; exit ;; esac
if ((EUID != 0)); then
    command -v sudo >/dev/null || die '请以 root 运行 armguard'
    exec sudo -- "$cli" "$@"
fi
case ${1:-} in
    status) exec bash "$base/manage.sh" "${flags[@]}" status ;;
    start|stop|restart) lock; systemctl "$1" "$unit"; systemctl show "$unit" -p ActiveState ;;
    init|vault)
        [[ $unit == armguard-v1 ]] || die '仅正式安装实例可用'
        cmd=$1
        shift
        if [[ $cmd == vault ]]; then lock; exec bash "$base/modules/configure-vault.sh" "$@"; fi
        exec bash "$base/modules/initialize.sh" "$@" ;;
    observe)
        hours=${2:-24}
        [[ $hours =~ ^[1-9][0-9]{0,2}$ && $hours -le 168 ]] || die '请指定 1 到 168 小时'
        systemctl is-active --quiet "$unit" || die '请先启动面板'
        systemd-run --collect --unit="$unit-observe" --property=User=ag-panel --property=Group=ag-panel \
            --property=MemoryMax=48M --property=NoNewPrivileges=yes --property=ProtectHome=yes \
            --property=ProtectSystem=strict --property=ReadWritePaths="$state" \
            --property=RuntimeMaxSec="$((hours * 3600 + 180))" \
            /usr/bin/python3 -I "$base/observe.py" "$unit" "$port" "$hours"
        echo "已启动 $hours 小时观测，使用 ${cli##*/} report 查看进度" ;;
    report)
        systemctl show "$unit-observe" -p ActiveState
        as_panel python3 -I - "$state/observation.json" <<'PY'
import json, os, stat, sys
try:
    with os.fdopen(os.open(sys.argv[1], os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)) as f:
        if not stat.S_ISREG(os.fstat(f.fileno()).st_mode):
            sys.exit("Invalid report")
        print(json.dumps(json.loads(f.read(4096)),indent=2))
except FileNotFoundError:
    sys.exit("暂无报告，请先运行 observe")
PY
        ;;
    doctor)
        echo "ArmGuard $(cat "$base/VERSION") · $(uname -m) · 127.0.0.1:$port${https_port:+ · https://:$https_port}"
        grep '^PRETTY_NAME=' /etc/os-release
        systemctl show "$unit" -p ActiveState -p MemoryCurrent -p CPUUsageNSec -p NRestarts
        df -h "$state"
        failed=0
        for tool in curl bwrap prlimit python3 ss tar; do
            if ! command -v "$tool" >/dev/null; then echo "Missing: $tool"; failed=1; fi
        done
        if [[ $unit == armguard-v1 ]]; then
            if systemctl is-active --quiet armguard-admin.socket && as_panel test -w /run/armguard-admin.sock; then
                echo 'System management: root (on demand)'
                echo '宿主机文件 · 管理员可从根目录浏览和管理普通文件'
            else
                echo 'System management unavailable. Run systemctl restart armguard-admin.socket'
                failed=1
            fi
        fi
        if curl -q -fsS --max-time 3 "http://127.0.0.1:$port/healthz"; then echo 'Health: OK'; else failed=1; fi
        if [[ -n $https_port ]]; then
            if curl -q -kfsS --max-time 3 "https://127.0.0.1:$https_port/healthz"; then echo "HTTPS (:$https_port): OK"; else failed=1; fi
        fi
        as_panel python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3,sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
db.execute('PRAGMA trusted_schema=OFF')
if db.execute('PRAGMA quick_check').fetchone()!=('ok',): sys.exit('Database check failed')
print('Database: OK, schema',db.execute('PRAGMA user_version').fetchone()[0])
PY
        echo "Notifications: $config (example: $base/notify.example.json)"
        if [[ -e $config ]]; then
            as_panel python3 -I - "$config" <<'PY'
import json,sys
with open(sys.argv[1]) as f: conf=json.load(f)
print('Channels:',', '.join(k for k in ('smtp','webhook','telegram') if isinstance(conf.get(k),dict)) or 'none')
PY
        fi
        exit "$failed" ;;
    notify-test)
        [[ ${2:-} =~ ^(smtp|telegram|webhook)$ ]] || die 'Choose smtp, telegram or webhook'
        as_panel timeout 22 python3 -I "$base/notify.py" "$config" "$2" test '{}'
        echo 'Delivered' ;;
    backup|reset-password)
        lock
        [[ -f $state/panel.sqlite3 ]] || die 'Database not found'
        if [[ $(cat "$base/VERSION") =~ ^1\.0\.0-alpha\.[0-9]$ ]]; then die 'Upgrade the core first'; fi
        if [[ $1 == backup ]]; then
            as_panel "$base/armguard" backup
        else
            [[ -t 0 ]] || die 'Interactive terminal required'
            IFS= read -r -s -p 'admin 新密码（12 到 256 字节）> ' first
            echo
            IFS= read -r -s -p '确认密码 > ' second
            echo
            [[ $first == "$second" ]] || die '两次密码不一致'
            printf '%s\n' "$first" | as_panel "$base/armguard" reset-password
            unset first second
            echo '密码已更新，admin 旧会话已撤销。'
        fi ;;
    restore)
        [[ -n ${2:-} ]] || die 'Specify the backup filename'
        confirm '将替换面板数据库、注销会话并暂停计划。' RESTORE
        exec bash "$base/restore-panel.sh" "${flags[@]}" "$2" ;;
    online-update)
        [[ $# == 4 && $unit == armguard-v1 ]] || die 'Invalid update'
        # Keep the result across panel restarts, independent of the HTTP connection.
        printf 'running %s\n' "$4" > /run/armguard-update.status
        if "$cli" update "$2" "$3" && [[ $(cat "$base/VERSION") == "$4" ]]; then
            printf 'success %s\n' "$4" > /run/armguard-update.status
        else
            printf 'failed %s\n' "$4" > /run/armguard-update.status
            exit 1
        fi ;;
    check-update)
        [[ $# == 3 ]] || die 'Usage: armguard check-update FILE_OR_HTTPS SHA256'
        exec bash "$base/setup.sh" "${flags[@]}" check "$2" "$3" ;;
    update)
        [[ $# == 3 ]] || die 'Usage: armguard update FILE_OR_HTTPS SHA256'
        exec bash "$base/setup.sh" "${flags[@]}" upgrade "$2" "$3" ;;
    snapshots)
        for f in "$snapshots"/upgrade-????????; do
            if [[ -f $f/checksums && -f $f/VERSION ]]; then
                printf '%s  %s  %s\n' "$(date -r "$f" -Iseconds)" "${f##*/}" "$(cat "$f/VERSION")"
            fi
        done | sort -r ;;
    rollback)
        [[ ${2:-} =~ ^upgrade-[a-zA-Z0-9]{8}$ ]] || die 'Use snapshots to choose a rollback point'
        confirm '将回退面板、账号和文件至指定时间。当前状态会另存。' "$2"
        exec bash "$base/manage.sh" "${flags[@]}" rollback "$2" ;;
    uninstall)
        if [[ $unit == armguard-v1 ]]; then
            for svc in armguard-ops.socket armguard-web.socket armguard-inventory.timer; do
                if systemctl is-active --quiet "$svc" || systemctl is-enabled --quiet "$svc" 2>/dev/null; then
                    die "Disable dependent unit first: $svc"
                fi
            done
        fi
        confirm '卸载核心面板并归档状态，已有网站与数据库不会删除。' UNINSTALL
        lock
        [[ -d $state && ! -L $state && $(readlink "$cli") == "$base/control.sh" ]] || die 'Unexpected installation'
        saved=$(mktemp -d "$snapshots/uninstall-XXXXXXXX")
        echo "Archive: $saved"
        as_panel python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3,sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
db.execute('PRAGMA trusted_schema=OFF')
if db.execute("SELECT count(*) FROM jobs WHERE stage IN ('queued','running')").fetchone()[0]:
    sys.exit('Wait for active jobs')
PY
        if systemctl is-active --quiet "$unit-observe"; then systemctl stop "$unit-observe"; fi
        systemctl disable --now "$unit"
        if [[ $unit == armguard-v1 ]]; then
            for item in armguard-admin.socket armguard-admin@.service; do
                if [[ -f /etc/systemd/system/$item ]]; then mv "/etc/systemd/system/$item" "$saved/$item"; fi
            done
        fi
        mv "/etc/systemd/system/$unit.service" "$saved/unit"
        mv "$state" "$saved/state"
        mv "$base" "$saved/bin"
        unlink "$cli"
        systemctl daemon-reload ;;
    *) usage; exit 2 ;;
esac
