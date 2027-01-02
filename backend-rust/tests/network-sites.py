"""Run from WSL/Linux with a built broker. Only a new --network none Nginx container is modified."""
import json
import pathlib
import subprocess as sp
import sys
import uuid

name = "mint-web-test-" + uuid.uuid4().hex[:12]
binary = pathlib.Path(sys.argv[1]).resolve(strict=True)
domain = "test.example.org"
def docker(*args, stdin=None):
    return sp.check_output(["docker", *args], input=stdin)
def execute(*args, stdin=None):
    return docker("exec","-i",name,*args,stdin=stdin)
def shell(script):
    return execute("sh","-ec",script).decode()
def request(action, expected=0, **extra):
    data=dict(action=action,domain=extra.pop("domain",domain),**extra)
    out=json.loads(execute("/broker",stdin=json.dumps(data).encode()))
    assert out["code"]==expected, (action,out["code"],out["message"])
    return out["data"]
def check(path):
    return execute("cat",path)
conf=f"/etc/nginx/armguard/{domain}.conf"
live=f"/etc/letsencrypt/live/{domain}"
docker("run","--rm","-d","--network","none","--name",name,"--entrypoint","sleep","nginx:latest","1800")
try:
    docker("cp",str(binary),name+":/broker")
    shell(r"""
mkdir -p /etc/armguard-v1 /etc/nginx/armguard /etc/nginx/sites-enabled /etc/letsencrypt/live /var/www/armguard-sites /etc/nginx/modules-enabled
echo '{"panel":"","ports":[]}' >/etc/armguard-v1/web.json
echo 'include /etc/nginx/armguard/*.conf;' >/etc/nginx/conf.d/web.conf
touch /etc/nginx/sites-enabled/zz-armguard-sites
cat >/usr/bin/systemctl <<'EOF'
#!/bin/sh
case "$1" in
  reload) if test -f /tmp/break-reload;then unlink /tmp/break-reload;exit 1;fi
          /usr/sbin/nginx -s reload;;
  show) echo ARMGUARD_PORT=18089 ARMGUARD_HTTPS_PORT=12388;;
  is-active) exit 0;;
  *) exit 1;;
esac
EOF
sed -i 's/^worker_processes .*/worker_processes 1;/' /etc/nginx/nginx.conf
chmod +x /usr/bin/systemctl
nginx
""")
    def admin(action,**kwargs):
        data=dict(op="security_fw",name=action,**kwargs)
        return json.loads(execute("/broker","--system",stdin=json.dumps(data).encode()))
    shell(r"""
cat >/usr/bin/ss <<'EOF'
#!/bin/sh
case "$2" in
 -6) echo 'LISTEN 0 511 [::]:443 [::]:*';;
 -4) echo 'LISTEN 0 511 127.0.0.1:80 0.0.0.0:*';;
esac
EOF
printf '#!/bin/sh\necho "443/tcp (v6) ALLOW IN Anywhere (v6)"\n' >/usr/sbin/ufw
chmod +x /usr/bin/ss /usr/sbin/ufw
""")
    assert admin("addresses",content='{"ipv6":"127.0.0.1"}')["code"]==400
    assert admin("addresses",content='{"ipv6":"2001:db8::3"}')["code"]==0
    net=admin("network",scope="tcp",target="443")["data"]
    assert net["manual"]["ipv6"]=="2001:db8::3" and net["observed"] is None
    v4,v6=net["families"]
    assert not v4["listen"] and not v4["ufw"] and v6["listen"]==["[::]:443"] and v6["ufw"]
    assert b"manual6=2001:db8::3" in execute("/broker","--addresses")
    print("IPv6 address validation, CLI and per-family listener/UFW diagnostics OK")
    site=request("create",port=8080)
    print("Nginx live isolated site created")
    original=check(conf)
    shell("echo '# manually added' >> "+conf)
    change=dict(revision=site["revision"],route="socket",rules=dict(nginx=dict(
        buffering=False,read=600,send=600,request_buffering=False,http2=True,include=True,
        request_headers="X-Provider: example",response_headers="X-Test: yes")))
    request("rules",409,**change)
    review=request("rules",preview=True,**change)
    assert review["external"] and "manually added" in review["before"]
    shell("echo '# changed during review' >> "+conf)
    request("rules",409,confirm=review["confirm"],**change)
    custom=check(conf)
    review=request("rules",preview=True,**change)
    site=request("rules",confirm=review["confirm"],**change)
    for line in (b"proxy_read_timeout 600s;",b"proxy_buffering off;",b"proxy_request_buffering off;",b"proxy_set_header X-Provider",b"add_header X-Test"):
        assert line in check(conf)
    assert request("read")["rules"]["nginx"]["read"]==600
    version=request("history")[0]["id"]
    site=request("rollback",version=version,revision=site["revision"])
    assert check(conf).split(b"\n",1)[1]==custom.split(b"\n",1)[1]
    change["revision"]=site["revision"]
    review=request("rules",preview=True,**change)
    site=request("rules",confirm=review["confirm"],**change)
    print("External edits protected, stale approval rejected, rollback preserved custom settings")
    request("self_signed",revision=site["revision"])
    current=request("list",domain="")["list"][0]
    cert=current["certificate"]
    assert current["tls"] and not cert["renewal"] and cert["kind"]=="自签名"
    assert b"http2 on;" in check(conf)
    rev=current["revision"]
    before=check(live+"/cert.pem")
    def pem(**kwargs):return dict(serial=cert["serial"],**kwargs)
    request("import",422,revision=rev,pem=pem(chain=before.decode(),key="broken"))
    shell("touch /tmp/break-reload")
    request("self_signed",409,revision=rev,pem=pem())
    assert check(live+"/cert.pem")==before
    csr=request("csr",revision=rev,pem=pem())["csr"]
    assert "BEGIN CERTIFICATE REQUEST" in csr and "PRIVATE" not in csr
    execute("sh","-c","cat >/tmp/test.csr",stdin=csr.encode())
    shell(r"""
openssl req -noout -verify -in /tmp/test.csr
openssl req -new -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -x509 -days 5 -keyout /tmp/ca.key -out /tmp/ca.pem -subj /CN=TestCA
cat /tmp/ca.pem >> /etc/ssl/certs/ca-certificates.crt
openssl x509 -req -in /tmp/test.csr -days 3 -CA /tmp/ca.pem -CAkey /tmp/ca.key -copy_extensions copy -out /tmp/good.pem
openssl x509 -req -in /tmp/test.csr -days 3 -CA /tmp/ca.pem -CAkey /tmp/ca.key -subj /CN=wrong.example.org -out /tmp/wrong.pem
""")
    request("sign_csr",422,revision=rev,pem=pem(chain=check("/tmp/wrong.pem").decode()))
    assert check(live+"/cert.pem")==before
    request("sign_csr",revision=rev,pem=pem(chain=check("/tmp/good.pem").decode()))
    assert check(live+"/cert.pem")==check("/tmp/good.pem")
    assert "PRIVATE KEY" not in json.dumps(request("list",domain=""))
    print("CSR, private key and SAN checks, chain trust, TLS activation and reload rollback OK")
    standalone="panel.example.org"
    request("self_signed",domain=standalone,pem=dict(standalone=True))
    row=request("list",domain="")["standalone"][0]
    assert row["domain"]==standalone and row["certificate"]["kind"]=="自签名"
    request("self_signed",409,domain=domain,pem=dict(standalone=True))
    other="other.example.org"
    second=request("create",domain=other,port=8081)
    request("reuse",422,domain=other,revision=second["revision"],pem=dict(source=domain))
    shell(r"""
cat >/usr/bin/certbot <<'EOF'
#!/bin/sh
set -eu
test "$1" = "--config"
test "$(stat -c %a "$2")" = 600
grep -Fxq "server = https://acme.zerossl.com/v2/DV90" "$2"
grep -Fxq "eab-hmac-key = placeholder" "$2"
case "$*" in *placeholder*) exit 2;; esac
touch /tmp/config-checked
exit 1
EOF
chmod +x /usr/bin/certbot
""")
    request("issue",502,domain=other,revision=second["revision"],agree_tos=True,
            eab=dict(kid="id",email="test@example.org",hmac="placeholder"))
    shell('test -f /tmp/config-checked && test -z "$(find /etc/letsencrypt/.mintpanel -name client.ini)"')
    print("Standalone cert, cross-domain reuse rejection, simulated ACME failure and credential cleanup OK")
finally:
    docker("rm","-f",name)
