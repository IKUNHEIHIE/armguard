"""Run only on an empty armguard-qa11 instance with the matching local brokers."""
import hashlib
import json
import os
from pathlib import Path
import secrets
import sqlite3
import subprocess
import time
import urllib.error
import urllib.request
from urllib.parse import urlencode
import live

if not __debug__ or os.environ.get("AG_DISPOSABLE") != "yes":
    raise RuntimeError("Requires an isolated instance")
root = Path("/var/lib/armguard-qa11")
live.base = "http://127.0.0.1:18489"
token = live.login((root / "initial_admin_password").read_text().strip())["token"]
key = "qa" + secrets.token_hex(4)

def api(url, data=None, status=200):
    return live.check("/"+url, token, "POST" if data is not None else "GET", data, status)

def operation(engine, action, status=200, **args):
    return api("operations", dict(engine=engine,action=action,**args),status)

def upload(path, block, count):
    opts = dict(path=path,total=len(block)*count)
    def part(action, body=b"", status=200, **args):
        url = live.base+"/api/v1/files/chunk?"+urlencode(dict(opts,action=action,**args))
        req=urllib.request.Request(url, body, {"Authorization":"Bearer "+token})
        try:
            reply=urllib.request.urlopen(req,timeout=15)
        except urllib.error.HTTPError as e:
            reply=e
        with reply:
            assert reply.status==status,(reply.status,action)
            return json.load(reply)["data"]
    opts["id"]=part("start")["id"]
    part("part",b"x",409,offset=1)
    part("finish",status=400)
    for i in range(count):
        part("part",block,offset=i*len(block))
    part("finish")

def files_and_database():
    block=os.urandom(4*1024*1024)
    upload(key+".bin",block,17)
    h=hashlib.sha256()
    for _ in range(17): h.update(block)
    with (root/"files"/(key+".bin")).open("rb") as stream:
        assert hashlib.file_digest(stream,"sha256").digest()==h.digest()
    print("PASS 68 MiB, out-of-order rejection, incomplete finish, SHA256")
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE items(id integer); INSERT INTO items VALUES(711)")
    upload(key+".db",db.serialize(),1)
    url="databases/"+key+"/transfer"
    api(url,dict(action="import",path=key+".db"))
    api(url,dict(action="import",path=key+".db"),409)
    api(url,dict(action="export",path=key+"-copy.db"))
    with sqlite3.connect("file:"+str(root/"files"/(key+"-copy.db"))+"?mode=ro",uri=True) as check:
        assert check.execute("select id from items").fetchone()==(711,)
    assert "711" in api("databases/"+key+"/query",dict(sql="SELECT * FROM items LIMIT 10"))["output"]
    print("PASS SQLite import, conflict, query and export")

def sites():
    domains=[key+".invalid",key+"-restore.invalid"]
    def read(domain,path):
        # Nginx may still route the first request to the old workers.
        for attempt in range(15):
            result=subprocess.run(["curl","-fsS","--max-time","4","-H","Host: "+domain,"http://127.0.0.1/"+path],capture_output=True)
            if result.returncode==0:return result.stdout
            time.sleep(.2)
        raise AssertionError(result.stderr)
    def lookup(domain):
        return next((s for s in api("websites")["list"] if s["domain"]==domain),None)
    assert not any(lookup(d) for d in domains)
    try:
        for folder in [key,key+"/assets"]:
            api("files/operate",dict(action="mkdir",path=folder))
        upload(key+"/index.html",b"<h1>armguard-11</h1>",1)
        photo=os.urandom(10007)
        upload(key+"/assets/photo.png",photo,1)
        api("websites",dict(action="create",directory=key,route="spa",domain=domains[0]))
        assert read(domains[0],"assets/photo.png")==photo
        assert b"armguard-11" in read(domains[0],"a/b")
        copy=api("copies",dict(action="backup",domain=domains[0]))
        api("copies",dict(action="restore",domain=domains[1],id=copy["id"]))
        row=lookup(domains[1])
        assert row["bundle"] and not row["enabled"]
        api("websites",dict(action="toggle",domain=domains[1],revision=row["revision"],enabled=True))
        assert read(domains[1],"assets/photo.png")==photo
        print("PASS Nginx static directory, SPA routing and backup restore")
    finally:
        for domain in domains:
            row=lookup(domain)
            if row:api("websites",dict(action="remove",domain=domain,revision=row["revision"]))

def network():
    operation("network","create",name=key)
    container=None
    try:
        container=operation("docker","create",name=key,network=key,image="nginx:alpine")["id"]
        status=operation("docker","list")
        assert key in status["networks"]
        row=next(c for c in status["containers"] if c["id"]==container)
        assert row["state"]=="running" and "agn-"+key in row["networks"]
        operation("network","remove",409,name=key)
    finally:
        if container:
            operation("docker","stop",id=container)
            operation("docker","remove",id=container)
        operation("network","remove",name=key)
    print("PASS internal network, container, in-use protection, cleanup")

try:
    if not os.getenv("AG_SKIP_FILES"): files_and_database()
    sites()
    network()
finally:
    live.check("/auth/logout",token,"POST")
