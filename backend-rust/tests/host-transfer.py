"""Run only inside a disposable installation. Exercise the public HTTP contract."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
from urllib import request, error
import live

if not __debug__ or os.getenv("AG_DISPOSABLE") != "yes":
    raise SystemExit("Disposable installations only")
live.base = "http://127.0.0.1:18089"
password = os.getenv("AG_TEST_PASSWORD") or Path("/var/lib/armguard-v1/initial_admin_password").read_text().strip()
token = live.login(password)["token"]
part = 4 * 1024 * 1024
# Set a small default for CI. Optional larger local run uses constant client memory.
count = int(os.getenv("AG_TRANSFER_PARTS", "2"))
size = count * part + 37
name = "resume.bin"


def transfer(action, *, offset=0, ident=None, data=b"", status=200):
    meta = dict(action=action, path=directory, name=name, size=size, offset=offset, id=ident)
    body = json.dumps(meta).encode() + b"\n" + data
    req = request.Request(live.base + "/api/v1/admin/transfer", data=body,
                          headers={"Content-Type": "application/octet-stream",
                                   "Authorization": "Bearer " + token})
    try:
        reply = request.urlopen(req, timeout=30)
    except error.HTTPError as exc:
        reply = exc
    with reply:
        assert reply.status == status, (action, reply.status, reply.read(150))
        if action == "read" and status == 200:
            return reply.headers["X-File-Revision"], reply.read()
        return json.load(reply)["data"] if status == 200 else None


def run():
    file = Path(directory, name)
    ident = transfer("start")["id"]
    transfer("part", ident=ident, data=b"partial")
    transfer("cancel", ident=ident)
    assert not list(file.parent.iterdir())
    ident = transfer("start")["id"]
    expected = hashlib.sha256()
    for i in range(count + 1):
        buf = bytes([i % 256]) * min(part, size - i * part)
        expected.update(buf)
        if i == 1:
            assert not file.exists()
            transfer("part", offset=0, ident=ident, data=b"repeat", status=409)
            transfer("finish", ident=ident, status=409)
            saved = transfer("status", ident=ident)
            assert saved["offset"] == part
            assert saved["hashes"] == [hashlib.sha256(bytes(part)).hexdigest()]
        done = transfer("part", offset=i * part, ident=ident, data=buf)
        assert done["offset"] == i * part + len(buf)
    transfer("finish", ident=ident)
    transfer("start", status=409)
    assert file.stat().st_size == size
    op = dict(op="chmod", scope="system", path=directory, name=name, revision="0600", target="640")
    live.check("/admin", token, "POST", op)
    assert file.stat().st_mode & 0o777 == 0o640
    live.check("/admin", token, "POST", op, 409)
    live.check("/admin", token, "POST", dict(op, target="7777"), 400)
    digest = hashlib.sha256()
    ident = None
    for offset in range(0, size, part):
        ident, buf = transfer("read", offset=offset, ident=ident)
        digest.update(buf)
    assert digest.digest() == expected.digest()
    print("PASS", size, "bytes, resume, conflict, cancel, mode, streamed download")


try:
    with tempfile.TemporaryDirectory(prefix="armguard-transfer-") as directory:
        run()
finally:
    live.check("/auth/logout", token, "POST")
