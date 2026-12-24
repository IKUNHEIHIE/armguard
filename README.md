# ArmGuard

为低配置 ARM Linux 服务器设计的运维面板。Rust 主程序内嵌 Angular Material 前端，使用 SQLite 管理状态。核心面板运行时无需 Node.js 和 Docker，数据库、网站和容器管理按需启用。

**[最新正式版](https://github.com/IKUNHEIHIE/armguard/releases/latest)** · [新用户手册](backend-rust/GUIDE.md) · [部署指南](backend-rust/README.md) · [验证记录](backend-rust/TESTING.md) · [开发接手指南](DEVELOPMENT.md) · [正式版路线](ROADMAP.md)

在一个面板内管理宿主机文件、网站和证书、Docker、数据库、监控告警及定时备份。可在「备份」里将本地或加密异地版本恢复到新目标。

## 1.2.0 开发版

当前分支默认推荐 MariaDB，也可从「应用商店 → 基础应用」单独安装 PostgreSQL。两者通过系统 APT 源安装，使用本机连接，无需 Docker。在应用设置里可以限制内存、调整常用参数、编辑托管配置文件和更新同系列版本。SQLite 仍可直接使用。旧版数据库容器保留独立入口，升级不会自动迁移业务数据。详见[数据库安装与升级](backend-rust/GUIDE.md#数据库安装与升级)。

## 1.1.0 更新内容

此处介绍 1.1.0 的功能。请在发布页核对版本号，只有已发布的版本才能通过 GitHub 在线安装。

- **文件和终端**　多标签编辑、连续保存、冲突草稿下载、拖拽上传和可暂停的分片下载。宿主机 UTF-8 文本编辑上限为 1 MiB。进入 Web 终端自动连接，支持双会话。
- **网站和数据库**　在应用商店安装 Nginx 后创建网站，可配置反向代理、编辑规则、查看日志。MariaDB 和 PostgreSQL 分别安装后开放建库，SQLite 可独立使用。三种数据库支持符合条件的单字段编辑。
- **Docker 和应用**　独立容器支持终端、日志筛选、资源限制、重建和配置回退。挂载数据需单独备份。在应用商店的「设置」中管理基础应用。
- **备份与计划任务**　任务中心集中展示进度与失败记录。异地上传失败后重试可复用本地备份。面板数据库升级到版本 9，回退到 1.0 请使用升级快照。
- **面板管理**　设置中可检查正式版升级。原有 `/security` 地址继续可用。附加 HTTPS 入口需要现有证书，不会替换原面板入口。

## 一键安装

适用于使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。1.0.0 在 Ubuntu 24.04 的 ARM64 和 AMD64 均已通过[原生安装与升级验证](https://github.com/IKUNHEIHIE/armguard/actions/runs/50971373679)。安装包另含 ARMv7 hard-float 构建，尚未在真机上验证。低配置主机建议先使用核心面板和内置 SQLite。

**在线安装**　打开 [最新正式版安装页](https://github.com/IKUNHEIHIE/armguard/releases/latest)，复制该版本「一键安装」下的整行命令。需有 Bash、curl、可信 CA 和 root 或 sudo 权限。命令先校验安装器，再由安装器校验对应版本的压缩包。只有已发布的版本才能在线安装，0.x 的脚本不能安装 1.0。

**本地安装**　把同版本的安装器和 Linux 压缩包放在服务器的同一目录，先独立核对安装器 SHA-256。在该目录执行以下命令，无需手动解压。

```sh
bash armguard-v1.1.0-setup.sh check
bash armguard-v1.1.0-setup.sh install
```

以上以 1.1.0 为例。`check` 通过后，新主机用 `install`，已安装 1.x 的主机将 `install` 换成 `upgrade`。同目录有对应压缩包时优先校验本地文件，校验失败即停止。缺少压缩包时才尝试从该版本的 GitHub Release 下载。

从源码仓库根目录安装时，执行 `sudo bash install.sh install 本地包路径或HTTPS地址 可信SHA256`。已校验并解压的完整发布包也可以直接在解压目录运行 `bash install.sh install`。

安装和命令行维护默认以 root 执行，普通用户会通过 sudo 请求授权。系统管理服务按需以 root 执行内置操作，HTTP 服务使用 ag-panel 账号，文件页默认打开宿主机根目录，管理员可切换工作区。HTTPS 子站通过同源 WebSocket 提供隔离终端。

安装程序检查架构、系统、端口与依赖，缺少软件包时调用 APT。默认仅监听回环地址，不会打开防火墙或接管已有网站。初始账号为 `admin`，在服务器的私有终端执行 `sudo cat /var/lib/armguard-v1/initial_admin_password` 查看密码。

在本机使用 SSH 转发，替换用户名和主机地址。连接期间访问 [本机面板](http://127.0.0.1:18089)，登录后跟随概览引导修改初始密码、启用服务并备份。

```sh
ssh -N -L 18089:127.0.0.1:18089 -L 18091:127.0.0.1:18091 user@host
```

## 首次使用

- 在「应用商店」按需安装基础应用。创建网站前先安装 Nginx，核对受保护的面板域名与 80 端口。MariaDB、PostgreSQL 分别安装后即可建库，SQLite 可直接使用。
- 「文件 → 宿主机」支持多标签、路径跳转、筛选、上传下载和目录回收站。管理员能以 root 身份修改系统文件，公开面板前请更换初始密码。请勿向公网直接开放 18089 至 18091 端口。
- 在源端「备份」选择版本上传，在目标端「备份 → 异地版本」恢复。两端需配置相同的可信加密存储，详见[跨服务器恢复](backend-rust/README.md#跨服务器恢复)。

## 日常维护

```sh
sudo armguard
sudo armguard doctor
sudo armguard backup
sudo armguard snapshots
sudo armguard observe 24
sudo armguard report
```

升级已有 1.0 预览版时，从经过校验的新发布目录先运行 `bash install.sh check`，确认预检通过后执行 `bash install.sh upgrade`。升级前另存重要数据，回退将恢复快照中的账号和文件。应用卷、外部数据库和证书需要独立备份。

`observe 24` 会启动一次为期 24 小时的观察，`report` 随时查看阶段结果。升级时保留观测任务，时长结束后自动退出。详见[后台观测与自动发布](backend-rust/README.md#低配置主机观测)。

## 构建与发布

[Linux release 工作流](.github/workflows/linux.yml) 对相关拉取请求和手动运行只构建、验证并保存附件。推送与 Cargo 版本一致的 `v1.*` 标签会自动公开发布。alpha、beta、rc 标为预发布，不替换最新正式版。操作步骤见[发布说明](backend-rust/README.md#自动构建与发布)。

## 开源许可

[Apache License 2.0](LICENSE)

## 代码与版本

- [Rust 后端](backend-rust) 与 [Angular 界面](frontend/src/v1) 是 1.0 的开发入口。仓库根目录运行 `npm run build:v1` 构建新界面，`sudo bash ag.sh` 打开已安装的 1.0 管理工具。
- Linux 本地开发可运行 `npm --prefix frontend ci` 后执行 `npm start`，由 Rust 嵌入新版前端并使用独立的 `backend-rust/target/dev-panel` 目录。`npm run dev` 仅启动 Angular，默认将 API 转到已有的本地 18089 端口。终端和系统管理请使用正常部署的测试面板验证。
- `npm run build` 构建新版界面，`npm test` 在 Linux 上构建前端并运行 Rust 测试。0.x 的开发、构建、启动、测试和管理员重置命令使用 `legacy:` 前缀。
- [旧版说明](README.legacy.md)、[归档脚本](legacy/node)、`backend/` 和 `frontend/src/app/` 对应 Node.js 0.x。1.0 不会自动导入旧版本数据，两个版本的安装脚本不能混用。
