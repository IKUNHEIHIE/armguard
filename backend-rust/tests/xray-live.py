"""Opt-in smoke test for an empty disposable systemd guest. Never run on an existing install."""
import json
import os
from pathlib import Path
import subprocess
import sys
from urllib.parse import parse_qs, urlsplit


def call(action, instance=None, expected=0, **fields):
    instance = instance or {}
    payload = dict(op="xray", name=action, target=instance.get("unit", ""),
                   revision=instance.get("revision"), content=json.dumps(fields))
    response = subprocess.run([binary, "--system"], input=json.dumps(payload).encode(),
                              capture_output=True, timeout=230, check=True)
    result = json.loads(response.stdout)
    if result["code"] != expected:
        raise AssertionError((action, result["code"], result["message"]))
    return result["data"]


def smoke():
    status = call("enable")
    assert not status["instances"] and not status["external"]
    release = next(r for r in call("releases")["versions"] if not r["preview"])
    i = call("install", version=release["version"])
    assert not i["active"] and i["boot"]
    domain = "node.example.org"
    cert = call("self", i, domain=domain)["certs"][0]
    form = dict(host="127.0.0.1", listen="127.0.0.1", name="测试 #1", port=28443,
                security="tls", vision=True, sni=domain, cert=cert["id"])
    i = call("save", i, **form)
    assert i["active"]
    node = i["nodes"][0]["id"]
    link = call("share", i, id=node)["link"]
    uri = urlsplit(link)
    assert uri.hostname == "127.0.0.1" and uri.port == 28443 and uri.scheme == "vless"
    assert parse_qs(uri.query)["pcs"][0] == cert["fingerprint"].replace(":", "")
    call("save", i, expected=409, **form)
    previous = i
    i = call("device", i, id=node, operation="add", label="Laptop")
    call("delete", previous, expected=409, id=node)
    assert call("share", i, id=node, device=1)["link"] != link
    i = call("device", i, id=node, device=1, operation="remove")
    assert call("share", i, id=node)["link"] == link
    assert "restore" not in i and "previousBinary" not in i
    for action in ("detach", "backup", "restore"):
        call(action, i, expected=400, slot="previous")
    inbound = call("node", i, id=node)["inbound"]
    # A syntactically valid config which the OS cannot bind forces real startup rollback.
    call("save", i, expected=502, id=node, inbound=dict(inbound, listen="192.0.2.87"), **form)
    i = call("inspect", i)
    assert i["active"] and call("share", i, id=node)["link"] == link
    i = call("toggle", i, id=node)
    assert i["nodes"][0]["disabled"]
    i = call("toggle", i, id=node)
    assert not i["nodes"][0]["disabled"]
    assert call("share", i, id=node)["link"] == link
    i = call("stop", i)
    call("purge", i, confirm=i["unit"])
    assert not call("status")["instances"]
    print("PASS", status["arch"], release["version"], "install, TLS, devices, rollback, toggle, uninstall")


if __name__ == "__main__":
    if (os.geteuid() or os.environ.get("AG_DISPOSABLE") != "yes" or
            not Path("/root/.armguard-xray-test").is_file() or
            any(Path(p).exists() for p in ("/var/lib/armguard-xray", "/opt/armguard-xray",
                                           "/etc/armguard-xray", "/usr/local/etc/xray", "/etc/xray"))):
        sys.exit("Requires a fresh disposable guest and explicit opt-in")
    binary = sys.argv[1] if len(sys.argv) > 1 else "/opt/armguard-v1/armguard-web"
    smoke()
