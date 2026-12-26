"""Run ONLY inside a fresh, disposable systemd guest with a private network.

Use a second connection outside the guest to test access between phases.
The guest needs a running ssh.service on 22, nftables, and no existing rules.
"""
import json
import os
from pathlib import Path
import subprocess
import sys

import live

if not __debug__ or os.environ.get("AG_DISPOSABLE") != "yes" or not Path("/root/.armguard-security-test").is_file():
    raise SystemExit("Disposable guest required")
root = Path("/var/lib/armguard-v1")
live.base = "http://127.0.0.1:18089"
token = live.login((root / "initial_admin_password").read_text().strip())["token"]


def admin(op, name, target="", payload=None, expected=200, **fields):
    body = dict(op=op, name=name, target=target, **fields)
    if payload is not None:
        body["content"] = json.dumps(payload)
    return live.check("/admin", token, "POST", body, expected)


def fw(name, *args, **kwargs):
    return admin("security_fw", name, *args, **kwargs)


def ssh(name, *args, **kwargs):
    return admin("security_ssh", name, *args, **kwargs)


def exercise():
    phase = sys.argv[1]
    if phase == "keys":
        original = Path("/root/.ssh/id_ed25519")
        authorized = original.with_name("authorized_keys")
        previous = authorized.read_bytes()
        assert not original.exists() and not original.with_name("armguard_ed25519").exists()
        with original.open("xb") as f:
            f.write(b"existing default key")
        try:
            assert not ssh("root_key_read")["has_private"]
            ssh("root_key_download", expected=404)
            created = ssh("root_key_gen")
            assert created["public_key"].encode() in authorized.read_bytes()
            assert authorized.read_bytes().startswith(previous)
            ssh("root_key_gen", expected=409)
            assert ssh("root_key_download")["private_key"] == created["private_key"]
            assert original.read_bytes() == b"existing default key"
        finally:
            if original.read_bytes() == b"existing default key":
                original.unlink()
    elif phase == "swap":
        swap = Path("/swapfile")
        fstab = Path("/etc/fstab")
        assert not swap.exists()
        saved = fstab.read_bytes()
        fixture = saved + b"\n/swapfile none swap sw 0 0\n"
        try:
            fstab.write_bytes(fixture)
            admin("toolbox", "set", payload={"size_mb": 0}, scope="swap", expected=409)
            assert fstab.read_bytes() == fixture
        finally:
            fstab.write_bytes(saved)
    elif phase == "enable":
        assert ssh("read")["port"] == 22
        before = fw("read")
        assert not before["enabled"] and not before["rules"] and not before["forwards"]
        result = fw("toggle", "on")
        assert result["enabled"]
        ssh_rule = next(r for r in result["rules"] if r["ports"] == "22")
        fw("rule_delete", payload={"ids": [ssh_rule["id"]]}, expected=409)
        fw("rule_save", payload=dict(protocol="tcp", ports="20-25", source="all",
                                      strategy="deny", direction="in"), expected=409)
        fw("forward_save", payload=dict(protocol="tcp", src_port=22,
                                         dst_ip="", dst_port=2222), expected=409)
        ssh("config", payload={"port": int(sys.argv[2])}, expected=409)
        assert ssh("read")["port"] == 22
        fw("forward_save", payload=dict(protocol="tcp", src_port=2223, dst_ip="", dst_port=22))
        assert fw("ping", "on")["block_ping"]
        assert fw("ping", "off")["enabled"]
        swap = Path("/swapfile")
        assert not swap.exists()
        with swap.open("x") as f:
            f.write("owned by test")
        try:
            admin("toolbox", "set", payload={"size_mb": 0}, scope="swap", expected=409)
            assert swap.read_text() == "owned by test"
        finally:
            swap.unlink(missing_ok=True)
    elif phase == "move":
        for item in fw("read")["forwards"]:
            fw("forward_delete", item["id"])
        assert ssh("config", payload={"port": 2222})["port"] == 2222
        assert fw("read")["ssh_port"] == 2222
        assert ssh("service", "restart")["running"]
        subprocess.run(["systemctl", "restart", "armguard-firewall.service"], check=True)
    elif phase == "restore":
        assert ssh("logs", payload={"days": 1, "query": "", "status": "success"})["list"]
        assert ssh("config", payload={"port": 22})["port"] == 22
        assert not fw("toggle", "off")["enabled"]
    else:
        raise SystemExit("expected keys, swap, enable, move or restore")
    print("PASS", phase)


try:
    exercise()
finally:
    live.check("/auth/logout", token, "POST", {})
