## Xray 管理插件 1.5.0-alpha.1

本版为独立插件预发布版本。需要 [MintPanel 1.4.2](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.4.2) 或更高版本加载新页面。进程协议和页面协议仍为 1。更新插件会保留 Xray-core 和已有节点。

- 新建时选择 VLESS、VMess 或 SOCKS5。VLESS 默认启用 Vision，REALITY 可自动推荐回落域名。两种 TLS 组合均可匹配证书并按域名共享 443。
- VMess + TLS 供旧客户端兼容使用。Xray-core 26.12.31 已提示 VMess 弃用。使用自签证书时，VMess 客户端需要单独信任对应公开证书。
- SOCKS5 默认只监听本机，自动生成账号密码。请妥善保管链接和二维码。SOCKS5 本身不提供加密，请勿向不可信网络开放。

在线更新只跟踪正式版本。预发布包请按以下步骤手动更新。

### 离线更新与回退

下载对应架构的 `mintpanel-xray-v1.5.0-alpha.1-架构` 和同名 `.sha256`，核对来源和摘要，运行 `sudo mintpanel plugin xray update 文件路径 SHA256`。回退时改用此前可用的可信插件包与对应摘要。操作后在管理页点击「刷新」或重新进入。

ARM64、AMD64 提供原生构建，ARMv7 仅交叉构建。面板安装与升级见[项目首页](https://github.com/IKUNHEIHIE/MintPanel)。
