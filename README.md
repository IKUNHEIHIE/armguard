# <img src="frontend/src/v1/favicon.svg" width="40" height="40" align="center" alt=""> MintPanel · 薄荷面板

**轻量、开源的 Linux 服务器管理面板，支持 ARM64 和 AMD64。**

MintPanel 为个人开发者和自托管用户设计。Rust 后端内嵌 Angular Material 界面，装好就能管理文件、查看监控、打开终端。需要建站或运行应用时，再按需安装 Nginx、数据库和 Docker。

**ArmGuard 已更名为 MintPanel。** 下方安装命令仍指向稳定版 v1.3.0，界面显示 ArmGuard。新版薄荷绿主题与 `mintpanel` 命令正在 v1.4 开发中。

## 一键安装

**[v1.3.0 正式版](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.3.0) · 全新安装**　复制整个代码块，在服务器的 Bash 终端粘贴执行。

```bash
(
  d=$(mktemp -d) && f="$d/setup.sh" &&
  trap 'rm -f "$f"; rmdir "$d"' EXIT &&
  curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 \
    'https://github.com/IKUNHEIHIE/MintPanel/releases/download/v1.3.0/armguard-v1.3.0-setup.sh' -o "$f" &&
  echo "7976a33fbbc8364c3fe8e5ec041fef2a49275a7a3a1586a6739870bb3ad3757c  $f" | sha256sum -c - &&
  bash "$f" install
)
```

安装完成后，终端会显示**面板地址、用户名和初始密码**。保存完整的 HTTPS 地址和密码，首次访问前[核对证书指纹](https://github.com/IKUNHEIHIE/MintPanel/blob/v1.3.0/backend-rust/GUIDE.md#首次登录)。云服务器需在安全组中为自己的 IP 放行该端口。

管理员首次成功登录后，系统会删除初始密码明文，`sudo armguard info` 仍可查看地址。请及时在「设置 → 账户」修改密码。忘记密码可在服务器执行 `sudo armguard reset-password`。

**已有面板**　先备份数据，再使用 [v1.3.0 升级命令](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.3.0)。升级保留原访问方式，已有 SSH 隧道不会自动改为公网入口。

**旧版提示**　仓库更名后，ArmGuard 1.3.0 的「检查更新」无法识别新地址。下个版本发布后，请先备份，再从[发布页](https://github.com/IKUNHEIHIE/MintPanel/releases)复制目标版本的升级命令。继续使用 `sudo armguard` 即可，无需卸载。升级至 1.4 后可使用 `sudo mintpanel`，旧命令仍可用。

[稳定版手册](https://github.com/IKUNHEIHIE/MintPanel/blob/v1.3.0/backend-rust/GUIDE.md) · [1.4 手册](backend-rust/GUIDE.md) · [全部版本](https://github.com/IKUNHEIHIE/MintPanel/releases) · [版本记录](CHANGELOG.md) · [开发指南](DEVELOPMENT.md) · [实测数据](backend-rust/TESTING.md)

## 系统要求

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。安装需要 curl、可信 CA 证书和 root 或 sudo 权限，脚本会校验安装器和安装包的 SHA-256。提供 ARM64、AMD64 和 ARMv7 构建，ARMv7 尚未完成真机验证。面板本身无需 Node.js 或 Docker。

## MintPanel 1.4 界面预览

[浅色登录页](docs/screenshots/mint-login.png) · [深色登录页](docs/screenshots/mint-night.png) · [手机登录页](docs/screenshots/mint-mobile.png)

![MintPanel 主机概览与首次使用引导（开发版演示数据）](docs/screenshots/mint-overview.png)

## 功能一览

<details>
<summary>查看 v1.3.0 稳定版界面（原 ArmGuard）</summary>

![ArmGuard 主机概览](docs/screenshots/overview.png)

| [应用商店](backend-rust/GUIDE.md#基础应用设置) | [防火墙与 SSH](backend-rust/GUIDE.md#主机安全与系统工具) |
| --- | --- |
| ![四个按需安装的基础应用](docs/screenshots/store.png) | ![系统防火墙规则和转发](docs/screenshots/firewall.png) |
| Nginx、MariaDB、PostgreSQL 和 Docker。优先推荐 APT 原生 MariaDB，SQLite 可直接使用。 | 管理端口、转发、SSH 账号与公钥，查看登录记录。面板登录策略独立配置。 |

| [账户设置](backend-rust/GUIDE.md#账户与登录安全) | [Xray 管理](backend-rust/GUIDE.md#xray-管理) |
| --- | --- |
| ![账户信息、主题和密码](docs/screenshots/account.png) | ![Xray 节点管理](docs/screenshots/xray.png) |
| 在「设置 → 账户」切换主题、修改个人密码。只读用户也能管理自己的账户。 | 管理插件可独立安装和更新。在「节点管理」配置节点，在「服务与内核」查看日志。 |

</details>

- **文件与网站**　从根目录浏览，支持分片续传、权限编辑、压缩和回收站。安装 Nginx 免填域名，使用 IP 访问面板也能安装。创建静态站点可自动生成首页，也能自定义反代地址和申请证书。
- **终端与容器**　打开终端自动连接，支持多会话。可查看容器日志、调整配置并管理 Compose 项目。
- **监控与备份**　查看资源历史，从右上角铃铛处理告警。在「任务」跟踪升级和备份进度，断线后自动重连。支持备份重试、恢复到新目标和异地迁移。
- **低配置实测**　在限制为 448 MiB、0.8 核的 ARM64 隔离环境中，开发版主进程空闲 RSS 约 9.2 MiB。采样持续 60 秒，不含业务进程。[查看测量范围与历史结果](backend-rust/TESTING.md)

## 参与项目

[开发与构建](DEVELOPMENT.md) · [1.2 审查记录](docs/REVIEW-1.2.md) · [路线图](ROADMAP.md) · [反馈问题](https://github.com/IKUNHEIHIE/MintPanel/issues) · [Apache-2.0](LICENSE)

反馈时请附上系统版本、架构、面板版本与复现步骤。请隐去可访问的面板地址、安全入口、密码、令牌及密钥。
