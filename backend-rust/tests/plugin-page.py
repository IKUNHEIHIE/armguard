"""Check authenticated UI delivery after a disposable offline installation."""
import base64
import gzip
import hashlib
import os
import sys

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
    legacy = "--legacy" in sys.argv
    assert status["enabled"]
    if legacy:
        assert status["plugin_version"] == "1.4.1" and not status.get("plugin_ui")
    else:
        assert status["plugin_ui"]["api"] == 1
    sources = ("offline",) if legacy else ("installed", "offline")
    for source in sources:
        page = live.check("/admin", token, "POST", dict(query, target=source))
        contents = base64.b64decode(page.pop("gzip"), validate=True)
        assert page["api"] == 1
        if not legacy:
            assert page == status["plugin_ui"]  # Fresh install uses the offline copy
        assert hashlib.sha256(contents).hexdigest() == page["sha256"]
        assert b"mount" in gzip.decompress(contents)
    print("PASS authenticated Xray UI delivery and digest", sources)
finally:
    live.check("/auth/logout", token, "POST")
