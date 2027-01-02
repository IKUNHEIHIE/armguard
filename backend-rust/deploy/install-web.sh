#!/bin/bash
# Run as root on Debian with a working panel vhost, Nginx and Certbot account.
set -euo pipefail
cd "$(dirname "$0")"
test "$(id -u)" = 0
binary="${1:?absolute path to the trusted armguard-web binary}"
[[ "$binary" = /* && -x "$binary" ]]
id ag-panel >/dev/null
test -f /etc/armguard-v1/web.json
test -d /etc/letsencrypt/live
test -x /usr/bin/certbot
test -x /usr/bin/openssl
install -d -m 0755 /etc/nginx/armguard /var/www/armguard-sites /var/www/armguard-acme /opt/armguard-v1
# Never change ownership or permissions on existing web directories.
if [[ ! -e /www && ! -L /www ]]; then mkdir -m 0755 /www; fi
if [[ -d /www && ! -L /www && ! -e /www/wwwroot && ! -L /www/wwwroot ]]; then
    mkdir -m 0755 /www/wwwroot
fi
include=/etc/nginx/sites-enabled/zz-armguard-sites
if [[ -e "$include" || -L "$include" ]]; then
    cmp web-include.conf "$include"
else
    install -m 0644 web-include.conf "$include"
    if ! /usr/sbin/nginx -t; then unlink "$include"; exit 1; fi
fi
/usr/sbin/nginx -t
systemctl reload nginx
install -m 0755 "$binary" /opt/armguard-v1/armguard-web.next
mv -f /opt/armguard-v1/armguard-web.next /opt/armguard-v1/armguard-web
install -m 0644 armguard-web.socket armguard-web@.service /etc/systemd/system/
install -d -m 0755 /etc/letsencrypt/renewal-hooks/deploy
install -m 0755 renew-nginx.sh /etc/letsencrypt/renewal-hooks/deploy/armguard-nginx
install -D -m 0755 renew-status.sh /etc/letsencrypt/renewal-hooks/post/armguard-status
systemctl daemon-reload
systemctl enable --now certbot.timer armguard-web.socket
systemctl is-active nginx certbot.timer armguard-web.socket
