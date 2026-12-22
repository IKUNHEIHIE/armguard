#!/bin/bash
# Input is an existing trusted rclone INI with a [vault] crypt remote.
set -euo pipefail
umask 077
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
[[ $EUID == 0 ]] || { echo 'Run with sudo' >&2; exit 1; }
source_file=${1:?Pass an absolute path to a private rclone config}
[[ $source_file == /* && -s $source_file && ! -L $source_file ]]
if ! command -v rclone >/dev/null; then apt-get update; DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends --no-remove rclone; fi
python3 - "$source_file" <<'PY'
import configparser,sys,os
path=sys.argv[1]
if os.stat(path).st_mode & 0o077: sys.exit("Restrict the input file to mode 0600")
cfg=configparser.ConfigParser(interpolation=None)
cfg.read(path)
crypt=cfg['vault']
if crypt['type']!='crypt' or not crypt.get('password'): sys.exit('Configure vault as crypt')
name,sep,prefix=crypt['remote'].partition(':')
if not sep or not prefix or cfg[name]['type'] not in ('s3','webdav'): sys.exit('vault requires a dedicated S3 or WebDAV remote and prefix')
if set(cfg.sections())!={'vault',name}: sys.exit('Use a dedicated two-remote config')
endpoint=cfg[name].get('endpoint','')
if cfg[name]['type']=='webdav':
    from urllib.parse import urlparse
    url=urlparse(cfg[name].get('url',''))
    if not url.hostname or not (url.scheme=='https' or (url.scheme=='http' and url.hostname=='127.0.0.1')): sys.exit('WebDAV requires HTTPS or a loopback tunnel')
    if cfg[name].get('vendor','other')!='other':sys.exit('Set WebDAV vendor to other for file names compatible with crypt')
if endpoint and not endpoint.startswith('https://') and not endpoint.startswith('http://127.0.0.1:'):sys.exit('Use HTTPS for remote S3')
PY
timeout 30 rclone --config "$source_file" mkdir vault:armguard-v1 --retries 1 --low-level-retries 1
timeout 30 rclone --config "$source_file" lsd vault: --retries 1 --low-level-retries 1 >/dev/null
install_config() {
    local group=$1 dest=$2
    if [[ -e $dest ]] && ! cmp -s "$source_file" "$dest"; then
        local prev
        prev=$(mktemp /var/backups/armguard-vault-XXXXXXXX)
        cat "$dest" >"$prev"
        echo "Previous key file saved to $prev"
    fi
    install -o root -g "$group" -m0640 "$source_file" "$dest.next"
    mv -f "$dest.next" "$dest"
}
if [[ ${2:-} == --trial ]]; then
    install_config ag-panel /run/ag8-vault.conf
    install_config ag-ops /run/ag8-ops-vault.conf
    exit
fi
install_config ag-panel /etc/armguard-vault.conf
if id ag-ops >/dev/null 2>&1; then
    install_config ag-ops /etc/armguard-ops-vault.conf
    install -d -m0755 /etc/systemd/system/armguard-ops@.service.d
    printf '[Service]\nEnvironment=ARMGUARD_VAULT_CONFIG=/etc/armguard-ops-vault.conf\n' >/etc/systemd/system/armguard-ops@.service.d/vault.conf
    systemctl daemon-reload
fi
echo 'Vault configured. Keep an offline copy of the encryption credentials.'
