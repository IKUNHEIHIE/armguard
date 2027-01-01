#!/bin/bash
# ARM64 builder, either rustup targets or Debian cross sysroots.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ $(uname -m) == aarch64 ]]
export ARMGUARD_WEB_DIR=${ARMGUARD_WEB_DIR:-$PWD/../frontend/dist-v1}
test -s "$ARMGUARD_WEB_DIR/index.html"
test -s ../frontend/dist-xray/ui.gz && test -s ../frontend/dist-xray/ui.sha256 || {
    echo "Missing Xray UI. Run npm run build:xray." >&2
    exit 1
}
version=$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)
if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Tag does not match v$version" >&2
    exit 1
fi
for f in deploy/*.sh tests/*.sh; do bash -n "$f"; done
bash tests/check-consistency.sh
export CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-2}
cargo test --release --locked
cargo build --release --locked
cross() {
    local target=$1 gcc=$2
    local upper=${target^^} prefix=${ARMGUARD_SYSROOTS:-$PWD/cross}/$3/usr
    upper=${upper//-/_}
    local flags=()
    if [[ -d $prefix/lib/rustlib/$target ]]; then
        flags+=("CARGO_TARGET_${upper}_RUSTFLAGS=--sysroot=$prefix")
    fi
    env "${flags[@]}" "CARGO_TARGET_${upper}_LINKER=$gcc-gcc" "CC_${target//-/_}=$gcc-gcc" \
        cargo build --release --locked --target "$target"
}
cross x86_64-unknown-linux-gnu x86_64-linux-gnu amd64
cross armv7-unknown-linux-gnueabihf arm-linux-gnueabihf armhf
bash deploy/package.sh
