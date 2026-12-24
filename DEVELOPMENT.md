# 开发接手指南

## 当前状态

当前代码为 1.2.0-alpha.2 开发版，最新正式版请查看 GitHub Releases。面板使用 Rust 后端、Angular Material 前端和 SQLite 状态库，面向低配置 Linux 服务器。维护现有功能、保持轻量和简单易用，应用商店暂不扩充容器模板。

MariaDB 和 PostgreSQL 通过 APT 原生安装，推荐 MariaDB，SQLite 可独立使用。旧版 MySQL 和 PostgreSQL 容器及其数据保留，不能假设已经迁移。应用商店仅保留 Nginx、MariaDB、PostgreSQL 和 Docker 四个基础应用（容器模板及旧版容器数据库卡片与商店操作接口均已移除），独立 Docker 和 Compose 管理以及「数据库」「备份」中的旧版容器入口仍保留。旧商店项目与备份的处理方式见[用户指南](backend-rust/GUIDE.md#旧版容器应用)。

## 目录与职责

- `frontend/src/v1/` 是当前 Angular 界面。商店、数据库和网站分别从 `store.*`、`resources.*`、`websites.*` 入手。
- `backend-rust/src/` 是当前 Rust 后端。入口在 `src/bin/`，模块生命周期与设置在 `module_*.rs`，原生数据库设置在 `native_settings.rs`，数据库和容器操作在 `ops/`。
- `backend-rust/migrations/` 管理面板 SQLite 结构，目前最新迁移为 010。升级和回退必须考虑数据库版本及快照。
- `backend-rust/deploy/` 包含安装、升级、systemd 单元和发布打包脚本。用户操作见 [部署指南](backend-rust/README.md) 和 [用户手册](backend-rust/GUIDE.md)。
- `backend/`、`frontend/src/app/` 和 `legacy/node/` 属于旧版 Node.js 项目，不能与当前安装流程混用。

核心 HTTP 服务以 ag-panel 运行，系统管理通过按需启动的本地服务执行。安装默认以 root 管理，管理员可管理宿主机文件。修改权限、终端或操作协议时应同时检查前端、后端、systemd 单元和已有部署兼容性。

## 本地构建和验证

在 Linux 使用 Node.js 22 与 Rust 工具链。首次安装前端依赖，在仓库根目录运行：

```sh
npm --prefix frontend ci
npm run build:v1
npm run test:rust
```

`npm start` 构建前端并启动独立开发面板，`npm run dev` 仅运行 Angular 开发服务器并将 API 代理到本机 18089。Rust 发布构建需要设置 `ARMGUARD_WEB_DIR` 指向构建后的 `frontend/dist-v1`，以便将前端嵌入二进制文件。完整构建与跨架构打包参考 `backend-rust/deploy/build-linux.sh` 和 `package.sh`。

需要真实 systemd、APT、数据库或 Docker 的测试请使用可丢弃环境。部分测试会创建和删除资源或中断服务，执行前阅读脚本及 [验证记录](backend-rust/TESTING.md)。不要把凭据、服务器密钥、实际数据库或备份加入仓库。

## 发布与交接

`.github/workflows/linux.yml` 在拉取请求和手动触发时构建验证，推送匹配 Cargo 版本的 `v1.*` 标签会触发公开发布。版本需同步到 Cargo、根目录及前端的 package 和 lock 文件。开发分支的代码不等于已发布安装包，不要复用已有版本标签。上线或升级前检查备份、运行中的任务和各依赖状态，必要时先在隔离系统验证升级与回退。

修改功能后更新本指南、用户手册和验证记录，区分实际验证结果与未覆盖的环境。当前 AWS 测试站已部署此开发版，但 GitHub 自动构建和其他架构未针对本次容器模板移除重新验证。
