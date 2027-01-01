#!/bin/bash
# Only trusted release assets or explicitly supplied local root packages.
set -Eeuo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 077
die(){ echo "$*" >&2; exit 1; }
[[ $EUID == 0 ]] || die '请以 root 身份安装插件'
base=/opt/armguard-v1
dir=$base/plugins
state=/var/lib/armguard-xray
worker=$dir/armguard-xray
action=${1:-}
for path in "$base" "$dir" "$state"; do
    [[ ! -L $path ]] || die '插件目录不允许符号链接'
    if [[ -e $path ]]; then
        [[ -d $path && $(stat -c %u "$path") == 0 && -z $(find "$path" -maxdepth 0 -perm /022) ]] || die '插件目录权限异常'
    fi
done
case $(dpkg --print-architecture) in
    amd64) arch=amd64; cpu=x86_64 ;;
    arm64) arch=arm64; cpu=aarch64 ;;
    armhf) arch=armv7; cpu=arm ;;
    *) die '不支持的架构' ;;
esac
if [[ $action != migrate ]]; then
    exec 9>/run/armguard-v1-activate.lock
    flock -n 9 || die '已有维护任务'
fi
install -d -m0700 "$dir" "$state"
[[ ! -L $worker && ! -L $state/enabled ]] || die '插件文件异常'
if [[ $action == remove ]]; then
    exec 8>/run/armguard-xray.lock
    flock -n 8 || die '插件正在使用'
    [[ ! -e /etc/nginx/modules-enabled/zz-armguard-443.conf ]] || die '请先关闭共享 443'
    for marker in "$state"/*/managed; do [[ ! -e $marker ]] || die '仍有托管实例'; done
    rm -f -- "$state/enabled" "$worker"
    echo '管理插件已移除'
    exit
fi
if [[ $action == install && -x $worker ]]; then die '已有插件，请使用更新操作'; fi
if [[ $action == update || $action == download ]]; then [[ -x $worker ]] || die '请先安装插件'; fi
stage=$(mktemp -d "$dir/.stage.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
next=$stage/worker
case "$action" in
    install|update|migrate)
        if [[ $# == 1 && $action != update ]]; then
            source_file=$base/modules/armguard-xray
            read -r hash _ < "$source_file.sha256"
        else
            [[ $# == 3 ]] || die '需要本地插件包和 SHA256'
            source_file=$2
            hash=$3
        fi
        [[ -f $source_file ]] || die '找不到插件包'
        install -m0700 -- "$source_file" "$next" ;;
    download)
        [[ $# == 3 && $2 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die '无效插件版本'
        hash=$3
        curl -q -fsSL --proto '=https' --proto-redir '=https' --max-time 90 --max-filesize 16777216 \
            "https://github.com/IKUNHEIHIE/MintPanel/releases/download/xray-v$2/mintpanel-xray-v$2-$arch" -o "$next"
        chmod 0700 "$next" ;;
    *) die '无效插件操作' ;;
esac
[[ $hash =~ ^[a-fA-F0-9]{64}$ ]] || die '校验值无效'
printf '%s  %s\n' "$hash" "$next" | sha256sum --quiet -c - || die '插件校验失败'
identity=$(timeout 5 "$next" --plugin-info) || die '无法启动插件'
read -r name api target version extra <<< "$identity"
[[ $name == armguard-xray && $api == 1 && $target == "$cpu" && -z $extra ]] || die '不兼容的插件或架构'
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]] || die '插件版本无效'
if [[ $action == download ]]; then [[ $version == "$2" ]] || die '插件版本不匹配'; fi
exec 8>/run/armguard-xray.lock
flock -n 8 || die '插件正在使用'
if [[ -f $worker ]]; then cp -p -- "$worker" "$stage/old"; fi
printf 'true\n' > "$stage/enabled"
mv -fT "$next" "$worker"
if ! [[ $(timeout 5 "$worker" --plugin-info) == "$identity" ]] || ! install -m0600 "$stage/enabled" "$state/enabled"; then
    if [[ -f $stage/old ]]; then mv -fT "$stage/old" "$worker"; else rm -f -- "$worker"; fi
    die '激活失败，已撤销插件变更'
fi
echo "Xray 管理插件 $version 已就绪"
