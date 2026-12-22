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

### 1.1 更新内容

- 文件编辑器支持多标签连续保存和冲突后下载草稿。Web 终端进入页面后自动连接。
- 网站和数据库按已安装的基础应用开放。SQLite 仍可独立使用。通过应用商店的「设置」管理基础应用。
- MySQL、PostgreSQL 和 SQLite 可编辑符合条件的单个字段。Docker 独立容器可重建并回退配置，挂载数据需单独备份。
- 任务中心统一展示进度，异地备份重试复用本地副本。数据库迁移至结构版本 9。回退到 1.0 请使用升级快照。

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
