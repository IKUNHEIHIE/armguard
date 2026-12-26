#!/bin/bash
# Run from an extracted, trusted Linux bundle. --trial uses separate paths and ports.
set -Eeuo pipefail
cd "$(dirname "$0")/.."
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
die() { echo "$*" >&2; exit 1; }
unit=armguard-v1
port=18089
https_port=''
if [[ ${1:-} == --trial ]]; then unit=armguard-trial; port=18489; shift; fi
base=/opt/$unit
state=/var/lib/$unit
service=/etc/systemd/system/$unit.service
snapshots=/var/backups/$unit
cli=/usr/local/bin/armguard
if [[ $unit == armguard-trial ]]; then cli=/usr/local/bin/armguard-trial; fi
admin_units=()
if [[ $unit == armguard-v1 ]]; then
    admin_units=(armguard-admin.socket armguard-admin@.service)
fi
modules=(initialize.sh install-native.sh install-maintenance.sh install-web.sh install-ops.sh install-data.sh configure-vault.sh docker-inventory.sh armguard-ops-sysusers.conf armguard-web.socket armguard-web@.service armguard-ops.socket armguard-ops@.service armguard-inventory.service armguard-inventory.timer web-include.conf renew-nginx.sh ops-policy.example.json)
tools=(observe.py control.sh manage.sh setup.sh restore-panel.sh notify.example.json notify.py)
action=${1:-help}
# Drop-ins are retained by systemd. Read their effective port for checks instead of
# probing a different instance at the default address. Never source unit files.
configured_port() {
    local settings value
    settings=$(systemctl show "$unit" -p Environment --value) || return 1
    if [[ $settings =~ (^|[[:space:]])ARMGUARD_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
        value=$((10#${BASH_REMATCH[2]}))
        (( value > 0 && value <= 65535 )) || return 1
        port=$value
    fi
    https_port=''
    if [[ $settings =~ (^|[[:space:]])ARMGUARD_HTTPS_PORT=([0-9]{1,5})($|[[:space:]]) ]]; then
        value=$((10#${BASH_REMATCH[2]}))
        (( value > 0 && value <= 65535 )) || return 1
        https_port=$value
    fi
}
if [[ -f $service && $action != install ]]; then configured_port || die '无法确认现有面板端口'; fi
# An ARM64 kernel can run a 32-bit Debian armhf userspace.
case "$(uname -m):$(dpkg --print-architecture)" in
    aarch64:arm64) arch=arm64 ;;
    aarch64:armhf|armv8l:armhf|armv7l:armhf) arch=armv7 ;;
    x86_64:amd64) arch=amd64 ;;
    *) die 'Unsupported CPU or userspace architecture' ;;
esac
case "$action" in
    status)
        systemctl is-active "$unit"
        if [[ -f $base/VERSION ]]; then cat "$base/VERSION"; fi
        curl -fsS --max-time 5 "http://127.0.0.1:$port/healthz"
        exit ;;
    check|install|upgrade|rollback) ;;
    *) echo "Usage: sudo bash deploy/manage.sh [--trial] check|status|install|upgrade|rollback SNAPSHOT"; exit 2 ;;
esac
if [[ $action == install && $unit == armguard-v1 ]]; then
    if [[ -n ${ARMGUARD_HTTPS_PORT:-} ]]; then
        [[ $ARMGUARD_HTTPS_PORT =~ ^[0-9]{1,5}$ ]] || die '无效的 ARMGUARD_HTTPS_PORT'
    fi
    if [[ -n ${ARMGUARD_ENTRY_PATH:-} && $ARMGUARD_ENTRY_PATH != off ]]; then
        entry_check=${ARMGUARD_ENTRY_PATH#/}
        entry_check=${entry_check%/}
        [[ $entry_check =~ ^[a-zA-Z0-9_-]{4,32}$ ]] || die '无效的安全入口路径'
        case ${entry_check,,} in
            api|healthz|monitor|files|websites|store|docker|databases|terminal|tasks|backups|host-security|logs|security|account|favicon.svg|routes.json|index.html)
                die '入口与面板内置路由冲突' ;;
        esac
    fi
fi
requirements=(ldd systemctl systemd-sysusers sha256sum curl tar flock prlimit bwrap python3 runuser ss)
if [[ $action == install && $unit == armguard-v1 ]]; then requirements+=(openssl); fi
if [[ $action == check && ! -e $base ]]; then requirements=(ldd systemctl sha256sum tar); fi
for cmd in "${requirements[@]}"; do
    command -v "$cmd" >/dev/null || die "Missing $cmd"
done
[[ -d /run/systemd/system ]] || die 'systemd required'
bins=(armguard armguard-web armguard-ops)
if [[ $action != rollback ]]; then
    [[ -f SHA256SUMS && -f VERSION ]] || die 'Use the extracted release bundle'
    sha256sum --quiet -c SHA256SUMS
    # A truncated manifest can still pass sha256sum. Check all files that
    # activation will read before the installed service is stopped.
    required=(armguard-v1.service armguard-sysusers.conf "${tools[@]}" "${admin_units[@]}")
    if [[ $unit == armguard-v1 ]]; then required+=("${modules[@]}"); fi
    for item in "${required[@]}"; do
        [[ -f deploy/$item && ! -L deploy/$item && -s deploy/$item ]] || die "安装包缺少 deploy/$item，现有服务未变更。"
        if [[ $item == *.sh ]]; then bash -n "deploy/$item" || die "安装脚本无效 deploy/$item"; fi
    done
    [[ $(cat VERSION) =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]] || die 'Invalid release version'
    for bin in "${bins[@]}"; do
        [[ -x $bin-$arch ]] || die "Missing executable $bin-$arch"
        deps=$(LC_ALL=C ldd "./$bin-$arch" 2>&1) || die "Unable to load $bin-$arch on this host"
        if [[ $deps == *'not found'* ]]; then echo "$deps" >&2; die 'Missing runtime libraries. Existing deployment unchanged.'; fi
    done
    if [[ -f $base/VERSION ]]; then
        python3 -I - "$(cat "$base/VERSION")" "$(cat VERSION)" <<'PY'
import re,sys
def version(s):
    match=re.fullmatch(r'(\d+)\.(\d+)\.(\d+)(?:-(alpha|beta|rc)\.(\d+))?',s)
    if not match:
        sys.exit("Invalid version. Check the bundle and installation.")
    major,minor,patch,stage,n=match.groups()
    return int(major),int(minor),int(patch),['alpha','beta','rc',None].index(stage),int(n or 0)
if version(sys.argv[2])<version(sys.argv[1]):
    sys.exit("Older release refused. Use rollback with a snapshot.")
PY
    fi
    echo "Bundle $(cat VERSION), $arch, $unit (127.0.0.1:$port)"
fi
if [[ -e $cli || -L $cli ]]; then
    [[ $(readlink "$cli") == "$base/control.sh" ]] || die "Existing command: $cli"
fi
for item in "${admin_units[@]}"; do
    dest=/etc/systemd/system/$item
    if [[ -L $dest || ( -e $dest && ! -f $dest ) ]]; then die "Unexpected unit: $dest"; fi
    if [[ -f $dest ]] && ! grep -q '^Description=ArmGuard ' "$dest"; then die "Existing unit: $dest"; fi
    if [[ -e $dest && $action == install ]]; then die "Existing unit: $dest"; fi
done
idle() {
        runuser -u ag-panel -- python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
if c.execute('PRAGMA quick_check').fetchone()!=('ok',): sys.exit('Database check failed')
version=c.execute('PRAGMA user_version').fetchone()[0]
if not 1<=version<=10:sys.exit('Unsupported database schema. Check the installed version.')
if version>=2 and c.execute("SELECT count(*) FROM jobs WHERE stage IN ('queued','running')").fetchone()[0]:sys.exit('Wait for active jobs')
if version>=8 and c.execute('SELECT count(*) FROM schedules WHERE manual=1').fetchone()[0]:sys.exit('Wait for pending manual schedules')
PY
    }
check_ports() {
    local check_list=("$port" "$((port+1))" "$((port+2))")
    if [[ $unit == armguard-v1 && -n ${ARMGUARD_HTTPS_PORT:-} ]]; then
        [[ $ARMGUARD_HTTPS_PORT =~ ^[0-9]{1,5}$ && 10#$ARMGUARD_HTTPS_PORT -ge 1024 && 10#$ARMGUARD_HTTPS_PORT -le 65535 ]] || die 'ARMGUARD_HTTPS_PORT 需为 1024 至 65535 的整数'
        check_list+=("$((10#$ARMGUARD_HTTPS_PORT))")
    fi
    for p in "${check_list[@]}"; do
        if ((p==port+1)) && [[ ! -x $base/nginx && ! -x /usr/sbin/nginx ]]; then continue; fi
        listeners=$(ss -H -ltn "sport = :$p")
        [[ -z $listeners ]] || die "Port $p in use"
    done
}
pick_https_port() {
    local cand
    if [[ -n ${ARMGUARD_HTTPS_PORT:-} ]]; then
        cand=$((10#$ARMGUARD_HTTPS_PORT))
        (( cand >= 1024 && cand <= 65535 && cand != port && cand != port+1 && cand != port+2 )) || die "无效的 ARMGUARD_HTTPS_PORT: $ARMGUARD_HTTPS_PORT"
        [[ -z $(ss -H -ltn "sport = :$cand") ]] || die "Port $cand in use"
        https_port=$cand
        return 0
    fi
    for _ in {1..40}; do
        cand=$(python3 -I -c 'import secrets; print(10000 + secrets.randbelow(50001))')
        (( cand == port || cand == port+1 || cand == port+2 )) && continue
        if [[ -z $(ss -H -ltn "sport = :$cand") ]]; then
            https_port=$cand
            return 0
        fi
    done
    die '未能分配可用的随机高位端口，请检查端口占用或通过 ARMGUARD_HTTPS_PORT 指定端口'
}
[[ $EUID == 0 ]] || die 'Run with sudo'
umask 077
[[ ! -L $base && ! -L $snapshots && ! -L $state && ! -L $service ]] || die 'Unexpected deployment symlink'
if [[ -d $base ]]; then
    [[ $(stat -c %u "$base") == 0 && -z $(find "$base" -maxdepth 0 -perm /022) ]] || die 'Unsafe program directory'
fi
if [[ $action != check ]]; then
    exec 9>"/run/$unit-activate.lock"
    flock -n 9 || die '已有维护或初始化任务在执行，请稍后重试'
    [[ -d /var/backups ]] || install -d -m0755 /var/backups
elif [[ -f /run/$unit-activate.lock ]]; then
    exec 9<"/run/$unit-activate.lock"
    flock -n 9 || die '已有维护或初始化任务在执行，请稍后重试'
fi
needed=65536
if [[ -d $state ]]; then
    # The state archive stores the full length of sparse files.
    needed=$((needed+$(du --apparent-size -sk "$state" | cut -f1)))
fi
disk=/var/backups
if [[ ! -d $disk ]]; then disk=/var; fi
available=$(df -Pk "$disk" | awk 'END{print $4}')
echo "快照空间预检 · 需要 $needed KiB · 可用 $available KiB"
[[ $available -gt $needed ]] || die "备份分区空间不足，请先释放空间"
if [[ $action == check ]]; then
    if [[ -x $base/armguard ]]; then
        [[ -f $base/VERSION && -f $state/panel.sqlite3 && -f $service ]] || die '安装不完整，请检查安装目录和数据库'
        echo "升级预检 · $(cat "$base/VERSION") → $(cat VERSION)"
        idle
        echo '面板数据库检查通过，没有排队或运行中的任务。可执行 upgrade。'
    else
        [[ ! -e $base && ! -e $state && ! -e $service && ! -L $cli ]] || die '存在旧安装或残留数据，请先核对'
        for item in "${admin_units[@]}";do [[ ! -e /etc/systemd/system/$item ]] || die "Existing unit: $item"; done
        if command -v ss >/dev/null; then check_ports; else echo '端口检查将在安装 iproute2 后进行'; fi
        echo '新主机预检通过，可执行 install。'
    fi
    exit 0
fi
install -d -m0700 "$snapshots"
healthy() {
    for i in {1..12}; do
        sleep 1
        if systemctl is-active --quiet "$unit" &&
           curl -fs --max-time 3 "http://127.0.0.1:$port/healthz" >/dev/null &&
           curl -fs --max-time 3 "http://127.0.0.1:$port/" | grep -q ag-console &&
           [[ $(curl -s -o /dev/null -w '%{http_code}' --max-time 3 "http://127.0.0.1:$port/api/v1/system/info") == 401 ]] &&
           [[ -z $https_port || $(curl -k -s -o /dev/null -w '%{http_code}' --max-time 3 "https://127.0.0.1:$https_port/healthz") == 200 ]]; then return 0; fi
    done
    return 1
}
restore() {
    local from=$1
    systemctl stop "$unit"
    local failed
    failed=$(mktemp -d "/var/lib/.$unit-old-XXXXXXXX")
    if [[ -d $state ]]; then mv "$state" "$failed/state"; fi
    install -d -m0700 -o ag-panel -g ag-panel "$state"
    tar -xf "$from/state.tar" -C "$state"
    # A rollback must never reactivate an old browser session or resend queued notifications.
    runuser -u ag-panel -- python3 -I - "$state/panel.sqlite3" <<'PY'
import sqlite3,sys
with sqlite3.connect(sys.argv[1]) as db:
    db.execute('PRAGMA trusted_schema=OFF')
    db.execute('DELETE FROM sessions')
    if db.execute('PRAGMA user_version').fetchone()[0]>=5:
        db.execute('DELETE FROM factors WHERE pending_session IS NOT NULL')
    if db.execute('PRAGMA user_version').fetchone()[0]>=7:
        db.execute('DELETE FROM deliveries')
    if db.execute('PRAGMA user_version').fetchone()[0]>=8:
        db.execute('UPDATE schedules SET manual=0')
PY
    if [[ -d $base/modules ]]; then mv "$base/modules" "$failed/modules"; fi
    if [[ -d $from/modules ]]; then cp -a "$from/modules" "$base/modules"; fi
    for tool in "${tools[@]}"; do
        if [[ -f $from/$tool ]]; then
            install -m0755 "$from/$tool" "$base/$tool.next"
            mv -f "$base/$tool.next" "$base/$tool"
        elif [[ -f $base/$tool ]]; then
            mv "$base/$tool" "$failed/$tool"
        fi
    done
    for bin in "${bins[@]}" VERSION; do
        if [[ -f $from/$bin ]]; then cp -p "$from/$bin" "$base/$bin.next"; mv -f "$base/$bin.next" "$base/$bin"
        elif [[ -f $base/$bin ]]; then mv "$base/$bin" "$failed/$bin"; fi
    done
    for item in "${admin_units[@]}"; do
        dest=/etc/systemd/system/$item
        if [[ -f $from/$item ]]; then
            install -m0644 "$from/$item" "$dest"
        elif [[ -f $dest ]]; then
            mv "$dest" "$failed/$item"
        fi
    done
    cp -p "$from/unit" "$service"
    systemctl daemon-reload
    configured_port
    systemctl reset-failed "$unit" 2>/dev/null || true
    systemctl start "$unit"
    healthy
    echo "Restored $from. Displaced files preserved under $failed"
}
if [[ $action == install ]]; then
    [[ ! -e $base && ! -e $state && ! -e $service && ! -L $state && ! -L $service ]] || die 'Existing deployment detected'
    check_ports
    systemd-sysusers "$PWD/deploy/armguard-sysusers.conf"
    fresh_failed() {
        trap - ERR
        local saved
        saved=$(mktemp -d "$snapshots/failed-install-XXXXXXXX")
        echo "Install failed. Preserving files in $saved" >&2
        systemctl disable --now "$unit" 2>/dev/null || true
        for item in "${admin_units[@]}"; do
            if [[ -f /etc/systemd/system/$item ]]; then mv "/etc/systemd/system/$item" "$saved/$item"; fi
        done
        if [[ -f $service ]]; then mv "$service" "$saved/unit"; fi
        if [[ -d $state ]]; then mv "$state" "$saved/state"; fi
        if [[ -L $cli && $(readlink "$cli") == "$base/control.sh" ]]; then unlink "$cli"; fi
        if [[ $unit == armguard-v1 && -L /usr/local/bin/ag && $(readlink /usr/local/bin/ag) == "$base/control.sh" ]]; then unlink /usr/local/bin/ag; fi
        if [[ -d $base ]]; then mv "$base" "$saved/bin"; fi
        systemctl daemon-reload
        exit 1
    }
    trap fresh_failed ERR
    install -d -m0755 "$base"
    if [[ ! -x $base/nginx && -x /usr/sbin/nginx ]]; then ln -s /usr/sbin/nginx "$base/nginx"; fi
else
    [[ -d $state && ! -L $state && -f $state/panel.sqlite3 && -f $service && -x $base/armguard ]] || die 'Expected a standard installation'
    if [[ $action == rollback ]]; then
        [[ ${2:-} =~ ^upgrade-[a-zA-Z0-9]{8}$ ]] || die 'Supply an upgrade-XXXXXXXX identifier'
        from=$snapshots/$2
        (cd "$from"; sha256sum --quiet -c checksums)
        tar -tf "$from/state.tar" >/dev/null
    fi
    # Do not stop a running deployment if its old unit would be impossible to restore.
    [[ -r $service && -s $base/VERSION ]] || die '现有服务配置或版本信息缺失，请先检查安装目录。'
    # Avoid leaving a partial snapshot when a task is already queued.
    idle
    snapshot=$(mktemp -d "$snapshots/upgrade-XXXXXXXX")
    echo "Snapshot $snapshot"
    cp -p "$service" "$snapshot/unit"
    if [[ -d $base/modules ]]; then cp -a "$base/modules" "$snapshot/modules"; fi
    for item in "${admin_units[@]}"; do
        if [[ -f /etc/systemd/system/$item ]]; then cp -p "/etc/systemd/system/$item" "$snapshot/"; fi
    done
    for bin in "${bins[@]}" VERSION "${tools[@]}"; do
        if [[ -f $base/$bin ]]; then cp -p "$base/$bin" "$snapshot/"; fi
    done
    # Recheck with the service offline after staging the program snapshot.
    if systemctl is-active --quiet "$unit-observe"; then
        echo "已保留观测任务，报告将记录本次升级的进程变化。"
    fi
    systemctl stop "$unit"
    trap 'trap - ERR; echo "快照未完成，正在重启原版本。请检查磁盘和数据库。" >&2; systemctl start "$unit"; exit 1' ERR
    idle
    tar -cf "$snapshot/state.tar" -C "$state" .
    tar -tf "$snapshot/state.tar" >/dev/null
    (cd "$snapshot"; find . -type f ! -name .sums -exec sha256sum {} + > .sums; mv .sums checksums)
    trap - ERR
    trap 'trap - ERR; echo "Activation failed, restoring $snapshot" >&2; restore "$snapshot"; exit 1' ERR
    if [[ $action == rollback ]]; then restore "$from"; trap - ERR; exit 0; fi
fi
for bin in "${bins[@]}"; do
    install -m0755 "$bin-$arch" "$base/$bin.next"
    mv -f "$base/$bin.next" "$base/$bin"
done
install -m0644 VERSION "$base/VERSION"
if [[ $unit == armguard-v1 ]];then
    install -d -m0700 "$base/modules"
    for part in "${modules[@]}"; do install -m0600 "deploy/$part" "$base/modules/$part";done
    if [[ ! -e /srv/armguard && ! -L /srv/armguard ]];then
        install -d -m0700 /srv/armguard
        touch /srv/armguard/.armguard-managed
    fi
fi
for tool in "${tools[@]}"; do
    install -m0755 "deploy/$tool" "$base/$tool.next"
    mv -f "$base/$tool.next" "$base/$tool"
done
[[ -d /usr/local/bin ]] || install -d -m0755 /usr/local/bin
if [[ ! -L $cli ]]; then ln -s "$base/control.sh" "$cli"; fi
if [[ $unit == armguard-v1 && ! -e /usr/local/bin/ag && ! -L /usr/local/bin/ag ]]; then
    ln -s "$base/control.sh" /usr/local/bin/ag
fi
if [[ $unit == armguard-trial ]]; then
    sed -e '/^Wants=armguard-admin.socket/d' -e 's/^After=network.target armguard-admin.socket$/After=network.target/' -e 's/armguard-v1/armguard-trial/g' -e 's/18089/18489/g' -e 's/18091/18491/g' -e '/_SOCKET=/d' -e '/^Environment=ARMGUARD_PORT/a Environment=ARMGUARD_PREVIEW_PORT=18490' deploy/armguard-v1.service > "$service"
    chmod 0644 "$service"
else
    for item in "${admin_units[@]}"; do
        install -m0644 "deploy/$item" "/etc/systemd/system/$item"
    done
    install -m0644 deploy/armguard-v1.service "$service"
    public_ip=''
    lan_ip=''
    entry_path=''
    if [[ $action == install ]]; then
        pick_https_port
        install -d -m0700 -o ag-panel -g ag-panel "$state" "$state/tls"
        if [[ ${ARMGUARD_ENTRY_PATH:-} == off ]]; then
            entry_path=''
        elif [[ -n ${ARMGUARD_ENTRY_PATH:-} ]]; then
            entry_path=${ARMGUARD_ENTRY_PATH#/}
            entry_path=${entry_path%/}
            [[ $entry_path =~ ^[a-zA-Z0-9_-]{4,32}$ ]] || die "无效的 ARMGUARD_ENTRY_PATH: $ARMGUARD_ENTRY_PATH"
        else
            entry_path=$(python3 -I -c 'import secrets; print(secrets.token_hex(4))')
        fi
        if [[ -n $entry_path ]]; then
            printf '%s\n' "$entry_path" > "$state/entry_path"
            chown ag-panel:ag-panel "$state/entry_path"
            chmod 0600 "$state/entry_path"
        fi
        for ip_url in https://api.ipify.org https://icanhazip.com https://ifconfig.me/ip; do
            cand=$(curl -q -4 -fsS --connect-timeout 2 --max-time 4 "$ip_url" 2>/dev/null | tr -d '[:space:]' || true)
            if [[ $cand =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ ]]; then
                public_ip=$cand
                break
            fi
        done
        san='IP:127.0.0.1,DNS:localhost'
        if [[ -n $public_ip ]]; then
            san="$san,IP:$public_ip"
        fi
        for addr in $(hostname -I 2>/dev/null || true); do
            [[ $addr == 127.* || $addr == ::1 || $addr == fe80:* || $addr == *%* ]] && continue
            if [[ -z $lan_ip && $addr =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ && $addr != 172.17.* && $addr != 172.18.* ]]; then
                lan_ip=$addr
            fi
            if [[ $san != *"IP:$addr"* ]]; then
                san="$san,IP:$addr"
            fi
        done
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 \
            -subj '/CN=ArmGuard Panel' \
            -addext "subjectAltName=$san" \
            -addext 'basicConstraints=CA:FALSE' \
            -addext 'keyUsage=digitalSignature,keyEncipherment' \
            -addext 'extendedKeyUsage=serverAuth' \
            -keyout "$state/tls/panel.key" -out "$state/tls/panel.crt" >/dev/null 2>&1
        chown ag-panel:ag-panel "$state/tls/panel.key" "$state/tls/panel.crt"
        chmod 0600 "$state/tls/panel.key"
        chmod 0644 "$state/tls/panel.crt"
        sed -i "/^Environment=ARMGUARD_PORT=/a Environment=ARMGUARD_HTTPS_PORT=$https_port\nEnvironment=ARMGUARD_TLS_CERT=$state/tls/panel.crt\nEnvironment=ARMGUARD_TLS_KEY=$state/tls/panel.key" "$service"
    fi
    if [[ $action == upgrade ]]; then
        # Preserve ports and TLS paths set in service files, without carrying
        # obsolete service hardening, ExecStart or arbitrary shell text forward.
        for key in ARMGUARD_PORT ARMGUARD_PREVIEW_PORT ARMGUARD_TERMINAL_PORT ARMGUARD_TERMINAL_ORIGIN ARMGUARD_HTTPS_PORT ARMGUARD_TLS_CERT ARMGUARD_TLS_KEY; do
            old=$(sed -n "s/^Environment=$key=//p" "$snapshot/unit" | tail -n1)
            [[ -n $old ]] || continue
            if [[ $key == ARMGUARD_TERMINAL_ORIGIN ]];then
                [[ $old =~ ^http://127\.0\.0\.1:[0-9]{1,5}$ ]] || continue
            elif [[ $key == ARMGUARD_TLS_CERT || $key == ARMGUARD_TLS_KEY ]];then
                [[ $old =~ ^/(var/lib/armguard-v1|etc)/[a-zA-Z0-9._/-]+$ ]] || continue
            else
                [[ $old =~ ^[0-9]{1,5}$ ]] || continue
            fi
            if grep -q "^Environment=$key=" "$service";then
                sed -i "s|^Environment=$key=.*|Environment=$key=$old|" "$service"
            else
                sed -i "/^\[Service\]/a Environment=$key=$old" "$service"
            fi
        done
    fi
fi
if [[ ! -x $base/nginx ]]; then
    sed -i '/^Environment=ARMGUARD_NGINX=/d' "$service"
    echo 'Optional static preview disabled (no Nginx binary).'
fi
systemctl daemon-reload
configured_port
if [[ $action == install && $unit == armguard-v1 ]]; then systemctl enable "$unit"; fi
systemctl start "$unit"
healthy
if [[ $unit == armguard-v1 ]]; then
    systemctl is-active --quiet armguard-admin.socket
    runuser -u ag-panel -- test -w /run/armguard-admin.sock
fi
trap - ERR
if [[ $action == install ]]; then
    init_pw=$(cat "$state/initial_admin_password" 2>/dev/null || true)
    entry_suffix=''
    if [[ -n ${entry_path:-} ]]; then entry_suffix="/$entry_path"; fi
    echo "=================================================="
    echo "ArmGuard $(cat "$base/VERSION") 安装完成！"
    echo "=================================================="
    if [[ -n $https_port ]]; then
        if [[ -n ${public_ip:-} ]]; then
            echo "公网面板：https://$public_ip:$https_port$entry_suffix"
        fi
        if [[ -n ${lan_ip:-} && ${lan_ip:-} != ${public_ip:-} ]]; then
            echo "内网面板：https://$lan_ip:$https_port$entry_suffix"
        fi
        if [[ -z ${public_ip:-} && -z ${lan_ip:-} ]]; then
            echo "面板地址：https://127.0.0.1:$https_port$entry_suffix"
        fi
    else
        echo "面板地址：http://127.0.0.1:$port"
    fi
    echo "默认用户：admin"
    if [[ -n $init_pw ]]; then
        echo "默认密码：$init_pw"
    fi
    if [[ -n ${entry_path:-} ]]; then
        echo "安全入口：/$entry_path（未携带安全入口访问将返回 404）"
    fi
    echo "管理命令：sudo armguard （或 sudo ag）"
    echo "=================================================="
    if [[ -n $https_port ]]; then
        echo "提示：已自动配置自签 IP HTTPS 证书，首次打开请在浏览器点击「继续前往」，登录后请及时修改密码。"
        echo "如无法连接，请在云服务商安全组放行 TCP $https_port 端口。"
    else
        echo "首次登录后请及时修改密码。"
    fi
    echo ""
    cat <<'MENU_TIP'
================== ArmGuard 快捷管理命令 ==================
 输入 sudo armguard 或 sudo ag 即可打开交互式管理菜单：
  (1) 重启面板服务            (8) 修改面板端口
  (2) 停止面板服务            (9) 修改面板安全入口
  (3) 启动面板服务           (10) 关闭面板安全入口
  (4) 查看面板访问信息       (11) 关闭双因素认证 (2FA)
  (5) 修改面板管理员密码     (12) 清除登录锁定限制
  (6) 查看面板运行日志       (13) 关闭系统防火墙 (应急解锁)
  (7) 面板健康检查 (doctor)   (0) 退出
===========================================================
MENU_TIP
else
    echo "ArmGuard $(cat "$base/VERSION") 已启动，服务状态正常。"
    echo "请刷新浏览器。原有账号保持不变。回退命令：sudo ${cli##*/} rollback ${snapshot##*/}"
    echo "健康检查：sudo ${cli##*/} doctor"
fi
