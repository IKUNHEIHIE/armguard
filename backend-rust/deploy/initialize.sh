#!/bin/bash
# Root-only fixed service recipes, called by systemd or the local CLI.
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin DEBIAN_FRONTEND=noninteractive
umask 022
[[ $EUID == 0 ]]
cd /opt/armguard-v1/modules
kind=${1:-}
case "$kind" in web|docker|mysql|postgres|mariadb|pgsql) ;; *) echo 'Choose web, docker, mariadb or pgsql' >&2; exit 2;; esac
if [[ $kind == mysql || $kind == postgres ]]; then
    [[ -f /etc/armguard-v1/engines/$kind ]] || { echo 'For a new installation choose mariadb or pgsql.' >&2; exit 1; }
fi
phase=locked
result=/run/armguard-init.result
trap 'printf "%s %s\n" "$kind" "$phase" > "$result"' EXIT
exec 8>/run/armguard-v1-activate.lock
flock -n 8 || exit 1
echo "$kind running" > "$result"
packages(){
    phase=apt_index
    apt-get -o Acquire::Retries=1 update
    phase=packages
    apt-get -o DPkg::Lock::Timeout=60 -y --no-install-recommends --no-remove install "$@"
}
docker_setup(){
    if ! command -v docker >/dev/null; then
        . /etc/os-release
        local deps=(docker.io openssl)
        if [[ $ID == ubuntu ]]; then deps+=(docker-compose-v2); else deps+=(docker-cli docker-compose); fi
        packages "${deps[@]}"
    elif ! docker compose version >/dev/null 2>&1; then
        if [[ $(dpkg-query -W -f='${db:Status-Status}' docker.io 2>/dev/null || true) == installed ]]; then
            . /etc/os-release
            if [[ $ID == ubuntu ]]; then packages docker-compose-v2; else packages docker-compose; fi
        else
            phase=compose
            echo "Install Compose v2 from the same source as your Docker engine." >&2
            return 1
        fi
    fi
    phase=compose
    docker compose version
    phase=docker
    systemctl enable --now docker.service
    docker info >/dev/null
    bash install-ops.sh /opt/armguard-v1/armguard-ops
    install -m0755 docker-inventory.sh /opt/armguard-v1/docker-inventory.sh
    install -m0644 armguard-inventory.service armguard-inventory.timer /etc/systemd/system/
    systemctl daemon-reload
    systemctl enable --now armguard-inventory.timer
    configure_ops_vault
}
configure_ops_vault(){
    if [[ -f /etc/armguard-vault.conf && ! -f /etc/armguard-ops-vault.conf ]];then
        phase=vault
        install -m0600 /etc/armguard-vault.conf /run/armguard-vault-init.conf
        bash configure-vault.sh /run/armguard-vault-init.conf || { unlink /run/armguard-vault-init.conf;return 1; }
        unlink /run/armguard-vault-init.conf
    fi
}
if [[ $kind == mariadb || $kind == pgsql ]];then
    source ./install-native.sh
elif [[ $kind == web ]];then
    phase=domain
    domain=${2:-}
    if [[ ! -f /etc/armguard-v1/web.json ]];then
        install -d -m0750 /etc/armguard-v1
        python3 -I - "$domain" <<'PY'
import json,os,re,sys,tempfile
domain=sys.argv[1].lower().removesuffix(".")
labels=domain.split('.')
if domain and (len(domain)>200 or len(labels)<2 or not re.search('[a-z]',labels[-1])
    or not all(re.fullmatch('[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?',x) for x in labels)):
    sys.exit('Invalid panel domain')
directory='/etc/armguard-v1'
with tempfile.NamedTemporaryFile(mode='w', dir=directory) as tmp:
    json.dump({'panel':domain},tmp)
    tmp.flush()
    os.fchmod(tmp.fileno(),0o640)
    os.link(tmp.name,directory+'/web.json')
PY
    fi
    if [[ ! -x /usr/sbin/nginx || ! -x /usr/bin/certbot || ! -x /usr/bin/openssl || ! -f /usr/lib/nginx/modules/ngx_stream_module.so ]];then
        packages nginx certbot openssl libnginx-mod-stream
    fi
    phase=nginx
    if [[ ! -d /etc/letsencrypt/live ]]; then install -d -m0700 /etc/letsencrypt/live; fi
    nginx -t
    systemctl enable --now nginx.service
    bash install-web.sh /opt/armguard-v1/armguard-web
else
    if [[ $kind == docker ]] || ! systemctl is-active --quiet armguard-ops.socket || ! systemctl is-active --quiet docker.service;then docker_setup;fi
    if [[ $kind != docker ]];then
        phase=engine
        if ! command -v openssl >/dev/null;then packages openssl;phase=engine;fi
        bash install-data.sh "$kind"
    fi
fi
phase=done
