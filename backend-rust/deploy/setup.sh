#!/bin/bash
# Bootstrap from a trusted extracted bundle, or verify an external artifact before extracting.
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
die() { echo "$*" >&2; exit 1; }
# Only the standalone installer is stamped, after the archive is complete.
release_url=''
release_sha=''

if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    echo 'MintPanel · bash install.sh check|install|upgrade [FILE_OR_HTTPS SHA256]'
    if [[ -n $release_url ]]; then printf 'URL %s\nSHA256 %s\n' "$release_url" "$release_sha"; fi
    exit 0
fi
if [[ -z ${BASH_SOURCE[0]:-} ]]; then die '请将安装器下载到本地并校验后执行。'; fi
if ((EUID != 0)); then
    command -v sudo >/dev/null || die 'Please run the installer as root'
    exec sudo ${ARMGUARD_PUBLIC_IPV4:+ARMGUARD_PUBLIC_IPV4="$ARMGUARD_PUBLIC_IPV4"} ${ARMGUARD_PUBLIC_IPV6:+ARMGUARD_PUBLIC_IPV6="$ARMGUARD_PUBLIC_IPV6"} ${ARMGUARD_HTTPS_FAMILY:+ARMGUARD_HTTPS_FAMILY="$ARMGUARD_HTTPS_FAMILY"} ${ARMGUARD_HTTPS_PORT:+ARMGUARD_HTTPS_PORT="$ARMGUARD_HTTPS_PORT"} ${ARMGUARD_ENTRY_PATH:+ARMGUARD_ENTRY_PATH="$ARMGUARD_ENTRY_PATH"} -- /bin/bash "$0" "$@"
fi
unit=armguard-v1
flags=()
if [[ ${1:-} == --trial ]]; then flags=(--trial); unit=armguard-trial; shift; fi
action=${1:-install}
case "$action" in check|install|upgrade) ;; *) die 'Usage: setup.sh [--trial] check|install|upgrade [BUNDLE_OR_HTTPS SHA256]' ;; esac
if (($#)); then shift; fi
[[ $# == 0 || ( $# == 2 && $2 =~ ^[0-9a-fA-F]{64}$ ) ]] || die 'Supply a bundle and its independent SHA256'
if (( $# == 0 )) && [[ -n $release_url ]]; then
    [[ $release_url == https://github.com/* && $release_sha =~ ^[0-9a-f]{64}$ ]] || die '安装器发布信息不完整'
    sibling="$(dirname -- "${BASH_SOURCE[0]}")/${release_url##*/}"
    if [[ -f $sibling && ! -L $sibling ]]; then
        echo "使用同目录安装包 $sibling"
        set -- "$sibling" "$release_sha"
    else
        set -- "$release_url" "$release_sha"
    fi
fi
[[ -e /etc/os-release && -d /run/systemd/system ]] || die 'Requires Linux with systemd'
. /etc/os-release
echo "$PRETTY_NAME / $(uname -m)"
case "$(uname -m):$(dpkg --print-architecture)" in
    aarch64:arm64|aarch64:armhf|armv8l:armhf|armv7l:armhf|x86_64:amd64) ;;
    *) die '需要 ARM64、ARMv7 hard-float 或 AMD64 用户空间。请检查 dpkg --print-architecture。' ;;
esac
case "$ID" in debian|ubuntu) ;; *) die 'Automatic setup supports Debian and Ubuntu only' ;; esac
if [[ $action == upgrade && ! -f /opt/$unit/VERSION ]];then
    die '未检测到可升级的 MintPanel / ArmGuard 1.x 安装。首次安装请使用 install。'
fi
if [[ $action == install || ( $action == check && ! -f /opt/$unit/VERSION ) ]]; then
    if [[ -f /opt/$unit/VERSION ]]; then
        die "已安装面板 $(cat "/opt/$unit/VERSION")，如需升级请使用 upgrade。"
    fi
    [[ ! -e /opt/$unit && ! -e /var/lib/$unit && ! -e /etc/systemd/system/$unit.service ]] || die '检测到已有目录或保留数据，请先核对，未覆盖现有安装。'
    if [[ $ID == debian && ${VERSION_ID%%.*} -lt 13 ]] || [[ $ID == ubuntu && ${VERSION_ID%%.*} -lt 24 ]]; then
        die 'Prebuilt packages target Debian 13 or Ubuntu 24.04 and newer'
    fi
fi
# Bootstrap only what is needed to fetch and unpack. Keep preflight read-only.
install_dependencies() {
    echo "补齐安装依赖 $*"
    apt-get update
    DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends --no-remove "$@"
}
bootstrap=()
if [[ ${1:-} == https://* ]]; then
    command -v curl >/dev/null || bootstrap+=(curl)
    [[ -s /etc/ssl/certs/ca-certificates.crt ]] || bootstrap+=(ca-certificates)
fi
if (($#)); then
    command -v tar >/dev/null || bootstrap+=(tar)
    command -v gzip >/dev/null || bootstrap+=(gzip)
fi
if ((${#bootstrap[@]})); then
    [[ $action != check ]] || die "预检缺少 ${bootstrap[*]}，请补齐或使用已解压的安装包。"
    install_dependencies "${bootstrap[@]}"
fi
if (($#)); then
    stage=$(mktemp -d /var/tmp/armguard-setup-XXXXXXXX)
    trap '[[ $stage == /var/tmp/armguard-setup-???????? ]] && rm -rf -- "$stage"' EXIT
    if [[ $1 == https://* ]]; then
        command -v curl >/dev/null || die '远程检查需要 curl，也可提供已下载的本地包'
        echo "正在下载 $1"
        curl -q --proto '=https' --proto-redir '=https' -fsSL --retry 2 --connect-timeout 15 --max-time 300 --max-filesize 134217728 -o "$stage/release.tgz" "$1" || die '下载失败，请确认版本已发布并检查网络，或使用离线安装包。'
    else
        [[ -f $1 ]] || die 'Expected a local file or HTTPS URL'
        cp -- "$1" "$stage/release.tgz"
    fi
    printf '%s  %s\n' "$2" "$stage/release.tgz" | sha256sum --check --status || die 'SHA256 mismatch · 安装包校验失败，未执行部署。请核对版本并重新下载。'
    tar --no-same-owner -xzf "$stage/release.tgz" -C "$stage"
    dirs=("$stage"/armguard-v*-linux)
    [[ ${#dirs[@]} == 1 && -d ${dirs[0]} ]] || die 'Unexpected release layout'
    cd "${dirs[0]}"
else
    cd "$(dirname "$0")"
    if [[ ! -f VERSION && -f ../VERSION && -f ../SHA256SUMS ]]; then cd ..; fi
    [[ -f SHA256SUMS && -f deploy/manage.sh ]] || die 'Standalone mode requires a release bundle and checksum'
fi
[[ -f VERSION && -f SHA256SUMS ]] || die 'Use the full release bundle'
sha256sum --quiet -c SHA256SUMS
version=$(cat VERSION)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]] || die 'Invalid release version'
packages=()
for pair in curl:curl python3:python3 ss:iproute2 free:procps flock:util-linux prlimit:util-linux runuser:util-linux bwrap:bubblewrap systemd-sysusers:systemd tar:tar openssl:openssl; do
    command -v "${pair%:*}" >/dev/null || packages+=("${pair#*:}")
done
[[ -s /etc/ssl/certs/ca-certificates.crt ]] || packages+=(ca-certificates)
if ((${#packages[@]})); then
    if [[ $action == check ]]; then
        echo "安装或升级将自动补齐依赖 ${packages[*]}"
    else
        install_dependencies "${packages[@]}"
    fi
fi
# The bundle's manager also checks ordering for direct, offline invocations.
# For old bundles keep the local installer guard before running their scripts.
if [[ $action != install && -f /opt/$unit/VERSION ]]; then
    python3 -I - "$(cat "/opt/$unit/VERSION")" "$version" <<'PY'
import re,sys
def order(s):
    match=re.fullmatch(r'([0-9]+)\.([0-9]+)\.([0-9]+)(?:-(alpha|beta|rc)\.([0-9]+))?',s)
    if not match:sys.exit("版本号无效，请核对安装目录和安装包中的 VERSION 文件。")
    major,minor,patch,phase,n=match.groups()
    return int(major),int(minor),int(patch),['alpha','beta','rc',None].index(phase),int(n or 0)
if order(sys.argv[2])<order(sys.argv[1]):
    sys.exit("Older release refused. Use rollback with a snapshot.")
PY
fi
bash deploy/manage.sh "${flags[@]}" "$action"
