#!/bin/bash
# Debian arm64 build host. Run from backend-rust with ARMGUARD_WEB_DIR set.
set -euo pipefail
: "${ARMGUARD_WEB_DIR:?set the path to the compiled Angular assets}"
build_target() {
    local target="$1" cc="$2" arch="$3" emulator="$4"
    local upper="${target^^}"
    upper="${upper//-/_}"
    local toolchain="${ARMGUARD_SYSROOTS:-$PWD/cross}/$arch/usr"
    local flags=()
    if [ -d "$toolchain/lib/rustlib/$target" ]; then
        flags+=("CARGO_TARGET_${upper}_RUSTFLAGS=--sysroot=$toolchain")
    fi
    export "CARGO_TARGET_${upper}_LINKER=$cc-gcc"
    export "CARGO_TARGET_${upper}_RUNNER=$emulator -L /usr/$cc"
    export "CC_${target//-/_}=$cc-gcc"
    env "${flags[@]}" cargo build -j 2 --release --locked --target "$target"
    env "${flags[@]}" cargo test -j 2 --release --locked --target "$target"
    echo "PASSED $target"
}
build_target x86_64-unknown-linux-gnu x86_64-linux-gnu amd64 qemu-x86_64
build_target armv7-unknown-linux-gnueabihf arm-linux-gnueabihf armhf qemu-arm
