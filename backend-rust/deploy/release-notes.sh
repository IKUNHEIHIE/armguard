#!/bin/bash
# Run from the release directory. No token or network access required.
set -euo pipefail
tag=$1
repo=${GITHUB_REPOSITORY:-IKUNHEIHIE/MintPanel}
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
## MintPanel $tag

MintPanel（薄荷面板，原 ArmGuard）采用 Rust 后端和内嵌 Angular Material 界面，核心服务无需 Node.js 或 Docker。

### Xray 管理页面独立加载

- 使用 MintPanel 1.4.1 时，在「设置 → 版本更新」检查更新并选择「在线升级」，完成后重新加载面板。
- 升级一次面板后，兼容的管理页面即可随插件更新。打开时按需加载，更新完成自动刷新，旧插件自动使用离线兼容页面。请通过 HTTPS 或本机地址访问。
- 面板与管理插件使用独立的版本号和发布标签。面板带有离线插件，升级时保留已有插件。
- 打开「Xray 管理 → 管理插件 → 检查插件更新」即可单独更新管理插件。此操作保留面板、Xray-core 和现有节点，插件发布不会替换面板的最新正式版入口。

### 从 ArmGuard 升级

- 新版使用薄荷叶标志和明暗两套薄荷绿主题。安装或升级后执行 \`sudo mintpanel\`，兼容 \`armguard\` 和 \`ag\`。
- 原 ArmGuard 1.x 用户请用本页下方的升级命令。旧面板可能无法识别更名后的 GitHub 更新地址。
- 保留原服务、数据路径、访问地址、插件和安装包文件名前缀，无需重装。

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。提供 ARM64、AMD64 和 ARMv7 构建。ARMv7 仅验证交叉构建，尚未实机测试。

### 一键安装

在服务器终端粘贴整行。需要 Bash、curl 和可信 CA，普通用户需要 sudo。命令会先核对安装器，再由安装器校验压缩包。已有面板请使用下方升级命令。

\`\`\`bash
(d=\$(mktemp -d) && f="\$d/setup.sh" && trap 'rm -f "\$f"; rmdir "\$d"' EXIT && curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 '$base/$setup' -o "\$f" && echo "$installer_sha  \$f" | sha256sum -c - && bash "\$f" install)
\`\`\`

请保存终端显示的完整 HTTPS 地址和初始密码。首次访问请核对自签证书指纹，按需在云安全组中向自己的 IP 放行对应端口。管理员首次登录成功后，\`sudo mintpanel info\` 不再显示密码。登录后请到「设置 → 账户」修改密码。

### 一键升级 ArmGuard 或 MintPanel 1.x

**ArmGuard 1.3.0 的在线检查无法识别新仓库地址，请在服务器终端执行下方命令。** 先备份面板和业务数据。预检通过后才会升级，期间面板将短暂重启。0.x 用户请保留原环境并单独迁移。

\`\`\`bash
sudo armguard check-update '$base/$archive' $sha && sudo armguard update '$base/$archive' $sha
\`\`\`

升级后用 \`mintpanel --version\` 确认版本，并运行 \`sudo mintpanel doctor\` 检查服务。面板数据库结构仍为 11，独立安装的 Xray 管理插件保留原版本。

[用户手册](https://github.com/$repo/blob/$tag/backend-rust/GUIDE.md) · [离线安装包]($base/$archive) · [SHA-256]($base/$archive.sha256)
EOF
