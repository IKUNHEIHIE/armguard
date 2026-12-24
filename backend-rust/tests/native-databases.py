"""Run against a disposable, upgraded panel with both native services and no Docker."""
import os
from pathlib import Path
import secrets
import shutil
import subprocess
import time
import urllib.request

import live

if not __debug__ or os.getenv("AG_DISPOSABLE") != "yes" or shutil.which("docker"):
    raise SystemExit("Requires a disposable native installation without Docker")
live.base = "http://127.0.0.1:18089"
root = Path("/var/lib/armguard-v1")
token = live.login((root / "initial_admin_password").read_text().strip())["token"]


def post(path, **payload):
    result = live.check("/" + path, token, "POST", payload)
    if result and "task_id" in result:
        for _ in range(120):
            job = live.check("/tasks/" + str(result["task_id"]), token)
            if job["stage"] != "running":
                assert job["stage"] == "done", job["detail"]
                return
            time.sleep(0.5)
        raise TimeoutError(path)
    return result


def check_engine(engine):
    name = "demo" + secrets.token_hex(4)
    my = engine == "mariadb"
    settings = post("admin", op="module_info", name=engine)
    assert settings["native"] and settings["port"] == (3306 if my else 5432)
    print(engine, settings["version"], flush=True)
    for action in ("stop", "start", "restart"):
        post("admin", op="module_service", name=engine, scope=action)
        state = post("admin", op="modules")["states"][engine]
        assert state == ("stopped" if action == "stop" else "ready"), state

    def call(action, **args):
        return post("operations", engine=engine, action=action, **args)

    def read(db):
        result = call("query", name=db, sql="SELECT * FROM demo LIMIT 10")
        assert result["fields"]["key"] == "id"
        return result["output"]

    info = call("create", name=name, access="schema")
    assert info["host"] == "127.0.0.1" and not info["network"]
    cmd = (["mariadb", "--no-defaults", "-h", info["host"], "-u", info["login"], info["database"]]
           if my else ["psql", "-X", "-v", "ON_ERROR_STOP=1", "-h", info["host"],
                       "-U", info["login"], "-d", info["database"]])
    sql = b"CREATE TABLE demo(id INTEGER PRIMARY KEY, label VARCHAR(48)); INSERT INTO demo VALUES (1,'first');"
    subprocess.run(cmd, input=sql, check=True,
                   env={**os.environ, ("MYSQL_PWD" if my else "PGPASSWORD"): info["password"]})
    assert call("tables", name=name)["tables"] == ["demo"]
    assert "first" in read(name)
    call("edit_cell", name=name, edit=dict(table="demo", column="label", key="id", kind="text",
                                          id="1", original="first", value="second"))
    def transfer(target, action, payload):
        url = f"{live.base}/api/v1/data/{engine}/{target}/{action}"
        req = urllib.request.Request(url, payload, {"Authorization": "Bearer " + token,
                                                    "Content-Type": "application/octet-stream"})
        with urllib.request.urlopen(req, timeout=30) as response:
            return response.read()

    snapshot = transfer(name, "download", b"")
    assert snapshot
    transfer(name + "c", "upload", snapshot)
    assert "second" in read(name + "c")
    call("delete", name=name + "c", target=name + "c")
    plan = post("schedules", action="create", engine=engine, name=name, minutes=1440,
                retries=1, keep=2, daily=123, weekdays=5, offset=480)["id"]
    post("schedules", action="run", id=plan)
    for _ in range(60):
        item = next(p for p in live.check("/schedules", token)["list"] if p["id"] == plan)
        if item["last"] == "done" and item["tracked"] == 1:
            break
        time.sleep(0.5)
    else:
        raise AssertionError(item)
    post("schedules", action="remove", id=plan)
    db = next(d for d in call("list")["list"] if d["name"] == name)
    call("restore", name=name, id=db["backups"][0]["id"], target=name + "b")
    assert "second" in read(name + "b")
    call("account", name=name, access="read", rotate=True)
    call("delete", name=name, target=name)
    call("delete", name=name + "b", target=name + "b")
    print("PASS", engine, flush=True)


try:
    assert post("admin", op="modules")["states"]["docker"] == "missing"
    for engine in ("mariadb", "pgsql"):
        check_engine(engine)
finally:
    live.check("/auth/logout", token, "POST")
