"""Opt-in live tests on an isolated panel. Pass a NEW, dedicated DNS name.
Uses actual system Nginx. --issue obtains a production certificate and keeps the website.
"""
import argparse
import http.client
import json
import secrets
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("domain")
parser.add_argument("--issue", action="store_true")
parser.add_argument("--port", type=int, default=8080)
args = parser.parse_args()
domain = args.domain
token = None

def api(endpoint, payload=None, status=200, auth=True):
    conn = http.client.HTTPConnection("127.0.0.1", 18289, timeout=35)
    headers = {"Content-Type": "application/json"}
    if token and auth:
        headers["Authorization"] = "Bearer " + token
    conn.request("GET" if payload is None else "POST", "/api/v1/" + endpoint,
                 json.dumps(payload).encode() if payload is not None else None, headers)
    response = conn.getresponse()
    result = json.load(response)
    conn.close()
    assert response.status == status, (endpoint, response.status, result.get("message"))
    return result.get("data")

def change(action, rev=None, status=200, **fields):
    return api("websites",dict(action=action,domain=domain,revision=rev,**fields),status)

def check(path, status, value):
    for _ in range(40):
        conn = http.client.HTTPConnection("127.0.0.1",80,timeout=4)
        conn.request("GET", path, headers={"Host":domain})
        response = conn.getresponse()
        data = response.read()
        conn.close()
        if response.status==status and value in data:
            return
        time.sleep(.15)
    raise AssertionError((path,response.status,status))

def wait(job):
    for _ in range(160):
        row=api("tasks/"+str(job["task_id"]))
        if row["stage"] not in ["running","queued"]:
            assert row["stage"]=="done",row["detail"]
            print("PASS", row["detail"])
            return
        time.sleep(2)
    raise AssertionError("certificate job timeout")

class Upstream(BaseHTTPRequestHandler):
    def do_GET(self):
        assert self.headers["Host"] == domain
        assert self.headers["X-Forwarded-Proto"]=="http"
        self.send_response(200)
        self.end_headers()
        self.wfile.write(("upstream-ok "+self.path).encode())

api("websites",status=401)
password = Path("/run/ag-stage-v1/initial_admin_password").read_text().strip()
admin = api("auth/login",dict(username="admin",password=password))["token"]
token = admin
try:
    viewer=dict(username="v_"+secrets.token_hex(5),password=secrets.token_hex(15))
    api("users/readonly",viewer)
    token=api("auth/login",viewer)["token"]
    api("websites",status=403)
    change("create",status=403,html="forbidden")
    change("issue",status=403)
    api("auth/logout",{})
    token=admin
    info=api("websites")
    assert info["nginx"] and info["timer"]
    assert not any(s["domain"]==domain for s in info["list"]), "requires unused domain"
    if info["certificate"]:
        assert info["certificate"]["expires"]
    for panel in info["panels"]:
        api("websites",dict(action="create",domain=panel["domain"],html="protected"),403)
        change("create",aliases=[panel["domain"]],html="protected",status=403)
    if not info["panels"]:
        assert not info["panel"] and info["certificate"] is None
    change("create",port=18091,status=400)
    change("create",upstream="http://127.0.0.1:18089",status=400)
    change("create",upstream="ftp://localhost:3000",status=400)
    change("create",upstream="http://localhost:3000",html="mixed",status=400)
    print("PASS administrator, reserved name and port constraints")
    with HTTPServer(("127.0.0.1",args.port),Upstream) as upstream:
        threading.Thread(target=upstream.serve_forever,daemon=True).start()
        r=change("create",port=args.port)
        check("/app?q=42",200,b"upstream-ok /app?q=42")
        change("create",port=args.port,status=409)
        change("toggle","stale",enabled=False,status=409)
        disabled=change("toggle",r["revision"],enabled=False)
        check("/",404,b"")
        enabled=change("toggle",disabled["revision"],enabled=True)
        check("/again",200,b"upstream-ok /again")
        custom=f"localhost:{args.port}/api"
        enabled=change("update",enabled["revision"],upstream=custom)
        assert change("read")["upstream"]=="http://"+custom+"/"
        check("/via?q=42",200,b"upstream-ok /api/via?q=42")
        print("PASS reverse proxy, custom address, query, duplicate, stale edit, stop and start")
        html="""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>ArmGuard · 网站已上线</title>
<style>body{margin:0;background:#102d38;color:#effffa;font:16px/1.75 system-ui}
main{width:min(82%,700px);margin:25vh auto}b{color:#8de6cc;letter-spacing:3px}
h1{font-size:clamp(32px,7vw,60px);margin:15px 0}p{color:#bbd9d9}</style>
<main><b>ARMGUARD / 01</b><h1>网站已上线</h1><p>此页面由 ArmGuard 网站管理服务发布。</p></main></html>"""
        site=change("update",enabled["revision"],html=html)
        for path in ["/","/index.html"]:
            check(path,200,html.encode())
        assert change("read")["html"]==html
        upstream.shutdown()
    print("PASS static site, UTF-8, edit, index and readback")
    if args.issue:
        wait(change("issue",site["revision"]))
        secured=next(s for s in api("websites")["list"] if s["domain"]==domain)
        assert secured["tls"] and secured["certificate"]["renewal"]
        check("/",308,b"")
        change("remove",secured["revision"],status=409)
        wait(change("test",secured["revision"]))
        wait(change("renew",secured["revision"]))
        assert api("websites")["timer"]
    else:
        change("remove",site["revision"])
        change("read",status=404)
        print("PASS removal")
finally:
    token=admin
    api("auth/logout",{})
