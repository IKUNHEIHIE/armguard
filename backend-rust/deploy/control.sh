#!/bin/bash
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
die() { echo "$*" >&2; exit 1; }
base=$(dirname "$(readlink -f "$0")")
flags=()
case $base in
    /opt/armguard-v1) unit=armguard-v1; port=18089; cli=/usr/local/bin/armguard; aliases=(/usr/local/bin/mintpanel /usr/local/bin/ag) ;;
    /opt/armguard-trial) unit=armguard-trial; port=18489; flags=(--trial); cli=/usr/local/bin/armguard-trial; aliases=() ;;
    *) die 'Use the installed mintpanel command' ;;
esac
display_cli=mintpanel
if [[ $unit == armguard-trial ]]; then display_cli=armguard-trial; fi
service=/etc/systemd/system/$unit.service
state=/var/lib/$unit
config=/etc/$unit-notify.json
snapshots=/var/backups/$unit

refresh_ports() {
    local settings
    settings=$(systemctl show "$unit" -p Environment --value 2>/dev/null || true)
    https_port=''
    if [[ $settings =~ (^|[[:space:]])ARMGUARD_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
        port=$((10#${BASH_REMATCH[2]}))
    fi
    if [[ $settings =~ (^|[[:space:]])ARMGUARD_HTTPS_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
        https_port=$((10#${BASH_REMATCH[2]}))
    fi
}
refresh_ports

usage() {
    cat <<'HELP'
MintPanel · 管理命令（运行 sudo mintpanel 打开交互菜单，兼容 sudo armguard 和 sudo ag）
  version                     查看面板版本
  info                        查看面板访问地址、端口与安全入口
  status | doctor | start | stop | restart
  logs                        查看面板最近运行日志
  port [PORT]                 修改面板公网 HTTPS 端口
  entry [SLUG|random|off]     修改或关闭面板安全入口路径
  reset-password              重置 admin 密码，保留来源 IP 封禁
  disable-2fa                 关闭 admin 双因素认证 (2FA)
  unlock                      清除所有面板账号和来源 IP 的登录限制
  disable-firewall            应急关闭系统防火墙
  init web [DOMAIN] | docker | mariadb | pgsql   单独初始化模块
  vault FILE                  接入加密存储
  observe [1-168]             后台观察资源用量及健康状态，默认 24 小时
  report                      查看最近一次观察报告
  backup                      在线备份面板数据库
  restore FILE                离线恢复面板数据库，暂停备份计划
  notify-test CHANNEL         测试 smtp / webhook / telegram
  check-update FILE_OR_HTTPS SHA256  升级前检查，不停服
  update FILE_OR_HTTPS SHA256 校验并升级
  plugin xray install [FILE SHA256]   默认安装随面板提供的管理插件
  plugin xray update FILE SHA256      从本地文件更新管理插件
  plugin xray remove          移除未管理实例的插件，保留内核及配置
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

read_entry_path() {
    if [[ -f $state/entry_path ]]; then
        tr -d '[:space:]/' < "$state/entry_path" 2>/dev/null || true
    fi
}

valid_entry_slug() {
    local slug=$1
    [[ $slug =~ ^[a-zA-Z0-9_-]{4,32}$ ]] || return 1
    case "${slug,,}" in
        api|healthz|monitor|files|websites|store|docker|databases|terminal|tasks|backups|host-security|logs|security|account|favicon.svg|routes.json|index.html)
            return 1 ;;
    esac
    return 0
}

detect_ips() {
    network=$("$base/armguard-web" --addresses) || network=''
    family=auto
    local settings
    settings=$(systemctl show "$unit" -p Environment --value 2>/dev/null || true)
    if [[ $settings =~ ARMGUARD_HTTPS_FAMILY=(ipv4|ipv6|auto|dual) ]]; then family=${BASH_REMATCH[1]}; fi
}
https_ok() {
    curl -q -kfs --noproxy '*' --max-time 3 "https://127.0.0.1:$1/healthz" >/dev/null ||
        curl -q -gkfs --noproxy '*' --max-time 3 "https://[::1]:$1/healthz" >/dev/null
}
show_info() {
    refresh_ports
    detect_ips
    local entry suffix state_active init_pw
    entry=$(read_entry_path)
    suffix=''
    if [[ -n $entry ]]; then suffix="/$entry"; fi
    state_active=$(systemctl is-active "$unit" 2>/dev/null || true)
    echo "=================================================="
    echo "MintPanel $(cat "$base/VERSION") 面板访问信息"
    echo "=================================================="
    echo "运行状态：${state_active:-unknown}"
    if [[ -n $https_port ]]; then
        local kind addr label
        while IFS='=' read -r kind addr; do
            [[ -n $addr ]] || continue
            [[ $family == ipv4 && $kind == *6 || $family == ipv6 && $kind == *4 ]] && continue
            if [[ $kind == *6 ]]; then addr="[$addr]";fi
            case $kind in
                manual*) label=指定入口 ;;
                exit*) label=出口候选 ;;
                lan*) label=网卡地址 ;;
                *) continue ;;
            esac
            echo "$label：https://$addr:$https_port$suffix"
        done <<< "$network"
        if [[ $family == ipv6 ]]; then addr='[::1]';else addr=127.0.0.1;fi
        echo "本机面板：https://$addr:$https_port$suffix"
        echo "HTTPS 监听：$family · 出口候选不保证可从公网进入，请核对 NAT 和防火墙。"
        echo "面板端口：$https_port (HTTPS)"
    else
        echo "本机面板：http://127.0.0.1:$port"
        echo "面板端口：$port (仅本机/反向代理)"
    fi
    if [[ -n $entry ]]; then
        echo "安全入口：/$entry（已启用）"
    else
        echo "安全入口：未启用（建议运行 sudo mintpanel entry random 开启）"
    fi
    echo "用户名：admin"
    if [[ -s $state/initial_admin_password && ! -L $state/initial_admin_password && ! -e $state/initial_password_pending ]]; then
        if IFS= read -r init_pw < "$state/initial_admin_password"; then
            echo "初始密码：$init_pw"
        fi
    fi
    echo "=================================================="
}

change_port() {
    refresh_ports
    [[ -f $service ]] || die "未找到服务文件 $service"
    if [[ -z $https_port ]]; then
        [[ -f $state/tls/panel.crt && -f $state/tls/panel.key ]] || die '当前实例未启用内置 HTTPS 端口（可能使用 Nginx 反向代理，请在面板「设置 → 基础设置」修改）。'
    fi
    local new_port=${1:-}
    if [[ -z $new_port ]]; then
        [[ -t 0 ]] || die 'Usage: mintpanel port NEW_PORT'
        read -r -p "请输入新的面板 HTTPS 端口 (1024-65535，当前 ${https_port:-未开启}) > " new_port
    fi
    [[ $new_port =~ ^[0-9]{1,5}$ ]] || die '端口必须为 1024 至 65535 的整数'
    new_port=$((10#$new_port))
    (( new_port >= 1024 && new_port <= 65535 )) || die '端口必须为 1024 至 65535 的整数'
    (( new_port != port && new_port != port+1 && new_port != port+2 )) || die "端口 $new_port 与内部端口冲突，请更换"
    if [[ $new_port != "$https_port" ]]; then
        [[ -z $(ss -H -ltn "sport = :$new_port") ]] || die "端口 $new_port 已被其他进程占用"
    fi
    lock
    if [[ $unit == armguard-v1 && -f /etc/armguard-v1/firewall.json ]]; then
        runuser -u ag-panel -- python3 -I - "$new_port" <<'PY'
import json, socket, sys
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(45)
    s.connect('/run/armguard-admin.sock')
    s.sendall(json.dumps(dict(op='security_fw',name='allow_panel',target=sys.argv[1])).encode())
    s.shutdown(socket.SHUT_WR)
    result=json.load(s.makefile('rb'))
    if result['code']!=0:
        sys.exit(result['message'])
PY
    fi
    local saved
    saved=$(mktemp)
    cp -p "$service" "$saved"
    apply_port() {
        if grep -q '^Environment=ARMGUARD_HTTPS_PORT=' "$service"; then
            sed -i "s|^Environment=ARMGUARD_HTTPS_PORT=.*|Environment=ARMGUARD_HTTPS_PORT=$new_port|" "$service" || return 1
        else
            sed -i "/^Environment=ARMGUARD_PORT=/a Environment=ARMGUARD_HTTPS_PORT=$new_port\nEnvironment=ARMGUARD_TLS_CERT=$state/tls/panel.crt\nEnvironment=ARMGUARD_TLS_KEY=$state/tls/panel.key" "$service" || return 1
        fi
        systemctl daemon-reload || return 1
        systemctl restart "$unit" || return 1
        for _ in {1..10}; do
            sleep 1
            if https_ok "$new_port" 2>&1; then
                return 0
            fi
        done
        return 1
    }
    if ! apply_port; then
        cp -p "$saved" "$service"
        rm -f "$saved"
        systemctl daemon-reload
        systemctl restart "$unit"
        die "新端口 $new_port 未响应，已恢复原服务配置"
    fi
    rm -f "$saved"
    echo "面板端口已修改为 $new_port 并重启生效。如使用云服务器，请在安全组放行 TCP $new_port 端口。"
    show_info
}

set_entry() {
    local arg=${1:-}
    if [[ -z $arg ]]; then
        [[ -t 0 ]] || die 'Usage: mintpanel entry [SLUG|random|off]'
        local cur
        cur=$(read_entry_path)
        read -r -p "请输入新的安全入口（4-32位字母/数字，留空随机生成，输入 off 关闭；当前：${cur:-未启用}）> " arg
        arg=${arg:-random}
    fi
    arg=${arg#/}
    arg=${arg%/}
    if [[ ${arg,,} == off ]]; then
        rm -f "$state/entry_path"
        echo '已关闭面板安全入口保护（立即生效）。'
        return 0
    fi
    if [[ ${arg,,} == random ]]; then
        arg=$(python3 -I -c 'import secrets; print(secrets.token_hex(4))')
    fi
    valid_entry_slug "$arg" || die '安全入口无效：需为 4-32 位字母、数字、下划线或短横线，且不能与面板内置路由冲突'
    local tmp
    tmp=$(mktemp "$state/.entry.XXXXXXXX")
    printf '%s\n' "$arg" > "$tmp"
    chown ag-panel:ag-panel "$tmp"
    mv -fT "$tmp" "$state/entry_path"
    echo "面板安全入口已更新为：/$arg（立即生效，旧登录入口与 Cookie 已失效）"
    show_info
}

disable_firewall_emergency() {
    if [[ -S /run/armguard-admin.sock ]] && systemctl is-active --quiet armguard-admin.socket &&
        runuser -u ag-panel -- python3 -I - <<'PY'
import json, socket, sys
with socket.socket(socket.AF_UNIX) as s:
    s.settimeout(30)
    s.connect('/run/armguard-admin.sock')
    s.sendall(json.dumps(dict(op='security_fw', name='toggle', target='off')).encode())
    s.shutdown(socket.SHUT_WR)
    sys.exit(0 if json.load(s.makefile('rb'))['code'] == 0 else 1)
PY
    then
        echo '已关闭 MintPanel 系统防火墙，保留独立的禁 ping 和转发设置。'
        return
    fi
    # If the broker is down, stop boot-time replay of stale rules. Do not
    # rewrite a damaged state file or touch another application's tables.
    if [[ -f /etc/systemd/system/armguard-firewall.service ]]; then
        systemctl disable --now armguard-firewall.service
    fi
    if command -v nft >/dev/null 2>&1; then
        local tables
        tables=$(nft list tables) || die '无法检查 nftables 状态'
        if grep -Fxq 'table inet armguard_fw' <<<"$tables"; then
            nft delete table inet armguard_fw
        fi
    fi
    echo '已应急停用 MintPanel 过滤规则和开机加载。磁盘配置保留，修复管理服务后请重新核对防火墙及转发。'
}

show_menu() {
    cat <<'MENU'
================== MintPanel 面板命令行 ==================
 (1) 重启面板服务            (8) 修改面板端口
 (2) 停止面板服务            (9) 修改面板安全入口
 (3) 启动面板服务           (10) 关闭面板安全入口
 (4) 查看面板访问信息       (11) 关闭双因素认证 (2FA)
 (5) 修改面板管理员密码     (12) 清除登录锁定限制
 (6) 查看面板运行日志       (13) 关闭系统防火墙 (应急解锁)
 (7) 健康检查与修复建议     (14) 校验并升级面板
 (0) 退出                   (15) 查看快照与回退
                            (16) 归档并卸载面板
=========================================================
MENU
}

if [[ $# == 0 ]]; then
    if [[ ! -t 0 ]]; then
        usage
        exit 0
    fi
    if ((EUID != 0)); then
        command -v sudo >/dev/null || die '请以 root 运行 mintpanel'
        exec sudo -- "$cli"
    fi
    show_menu
    read -r -p '请输入命令编号 [0-16]：' choice
    case "$choice" in
        1) set -- restart ;;
        2) set -- stop ;;
        3) set -- start ;;
        4) set -- info ;;
        5) set -- reset-password ;;
        6) set -- logs ;;
        7) set -- doctor ;;
        8) set -- port ;;
        9) set -- entry ;;
        10) set -- entry off ;;
        11) set -- disable-2fa ;;
        12) set -- unlock ;;
        13) set -- disable-firewall ;;
        14)
            echo "当前版本 $(cat "$base/VERSION")。请从可信发布页取得 Linux 压缩包及其 SHA256。"
            IFS= read -r -p '安装包路径或 HTTPS 地址（留空取消）> ' bundle
            [[ -n $bundle ]] || exit 0
            [[ $bundle == https://* || ( -f $bundle && $bundle != -* ) ]] || die '请提供本地文件或 HTTPS 地址'
            read -r -p '安装包 SHA256（留空取消）> ' checksum
            [[ -n $checksum ]] || exit 0
            [[ $checksum =~ ^[0-9a-fA-F]{64}$ ]] || die 'SHA256 应为 64 位十六进制字符串'
            confirm '校验通过后将创建快照并重启面板。' UPDATE
            set -- update "$bundle" "$checksum" ;;
        15)
            points=$("$cli" snapshots)
            if [[ -z $points ]]; then echo '暂无可回退的升级快照。'; exit 0; fi
            printf '%s\n' "$points"
            read -r -p '要回退的 upgrade-XXXXXXXX 编号（留空退出）> ' point
            [[ -n $point ]] || exit 0
            [[ $point =~ ^upgrade-[a-zA-Z0-9]{8}$ && -f $snapshots/$point/checksums ]] || die '未找到该快照'
            set -- rollback "$point" ;;
        16) set -- uninstall ;;
        0|'') exit 0 ;;
        *) die "无效编号：$choice" ;;
    esac
fi

case ${1:-} in
    help|--help|-h) usage; exit ;;
    version|--version|-V) echo "MintPanel $(cat "$base/VERSION")"; exit ;;
esac
if ((EUID != 0)); then
    command -v sudo >/dev/null || die '请以 root 运行 mintpanel'
    exec sudo -- "$cli" "$@"
fi
case ${1:-} in
    info) show_info ;;
    status) exec bash "$base/manage.sh" "${flags[@]}" status ;;
    start|stop|restart) lock; systemctl "$1" "$unit"; systemctl show "$unit" -p ActiveState ;;
    logs) journalctl -u "$unit" -n 60 --no-pager ;;
    port) change_port "${2:-}" ;;
    entry) set_entry "${2:-}" ;;
    disable-2fa)
        lock
        [[ -f $state/panel.sqlite3 ]] || die 'Database not found'
        as_panel "$base/armguard" disable-2fa ;;
    unlock)
        lock
        [[ -f $state/panel.sqlite3 ]] || die 'Database not found'
        as_panel "$base/armguard" unlock-login
        echo '已清除面板账号和来源 IP 的登录限制。' ;;
    disable-firewall)
        disable_firewall_emergency ;;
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
        refresh_ports
        echo "MintPanel $(cat "$base/VERSION") · $(uname -m) · 127.0.0.1:$port${https_port:+ · https://127.0.0.1:$https_port}"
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
        if curl -q -fsS --max-time 3 "http://127.0.0.1:$port/healthz" >/dev/null; then echo 'Health: OK'
        else
            echo "本机面板无响应。先执行 sudo $display_cli logs 查看日志，服务已停止时执行 sudo $display_cli start。"
            failed=1
        fi
        if [[ -n $https_port ]]; then
            if curl -q -kfsS --max-time 3 "https://127.0.0.1:$https_port/healthz" >/dev/null; then echo "HTTPS (:$https_port): OK"
            else
                echo "本机 HTTPS 无响应。请核对证书和 TCP $https_port 占用，端口冲突时运行 sudo $display_cli port。"
                failed=1
            fi
        fi
        if ! as_panel python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3,sys
db=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
db.execute('PRAGMA trusted_schema=OFF')
if db.execute('PRAGMA quick_check').fetchone()!=('ok',): sys.exit('Database check failed')
print('Database: OK, schema',db.execute('PRAGMA user_version').fetchone()[0])
PY
        then
            echo "无法验证面板数据库。请先保留 $state，检查磁盘和权限，再运行 sudo $display_cli snapshots 查看升级快照。"
            failed=1
        fi
        if ((failed == 0)); then
            echo "本机检查通过。若仍无法访问，请用 sudo $display_cli info 核对完整入口，再检查防火墙、云安全组或反向代理。"
        fi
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
            echo '密码已更新，admin 旧会话已撤销。若来源 IP 受限，请执行 sudo mintpanel unlock。'
        fi ;;
    restore)
        [[ -n ${2:-} ]] || die 'Specify the backup filename'
        confirm '将替换面板数据库、注销会话并暂停计划。' RESTORE
        exec bash "$base/restore-panel.sh" "${flags[@]}" "$2" ;;
    plugin)
        [[ $unit == armguard-v1 && ${2:-} == xray ]] || die '仅支持 Xray 管理插件'
        shift 2
        case ${1:-} in
            install) [[ $# == 1 || $# == 3 ]] || die '请同时提供本地插件包和 SHA256' ;;
            update) [[ $# == 3 ]] || die '需要本地插件包和 SHA256' ;;
            remove) [[ $# == 1 ]] || die '无效参数' ;;
            *) die '使用 install、update 或 remove' ;;
        esac
        exec bash "$base/modules/install-plugin.sh" "$@" ;;
    online-update)
        [[ $# == 4 || $# == 5 ]] || die 'Invalid update'
        export ARMGUARD_UPDATE_JOB=${5:-0}
        [[ $ARMGUARD_UPDATE_JOB =~ ^[0-9]+$ && $unit == armguard-v1 ]] || die 'Invalid update'
        # Keep the result across panel restarts, independent of the HTTP connection.
        printf 'running %s\n' "$4" > /run/armguard-update.status
        if "$cli" update "$2" "$3" && [[ $(cat "$base/VERSION") == "$4" ]]; then
            printf 'success %s\n' "$4" > /run/armguard-update.status
        else
            printf 'failed %s\n' "$4" > /run/armguard-update.status
            exit 1
        fi ;;
    check-update)
        [[ $# == 3 ]] || die 'Usage: mintpanel check-update FILE_OR_HTTPS SHA256'
        exec bash "$base/setup.sh" "${flags[@]}" check "$2" "$3" ;;
    update)
        [[ $# == 3 ]] || die 'Usage: mintpanel update FILE_OR_HTTPS SHA256'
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
            if [[ -f /etc/systemd/system/armguard-forward.service ]]; then
                die 'IPv6 转发依赖面板程序。请先在系统防火墙中移除涉及 IPv6 的转发规则再卸载。'
            fi
            for svc in armguard-ops.socket armguard-web.socket armguard-inventory.timer; do
                if systemctl is-active --quiet "$svc" || systemctl is-enabled --quiet "$svc" 2>/dev/null; then
                    die "依赖服务 $svc 仍在使用面板。请先核对该服务的用途并停用，面板尚未卸载。"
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
        for alias_cli in "${aliases[@]}"; do
            if [[ -L $alias_cli && $(readlink "$alias_cli") == "$base/control.sh" ]]; then
                unlink "$alias_cli"
            fi
        done
        systemctl daemon-reload ;;
    *) usage; exit 2 ;;
esac
