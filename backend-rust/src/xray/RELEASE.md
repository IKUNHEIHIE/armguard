## Xray 管理插件 1.5.0

在 [MintPanel 1.4.2](https://github.com/IKUNHEIHIE/MintPanel/releases/tag/v1.4.2) 或更高版本打开「应用商店 → Xray 管理 → 管理插件 → 检查插件更新」，确认更新至 1.5.0。任务完成后管理页面会自动刷新。无需升级面板或重启 Xray-core，已有节点保持原配置。

- 新建时选择 VLESS、VMess 或 SOCKS5。VLESS 默认启用 Vision，REALITY 可自动推荐回落域名。两种 TLS 组合均可匹配证书并按域名共享 443。
- VMess + TLS 供旧客户端兼容使用。Xray-core 26.12.31 已提示 VMess 弃用。使用自签证书时，VMess 客户端需要单独信任对应公开证书。
- SOCKS5 默认只监听本机，自动生成账号密码。请妥善保管链接和二维码。SOCKS5 本身不提供加密，请勿向不可信网络开放。

新建节点时若未能识别服务器地址，可展开「修改连接」手动填写。使用 IP 证书时需要独立端口。详见[节点创建指南](https://github.com/IKUNHEIHIE/MintPanel/blob/xray-v1.5.0/backend-rust/GUIDE.md#按协议创建节点)。

### 离线更新与回退

下载对应架构的 `mintpanel-xray-v1.5.0-架构` 和同名 `.sha256`，核对来源和摘要，运行 `sudo mintpanel plugin xray update 文件路径 SHA256`。回退时改用此前可用的可信插件包与对应摘要。操作后在管理页点击「刷新」或重新进入。

ARM64、AMD64 提供原生构建，ARMv7 仅交叉构建。面板安装与升级见[项目首页](https://github.com/IKUNHEIHIE/MintPanel)。
