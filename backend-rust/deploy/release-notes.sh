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

### 1.2 新特性与改进

- **系统安全设置（新增「管理 → 安全设置」）**：
  - **系统防火墙**：基于原生 `nftables` 独立表（不干扰 Docker 网络），支持防火墙开关、禁 ping、多端口/端口范围/指定 IP 入站与出站规则及本机/远程端口转发；启用时自动放行 SSH 端口、当前面板访问端口、自定义面板入口端口及 Nginx 监听端口，防止断开连接。
  - **SSH 管理与登录日志**：支持 SSH 服务启停/重启、密码与密钥登录开关、SSH 端口修改（`sshd -t` 校验并自动回退与同步防火墙/Fail2ban）、Root 登录策略/密码弱口令检测/Ed25519 密钥托管与私钥下载、Fail2ban 一键安装与封禁管理、系统账号公钥管理，以及近 7/30 天 SSH 登录统计、筛选检索与一键拉黑 IP。
- **Linux 系统工具箱（集成至「设置 → 系统工具」）**：一站式管理 DNS、Swap 虚拟内存、系统时区、系统账号密码、tmpfs 内存盘、Hosts 与 APT 镜像源测速切换。
- **任务与备份合并**：将定时备份与备份恢复统一整合到「任务 → 备份与计划」，精简左侧导航。
- **原生数据库与 Docker 管理**：默认推荐 APT 原生 MariaDB / PostgreSQL（SQLite 开箱即用），彻底移除旧版商店容器数据库模板；Docker 管理支持所有常规容器的启停、重启、日志、终端、配置热更新/重建编辑及镜像批量操作。
- **工程一致性加固**：前后端 SPA 路由改为单一事实来源（`routes.json` 编译期同步），统一全仓库 LF 行尾与 CI 一致性门禁。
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
