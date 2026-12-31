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

### 1.4 品牌升级

- 新版使用薄荷叶标志和明暗两套薄荷绿主题。安装或升级后执行 \`sudo mintpanel\`，兼容 \`armguard\` 和 \`ag\`。
- 原 ArmGuard 1.x 用户请用本页下方的升级命令。旧面板可能无法识别更名后的 GitHub 更新地址。
- 保留原服务、数据路径、访问地址、插件和安装包文件名前缀，无需重装。

### 1.3 升级与兼容性

升级前请备份。面板升级和回退保留独立安装的 Xray 管理插件。在线检查插件更新只跟踪正式发布包，测试预发布插件请使用下方离线文件。各架构的验证范围见包内 TESTING.md。

- 任务中心可跟踪网站备份、恢复、面板升级和插件更新。
- 断网后自动重新同步任务。失败记录提供处理建议，可重新提交最近失败或中断的面板、网站备份。
- 正常重启后继续执行排队中的手动计划备份。回退或恢复历史备份时不会重放旧队列。
- 在应用商店按需安装 Xray 管理插件。「管理插件」可以检查更新或卸载，不影响 Xray-core 版本。
- 离线更新可下载下方对应架构的 armguard-$tag-xray-* 文件和同名 .sha256 文件。步骤见包内 GUIDE.md。

### 1.2.1 稳定性更新

- 宿主机文件列表每页 100 项，批量操作可查看部分失败的结果。中断后保留上传进度，下载时核对文件版本并减少分片复制。
- 区分原生数据库安装、端口占用、启动和授权故障，商店与任务记录提供对应处理建议。
- 终端断网时等待网络恢复，短时连续中断最多重连三次。全屏高度跟随可视区域，重连会新建会话。
- 首次申请网站证书可确认条款并无邮箱注册。证书已签发但 HTTPS 启用失败时可重试。
- 新装提前检查内部端口冲突。服务器终端运行 \`sudo mintpanel\`，可查看修复建议、校验升级包、回退快照或归档卸载。

### 从 1.1 升级的用户

- 全新安装直接显示完整面板地址、用户名和初始密码。管理员首次成功登录后删除明文，改密提醒保留到实际修改密码为止。
- 「账户」移入「设置」。安装 Nginx 自动识别面板域名，使用 IP 时也可安装。应用商店新增可选 Xray 管理插件。
- 应用商店提供 Nginx、MariaDB、PostgreSQL 和 Docker。原生数据库通过 APT 安装，可设置内存、调整参数并检查更新。SQLite 可直接使用。
- 在「安全设置」管理 nftables 和 SSH。提交规则前先校验，修改 SSH 端口前检查占用和放行条件，重启后验证监听。云安全组需单独设置。
- 在「设置 → 系统工具」管理 DNS、Swap、时区、账号、内存盘、Hosts 和 APT 源。在「任务 → 备份与计划」管理备份与恢复。
- 新装默认生成自签名 HTTPS 证书、随机高位端口和入口路径。已安装实例升级保留原访问方式。Web 终端在隔离模式不可用时允许以面板服务用户启动受限 Shell。
- 修复未托管 Swap 文件保护、SSH 密钥覆盖和容器重建设置丢失问题。移除容器会保留数据卷。
- 登录保护自动启用。连续失败 3 次需完成滑块拼图，5 次后首次封禁来源 IP 15 分钟。登录成功清除对应失败记录，管理员可手动解封。
- Nginx 网站和 Xray 可共享 TCP 443。网站支持强制 HTTPS，创建网站和申请证书时会检查内置防火墙，保留手动限制。云安全组仍需单独配置。
- 面板数据库结构版本为 11。回退请使用升级快照，业务数据库需单独备份。

0.x 用户请保留原环境，使用独立主机安装后迁移业务数据。

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。安装包包含 ARM64、AMD64 和 ARMv7。

### 一键安装

在服务器终端粘贴整行。需要 Bash、curl 和可信 CA，普通用户需要 sudo。命令会先核对安装器，再由安装器校验压缩包。已有面板请使用下方升级命令。

\`\`\`bash
(d=\$(mktemp -d) && f="\$d/setup.sh" && trap 'rm -f "\$f"; rmdir "\$d"' EXIT && curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 '$base/$setup' -o "\$f" && echo "$installer_sha  \$f" | sha256sum -c - && bash "\$f" install)
\`\`\`

请保存终端显示的完整 HTTPS 地址和初始密码。首次访问请核对自签证书指纹，按需在云安全组中向自己的 IP 放行对应端口。管理员首次登录成功后，\`sudo mintpanel info\` 不再显示密码。登录后请到「设置 → 账户」修改密码。

### 升级已有的 ArmGuard 1.x

先备份重要数据。预检通过后才会升级，期间服务会短暂重启。

\`\`\`bash
sudo armguard check-update '$base/$archive' $sha && sudo armguard update '$base/$archive' $sha
\`\`\`

[用户手册](https://github.com/$repo/blob/$tag/backend-rust/GUIDE.md) · [离线安装包]($base/$archive) · [SHA-256]($base/$archive.sha256)
EOF
