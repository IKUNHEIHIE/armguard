# ArmGuard 1.2 代码审查与交接

审查范围为 `2c4eb4f..9d0e32b`，从 alpha.3 的第一批改动到 alpha.9。`git diff --shortstat 2c4eb4f 9d0e32b` 为 67 个文件，新增 9359 行、删除 876 行，包含文档、清单与锁文件。统计取两个版本的文件差异，避免把中间反复修改计作多份代码。

## 审查结论

| 版本与代码 | 检查重点及处理 | 验证边界 |
| --- | --- | --- |
| alpha.3 · `ops/docker.rs`、`ops/recreate.rs`、`ops_protocol.rs`、`resources` | 处理无标签容器的归属解析，移除普通容器保留匿名卷。原镜像标签漂移需显式确认更新。重建保留只读、日志和安全选项，拒绝无法保留的特殊权限、设备、临时挂载和不兼容端口组合 | 临时 Redis 容器实测设置、重建、删除与卷保留。复杂自定义网络和共享数据不在此结论内 |
| alpha.3 · `module_*`、`database-modules`、`store` | 新商店和建库页只列原生引擎及 SQLite。保留旧引擎的备份标识、协议和升级数据。移除仍依赖 MySQL 商店入口的旧界面用例 | 核对前后端引擎列表及未安装时的入口。旧数据库业务迁移需独立核验 |
| alpha.4 · `admin.rs`、`hosting.rs`、`toolbox/` | 对照管理员请求、耗时操作和审计分类。拆分 DNS、内存、Hosts、系统设置和镜像源。APT 更新失败区分原文件为空与不存在。Swap 仅修改带托管标记的条目，内存盘和 Swap 共用挂载表写锁 | 非托管文件和挂载记录回归。未修改测试宿主机的真实 DNS、Swap 或软件源 |
| alpha.4 · `firewall.rs`、`firewall/nft.rs`、`panel_access.rs` | 规则写入串行化，读取异常时保留状态。先运行 nft 校验，过滤与转发表在同一事务更新。管理端口拒绝冲突检查，保护最后一条放行规则。启用转发时同步处理目标端口。附加入口放行失败恢复原配置 | 私网外部实连与规则重载。来源限定、云安全组、Docker 转发链和远端路由仍需用户单独核对 |
| alpha.4 · `ssh_mgr.rs`、`ssh_mgr/`、`ssh-settings` | SSH 先校验配置和有效端口，放行后重启并检查监听，异常尝试回退。托管密钥独立命名，拒绝覆盖。分离账号、日志和 Fail2ban，修复分页未重新计算 | Debian ssh.service 新旧端口与授权公钥验证。未在 Ubuntu ssh.socket 实机或 Fail2ban 封禁下验证 |
| alpha.4 · `routes.json`、`build.rs`、`web.rs`、`backups`、`schedules`、`records` | 对照导航、历史地址、旧 `backups` 别名、任务计划与执行记录。检查构建清单与真实页面，调整合并后的用例。复用 `ag-feedback`，弹窗保留操作上下文 | 前端生产构建和浏览器检查。未执行所有历史端到端脚本 |
| alpha.5 至 alpha.7 · `setup.sh`、`manage.sh`、`main.rs`、`tls.rs` | 核对初装输出、自签 IP 证书、随机监听与升级环境继承。提前拒绝非法端口和保留入口。避免把安装输出复制到公开文档 | 全新安装、证书信任与端口切换。未进行公有 CA 签发 |
| alpha.8 至 alpha.9 · `control.sh`、`entry.rs`、`auth.rs`、`security` | CLI 和浏览器入口原子替换，审计不记录入口值。改端口先同步防火墙，重启后检查 HTTPS，失败恢复服务配置。应急操作在管理服务停用时同时停止旧规则开机重放 | 入口冲突、轮换、Cookie 失效、CLI 切换和两种应急关闭路径。安全入口不替代身份验证 |
| alpha.9 · `terminal.rs`、`panel-settings` | 保留产品要求的完整隔离、共享网络和直接 Shell 三种模式。直接 Shell 在工作区启动，沿用 `ag-panel` 文件访问权限、systemd 和 prlimit 边界。文档不再承诺始终隔离 | 真实浏览器通过 HTTPS 登录和收发终端命令。仅覆盖本机自动选中的模式 |
| 跨版本 · 依赖、脚本、CI、测试和文档 | 移除已停用的 Node 后端、旧 Angular 入口、未引用的激活脚本和过时用例，保留当前构建链及兼容初始化。修复并发测试中目录锁短暂占用导致启动失败，最多重试 5 次，每次 20 ms | 一致性脚本、生产构建、Rust release 测试。完整发布矩阵需另行触发 |

## 复核建议

- 使用 `git diff 2c4eb4f 9d0e32b -- 路径` 查看原改动，再查看 `git diff 9d0e32b HEAD -- 路径` 核对处置。旧版 Node 防火墙逻辑未移植到 nftables。
- 更改 SSH 端口后旧放行规则不会代替人工清理。先用第二个会话验证，再核对旧端口和外部访问策略。应急模式若遇到管理服务不可用会保留磁盘状态，修复后需要核对再同步。
- [实测数据](../backend-rust/TESTING.md) 区分当前候选与旧机记录。[路线图](../ROADMAP.md) 列出 RC 前的验证范围。本次审查不代表对每种主机配置做了动态测试。
