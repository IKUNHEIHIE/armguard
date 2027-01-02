# MintPanel 开发接手指南

当前正式版为 [MintPanel 1.5.0](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.5.0) 和 [Xray 管理插件 1.5.2](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/xray-v1.5.2)。稳定版、预发布版和源码有不同的安装行为，按目标标签阅读对应手册。[维护约定](AGENTS.md) · [变更记录](CHANGELOG.md) · [审查记录](docs/REVIEW-1.2.md) · [实测数据](backend-rust/TESTING.md)

接手时先查看[开发路线图](ROADMAP.md)和[1.5.0 发布验证](backend-rust/TESTING.md#150-发布验证)。共享 443、证书续期和 GitHub 插件更新的隔离环境验证见 [1.3.0 记录](backend-rust/TESTING.md#130-发布验证)。低配 ARM64 真机的 24 小时观测由维护者独立进行，核对报告时查看 `complete`、`failures` 和 `process_changes`。

## 1.5.0 · 登录与站点管理

数据库版本 12 增加标签页名称，登录有效期支持 5 至 4320 分钟。新装默认 4320 分钟，升级沿用旧值。同步维护迁移、升级预检、备份恢复与会话恢复测试。站点配置和证书回归用例见 `backend-rust/tests/network-sites.py`。

## 1.4.3 · 双向端口转发

转发规则的 `family` 指入口类型，值为 `ipv4` 或 `ipv6`。旧记录缺省为 IPv4。目标由 `dst_ip` 确定，端口使用独立字段。入口冲突按 IP 类型、协议和端口判断。校验、端口预检和服务管理在 `backend-rust/src/firewall/forward.rs`，IPv4 NAT 与按入口类型放行的过滤规则在 `firewall/nft.rs`。网站放行操作只更新防火墙规则。

只在涉及 IPv6 时启用 `armguard-forward.service`。systemd 通过标准输入传入防火墙状态，`armguard-web --forward-relay` 使用独立动态账号运行。所有入口绑定后才确认就绪。监听失败时恢复旧配置。TCP 最多 256 个并发连接，连接目标超时 10 秒，双向空闲 15 分钟回收。UDP 最多 128 个会话，按客户端和本机目的地址区分，空闲 60 秒回收。转发不改 IPv6 全局路由设置。

变更时运行 `cargo test --locked --bin armguard-web firewall::`，并参考[隔离网络验证](backend-rust/TESTING.md#双向端口转发验证)。面板升级或回退要核对服务版本和重启结果，避免旧版将 IPv6 入口误读为 IPv4。

## Xray 管理插件 1.5.1 快速创建与传输选择

快速创建与自定义创建共用表单和提交逻辑。常用预设在 frontend/src/v1/xray/manager.ts 中维护。切回快速创建后，只有明确选择预设才会替换自定义参数。编辑和克隆沿用已有配置。检查[快速创建与节点卡片](backend-rust/TESTING.md#快速创建与节点卡片验证)时也要验证从不同传输方式切回 TCP 后提交的字段。

在 `backend-rust/src/xray/nodes/transport.rs` 统一处理传输字段、组合检查及分享参数，兼容 `network` 和 `method`。旧表单没有传输字段时继续使用 TCP。复杂 HTTP 选项交给高级 JSON，避免表单丢失配置。变更时同时核对 `shared.rs` 的 SNI 检查、所有设备的 flow 和客户端分享格式。见[传输方式验证](backend-rust/TESTING.md#传输方式验证)。

## Xray 管理插件 1.5.0 协议预设

节点表单和请求字段在 `frontend/src/v1/xray/manager.ts`，配置、设备凭据和链接格式在 `backend-rust/src/xray/nodes/profiles.rs`。新建节点仅提交当前组合需要的字段。旧表单省略 protocol 时按 VLESS 处理，原始 JSON 仍可编辑。管理程序需兼容两类账号数组，读取 users 或原有的 clients、accounts。请同时验证[协议预设](backend-rust/TESTING.md#插件协议预设验证)和下方独立页面流程。

## 1.4.2 插件页面协议 1

首次启用独立页面需要升级一次面板。之后只要沿用页面协议和管理接口，单改 Xray 界面只发布管理插件。面板里没有节点编辑器，也不直接导入插件的 Angular 运行时。

- 应用商店的 `extensions.ts` 负责检测、安装、返回和重新加载。`frontend/src/v1/plugin-api.ts` 定义接口，`plugin-page.ts` 校验、解压并加载单个 ES 模块。入口 `xray/entry.ts` 导出 `mount(element, host)`，返回销毁函数。只传状态、提示、Xray 请求、等待任务和导航回调。宿主与插件通过普通对象通信，不传 Angular 实例或登录令牌。
- 已启用插件的 `status` 和 `enable` 可返回 `plugin_ui`，包含 `api=1` 与压缩内容的 SHA-256。管理员通过 `op=xray, name=plugin_ui` 获取页面。`installed` 读取已安装插件，`offline` 读取随面板安装的兼容副本。只允许这两个固定位置的可信程序执行 `--plugin-ui`，不接受路径、网址或用户上传的脚本。
- 页面与面板同源执行，限可信插件。包来源由现有发行和安装流程控制，页面摘要用于检测传输损坏和版本错配。浏览器限制压缩包 512 KiB、解压后 2 MiB。通过 HTTPS 或本机地址访问，代理追加 CSP 时须允许 `script-src-elem 'self' blob:`。旧插件没有清单时直接用离线页面，校验、加载或接口不兼容时提示并尝试兼容页面。
- 在仓库根目录安装前端依赖后执行 `npm run build:xray`，再执行 `cargo build --locked --release --manifest-path backend-rust/Cargo.toml --bin armguard-xray`。Angular 组件、样式与二维码库打进同一个模块，构建时压缩到 `frontend/dist-xray/`，Rust 编译时嵌入插件。同时构建面板和离线包时可用 `npm run build:v1` 一次生成两份产物。没有页面产物时 Cargo 仍能做后端调试，不能用这类二进制发布插件。
- 维护页面时同步插件版本和 `src/xray/RELEASE.md`。验证 `--plugin-ui`、`node backend-rust/tests/xray-targets.cjs` 和 `node backend-rust/tests/daily.cjs`。前端更新后应在同一标签页切换版本，返回商店销毁旧实例。保持旧面板能忽略新字段，旧插件仍可用兼容页面更新。

## 1.4.1 独立插件发布

- 面板版本与插件版本独立。后者由 `backend-rust/src/xray/VERSION` 提供。面板打包时把对应版本写入 `deploy/xray-version` 并校验离线副本。升级面板不覆盖用户已安装的插件。插件进程协议仍为 1，新增响应字段须兼容旧客户端。
- 只改插件时更新插件版本和同目录的 RELEASE.md，走 [.github/workflows/xray.yml](.github/workflows/xray.yml)。手动运行只构建、测试和上传工作流产物。获得明确授权后推送与插件版本一致的独立标签（如 xray-v1.4.1）。正式版本号必须递增，预发布不进入更新通道。不要将插件设为仓库 Latest。
- 更新检查按需读取 GitHub 的公开发布列表，最多 4 页，每页 12 条，仅识别稳定的 xray-v1.*。安装前服务端重新检查版本和同名 SHA-256，固定仓库、包名和架构。单独更新不得重启面板或 Xray-core。旧面板的手动安装仍支持本地文件与 SHA-256。

### REALITY 手动检测回归（插件 1.5.2）

`backend-rust/src/xray/targets.rs` 处理手填域名和共享 443 冲突。只有用户点「检测」才调用 `probe`。参数为 `dest`、`destPort`、`sni`、监听端口 `port`、客户端地址 `host` 和编辑中的节点 `id`。新建与克隆时传空 ID。只解析目标，固定校验后的地址并用表单 SNI 做 HTTPS 校验。成功返回 `ms`，失败使用标准错误消息。保存共用地址检查，不重复发起 HTTPS 请求。

兼容页面通过 `inspect.targetCheck` 判断插件是否支持单目标检测。旧页面的候选请求只返回空列表，不读取或写入旧缓存。运行 `cargo test --manifest-path backend-rust/Cargo.toml --locked --bin armguard-xray`。用生产前端构建和 Playwright Core 执行 `node backend-rust/tests/xray-targets.cjs`，检查无自动请求、手动 SNI、端口变更、异步结果失效、旧插件和手机布局。

## 1.4 品牌兼容

- 仓库为 `IKUNHEIHIE/MintPanel`。旧克隆可运行 `git remote set-url origin https://github.com/IKUNHEIHIE/MintPanel.git`。请勿复用旧仓库名，历史安装器仍从旧地址下载。1.3.0 的版本检查只接受旧仓库的标签跳转，首次升级需使用发布页给出的 CLI 命令。
- 运行时和安装协议沿用 `armguard-v1` 服务与目录、`ARMGUARD_*`、插件标识、配置托管标记、存档目录和资产文件名前缀。1.3.0 安装器使用该目录名定位解压后的包。不要批量替换这些标识。面板与插件更新地址见 `src/release_info.rs` 和 `deploy/install-plugin.sh`。
- 新旧命令指向同一个 `control.sh`。升级预检接受两种服务描述，启动成功后才添加新命令。修改安装、卸载和回退流程时同时核对这三个入口。Logo 复用 `frontend/src/v1/favicon.svg`，主题变量在 `styles.scss`，浏览器保留 `ag.theme`。

## 1.3.0 升级与插件回归

数据库版本仍为 11。ARM64 跨版本升级和回退范围见[预发布阶段记录](backend-rust/TESTING.md#130-beta1-验证)。

- 在全新、可丢弃的隔离 systemd 环境中准备好本地发布包，以 root 运行 `AG_DISPOSABLE=yes bash backend-rust/tests/install-smoke.sh --upgrade`。脚本安装插件，模拟启动失败，检查自动回退和正常升级后插件仍可执行，最后卸载插件。
- 跨版本测试只在专用测试机进行。先安装旧面板和旧插件，确认有 `/root/.armguard-install-test` 标记并提供可用的测试密码，再以 root 运行 `AG_DISPOSABLE=yes bash backend-rust/tests/upgrade-smoke.sh`。脚本核对插件文件和启用标记。随后单独更新插件并手动回退面板，确认新插件可用，旧会话已注销，历史升级任务不会重放。
- 更新独立插件时，对比前后的服务进程编号、节点链接、证书和共享 443 流量。续期部署钩子异步执行，完成后再核对实时握手和磁盘证书序列号。

## 1.3.0-alpha.3 任务恢复

- `backend-rust/src/jobs/recovery.rs` 在调度器启动前处理遗留任务。只保留与计划编号、所有者及手动标记都匹配的排队任务。升级状态由 systemd 提供，恢复快照前先将历史升级记录标为中断。
- `POST /api/v1/tasks/{id}/retry` 仅管理员可用，只支持当前同类最后一条失败或中断的面板备份和网站备份。网站备份详情的第一个字段是域名，读取后再次校验。变更详情格式时需考虑旧记录。检查原编号和插入新任务通过同一条 SQL 完成。计划重试继续使用 `/schedules`。
- `src/schedules/artifacts.rs` 维护副本生成、重传及清理，调度与事务留在 `schedules.rs`。`src/system_files/transfer.rs` 维护分片协议。前端任务建议由 `job-help.ts` 提供，页面等待统一走 `JobFeed`。
- [跨版本验证范围](backend-rust/TESTING.md#130-alpha3-开发验证)包括本地包升级、手动回退、启动失败后自动回退、再次升级及插件版本保留。

## 1.3.0-alpha.2 插件和后台任务

- 网站管理服务不再编入 Xray 业务代码。插件入口为 `src/bin/armguard-xray.rs`，按请求启动，标准输入输出使用现有 Admin / Reply JSON 协议。`--plugin-info` 输出名称、协议号、架构、版本。修改协议时保留旧插件兼容性。公共网站类型和检查在 `web_common.rs`，配置生成在 `site_render.rs`，共享路由只读解析在 `shared_443.rs`。
- `deploy/install-plugin.sh` 负责校验、互斥、原子替换和失败撤销。面板包保留离线副本，已安装插件位于 `/opt/armguard-v1/plugins`。1.4.1 及以前的界面随面板发布。1.3 和 1.4.0 在线更新查面板最新稳定版，1.4.1 起改查独立发布的同架构插件，服务端重新校验目标版本和摘要，使用 `xray_update` 任务。禁止将用户传入的路径或 URL 作为在线插件来源。
- 更新服务将任务编号传递给安装器。仅当编号、运行状态、类型和目标版本都匹配时跳过该任务的空闲检查。alpha.1 的更新服务不会传递任务编号，从该开发版升级请使用命令行 `sudo ag update 文件路径 SHA256`。
- 后台写操作优先使用 `backend-rust/src/jobs/runner.rs` 的 `Task::start`。先鉴权和校验，再按 `kind` 预留运行位置。任务详情和审计中只能保存可公开给管理员的说明，不要保存请求正文、凭据或下载地址。计划任务仍由调度器原子维护排队、取消与重试。
- `POST /api/v1/copies` 的备份和恢复传 `background: true` 时返回 `task_id`，省略时沿用同步响应。归档读写与旧格式兼容逻辑见 `hosting/site_copies.rs`。
- `panel_update` 使用 `scope: "background"` 接入任务中心。运行中的任务用 `detail` 保存目标版本，面板重启后由 `hosting/panel_update.rs` 只查询 systemd 更新结果。服务报告成功且当前运行版本匹配才标记完成。其余运行中任务在重启后标为中断。
- 前端从 `JobFeed.wait` 订阅进度，页面销毁时取消订阅。任务列表最多 50 条，缺少正在等待的任务时再单独查询。Docker 的资源采样由 `docker-stats.ts` 管理。
- `backend-rust/src/plugins.rs` 负责网站和插件的交互，普通 HTTPS 预检走 `prepare_https`。默认构建带 Xray。可在 `backend-rust` 下用 `cargo test --locked --bin armguard-web --no-default-features` 检查无插件构建。该构建会隐藏插件入口。已生成的共享 443 路由仍由网站模块校验，新增共享 HTTPS 站点的预检需要可用的管理插件。现有共享 443 主机继续使用完整构建。

## 日常维护

宿主机列表和回收站通过 `target` 传递 `偏移量:页大小`，旧请求只传偏移量时仍取 500 项。数据库安装步骤由 `deploy/initialize.sh` 和 `deploy/install-native.sh` 标记，任务与商店复用 `module_jobs.rs` 的提示。构建前端后，可在具备 playwright-core 和 Chromium 的环境运行 `node backend-rust/tests/daily.cjs`，用模拟接口检查文件、商店和终端交互。可通过 `CHROME_PATH` 指定浏览器。

## 近期入口变更

- **登录保护**　`login_guard.rs` 处理直连和本机代理来源、拼图、封禁与管理操作。登录接口在密码验证前检查挑战，拼图绑定来源和用户名。数据库版本 11 持久化最多 4096 个失败来源和 32 个可信 IP，临时表仅保留最近 1024 个拼图。保留旧账号阈值作为跨来源拼图触发条件，IP 阈值固定。修改数据库版本时同步核对安装、备份恢复和升级用例。仅在独立测试实例验证封禁。

- **首次登录**　`auth.rs` 在管理员成功登录后删除 `initial_admin_password`，以空文件 `initial_password_pending` 保留改密提醒。改密和命令行重置会清理两者。旧版本升级时根据管理员成功登录审计记录清理遗留明文。发布测试在同一次运行中执行 `tests/install-smoke.sh --upgrade`，只在测试进程内传递临时密码，禁止打印安装输出。
- **设置与账户**　`frontend/src/v1/routes.json` 将 `account` 保留为「设置」的别名。`routes.ts` 使用绝对地址 `/security?tab=account` 跳转，避免丢失查询参数。`main.ts` 和 `console.html` 管理导航及改密表单，`panel-settings.ts` 管理设置分类。管理员默认打开系统工具，只读用户只显示账户。保留 `security` 和 `account` 两个入口保留字。回归用例见 `backend-rust/tests/experience.cjs`、`interface.cjs` 和 `responsive.cjs`。
- **网站初始化**　商店首次安装 Nginx 时从浏览器主机名识别面板域名。IP 和 localhost 对应空字符串。`backend-rust/deploy/initialize.sh` 支持无域名初始化，修复安装时保留已有 `web.json`。网站服务将主域名和附加 HTTPS 入口合并去重，返回 `panels` 列表，同时保留旧客户端使用的 `panel` 和 `certificate` 字段。修改时一起检查主域名、别名和反向代理目标的冲突处理。

## Xray 插件开发范围

Xray 管理是独立于四个基础应用的可选插件，面向个人用户的单机多节点管理。接手前请阅读 `docs/XRAY-PLAN.md` 中的「明确不开发的功能」。这七项已永久排除，不列入后续版本或待办清单。

- 前端 `frontend/src/v1/xray/` 由应用商店延迟加载，无独立路由。独立页面将二维码库打包在插件中。请求经 `POST /api/v1/admin` 的 `op=xray` 进入管理员套接字。请求体的 `content` 可能包含密钥，审计只记录操作名。
- Rust 代码在 `backend-rust/src/xray/`。`service.rs` 处理实例、版本切换和失败自动回滚，`releases.rs` 处理 GitHub 资产，`nodes.rs` 处理入站和分享，`certs.rs` 处理证书，`targets.rs` 处理手填目标的地址与兼容性检查。`armguard-web --xray-check` 用于只读发现和校验，`--xray-renew` 供 Certbot 部署钩子使用。
- 操作通过 `/run/armguard-xray.lock` 串行执行。配置或内核变更前仅记录上一份 `previous`。旧版 `initial`、`backup`、`version` 文件仅供清理内核时识别引用。已移除 `detach`、`backup`、`restore` 操作及 `inspect` 的快照字段。新装实例的 systemd 服务为 `armguard-xray.service`。内核在 `/opt/armguard-xray`，管理数据与实际配置位置见用户手册。禁止提交业务配置、分享链接和证书密钥。
- 最小验证可先运行 `cargo test --manifest-path backend-rust/Cargo.toml --locked --bin armguard-xray xray` 与 `npm run build:v1`。独立空白 systemd 客机上的集成测试说明见 [验证记录](backend-rust/TESTING.md)。

### 共享 TCP 443

网站联动内置防火墙的入口在 `armguard-web.rs`。网站启用时先检查端口，再在 Nginx 重载成功后提交规则。签发前同时检查 TCP 80、443，涉及 Xray 迁移时先预检冲突。网站工作进程在既有防火墙锁下通过 `firewall.rs` 校验并应用规则，不改 systemd 启动单元或转发参数。不要将防火墙锁持有到 Certbot 网络请求结束。测试缺少放行规则的场景请使用隔离网络，避免中断在用端口。

`xray/shared.rs` 负责检查 SNI、生成 Stream 配置和切换托管站点。节点配置先持有 Xray 锁，再以非阻塞方式获取网站策略锁。网站签发通过管理员通道预检并按需迁移，随后才进入网站服务。保留 `previous` 和 `previous-nginx` 用于本次回滚。禁止在测试记录中写入真实实例的连接参数。

Nginx 通过 `modules-enabled/zz-armguard-443.conf` 读取共享路由。节点使用回环端口，网站使用 Unix 套接字，均接收 PROXY 协议。调整 `armguard-web.rs` 的 HTTPS 监听模板时，必须同步检查 `shared.rs` 的直接监听匹配和反向恢复。验证新增、重载、同名冲突、最后一个节点停用和再次启用。

## 接手和分支

```sh
git fetch origin --prune
git status -sb
git log --oneline --left-right --cherry-mark origin/main...HEAD
git switch -c fix/short-description origin/main
```

开始前单独保留已有工作。若本地分支和远端出现同内容不同哈希的提交，先建本地归档分支，分别比较提交和最终文件树。只在新分支迁移确认缺少的改动。不要将完整旧分支再次合入或强推公共主线。合并前检查 `git diff --check origin/main...HEAD` 和文件清单。

这次对齐以 `9d0e32b` 为基线。旧本地分支的最终树与该提交只差 6 个 0.x 文件。它们保留在原机器的本地归档中，未重新带入 Rust 主线。历史版本可按 Git 标签检出。

## 从源码运行

使用 Linux 或 WSL 的 Linux 文件系统。CI 使用 Node.js 22、Rust 1.85.1、Python 3.11 以上及 Bash。构建机需要 C 编译器等基础工具。服务器安装发布包无需 Node.js。

```sh
npm --prefix frontend ci --no-audit --no-fund
npm run build:v1
export ARMGUARD_WEB_DIR="$PWD/frontend/dist-v1"
bash backend-rust/tests/check-consistency.sh
cargo test --manifest-path backend-rust/Cargo.toml --release --locked --bins
cargo build --manifest-path backend-rust/Cargo.toml --release --locked
```

`npm start` 构建前端并在本机启动开发面板，默认使用 `backend-rust/target/dev-panel` 独立状态，初始密码在该目录的 `initial_admin_password`。`npm run dev` 单独启动 3000 端口的 Angular 开发服务器，需配合本机后端。勿将开发实例指向已有安装的状态目录。完整主机管理需要安装 systemd 单元。

## 修改入口

| 范围 | 位置与边界 |
| --- | --- |
| 面板服务 | `backend-rust/src/main.rs` 注册 HTTP、HTTPS 和任务，`auth.rs` 处理账号会话，`entry.rs` 处理入口，`tls.rs` 提供 TLS，`terminal.rs` 处理 PTY |
| 系统操作 | `hosting.rs` 接受管理员请求。`armguard-admin.socket` 按需启动 `armguard-web --system`，由 `admin.rs` 分发。`firewall/nft.rs` 生成规则，`ssh_mgr/` 包含账号、日志、Fail2ban，`toolbox/` 包含 DNS、Hosts、内存、系统和软件源操作 |
| 网站与数据 | `src/bin/armguard-web.rs` 负责网站与系统操作，`src/bin/armguard-ops.rs` 负责数据库和容器。修改协议时一起检查 `ops_protocol.rs`、`ops/` 和界面调用。保留旧引擎备份标识 |
| 界面 | `frontend/src/v1/main.ts`、`console.html` 是入口和导航。`routes.json` 同时供前端和 Rust 构建使用。`host-security` 管理防火墙，`ssh-settings` 管理 SSH，`feedback.ts` 提供加载、错误和成功反馈 |
| 部署 | `backend-rust/deploy/setup.sh` 校验下载包，`manage.sh` 负责安装升级回退，`control.sh` 提供 `mintpanel`、`armguard` 和 `ag` 命令。`install-data.sh` 仍由兼容初始化路径引用 |
| 状态 | 默认程序目录 `/opt/armguard-v1`，状态目录 `/var/lib/armguard-v1`，升级快照 `/var/backups/armguard-v1`。不要提交任何运行时状态 |

## 按风险验证

- 文案或导航改动检查生产构建和受影响页面。新增路由检查别名、入口保留字和深链接。弹窗错误留在弹窗，文件传输保留实际字节进度。
- 核心逻辑按模块运行 Cargo 测试。`backend-rust/tests/live.py` 需要独立的本地 release 二进制。安装和升级脚本只能在可销毁系统执行。
- 主机测试使用全新私有网络虚机，预装 nftables 和 ssh.service，保留宿主控制台。仅在该虚机创建 `/root/.armguard-security-test`，以 root 运行 `AG_DISPOSABLE=yes python3 -B backend-rust/tests/host-security.py enable HTTPS端口`。从外部登录 22 和 2223，执行 `move` 后验证 2222、HTTPS 及旧端口状态，最后执行 `restore` 并复查 22。`keys` 单独验证托管密钥，仅用于没有个人密钥的临时系统。另可执行 `swap` 验证临时挂载记录保留。
- 界面验收用 `backend-rust/tests/showcase.cjs`，需要 Playwright Core 及 Chromium。将隔离实例 HTTPS 转发到本机，标准输入传入包含 `url`、`entry`、`password` 的 JSON，入口无需前导斜杠。`CHROME_PATH` 可指定浏览器，`AG_SCREENSHOTS` 可指定截图输出目录。只用虚拟主机名和测试数据，逐张检查后再提交。该脚本容许测试证书，证书信任须另行验证。
- 资源使用 `sudo ag observe 24` 与 `sudo ag report`，记录版本、架构、时长、主进程切换次数和采样范围。

## 构建与发布

1. 同步 `backend-rust/Cargo.toml`、`Cargo.lock`、根目录与 `frontend/` 下的 `package.json` 和 `package-lock.json`，包含锁文件根包。更新 CHANGELOG、用户手册、测试记录及 `deploy/release-notes.sh`。
2. [.github/workflows/linux.yml](.github/workflows/linux.yml) 中普通主线推送运行一致性检查。命中路径的 PR 还会构建 Linux 包并验证 ARM64 和 AMD64。手动运行完整工作流还会检查从 1.0.0、1.3.0、1.4.0、1.4.1、1.4.2 和 1.4.3 的迁移，不发布。
   - GitHub 临时主机可能允许所有用户写入 /opt。工作流先确认该目录归 root 所有且没有安装面板，然后只在这些临时主机收紧目录写权限。管理程序继续逐级检查插件所在目录。排查插件未就绪时可用 `sudo namei -l /opt/armguard-v1/plugins/armguard-xray` 检查路径，勿在用户主机盲目修改共享目录。
3. 发布前检查三架构包、回退与重试、安装命令及清单。经确认后推送与版本完全一致的 `v1.*` 标签才会创建 Release。带 alpha、beta、rc 后缀的标签会标记为预发布，不替换稳定版。禁止覆盖现有标签与发布资产。
4. 正式发布后，下载 Release 的安装器、Linux 包和校验文件，核对发布资产摘要及包内清单。标签工作流会重新打包，不能直接沿用候选安装器的校验值。确认程序与实测版本一致后，再同步首页安装链接、安装器 SHA-256、升级链接和 Linux 压缩包 SHA-256。首页的安装和升级命令分别使用安装器和压缩包的摘要。

v1.2.1 构建期间 GitHub Actions 提示 `actions/checkout@v4` 和 `actions/download-artifact@v5` 使用旧版 Node.js 运行时。后续维护工作流时核对相关 Action 版本，保留安装与回退验证。
