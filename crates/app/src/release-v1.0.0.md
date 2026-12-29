## Stratum v1.0.0

### 品牌升级：正式更名为 Stratum

- 原 **CloudStorage** 正式更名为 **Stratum**，全面统一应用名称、二进制名、菜单栏、命令面板、HTTP User-Agent、自动更新器、Homebrew Cask（`Casks/stratum.rb`）与设计规范文档。
- 定稿应用 Bundle ID 为 `io.stratum.app`，Keychain Service 为 `io.stratum.app.credentials`，应用数据目录调整为 `~/Library/Application Support/Stratum/`。

### 全新浅 / 深双模 macOS 应用图标

- 采用全新「玻璃晶格叠层」设计语言，提供 1:1 像素对齐的浅色（瓷白钛银）与深色（深邃石墨）两套 1024px 高精度图标。
- 打包流程接入 `actool` 编译原生双模 `Assets.car` + `AppIcon.icns`，Finder / Launchpad 静态图标即可随系统外观自适应。
- 运行时监听外观设置（跟随系统 / 浅色 / 深色），通过 `NSApplication.setApplicationIconImage:` 实时同步 Dock 图标与「关于 Stratum」面板图标。

### 老用户平滑迁移说明

- **数据与账号零丢失**：首次启动 `Stratum.app` 时，若检测到旧目录 `~/Library/Application Support/CloudStorage/` 中的账号库或设置文件，会自动非破坏性迁入 `Stratum/`；Keychain 读取也会自动回退旧 service 并平滑迁入新条目（删除账号时双边清理）。
- **跨名升级提示**：因应用包名与 Bundle ID 变更，旧版 `CloudStorage.app (0.6.0)` 无法通过应用内自动更新直接升级；请下载本版本全新安装 `Stratum.app`，此后 Stratum 内部自动更新无缝衔接。

## 安装

下载 `Stratum-v1.0.0-macos-arm64.zip`，解压后将 `Stratum.app` 拖到「应用程序」。需要 macOS 14 或更新版本及 Apple Silicon。安装包采用 ad-hoc 签名，未经 Apple 公证。若首次打开被系统拦截，可到「系统设置 → 隐私与安全性」选择「仍要打开」。

SHA-256 `705404652cf22d144d526420c094a14e4cb3758da6f5df9cef006aca96f774eb`