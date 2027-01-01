# <img src="frontend/src/v1/favicon.svg" width="40" height="40" align="center" alt=""> MintPanel · 薄荷面板

**轻量、开源的 Linux 服务器管理面板，支持 ARM64 和 AMD64。**

MintPanel 为个人开发者和自托管用户设计。Rust 后端内嵌 Angular Material 界面，装好就能管理文件、查看监控、打开终端。需要建站或运行应用时，再按需安装 Nginx、数据库和 Docker。

**[v1.4.1 正式版](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.4.1)**　ArmGuard 已更名为 MintPanel。已安装 1.x 的用户可直接[一键升级](#一键升级)，无需重装。

## 一键安装

**首次安装**请将整个代码块复制到服务器的 Bash 终端执行。脚本会校验安装器和安装包。

```bash
(
  d=$(mktemp -d) && f="$d/setup.sh" &&
  trap 'rm -f "$f"; rmdir "$d"' EXIT &&
  curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 \
    'https://github.com/IKUNHEIHIE/MintPanel/releases/download/v1.4.1/armguard-v1.4.1-setup.sh' -o "$f" &&
  echo "2adb811785f5796e4f4d2ba14241419febe6ceb7d23a2279c1b30351cb705b42  $f" | sha256sum -c - &&
  bash "$f" install
)
```

保存终端显示的**面板地址、用户名和初始密码**。首次访问前[核对证书指纹](backend-rust/GUIDE.md#首次登录)，并在云安全组中向自己的 IP 放行面板端口。管理员首次登录后，系统会删除初始密码明文，请及时在「设置 → 账户」修改密码。

## 一键升级

适用于 **ArmGuard 1.x 和 MintPanel 1.x**。先备份面板和业务数据，再在服务器终端执行下方命令。预检通过后才会升级，期间面板会短暂重启。

**ArmGuard 1.3.0 用户**请用下方命令完成首次升级，旧面板的在线检查无法识别新仓库地址。0.x 用户请保留原环境并单独迁移。

```bash
(
  url='https://github.com/IKUNHEIHIE/MintPanel/releases/download/v1.4.1/armguard-v1.4.1-linux.tar.gz' &&
  sha='3714d5885770a59b47ada44a243a0332f9c49e2dc3ea25aae6ac509cb1c7acfd' &&
  sudo armguard check-update "$url" "$sha" &&
  sudo armguard update "$url" "$sha"
)
```

升级保留账号、访问方式、证书和数据目录。执行 `mintpanel --version` 确认版本，再运行 `sudo mintpanel doctor` 检查服务。原有 `armguard`、`ag` 命令和安装包文件名前缀继续保留。[升级与回退指南](backend-rust/GUIDE.md#升级与回退)

**Xray 管理插件**　面板 1.4.1 内置离线插件 1.4.0。要使用 REALITY 智能目标推荐，请在「应用商店 → Xray 管理 → 管理插件 → 检查插件更新」安装[插件 1.4.1](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/xray-v1.4.1)。以后可单独更新管理插件，保留面板、Xray-core 和现有节点。

**常用命令**　`sudo mintpanel` 打开管理菜单，`sudo mintpanel info` 查看入口，`sudo mintpanel reset-password` 重置管理员密码。

[用户手册](backend-rust/GUIDE.md) · [全部版本](https://github.com/IKUNHEIHIE/MintPanel/releases) · [版本记录](CHANGELOG.md) · [开发指南](DEVELOPMENT.md) · [实测数据](backend-rust/TESTING.md)

## 系统要求

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。安装需要 curl、可信 CA 证书和 root 或 sudo 权限，脚本会校验安装器和安装包的 SHA-256。提供 ARM64、AMD64 和 ARMv7 构建，ARMv7 尚未完成真机验证。面板本身无需 Node.js 或 Docker。

## MintPanel 1.4 界面预览

[浅色登录页](docs/screenshots/mint-login.png) · [深色登录页](docs/screenshots/mint-night.png) · [手机登录页](docs/screenshots/mint-mobile.png)

![MintPanel 主机概览与首次使用引导（开发版演示数据）](docs/screenshots/mint-overview.png)

## 功能一览

<details>
<summary>查看 v1.3.0 历史界面（原 ArmGuard）</summary>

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
