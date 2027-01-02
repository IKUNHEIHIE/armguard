#!/bin/bash
# Run on an ARM64 builder after deploy/cross-check.sh.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ARMGUARD_WEB_DIR:?missing frontend directory}"
test "$(uname -m)" = aarch64
version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)"
[[ "$version" =~ ^[a-zA-Z0-9._-]+$ ]]
base="armguard-v$version-linux"
build_dir=${CARGO_TARGET_DIR:-target}
stage="$(mktemp -d)"
trap 'rm -rf -- "$stage"' EXIT
out="$stage/$base"
install -d "$out/deploy"
install -m 0755 "$build_dir"/release/armguard "$out/armguard-arm64"
install -m 0755 "$build_dir"/x86_64-unknown-linux-gnu/release/armguard "$out/armguard-amd64"
install -m 0755 "$build_dir"/armv7-unknown-linux-gnueabihf/release/armguard "$out/armguard-armv7"
install -m 0755 "$build_dir"/release/armguard-web "$out/armguard-web-arm64"
install -m 0755 "$build_dir"/x86_64-unknown-linux-gnu/release/armguard-web "$out/armguard-web-amd64"
install -m 0755 "$build_dir"/armv7-unknown-linux-gnueabihf/release/armguard-web "$out/armguard-web-armv7"
install -m 0755 "$build_dir"/release/armguard-ops "$out/armguard-ops-arm64"
install -m 0755 "$build_dir"/x86_64-unknown-linux-gnu/release/armguard-ops "$out/armguard-ops-amd64"
install -m 0755 "$build_dir"/armv7-unknown-linux-gnueabihf/release/armguard-ops "$out/armguard-ops-armv7"
install -m 0755 "$build_dir"/release/armguard-xray "$out/armguard-xray-arm64"
install -m 0755 "$build_dir"/x86_64-unknown-linux-gnu/release/armguard-xray "$out/armguard-xray-amd64"
install -m 0755 "$build_dir"/armv7-unknown-linux-gnueabihf/release/armguard-xray "$out/armguard-xray-armv7"
# Reject stale cross-target output, including a previous embedded UI.
main=$(grep -oE 'main-[A-Z0-9]+\.js' "$ARMGUARD_WEB_DIR/index.html")
[[ $main =~ ^main-[A-Z0-9]+\.js$ ]]
ui_hash=$(<../frontend/dist-xray/ui.sha256)
[[ $ui_hash =~ ^[a-f0-9]{64}$ ]]
for arch in arm64 amd64 armv7; do
    case $arch in
        arm64) machine=AArch64; strip_tool=strip ;;
        amd64) machine='Advanced Micro Devices X86-64'; strip_tool=x86_64-linux-gnu-strip ;;
        armv7) machine=ARM; strip_tool=arm-linux-gnueabihf-strip ;;
    esac
    for bin in armguard armguard-web armguard-ops armguard-xray; do
        header=$(LC_ALL=C readelf -h "$out/$bin-$arch")
        grep -Eq "Machine: +$machine$" <<<"$header" || { echo "Wrong architecture: $bin-$arch" >&2; exit 1; }
        # Some builders retain the symbol table with per-package Cargo profiles.
        "$strip_tool" --strip-all "$out/$bin-$arch"
    done
    grep -aFq "$ui_hash" "$out/armguard-xray-$arch" || { echo "Stale Xray UI: $arch" >&2; exit 1; }
    grep -aFq "$main" "$out/armguard-$arch" || { echo "Stale frontend: $arch" >&2; exit 1; }
done
printf '%s\n' "$version" > "$out/VERSION"
install -m0644 src/xray/VERSION "$out/deploy/xray-version"
"$out/armguard-xray-arm64" --plugin-ui >/dev/null
[[ $("$out/armguard-xray-arm64" --plugin-info) == "armguard-xray 1 aarch64 $(cat src/xray/VERSION)" ]]
install -m 0644 README.md TESTING.md GUIDE.md ../LICENSE "$out/"
install -m 0755 deploy/setup.sh "$out/install.sh"
install -m 0644 deploy/*.service deploy/*.socket deploy/*.timer deploy/Connect-ArmGuard.ps1 deploy/Connect-MintPanel.ps1 deploy/*.conf deploy/*-policy.example.json "$out/deploy/"
install -m 0755 deploy/initialize.sh deploy/manage.sh deploy/restore-panel.sh deploy/configure-vault.sh deploy/docker-inventory.sh deploy/renew-nginx.sh deploy/renew-status.sh deploy/install-*.sh "$out/deploy/"
install -m 0755 deploy/control.sh deploy/setup.sh "$out/deploy/"
install -m 0644 deploy/observe.py deploy/notify.example.json src/notify.py "$out/deploy/"
if test -f "$ARMGUARD_WEB_DIR/3rdpartylicenses.txt"; then
    cp "$ARMGUARD_WEB_DIR/3rdpartylicenses.txt" "$out/"
fi
(cd "$out" && sha256sum armguard-* VERSION install.sh README.md TESTING.md GUIDE.md deploy/* >SHA256SUMS && sha256sum -c SHA256SUMS)
mkdir -p release
tar -czf "release/$base.tar.gz" -C "$stage" "$base"
(
    cd release
    repo=${GITHUB_REPOSITORY:-IKUNHEIHIE/MintPanel}
    [[ $repo =~ ^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]] || exit 1
    url="https://github.com/$repo/releases/download/v$version/$base.tar.gz"
    hash=$(sha256sum "$base.tar.gz" | cut -d ' ' -f1)
    setup="armguard-v$version-setup.sh"
    sed -e "s|^release_url=''$|release_url='$url'|" -e "s|^release_sha=''$|release_sha='$hash'|" ../deploy/setup.sh > "$setup"
    bash -n "$setup"
    info=$(bash "$setup" --help)
    grep -Fxq "URL $url" <<<"$info"
    grep -Fxq "SHA256 $hash" <<<"$info"
    for file in "$base.tar.gz" "armguard-v$version-setup.sh"; do
        sha256sum "$file" | tee "$file.sha256"
        sha256sum --quiet -c "$file.sha256"
    done
    bash ../deploy/release-notes.sh "v$version" > release-notes.md
    sha256sum "$base.tar.gz" "$setup" release-notes.md > release-manifest.sha256
)
