#!/bin/bash
# Run from the release directory. No token or network access required.
set -euo pipefail
tag=$1
repo=${GITHUB_REPOSITORY:-IKUNHEIHIE/armguard}
[[ $tag =~ ^v1\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$ ]]
[[ $repo =~ ^[a-zA-Z0-9_.-]+/[a-zA-Z0-9_.-]+$ ]]
base="https://github.com/$repo/releases/download/$tag"
archive="armguard-$tag-linux.tar.gz"
setup="armguard-$tag-setup.sh"
for file in "$archive" "$setup"; do
    [[ $(sha256sum "$file") == "$(cat "$file.sha256")" ]] || { echo "Invalid $file" >&2; exit 1; }
done
sha=$(cut -d ' ' -f1 "$archive.sha256")
installer_sha=$(cut -d ' ' -f1 "$setup.sha256")
grep -Fxq "release_sha='$sha'" "$setup"
grep -Fxq "release_url='$base/$archive'" "$setup"
[[ $(tar -xOzf "$archive" "armguard-$tag-linux/VERSION") == "${tag#v}" ]]

cat <<EOF
## ArmGuard $tag

ArmGuard 采用 Rust 后端和内嵌 Angular Material 界面，核心服务无需 Node.js 或 Docker。

### 1.2 数据库与 Docker 管理

- 默认推荐 MariaDB。MariaDB 和 PostgreSQL 通过系统 APT 源按需安装，无需 Docker；SQLite 仍可独立使用。
- 原生服务默认仅供本机连接。可从应用商店设置服务内存上限、调整参数、编辑托管配置和恢复上次设置，并支持通过 APT 更新同系列版本。
- 应用商店已移除容器模板与旧版容器数据库入口，数据库管理页仅展示 MariaDB、PostgreSQL 和 SQLite。
- Docker 管理支持所有常规容器的启停、重启、日志、终端、配置编辑（热更新与重建回退）及删除，并支持镜像批量拉取与移除。
- 面板数据库升级到结构版本 10，保留已有备份计划。回退面板时请使用升级快照，业务数据库需要单独备份。

0.x 用户请保留原环境，使用独立主机安装后迁移业务数据。

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。安装包包含 ARM64、AMD64 和 ARMv7。

### 一键安装

在服务器终端粘贴整行。需要 Bash、curl 和可信 CA，普通用户需要 sudo。命令会先核对安装器，再由安装器校验压缩包。已有面板请使用下方升级命令。

\`\`\`bash
(d=\$(mktemp -d) && f="\$d/setup.sh" && trap 'rm -f "\$f"; rmdir "\$d"' EXIT && curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 '$base/$setup' -o "\$f" && echo "$installer_sha  \$f" | sha256sum -c - && bash "\$f" install)
\`\`\`

安装完成后按终端提示建立 SSH 转发，浏览器打开 http://127.0.0.1:18089 。登录名为 admin。仅在服务器私有终端运行 \`sudo cat /var/lib/armguard-v1/initial_admin_password\` 查看初始密码。登录后立即修改。无需在防火墙开放面板端口。

### 升级已有的 ArmGuard 1.x

先备份重要数据。预检通过后才会升级，期间服务会短暂重启。

\`\`\`bash
sudo armguard check-update '$base/$archive' $sha && sudo armguard update '$base/$archive' $sha
\`\`\`

[用户手册](https://github.com/$repo/blob/$tag/backend-rust/GUIDE.md) · [离线安装包]($base/$archive) · [SHA-256]($base/$archive.sha256)
EOF
