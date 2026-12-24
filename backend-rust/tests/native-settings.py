"""Run only on a fresh disposable panel with both native databases and cgroup v2."""
import os
from pathlib import Path
import time

import live

if not __debug__ or os.getenv("AG_DISPOSABLE") != "yes":
    raise SystemExit("Disposable installations only")
live.base = "http://127.0.0.1:18089"
root = Path("/var/lib/armguard-v1")
token = live.login((root / "initial_admin_password").read_text().strip())["token"]


def check(engine):
    def info():
        return live.check("/admin", token, "POST", dict(op="module_info", name=engine))

    def change(scope, success=True, **kw):
        data = dict(op="module_change", name=engine, scope=scope, **kw)
        job = live.check("/admin", token, "POST", data)["task_id"]
        for _ in range(200):
            state = live.check(f"/tasks/{job}", token)
            if state["stage"] not in ("queued", "running"):
                print(engine, state["detail"], flush=True)
                assert state["stage"] == ("done" if success else "failed"), state
                return
            time.sleep(0.5)
        raise TimeoutError(scope)

    current = info()
    t = current["tuning"]
    print(engine, current["package"], current["version"], current["used"], t["cap"], flush=True)
    assert current["package"].startswith("mariadb-server" if engine == "mariadb" else "postgresql-")
    assert not t["custom"] and current["memory"] == 0 and t["cap"] == 0
    edited = t["raw"].replace("max_connections = 30", "max_connections = 41")
    edited = edited.replace("64M\n", "80M\n").replace("32MB\n", "48MB\n")
    args = dict(revision=current["revision"], target="384", content=edited)
    change("config", False, **{**args, "content": edited + "port = 1111\n"})
    if os.getenv("AG_TEST_ROLLBACK") == "yes":
        # Force a readback mismatch with a higher-priority file in the disposable instance.
        path = Path(t["path"])
        conflict = path.with_name("zzz-test" + path.suffix)
        prefix = "[mariadbd]\n" if engine == "mariadb" else ""
        with conflict.open("x") as out:
            out.write(prefix + "max_connections = 30\n")
        conflict.chmod(0o644)
        try:
            change("config", False, **args)
            rolled_back = info()
            assert rolled_back["tuning"]["cap"] == 0 and not path.exists()
            assert rolled_back["tuning"]["raw"] == t["raw"]
        finally:
            conflict.unlink()
    change("config", **args)
    after = info()
    assert after["tuning"]["cap"] == 384 and after["memory"] == 384
    assert after["tuning"]["fields"][1]["value"] == 41 and Path(t["path"]).read_text() == edited
    change("config", False, **args)
    change("check")
    latest = info()
    if os.getenv("AG_TEST_UPDATE") == "yes":
        target = next(v["version"] for v in latest["versions"] if v["kind"] == "update")
        change("apply", revision=latest["version"], target=target)
        latest = info()
        assert latest["version"] == target
        assert latest["tuning"]["cap"] == 384 and latest["tuning"]["fields"][1]["value"] == 41
    change("revert", revision=latest["revision"])
    restored = info()
    assert restored["tuning"]["raw"] == t["raw"] and restored["tuning"]["cap"] == 0
    assert not Path(t["path"]).exists()
    print("PASS", engine, flush=True)


try:
    for name in ("mariadb", "pgsql"):
        check(name)
finally:
    live.check("/auth/logout", token, "POST")
