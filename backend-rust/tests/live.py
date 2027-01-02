"""Run against a private disposable instance of the locally built binary on Linux."""
import concurrent.futures
import contextlib
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from urllib.parse import quote

BIN = Path(__file__).resolve().parents[1] / "target/release/armguard"


def check(endpoint, token=None, method="GET", data=None, expected=200):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request(base + "/api/v1" + endpoint,
                                 None if data is None else json.dumps(data).encode(),
                                 headers, method=method)
    try:
        response = urllib.request.urlopen(req, timeout=270 if endpoint in ("/operations","/vault") else 5)
    except urllib.error.HTTPError as err:
        response = err
    with response:
        assert response.status == expected, (endpoint, response.status, expected)
        body = json.load(response)
        assert body["code"] == (0 if expected == 200 else expected)
        return body["data"]


@contextlib.contextmanager
def instance():
    process = subprocess.Popen([BIN], env=dict(os.environ, ARMGUARD_STATE_DIR=str(root), ARMGUARD_PORT=str(port)))
    try:
        for _ in range(100):
            assert process.poll() is None
            try:
                with urllib.request.urlopen(base + "/healthz", timeout=1) as r:
                    if r.status == 200:
                        break
            except OSError:
                time.sleep(.05)
        else:
            raise TimeoutError("boot timeout")
        yield
    finally:
        process.terminate()
        try:
            assert process.wait(5) == 0
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            raise


def login(password, username="admin", status=200):
    return check("/auth/login", method="POST", data=dict(username=username, password=password), expected=status)


def browser_session(password, admin):
    headers = {"Content-Type": "application/json", "Origin": base, "X-MintPanel-Session": "1",
               "Sec-Fetch-Site": "same-origin"}
    def post(action, data=None):
        req = urllib.request.Request(base + "/api/v1/auth/" + action, json.dumps(data).encode(), headers)
        with urllib.request.urlopen(req, timeout=5) as response:
            return response.headers.get("Set-Cookie"), json.load(response)["data"]
    cookie, session = post("login", dict(username="admin", password=password))
    assert "HttpOnly" in cookie and "SameSite=Strict" in cookie and "Max-Age=259200" in cookie
    headers["Cookie"] = cookie.split(";")[0]
    headers["Sec-Fetch-Site"] = "cross-site"
    assert post("restore")[1] is None
    headers["Sec-Fetch-Site"] = "same-origin"
    renewal, restored = post("restore")
    assert renewal is None and restored["token"] == session["token"]
    other = next(d for d in check("/security", admin)["devices"] if not d["current"])
    check("/security", admin, "POST", dict(action="device", key=other["key"]))
    assert post("restore")[1] is None
    print("PASS browser session origin, fixed lifetime and device revocation")


def identity():
    with instance():
        initial = root / "initial_admin_password"
        assert initial.stat().st_mode & 0o777 == 0o600
        password = initial.read_text().strip()
        check("/system/info", expected=401)
        login("incorrect", status=401)
        assert initial.is_file()
        result = login(password)
        assert not initial.exists() and result["user"]["initial_password"]
        with sqlite3.connect(root / "panel.sqlite3") as db:
            assert db.execute("SELECT ttl_minutes FROM security_policy").fetchone() == (4320,)
            assert db.execute("SELECT expires_at-created_at FROM sessions").fetchone() == (3*86400,)
        print("PASS new admin session lasts 72 hours")
        admin = result["token"]
        check("/auth/user-info", admin)
        browser_session(password, admin)
        policy = check("/security", admin)
        assert result["expires_in"] == 3 * 86400
        for minutes, status in [(1440, 200), (4320, 200), (4321, 400), (4, 400)]:
            change = dict(action="policy", ttl_minutes=minutes, max_failures=policy["max_failures"],
                          lock_minutes=policy["lock_minutes"], single_session=policy["single_session"])
            check("/security", admin, "POST", change, status)
            updated = check("/security", admin)
            assert updated["ttl_minutes"] == (1440 if minutes == 1440 else 4320)
            if minutes == 1440:
                shortened = updated["expires"]
                assert shortened < policy["expires"]
            else:
                assert updated["expires"] == shortened
        print("PASS login policy limits and existing session lifetime")
        assert check("/system/info", admin)["memory_total_bytes"] == int(Path("/proc/meminfo").read_text().split()[1])*1024
        viewer = dict(username="viewer",password=secrets.token_urlsafe(24))
        check("/users/readonly",admin,"POST",viewer)
        check("/users/readonly",admin,"POST",viewer,409)
        readonly = login(viewer["password"], "viewer")["token"]
        check("/system/monitor/realtime",readonly)
        def set_title(value, status=200, user=admin):
            check("/security", user, "POST", dict(action="tab_title", title=value), status)
        set_title("  东京 & <网盘>  ")
        set_title("no", 403, readonly)
        set_title("a" * 49, 400)
        set_title("A\nB", 400)
        for url in ["/", "/security?tab=account", "/account"]:
            with urllib.request.urlopen(base + url, timeout=5) as page:
                assert "<title>东京 &amp; &lt;网盘&gt;</title>" in page.read().decode()
        set_title("")
        with urllib.request.urlopen(base + "/", timeout=5) as page:
            assert "<title>MintPanel · 薄荷面板</title>" in page.read().decode()
        print("PASS per-panel title, escaping, admin scope, routes and reset")
        check("/diagnostics/uname",readonly,"POST",expected=403)
        check("/diagnostics/unknown",admin,"POST",expected=400)
        for command in ["uname","uptime","free","df"]:
            output=check("/diagnostics/"+command,admin,"POST")["output"]
            assert output.strip()
            if command=="uname":assert os.uname().release in output
        print("PASS non-root diagnostics, output, permissions")
        check("/users/readonly",readonly,"POST",viewer,403)
        for endpoint in ("/files/list","/files/trash","/files/download?path=test"):
            check(endpoint,readonly,expected=403)
        check("/files/operate",readonly,"POST",dict(action="mkdir",path="bad"),403)
        check("/operations",readonly,"POST",dict(engine="docker",action="list"),403)
        check("/operations",readonly,"POST",dict(engine="mysql",action="backup",name="example"),403)
        check("/databases/shop/restore",readonly,"POST",dict(id="0"*64,target="new"),403)
        check("/operations",admin,"POST",dict(engine="docker",action="exec"),400)
        check("/schedules",readonly,expected=403)
        check("/schedules",readonly,"POST",dict(action="create",engine="panel"),403)
        check("/databases/shop/query",readonly,"POST",{},403)
        check("/operations",readonly,"POST",dict(engine="postgres",action="account",name="example",access="write"),403)
        check("/operations",readonly,"POST",dict(engine="volume",action="create",name="example"),403)
        check("/auth/logout",readonly,"POST")
        check("/auth/user-info",readonly,expected=401)
        new = secrets.token_urlsafe(24)
        check("/auth/password",admin,"PUT",dict(current_password=password,new_password=new))
        assert not initial.exists()
        check("/auth/user-info",admin,expected=401)
        login(password,status=401)
        result = login(new)
        assert not result["user"]["initial_password"]
        token = result["token"]
        with sqlite3.connect(root/"panel.sqlite3") as con:
            assert con.execute("select password_hash from users where username='admin'").fetchone()[0].startswith("$argon2id$")
            assert con.execute("select count(*) from sessions").fetchone()[0] == 1
            assert token.encode() not in (root/"panel.sqlite3").read_bytes()
        print("PASS login, protected API, read-only access, logout, password rotation")
    with instance():
        assert not initial.exists()
        check("/auth/user-info",token)
        with sqlite3.connect(root/"panel.sqlite3") as con:
            con.execute("update sessions set expires_at=0")
        check("/auth/user-info",token,expected=401)
        admin=login(new)["token"]
        for _ in range(2):
            assert login("incorrect","viewer",401) is None
        puzzle=login("incorrect","viewer",401)["puzzle"]
        assert set(puzzle)=={"id","board","piece"}
        assert all(puzzle[k].startswith("data:image/png;base64,") for k in ("board","piece"))
        assert login(viewer["password"],"viewer",401)["puzzle"]["id"]!=puzzle["id"]
        assert login("incorrect","viewer",429)["retry_after"]==900
        login(viewer["password"],"viewer",429)
        login(new,status=429)
        assert check("/monitor",admin)["events"][0]["metric"]=="login_ban"
        assert check("/security",admin)["login_guard"]["blocked"][0]["ip"]=="127.0.0.1"
        check("/security",admin,"POST",dict(action="unban",ip="127.0.0.1"))
        assert not check("/security",admin)["login_guard"]["blocked"]
        admin=login(new)["token"]
        with concurrent.futures.ThreadPoolExecutor(8) as pool:
            assert all(pool.map(lambda _:check("/system/monitor/realtime",admin),range(100)))
        print("PASS restart, session expiry, lockout, 100 monitored requests")
    return new


def jobs(password):
    def backup(endpoint="/settings/backup/create"):
        job=check(endpoint,token,"POST")["task_id"]
        for _ in range(100):
            result=check(f"/tasks/{job}",token)
            if result["stage"] not in ("queued","running"):
                return result
            time.sleep(.05)
        raise TimeoutError("backup")

    with instance():
        token=login(password)["token"]
        check("/tasks/999999",token,expected=404)
        folder=root/"backups"
        folder.write_text("simulate invalid directory")
        failed=backup()
        assert failed["stage"]=="failed" and failed["retryable"]
        folder.unlink()
        retry=f"/tasks/{failed['task_id']}/retry"
        done=backup(retry)
        assert done["stage"]=="done"
        check(retry,token,"POST",expected=409)
        assert not check(f"/tasks/{failed['task_id']}",token)["retryable"]
        with sqlite3.connect(folder/done["detail"]) as copy:
            assert copy.execute("pragma integrity_check").fetchone()==("ok",)
            assert copy.execute("select count(*) from sessions").fetchone()==(0,)
            assert copy.execute("select count(*) from users").fetchone()==(2,)
        logs=check("/logs/operation?action=panel_backup&page_size=1",token)
        query="/logs/operation?search=PANEL_BACK&status=failed"
        assert check(query,token)["total"]==1
        assert check("/logs/operation?search=%25%25",token)["total"]==0
        assert check("/logs/operation?action=panel_backup&ascending=true",token)["list"][0]["status"]=="failed"
        check("/logs/operation?status=other",token,expected=400)
        assert logs["total"]==2 and logs["list"][0]["status"]=="success"
    with sqlite3.connect(root/"panel.sqlite3") as c:
        c.execute("INSERT INTO jobs(kind,owner,stage) VALUES('panel_backup','admin','running')")
    with instance():
        assert check("/tasks",token)["list"][0]["stage"]=="interrupted"
        assert backup()["stage"]=="done"
        assert check("/logs/operation?action=panel_backup&page=2&page_size=1",token)["list"][0]["status"]=="failed"
    print("PASS real backup, failure, integrity check, interruption recovery and audit pagination")


def files(password):
    with instance():
        token = login(password)["token"]
        assert check("/files/list",token)["files"] == []
        edit = dict(path="notes.txt",content="初稿")
        first = check("/files/content",token,"PUT",edit)
        check("/files/content",token,"PUT",edit,409)
        edit.update(revision=first["revision"],content="修改后")
        check("/files/content",token,"PUT",edit)
        check("/files/content",token,"PUT",dict(edit,content="旧稿"),409)
        assert (root/"files"/"notes.txt").read_text()=="修改后"
        assert check("/files/content?path=notes.txt",token)["content"]=="修改后"
        assert check("/files/list",token)["files"][0]["size"]==9
        check("/files/content",token,"PUT",dict(path="../x",content="x"),400)
        escaped = "\t" * (48 * 1024)
        check("/files/content",token,"PUT",dict(path="tabs.txt",content=escaped))
        check("/files/content",token,"PUT",dict(path="too-long.txt",content=escaped+"a"),400)
        (root/"files").rename(root/"saved-files")
        (root/"files").symlink_to(root,target_is_directory=True)
        check("/files/list",token,expected=400)
        (root/"files").unlink()
        (root/"saved-files").rename(root/"files")
        def op(action,path,target=None,status=200):
            return check("/files/operate",token,"POST",dict(action=action,path=path,target=target),status)
        op("mkdir","文档")
        op("mkdir","文档/子目录")
        op("move","文档","文档/子目录/循环",400)
        op("move","notes.txt","文档/笔记.txt")
        op("copy","文档/笔记.txt","copy.txt")
        op("copy","文档/笔记.txt","copy.txt",409)
        assert (root/"files/copy.txt").read_text()=="修改后"
        check("/files/list?path="+quote("文档"),token)
        binary=os.urandom(2*1024*1024+17)
        path=quote("文档/子目录/二进制 + #.bin")
        headers={"Authorization":"Bearer "+token,"Content-Type":"application/octet-stream"}
        upload=urllib.request.Request(base+"/api/v1/files/upload?path="+path,data=binary,headers=headers)
        with urllib.request.urlopen(upload,timeout=10) as resp:
            assert json.load(resp)["data"]["size"]==len(binary)
        try:
            urllib.request.urlopen(upload,timeout=10)
        except urllib.error.HTTPError as e:
            assert e.code==409
        else:
            raise AssertionError("accepted duplicate upload")
        with urllib.request.urlopen(urllib.request.Request(base+"/api/v1/files/download?path="+path,headers=headers),timeout=10) as resp:
            assert resp.read()==binary
        check("/files/content?path="+path,token,expected=400)
        link=root/"files/link"
        link.symlink_to(root/"databases",target_is_directory=True)
        op("mkdir","link/other",status=400)
        link.unlink()
        removed=op("trash","文档")
        assert check("/files/trash",token)["list"][0]["id"]==removed["id"]
    with instance():
        op("mkdir","文档")
        op("restore",removed["id"],status=409)
        op("restore",removed["id"],"已恢复")
        assert (root/"files/已恢复/子目录/二进制 + #.bin").read_bytes()==binary
        assert not check("/files/trash",token)["list"]
        print("PASS nested folders, copy, move, upload/download, conflicts, trash after restart and restore")
    print("PASS file create, edit, conflict, workspace, persisted UTF-8")


def databases(password):
    with instance():
        token=login(password)["token"]
        for name in ("shop","shop_dev","shopping"):
            check("/databases",token,"POST",dict(db_name=name))
        with sqlite3.connect(root/"databases/shop.db") as c:
            c.execute("create table stock(id integer primary key)")
            c.execute("insert into stock values (123)")
        check("/databases",token,"POST",dict(db_name="shop"),409)
        check("/databases/absent/backup",token,"POST",expected=404)
        saved=check("/databases/shop/backup",token,"POST")
        with sqlite3.connect(root/"databases/backups/shop"/saved["file_name"]) as copy:
            assert copy.execute("select id from stock").fetchone()==(123,)
        assert {d["db_name"]:d["backup_count"] for d in check("/databases",token)["list"]}=={"shop":1,"shop_dev":0,"shopping":0}
        key=saved["file_name"][:-3]
        payload=dict(id=key,target="copy")
        check("/databases/shop/restore",token,"POST",payload)
        check("/databases/shop/restore",token,"POST",payload,409)
        check("/databases/shop/restore",token,"POST",dict(id=key,target="shop"),409)
        check("/databases/shop_dev/restore",token,"POST",dict(id=key,target="other"),404)
        with sqlite3.connect(root/"databases/copy.db") as restored:
            assert restored.execute("select id from stock").fetchone()==(123,)
    print("PASS SQLite create, duplicate, exact backup ownership and restored row")


def sites(password):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1",0))
        preview=sock.getsockname()[1]
    os.environ["ARMGUARD_PREVIEW_PORT"]=str(preview)
    with instance():
        token=login(password)["token"]
        doc=dict(name="example",html="<h1>ArmGuard preview</h1>")
        check("/sites",token,"POST",doc)
        check("/sites",token,"POST",doc,409)
        path=check("/sites",token)["list"][0]["path"]
        url=f"http://127.0.0.1:{preview}"+path
        with urllib.request.urlopen(url,timeout=3) as r:
            assert r.read().decode()==doc["html"]
            assert "sandbox" in r.headers["Content-Security-Policy"]
        check("/sites/example",token,"DELETE")
        try:
            urllib.request.urlopen(url,timeout=3)
        except urllib.error.HTTPError as e:
            assert e.code==404
        else:
            raise AssertionError("unpublished page still served")
    print("PASS Nginx publish, HTTP readback, duplicate protection and unpublish")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="armguard-live-") as directory:
        root=Path(directory)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            port=sock.getsockname()[1]
        base=f"http://127.0.0.1:{port}"
        password=identity()
        jobs(password)
        files(password)
        databases(password)
        if os.getenv("ARMGUARD_TEST_NGINX"):
            os.environ["ARMGUARD_NGINX"]=os.environ["ARMGUARD_TEST_NGINX"]
            sites(password)
        if os.getenv("ARMGUARD_TEST_CONTAINER"):
            with instance():
                token=login(password)["token"]
                data=check("/docker/containers",token)
                assert any(row["name"]==os.environ["ARMGUARD_TEST_CONTAINER"] and row["status"]=="running" for row in data["list"])
                print("PASS actual Docker container in restricted inventory")
