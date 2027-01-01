"""Check authenticated UI delivery after a disposable offline installation."""
import base64
import gzip
import hashlib
import os

import live

if not __debug__ or os.getenv("AG_DISPOSABLE") != "yes":
    raise SystemExit("Disposable installations only")
live.base = "http://127.0.0.1:18089"
token = live.login(os.environ["AG_TEST_PASSWORD"])["token"]
try:
    query = dict(op="xray", name="plugin_ui", target="installed")
    live.check("/admin", None, "POST", query, 401)
    live.check("/admin", token, "POST", dict(query, target="invalid"), 400)
    status = live.check("/admin", token, "POST", dict(op="xray", name="status"))
    assert status["enabled"] and status["plugin_ui"]["api"] == 1
    for source in ("installed", "offline"):
        page = live.check("/admin", token, "POST", dict(query, target=source))
        contents = base64.b64decode(page.pop("gzip"), validate=True)
        assert page == status["plugin_ui"]  # Fresh install uses the offline copy
        assert hashlib.sha256(contents).hexdigest() == page["sha256"]
        assert b"mount" in gzip.decompress(contents)
    print("PASS authenticated Xray UI delivery and digest")
finally:
    live.check("/auth/logout", token, "POST")
