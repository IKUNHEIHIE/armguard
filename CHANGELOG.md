# 版本记录

## 未发布 · Xray 扩展插件

- 应用商店增加可选 Xray 管理，支持 AMD64、ARM64 官方内核、原生实例接管、多文件配置、版本固定与回退。
- 支持 VLESS + REALITY、VLESS + TLS、多节点、设备凭据、链接与本地二维码，以及单入站 JSON 编辑。
- 增加 Certbot 证书匹配、签发与续期同步，支持自签和导入证书，在通知中心提示证书到期与同步失败。

## 1.2.0-beta.1 · 开发中

- SSH 修改端口时预检监听和配置，先同步防火墙再切换，重启异常尝试恢复。防火墙先检查规则，再以同一事务更新过滤和转发表。CLI 改端口失败恢复原服务文件。
- 保护既有 SSH 密钥、未托管的 Swap 文件及挂载记录 和容器卷。容器重建检查镜像、网络和无法保留的配置。入口更新原子写入，审计不记录路径值。
- 拆分系统工具、SSH 账号、登录日志、Fail2ban 和 nftables 生成器。前端分离 SSH 组件并统一常用操作反馈。修复 SSH 登录记录分页不刷新。
- 清理旧 Node.js 后端、旧前端、过时脚本和依赖。更新安装手册、开发交接和演示截图。详见[审查记录](docs/REVIEW-1.2.md)。

## 1.2.0-alpha.3 至 alpha.9

| 版本 | 主要变化 |
| --- | --- |
| alpha.9 | 浏览器编辑入口、登录安全页面、Web 终端三级兼容模式 |
| alpha.8 | 入口路径与 CLI 菜单 |
| alpha.7 | 新装随机 HTTPS 端口 |
| alpha.6 | 内置自签名 IP HTTPS |
| alpha.5 | 安装后显示访问方式 |
| alpha.4 | 主机安全、系统工具、任务与备份整合、路由一致性检查 |
| alpha.3 | Docker 容器编辑及镜像批量操作，精简旧数据库入口 |

## 1.2.0-alpha.1 至 alpha.2

APT 原生 MariaDB、PostgreSQL、内存与常用参数、配置恢复和同系列更新。移除商店容器模板，保留已部署数据。

## 已发布稳定版

- [v1.1.0](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.1.0) · 基础应用设置、任务跟踪、面板管理和 1.0 升级兼容。
- [v1.0.0](https://github.com/IKUNHEIHIE/armguard/releases/tag/v1.0.0) · Rust 核心与 Angular Material 面板首次正式发布。
