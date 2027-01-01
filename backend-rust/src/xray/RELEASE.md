## Xray 管理插件 1.5.1

本版需要 MintPanel 1.4.2 或更高版本加载独立管理页面。更新插件保留现有节点和 Xray-core。

- 新建节点默认进入「快速创建」。六个常用预设一键填入推荐参数，切到「自定义创建」后可继续修改。编辑和克隆已有节点直接打开完整表单。
- 节点卡片集中显示协议、传输、连接地址与监听状态。可直接复制链接、查看二维码、编辑和启停，也可按传输方式搜索。
- 在自定义表单选择 TCP、XHTTP 或 WebSocket。VLESS + REALITY 支持 XHTTP。WebSocket 会自动选择 TLS，使用 HTTP/1.1。
- XHTTP 默认使用自动模式。可修改传输路径、HTTP Host，在「高级参数」中修改模式。切换到 HTTP 传输会停用节点所有设备的 Vision，请重新导入链接。
- Xray-core 26.12.31 已提示 WebSocket 和 VMess 弃用。部分客户端需要手动核对 VMess + XHTTP 参数。

在「应用商店 → Xray 管理 → 管理插件 → 检查插件更新」中选择 1.5.1 并确认更新。更新完成后管理页面会自动重新加载，无需升级 MintPanel 1.4.2。

### 离线更新与回退

下载对应架构的 `mintpanel-xray-v1.5.1-架构` 和同名 `.sha256`，核对来源和摘要，运行 `sudo mintpanel plugin xray update 文件路径 SHA256`。回退时改用此前可用的可信插件包与对应摘要。操作后在管理页点击「刷新」或重新进入。

ARM64、AMD64 提供原生构建，ARMv7 仅交叉构建。面板安装与升级见[项目首页](https://github.com/IKUNHEIHIE/MintPanel)。
