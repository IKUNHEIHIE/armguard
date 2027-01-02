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
brand_cli=/usr/local/bin/mintpanel
# Stable paths are also used by pre-1.4 upgrades and systemd jobs.
remove_brand_cli() {
    if [[ $unit == armguard-v1 && -L $brand_cli && $(readlink "$brand_cli") == "$base/control.sh" ]]; then
        unlink "$brand_cli"
    fi
}
if [[ $unit == armguard-v1 ]]; then
    admin_units=(armguard-admin.socket armguard-admin@.service)
fi
modules=(initialize.sh install-plugin.sh install-native.sh install-maintenance.sh install-web.sh install-ops.sh install-data.sh configure-vault.sh docker-inventory.sh armguard-ops-sysusers.conf armguard-web.socket armguard-web@.service armguard-ops.socket armguard-ops@.service armguard-inventory.service armguard-inventory.timer web-include.conf renew-nginx.sh renew-status.sh ops-policy.example.json)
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
    if [[ $unit == armguard-v1 ]]; then
        required+=("${modules[@]}")
        [[ -x armguard-xray-$arch && ! -L armguard-xray-$arch ]] || die '缺少独立 Xray 插件包'
        case $arch in
            arm64) cpu=aarch64 ;;
            armv7) cpu=arm ;;
            amd64) cpu=x86_64 ;;
        esac
        required+=(xray-version)
        [[ -f deploy/xray-version && ! -L deploy/xray-version ]] || die '缺少插件版本信息'
        plugin_version=$(cat deploy/xray-version)
        [[ $plugin_version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]] || die '无效插件版本'
        [[ $(timeout 8 "./armguard-xray-$arch" --plugin-info) == "armguard-xray 1 $cpu $plugin_version" ]] || die 'Xray 插件包架构或版本错误'
    fi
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
if [[ $unit == armguard-v1 && $action != rollback && ( -e $brand_cli || -L $brand_cli ) ]]; then
    [[ -L $brand_cli && $(readlink "$brand_cli") == "$base/control.sh" ]] || die "命令已被其他程序占用，未覆盖：$brand_cli"
fi
for item in "${admin_units[@]}"; do
    dest=/etc/systemd/system/$item
    if [[ -L $dest || ( -e $dest && ! -f $dest ) ]]; then die "Unexpected unit: $dest"; fi
    if [[ -f $dest ]] && ! grep -Eq '^Description=(ArmGuard|MintPanel) ' "$dest"; then die "Existing unit: $dest"; fi
    if [[ -e $dest && $action == install ]]; then die "Existing unit: $dest"; fi
done
idle() {
        local job=0 version=''
        if [[ $action == upgrade && ${ARMGUARD_UPDATE_JOB:-0} =~ ^[1-9][0-9]*$ ]]; then
            job=$ARMGUARD_UPDATE_JOB
            version=$(cat VERSION)
        fi
        runuser -u ag-panel -- python3 -I - "$state/panel.sqlite3" "$job" "$version" <<'PY'
import sqlite3,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
if c.execute('PRAGMA quick_check').fetchone()!=('ok',): sys.exit('Database check failed')
version=c.execute('PRAGMA user_version').fetchone()[0]
if not 1<=version<=12:sys.exit('Unsupported database schema. Check the installed version.')
if version>=2 and c.execute("SELECT count(*) FROM jobs WHERE stage IN ('queued','running') AND NOT (id=? AND kind='panel_update' AND stage='running' AND detail=?)", (sys.argv[2],sys.argv[3])).fetchone()[0]:sys.exit('Wait for active jobs')
if version>=8 and c.execute('SELECT count(*) FROM schedules WHERE manual=1').fetchone()[0]:sys.exit('Wait for pending manual schedules')
PY
    }
check_ports() {
    local check_list=("$port" "$((port+1))" "$((port+2))")
    if [[ $unit == armguard-v1 && -n ${ARMGUARD_HTTPS_PORT:-} ]]; then
        [[ $ARMGUARD_HTTPS_PORT =~ ^[0-9]{1,5}$ && 10#$ARMGUARD_HTTPS_PORT -ge 1024 && 10#$ARMGUARD_HTTPS_PORT -le 65535 ]] || die 'ARMGUARD_HTTPS_PORT 需为 1024 至 65535 的整数'
        local requested=$((10#$ARMGUARD_HTTPS_PORT))
        (( requested != port && requested != port+1 && requested != port+2 )) || die "HTTPS 端口 $requested 与面板内部端口冲突，请更换 ARMGUARD_HTTPS_PORT"
        check_list+=("$requested")
    fi
    if ! command -v ss >/dev/null; then echo '端口占用将在安装 iproute2 后检查'; return 0; fi
    for p in "${check_list[@]}"; do
        if ((p==port+1)) && [[ ! -x $base/nginx && ! -x /usr/sbin/nginx ]]; then continue; fi
        listeners=$(ss -H -ltn "sport = :$p")
        [[ -z $listeners ]] || die "TCP $p 已被占用，请检查监听服务或更换端口"
    done
}
pick_https_port() {
    local cand
    if [[ -n ${ARMGUARD_HTTPS_PORT:-} ]]; then
        # check_ports has already validated the explicit port.
        https_port=$((10#$ARMGUARD_HTTPS_PORT))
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
        check_ports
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
           { [[ -z $https_port ]] || curl -q -kfs --noproxy "*" --max-time 3 "https://127.0.0.1:$https_port/healthz" >/dev/null || curl -q -gkfs --noproxy "*" --max-time 3 "https://[::1]:$https_port/healthz" >/dev/null; }; then return 0; fi
    done
    return 1
}
refresh_forwarder() {
    if [[ $unit == armguard-v1 && -f /etc/systemd/system/armguard-forward.service ]] &&
       systemctl is-enabled --quiet armguard-forward.service; then
        systemctl restart armguard-forward.service
    fi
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
    # An online update snapshot can contain the updater's own running job.
    # After rollback its result cannot be inferred from a later systemd unit.
    if db.execute('PRAGMA user_version').fetchone()[0]>=2:
        db.execute("INSERT INTO audit(username,action,target,status) SELECT owner,'host_panel_update',detail,'failed' FROM jobs WHERE kind='panel_update' AND stage='running'")
        db.execute("UPDATE jobs SET stage='interrupted',finished_at=unixepoch(),detail=detail||' · 已回退到升级前的快照' WHERE kind='panel_update' AND stage='running'")
    if db.execute('PRAGMA user_version').fetchone()[0]>=5:
        db.execute('DELETE FROM factors WHERE pending_session IS NOT NULL')
    if db.execute('PRAGMA user_version').fetchone()[0]>=7:
        db.execute('DELETE FROM deliveries')
    if db.execute('PRAGMA user_version').fetchone()[0]>=8:
        db.execute('UPDATE schedules SET manual=0')
PY
    # Keep independent plugin changes in sync with their state outside the
    # panel snapshot. Only repair a missing enabled worker from a saved copy.
    if [[ $unit == armguard-v1 && -f /var/lib/armguard-xray/enabled &&
          ! -L $base/plugins && ! -e $base/plugins/armguard-xray &&
          ! -L $base/plugins/armguard-xray && -x $from/plugins/armguard-xray ]]; then
        install -d -m0700 "$base/plugins"
        install -m0700 "$from/plugins/armguard-xray" "$base/plugins/armguard-xray"
    fi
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
    refresh_forwarder
    # Releases before 1.4 do not manage this link on uninstall.
    if [[ $(<"$base/VERSION") == 1.[0-3].* ]]; then remove_brand_cli; fi
    echo "Restored $from. Displaced files preserved under $failed"
}
if [[ $action == install ]]; then
    [[ ! -e $base && ! -e $state && ! -e $service && ! -L $state && ! -L $service ]] || die 'Existing deployment detected'
    check_ports
    if [[ $unit == armguard-v1 ]]; then pick_https_port; fi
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
        remove_brand_cli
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
        if [[ $unit == armguard-v1 && -f /etc/systemd/system/armguard-forward.service ]]; then
            # Older workers would treat IPv6 ingress rules as IPv4 NAT rules.
            [[ $(timeout 5 "$from/armguard-web" --forward-version </dev/null) == 'armguard-forward 1' ]] ||
                die '该快照不支持 IPv6 转发，请先在系统防火墙中移除涉及 IPv6 的转发规则再回退。'
        fi
    fi
    # Do not stop a running deployment if its old unit would be impossible to restore.
    [[ -r $service && -s $base/VERSION ]] || die '现有服务配置或版本信息缺失，请先检查安装目录。'
    # Avoid leaving a partial snapshot when a task is already queued.
    idle
    snapshot=$(mktemp -d "$snapshots/upgrade-XXXXXXXX")
    echo "Snapshot $snapshot"
    cp -p "$service" "$snapshot/unit"
    if [[ -d $base/plugins ]]; then cp -a "$base/plugins" "$snapshot/plugins"; fi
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
    if [[ -d /etc/letsencrypt/renewal-hooks && -f /etc/armguard-v1/web.json ]];then
        install -D -m0755 deploy/renew-status.sh /etc/letsencrypt/renewal-hooks/post/armguard-status
    fi
    install -m0700 "armguard-xray-$arch" "$base/modules/armguard-xray"
    sha256sum "$base/modules/armguard-xray" > "$base/modules/armguard-xray.sha256"
    if [[ -f /var/lib/armguard-xray/enabled && ! -x $base/plugins/armguard-xray ]]; then
        bash "$base/modules/install-plugin.sh" migrate
    fi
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
    entry_path=''
    if [[ $action == install ]]; then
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
        family=${ARMGUARD_HTTPS_FAMILY:-auto}
        case $family in auto|dual|ipv4|ipv6) ;; *) die 'ARMGUARD_HTTPS_FAMILY 应为 auto、dual、ipv4 或 ipv6' ;; esac
        network=$("$base/armguard-web" --install-addresses) || die '请核对公网地址参数'
        san='IP:127.0.0.1,IP:::1,DNS:localhost'
        while IFS='=' read -r kind addr; do
            [[ -n $addr ]] || continue
            [[ $family == ipv4 && $kind == *6 || $family == ipv6 && $kind == *4 ]] && continue
            [[ ,$san, == *",IP:$addr,"* ]] || san="$san,IP:$addr"
        done <<< "$network"
        openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 \
            -subj '/CN=MintPanel' \
            -addext "subjectAltName=$san" \
            -addext 'basicConstraints=CA:FALSE' \
            -addext 'keyUsage=digitalSignature,keyEncipherment' \
            -addext 'extendedKeyUsage=serverAuth' \
            -keyout "$state/tls/panel.key" -out "$state/tls/panel.crt" >/dev/null 2>&1
        chown ag-panel:ag-panel "$state/tls/panel.key" "$state/tls/panel.crt"
        chmod 0600 "$state/tls/panel.key"
        chmod 0644 "$state/tls/panel.crt"
        sed -i "/^Environment=ARMGUARD_PORT=/a Environment=ARMGUARD_HTTPS_FAMILY=$family\nEnvironment=ARMGUARD_HTTPS_PORT=$https_port\nEnvironment=ARMGUARD_TLS_CERT=$state/tls/panel.crt\nEnvironment=ARMGUARD_TLS_KEY=$state/tls/panel.key" "$service"
    fi
    if [[ $action == upgrade ]]; then
        # Preserve ports and TLS paths set in service files, without carrying
        # obsolete service hardening, ExecStart or arbitrary shell text forward.
        for key in ARMGUARD_PORT ARMGUARD_PREVIEW_PORT ARMGUARD_TERMINAL_PORT ARMGUARD_TERMINAL_ORIGIN ARMGUARD_HTTPS_FAMILY ARMGUARD_HTTPS_PORT ARMGUARD_TLS_CERT ARMGUARD_TLS_KEY; do
            old=$(sed -n "s/^Environment=$key=//p" "$snapshot/unit" | tail -n1)
            [[ -n $old ]] || continue
            if [[ $key == ARMGUARD_TERMINAL_ORIGIN ]];then
                [[ $old =~ ^http://127\.0\.0\.1:[0-9]{1,5}$ ]] || continue
            elif [[ $key == ARMGUARD_HTTPS_FAMILY ]];then
                [[ $old =~ ^(auto|dual|ipv4|ipv6)$ ]] || continue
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
if [[ $action == upgrade ]]; then refresh_forwarder; fi
if [[ $unit == armguard-v1 ]]; then
    systemctl is-active --quiet armguard-admin.socket
    runuser -u ag-panel -- test -w /run/armguard-admin.sock
    if [[ ! -L $brand_cli ]]; then ln -sT "$base/control.sh" "$brand_cli"; fi
    cli=$brand_cli
fi
trap - ERR
if [[ $action == install ]]; then
    echo
    echo "MintPanel $(cat "$base/VERSION") 安装完成"
    if [[ -n $https_port ]]; then
        suffix=${entry_path:+/$entry_path}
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
    else
        echo "面板地址：http://127.0.0.1:$port"
    fi
    echo "用户名：admin"
    echo "管理命令：sudo ${cli##*/}"
    if [[ -s $state/initial_admin_password && ! -L $state/initial_admin_password && ! -e $state/initial_password_pending ]]; then
        if IFS= read -r init_pw < "$state/initial_admin_password"; then
            echo "初始密码：$init_pw"
            unset init_pw
            echo "请保存密码，首次登录成功后不再显示。"
        fi
    fi

else
    echo "MintPanel $(cat "$base/VERSION") 已启动，服务状态正常。"
    echo "请刷新浏览器。原有账号保持不变。回退命令：sudo ${cli##*/} rollback ${snapshot##*/}"
    echo "健康检查：sudo ${cli##*/} doctor"
fi
