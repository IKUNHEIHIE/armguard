"""Exercise the cross-built release under qemu-user on a Debian ARM64 builder."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time
from urllib.request import Request, urlopen


def smoke(arch):
    target, emulator, prefix, label = {
        "amd64": ("x86_64-unknown-linux-gnu", "qemu-x86_64", "/usr/x86_64-linux-gnu", "x64"),
        "armhf": ("armv7-unknown-linux-gnueabihf", "qemu-arm", "/usr/arm-linux-gnueabihf", "arm"),
    }[arch]
    binary = Path(__file__).resolve().parents[1] / "target" / target / "release/armguard"
    with tempfile.TemporaryDirectory() as state, socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
        reservation.close()
        base = f"http://127.0.0.1:{port}"
        env = dict(os.environ, ARMGUARD_STATE_DIR=state, ARMGUARD_PORT=str(port))
        env.pop("ARMGUARD_NGINX", None)
        p = subprocess.Popen([emulator, "-L", prefix, binary], env=env)
        try:
            for _ in range(300):
                assert p.poll() is None
                try:
                    with urlopen(base + "/healthz", timeout=2) as r:
                        assert r.status == 200
                    break
                except OSError:
                    time.sleep(0.1)
            else:
                raise TimeoutError("startup")
            with urlopen(base, timeout=5) as r:
                assert b"ag-console" in r.read()
            password = (Path(state) / "initial_admin_password").read_text().strip()
            login = Request(base + "/api/v1/auth/login",
                            data=json.dumps(dict(username="admin", password=password)).encode(),
                            headers={"Content-Type": "application/json"})
            with urlopen(login, timeout=30) as r:
                token = json.load(r)["data"]["token"]
            info = Request(base + "/api/v1/system/info", headers={"Authorization": "Bearer " + token})
            with urlopen(info, timeout=5) as r:
                assert json.load(r)["data"]["arch"] == label
            print("PASS", target, "embedded frontend, bootstrap, login and system info")
        finally:
            p.terminate()
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()


for architecture in sys.argv[1:] or ["amd64", "armhf"]:
    smoke(architecture)
