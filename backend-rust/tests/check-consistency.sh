#!/bin/bash
# Fast architecture consistency checks:
# 1. No CRLF contamination in Linux scripts, systemd units, or Rust manifests.
# 2. Valid bash syntax on all shell scripts.
# 3. Single version across Cargo.toml, Cargo.lock, and Node manifests (when present).
# 4. Valid SPA routes.json manifest matching built ARMGUARD_WEB_DIR (when present).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
RUST_DIR="$ROOT/backend-rust"

# 1. CRLF check on critical Linux files
crlf_files=()
while IFS= read -r -d '' f; do
    if grep -q $'\r' "$f"; then
        crlf_files+=("${f#"$ROOT/"}")
    fi
done < <(
    find "$RUST_DIR/deploy" "$RUST_DIR/tests" -maxdepth 2 -type f \
        \( -name '*.sh' -o -name '*.service' -o -name '*.socket' -o -name '*.timer' -o -name '*.conf' -o -name '*.py' \) -print0
    printf '%s\0%s\0' "$RUST_DIR/Cargo.toml" "$RUST_DIR/Cargo.lock"
    printf '%s\0' "$ROOT/ag.sh"
    [[ -f "$ROOT/install.sh" ]] && printf '%s\0' "$ROOT/install.sh"
    [[ -f "$ROOT/frontend/src/v1/routes.json" ]] && printf '%s\0' "$ROOT/frontend/src/v1/routes.json"
)
if ((${#crlf_files[@]} > 0)); then
    echo "ERROR: CRLF line endings detected in Linux-critical files:" >&2
    printf '  - %s\n' "${crlf_files[@]}" >&2
    echo "Run 'git add --renormalize .' with .gitattributes to fix." >&2
    exit 1
fi

# 2. Shell syntax check
for f in "$RUST_DIR"/deploy/*.sh "$RUST_DIR"/tests/*.sh; do
    bash -n "$f"
done
if [[ -f "$ROOT/install.sh" ]]; then
    bash -n "$ROOT/install.sh"
fi

bash -n "$ROOT/ag.sh"
# 3 & 4. Version & SPA route manifest consistency
python3 - "$ROOT" "${ARMGUARD_WEB_DIR:-}" <<'PY'
import json
import pathlib
import re
import sys
import tomllib

root = pathlib.Path(sys.argv[1])
web_dir = pathlib.Path(sys.argv[2]) if sys.argv[2] else None
rust_dir = root / "backend-rust"

cargo = tomllib.loads((rust_dir / "Cargo.toml").read_text(encoding="utf-8"))
version = cargo["package"]["version"]
if not re.fullmatch(r"1\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?", version):
    sys.exit(f"Invalid MintPanel version in Cargo.toml: {version}")

plugin = (rust_dir / "src/xray/VERSION").read_text().strip()
if not re.fullmatch(r"1\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?", plugin):
    sys.exit(f"Invalid Xray plugin version: {plugin}")

lock = tomllib.loads((rust_dir / "Cargo.lock").read_text(encoding="utf-8"))
lock_versions = [p["version"] for p in lock["package"] if p["name"] == "armguard"]
if lock_versions != [version]:
    sys.exit(f"Version mismatch in backend-rust/Cargo.lock: {lock_versions} != [{version}]")

for directory in (root, root / "frontend"):
    for filename in ("package.json", "package-lock.json"):
        path = directory / filename
        if not path.is_file():
            continue
        manifest = json.loads(path.read_text(encoding="utf-8"))
        if manifest.get("version") != version:
            sys.exit(f"Version mismatch in {path}: {manifest.get('version')} != {version}")
        if filename == "package-lock.json":
            root_pkg_ver = manifest.get("packages", {}).get("", {}).get("version")
            if root_pkg_ver != version:
                sys.exit(f"Root package version mismatch in {path}: {root_pkg_ver} != {version}")

src_routes = root / "frontend" / "src" / "v1" / "routes.json"
dist_routes = (web_dir / "routes.json") if web_dir else None

def validate_routes(path: pathlib.Path):
    data = json.loads(path.read_text(encoding="utf-8"))
    paths = data.get("paths")
    aliases = data.get("aliases", {})
    if not isinstance(paths, dict) or not paths:
        sys.exit(f"{path}: 'paths' must be a non-empty object")
    if not isinstance(aliases, dict):
        sys.exit(f"{path}: 'aliases' must be an object")
    slug_re = re.compile(r"^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$")
    for label, slug in paths.items():
        if slug != "" and not slug_re.fullmatch(slug):
            sys.exit(f"{path}: invalid route slug {slug!r} for {label!r}")
    for alias, target in aliases.items():
        if not slug_re.fullmatch(alias):
            sys.exit(f"{path}: invalid alias slug {alias!r}")
        if target not in paths:
            sys.exit(f"{path}: alias {alias!r} points to unknown tab {target!r}")
    return data

src_data = validate_routes(src_routes) if src_routes.is_file() else None
if dist_routes is not None:
    if not dist_routes.is_file():
        sys.exit(f"Missing built route manifest: {dist_routes}")
    dist_data = validate_routes(dist_routes)
    if src_data is not None and src_data != dist_data:
        sys.exit(f"Built {dist_routes} is out of sync with {src_routes}; run 'npm run build:v1'")

print(f"Consistency checks passed (version={version}, xray={plugin})")
PY
