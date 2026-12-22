# ArmGuard

为低配置 ARM Linux 服务器设计的运维面板。Rust 主程序内嵌 Angular Material 前端，使用 SQLite 管理状态。核心面板运行时无需 Node.js 和 Docker，数据库、网站和容器管理按需启用。

**[1.0.0 正式版](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.0.0)** · [新用户手册](backend-rust/GUIDE.md) · [部署指南](backend-rust/README.md) · [验证记录](backend-rust/TESTING.md) · [正式版路线](ROADMAP.md)

在一个面板内管理宿主机文件、网站和证书、Docker、数据库、监控告警及定时备份。可在「备份」里将本地或加密异地版本恢复到新目标。

## 一键安装

适用于使用 systemd 的 Debian 13、Ubuntu 24.04 及更新版本。Ubuntu 24.04 的 ARM64 和 AMD64 均已通过[原生安装与升级验证](https://github.com/IKUNHEIHIE/armguard/actions/runs/50971373679)。安装包另含 ARMv7 hard-float 构建，尚未在真机上验证。低配置主机建议先使用核心面板和内置 SQLite。

**在线安装**　打开 [v1.0.0 安装页](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.0.0)，复制该版本「一键安装」下的整行命令。需有 Bash、curl、可信 CA 和 root 或 sudo 权限。命令先校验安装器，再由安装器校验对应版本的压缩包。只有已发布的版本才能在线安装，0.x 的脚本不能安装 1.0。

**本地安装**　把同版本的安装器和 Linux 压缩包放在服务器的同一目录，先独立核对安装器 SHA-256。在该目录执行以下命令，无需手动解压。

```sh
bash armguard-v1.0.0-setup.sh install
```

将 `install` 换成 `check` 可先预检。已安装 1.0 时使用 `upgrade`。同目录有对应压缩包时优先校验本地文件，校验失败即停止。缺少压缩包时才尝试从该版本的 GitHub Release 下载。

从源码仓库根目录安装时，执行 `sudo bash install.sh install 本地包路径或HTTPS地址 可信SHA256`。已校验并解压的完整发布包也可以直接在解压目录运行 `bash install.sh install`。

安装和命令行维护默认以 root 执行，普通用户会通过 sudo 请求授权。系统管理服务按需以 root 执行内置操作，HTTP 服务使用 ag-panel 账号，文件页默认打开宿主机根目录，管理员可切换工作区。HTTPS 子站通过同源 WebSocket 提供隔离终端。

安装程序检查架构、系统、端口与依赖，缺少软件包时调用 APT。默认仅监听回环地址，不会打开防火墙或接管已有网站。初始账号为 `admin`，在服务器的私有终端执行 `sudo cat /var/lib/armguard-v1/initial_admin_password` 查看密码。

在本机使用 SSH 转发，替换用户名和主机地址。连接期间访问 [本机面板](http://127.0.0.1:18089)，登录后跟随概览引导修改初始密码、启用服务并备份。

```sh
ssh -N -L 18089:127.0.0.1:18089 -L 18091:127.0.0.1:18091 user@host
```

## 首次使用

- 在「服务 → 初始化」中按需启用网站、Docker、MySQL 或 PostgreSQL，SQLite 无需安装。网站初始化会启动 Nginx，先确认受保护的面板域名与 80 端口。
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
- [旧版说明](README.legacy.md)、[归档脚本](legacy/node)、`backend/` 和 `frontend/src/app/` 对应 Node.js 0.x。1.0 不会自动导入旧版本数据，两个版本的安装脚本不能混用。
