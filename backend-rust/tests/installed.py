"""Smoke check for a disposable, freshly installed or upgraded systemd machine."""
import os
from pathlib import Path
import subprocess
import sys

import live

if not __debug__ or os.getenv("AG_DISPOSABLE") != "yes":
    raise SystemExit("Disposable installations only")
live.base = "http://127.0.0.1:18089"
root = Path("/var/lib/armguard-v1")
version = Path("/opt/armguard-v1/VERSION").read_text().strip()
assert sys.argv[1] == version
initial = root / "initial_admin_password"
password = os.getenv("AG_TEST_PASSWORD") or initial.read_text().strip()
if "--first-login" in sys.argv:
    live.login("incorrect", status=401)
    assert initial.is_file()
    assert password in subprocess.check_output(["armguard", "info"], text=True)
token = live.login(password)["token"]
try:
    host = live.check("/system/overview", token)["host"]
    assert host["panel_version"] == "v" + version
    if version not in {"1.0.0-alpha.12", "1.0.0-beta.1", "1.0.0-beta.2"}:
        setup = live.check("/setup", token)
        assert setup["initial"] and setup["modules"] is not None
        if "--upgrade" in sys.argv:
            assert setup["backup"]
    if "--upgrade" in sys.argv:
        assert (root / "files/upgrade.txt").read_text().strip() == "keep-12"
        assert any((root / "backups").glob("panel-*.sqlite3"))
    if "--seed-plan" in sys.argv:
        plan = live.check("/schedules", token, "POST", dict(
            action="create", engine="panel", name="", daily=123, weekdays=5,
            offset=480, minutes=1440, retries=1, keep=0))
        live.check("/schedules", token, "POST", dict(action="pause", id=plan["id"]))
        Path("/root/.armguard-ci-schedule-id").write_text(str(plan["id"]))
    if "--upgrade" in sys.argv and Path("/root/.armguard-ci-schedule-id").is_file():
        identifier = int(Path("/root/.armguard-ci-schedule-id").read_text())
        plan = next(p for p in live.check("/schedules", token)["list"] if p["id"] == identifier)
        assert (plan["weekdays"], plan["offset"], plan["daily"]) == (5, 480, 123)
        assert not plan["enabled"] and not plan["manual"]
    if "--legacy" not in sys.argv:
        assert subprocess.check_output(["systemctl", "show", "armguard-admin@probe.service",
                                        "-p", "User", "--value"], text=True).strip() == "root"
        listing = live.check("/services", token, "POST", dict(unit="", operation="list"))
        assert any(item["unit"] == "armguard-v1.service" and item["active"] == "active"
                   for item in listing["list"])
        live.check("/services", token, "POST", dict(unit="ssh.service", operation="stop"), 403)
        if not version.startswith(("1.0.", "1.1.")):
            import ssl, urllib.request, urllib.error
            for spa_path in ("/", "/host-security", "/tasks", "/security"):
                with urllib.request.urlopen(live.base + spa_path, timeout=5) as resp:
                    assert resp.status == 200 and "text/html" in resp.headers.get("Content-Type", "")
            try:
                urllib.request.urlopen(live.base + "/routes.json", timeout=5)
                raise AssertionError("/routes.json must not be publicly served")
            except urllib.error.HTTPError as err:
                assert err.code == 404
            if (root / "tls" / "panel.crt").is_file():
                import http.cookiejar
                env_str = subprocess.check_output(
                    ["systemctl", "show", "armguard-v1.service", "-p", "Environment", "--value"],
                    text=True,
                )
                https_port = next(
                    (int(item.split("=", 1)[1]) for item in env_str.split() if item.startswith("ARMGUARD_HTTPS_PORT=")),
                    None,
                )
                assert https_port is not None and 1024 <= https_port <= 65535, env_str
                ctx = ssl._create_unverified_context()
                base_https = f"https://127.0.0.1:{https_port}"
                with urllib.request.urlopen(base_https + "/healthz", timeout=5, context=ctx) as resp:
                    assert resp.status == 200
                entry_file = root / "entry_path"
                if entry_file.is_file():
                    entry = entry_file.read_text().strip()
                    assert len(entry) >= 4
                    # Without entry cookie, root and login must return 404 (anti-scan / anti-bruteforce)
                    for blocked in ("/", "/api/v1/auth/login"):
                        try:
                            req = urllib.request.Request(base_https + blocked, method="POST" if "login" in blocked else "GET")
                            urllib.request.urlopen(req, timeout=5, context=ctx)
                            raise AssertionError(f"{blocked} must return 404 without entry cookie")
                        except urllib.error.HTTPError as err:
                            assert err.code == 404, (blocked, err.code)
                    # Visiting /{entry} grants HttpOnly cookie and redirects to /
                    cj = http.cookiejar.CookieJar()
                    opener = urllib.request.build_opener(
                        urllib.request.HTTPSHandler(context=ctx),
                        urllib.request.HTTPCookieProcessor(cj),
                    )
                    with opener.open(f"{base_https}/{entry}", timeout=5) as resp:
                        assert resp.status == 200
                    for https_path in ("/", "/host-security"):
                        with opener.open(base_https + https_path, timeout=5) as resp:
                            assert resp.status == 200
                else:
                    for https_path in ("/", "/host-security"):
                        with urllib.request.urlopen(base_https + https_path, timeout=5, context=ctx) as resp:
                            assert resp.status == 200
            assert not initial.exists()
            assert password not in subprocess.check_output(["armguard", "info"], text=True)
            subprocess.run(["armguard", "unlock"], check=True, stdout=subprocess.DEVNULL)
    print("PASS", version, "login, overview, installed service checks", *sys.argv[2:])
finally:
    live.check("/auth/logout", token, "POST")
