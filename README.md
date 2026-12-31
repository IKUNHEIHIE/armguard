# ArmGuard

为小型 Linux 服务器设计的轻量运维面板。Rust 服务内嵌 Angular Material 界面，装好就能管理文件、查看监控和打开终端。网站、数据库和 Docker 按需安装。

## 一键安装

**稳定版 v1.1.0 · 全新安装**　复制整个代码块，在服务器的 Bash 终端粘贴执行。已有面板请使用[升级命令](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.1.0)。

```bash
(
  d=$(mktemp -d) && f="$d/setup.sh" &&
  trap 'rm -f "$f"; rmdir "$d"' EXIT &&
  curl -qfsSL --proto '=https' --proto-redir '=https' --max-time 90 \
    'https://github.com/IKUNHEIHIE/armguard/releases/download/v1.1.0/armguard-v1.1.0-setup.sh' -o "$f" &&
  echo "e477d0210fc3a72665f234397b0cb92ea801ae4a94fb9a9ed03566a173863952  $f" | sha256sum -c - &&
  bash "$f" install
)
```

支持使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。需要 curl、可信 CA 证书和 root 或 sudo 权限。脚本会校验安装器和安装包的 SHA-256。

**首次登录**　按终端提示建立 SSH 隧道，无需开放公网端口。在服务器私有终端执行 `sudo cat /var/lib/armguard-v1/initial_admin_password` 查看初始密码。在本机打开 [http://127.0.0.1:18089](http://127.0.0.1:18089)，使用 `admin` 登录并修改密码。

[稳定版手册](https://github.com/IKUNHEIHIE/armguard/blob/v1.1.0/backend-rust/GUIDE.md) · [其他版本](https://github.com/IKUNHEIHIE/armguard/releases) · [版本记录](CHANGELOG.md) · [开发指南](DEVELOPMENT.md) · [实测数据](backend-rust/TESTING.md)

![ArmGuard 主机概览与首次使用引导（演示数据）](docs/screenshots/overview.png)

## 选择版本

| 使用场景 | 入口 |
| --- | --- |
| 日常使用 | [稳定版 v1.1.0](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.1.0) · [对应手册](https://github.com/IKUNHEIHIE/armguard/blob/v1.1.0/backend-rust/GUIDE.md) |
| 试用 1.2 | 在 [Releases](https://github.com/IKUNHEIHIE/armguard/releases) 选择带 Pre-release 标记的版本，先在测试机验证 |
| 参与开发 | 主分支为 **1.2.0-beta.1** 开发代码。下面的界面与功能以此版本为准，安装包以发布页为准 |

下方截图使用演示数据，展示 1.2 开发版。已发布版本的功能以对应标签为准。

提供 ARM64、AMD64 和 ARMv7 构建，ARMv7 尚未完成真机验证。运行面板无需 Node.js 或 Docker。

**试用 1.2**　复制目标版本发布页的「一键安装」命令。新装后按安装器输出的完整 HTTPS 地址访问，保留末尾入口路径。在云安全组中为自己的来源地址放行对应 TCP 端口，首次访问前[核对证书指纹](backend-rust/GUIDE.md#首次登录)。使用 `admin` 登录后修改初始密码。管理员可以修改宿主机系统文件，请妥善保管账号和备份。

**升级已有面板**　先备份网站、数据库及容器卷，再使用目标版本发布页的升级命令。升级后保留原访问方式。详见 [1.2 用户手册](backend-rust/GUIDE.md#升级与回退)。

## 1.2 能做什么

| [应用商店](backend-rust/GUIDE.md#基础应用设置) | [防火墙与 SSH](backend-rust/GUIDE.md#主机安全与系统工具) |
| --- | --- |
| ![四个按需安装的基础应用](docs/screenshots/store.png) | ![系统防火墙规则和转发](docs/screenshots/firewall.png) |
| Nginx、MariaDB、PostgreSQL 和 Docker。优先推荐 APT 原生 MariaDB，SQLite 可直接使用。 | 管理端口、转发、SSH 账号与公钥，查看登录记录。面板登录策略独立配置。 |

| [账户设置](backend-rust/GUIDE.md#账户与登录安全) | [Xray 管理](backend-rust/GUIDE.md#xray-管理) |
| --- | --- |
| ![账户信息、主题和密码](docs/screenshots/account.png) | ![Xray 节点管理](docs/screenshots/xray.png) |
| 在「设置 → 账户」切换主题、修改个人密码。只读用户也能管理自己的账户。 | 在应用商店按需启用。通过「节点管理」配置节点，在「服务与内核」检查更新和查看日志。 |

- **文件与网站**　从根目录浏览，支持分片续传、权限编辑、压缩和回收站。安装 Nginx 免填域名，使用 IP 访问面板也能安装。创建静态站点可自动生成首页，也能自定义反代地址和申请证书。
- **终端与容器**　打开终端自动连接，支持多会话。可查看容器日志、调整配置并管理 Compose 项目。
- **监控与备份**　查看资源历史，从右上角铃铛处理告警。在「任务」创建计划、恢复到新目标或迁移异地备份。
- **低配置实测**　在限制为 448 MiB、0.8 核的 ARM64 隔离环境中，开发版主进程空闲 RSS 约 9.2 MiB。采样持续 60 秒，不含业务进程。[查看测量范围与历史结果](backend-rust/TESTING.md)

## 参与项目

[开发与构建](DEVELOPMENT.md) · [1.2 审查记录](docs/REVIEW-1.2.md) · [路线图](ROADMAP.md) · [反馈问题](https://github.com/IKUNHEIHIE/armguard/issues) · [Apache-2.0](LICENSE)

反馈时请附上系统版本、架构、面板版本与复现步骤。请隐去可访问的面板地址、安全入口、密码、令牌及密钥。
