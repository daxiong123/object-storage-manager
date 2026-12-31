<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/ui/assets/app-icon-dark.png">
    <img src="crates/ui/assets/app-icon-light.png" width="112" height="112" alt="">
  </picture>
</p>

<h1 align="center">Stratum</h1>

<p align="center">
  macOS 原生对象存储客户端，支持七牛 Kodo、阿里云 OSS 和腾讯云 COS。
</p>

<p align="center">
  <a href="https://github.com/daxiong123/Stratum/releases">下载应用</a> ·
  <a href="#快速上手">快速上手</a> ·
  <a href="#快捷键">快捷键</a> ·
  <a href="#本地开发">本地开发</a>
</p>

在一个窗口里切换多个云账号，像用 Finder 一样浏览文件。把文件拖进目标目录，按空格预览，打开文本就能直接编辑。写文档时，可以粘贴截图，上传后直接拿到 Markdown 图片链接。

**运行环境**　macOS 14 Sonoma 及以上，Apple Silicon（arm64）。

**当前版本**　[Stratum 1.2.0](https://github.com/daxiong123/Stratum/releases/tag/v1.2.0) 支持在菜单栏查看传输进度、用绑定的 CDN 域名分享文件，以及粘贴截图后直接复制 Markdown 链接。[查看本版更新](crates/app/src/release-v1.2.0.md)

## 安装

使用 Homebrew 安装发行版。

```sh
brew install --cask daxiong123/tap/stratum
```

也可以从 [GitHub Releases](https://github.com/daxiong123/Stratum/releases) 下载以 `-macos-arm64.zip` 结尾的压缩包，解压后将 `Stratum.app` 拖入「应用程序」。

当前发行包采用 ad-hoc 签名，尚未经过 Apple 公证。若 macOS 阻止首次打开，请先确认下载来源和版本。确认信任该应用后，可在「系统设置 → 隐私与安全性」中选择「仍要打开」。

<details>
<summary>更新、迁移与卸载</summary>

在 Stratum 应用菜单中选择「检查更新…」。应用会在安装前校验更新包，确认安装后重启。通过 Homebrew 安装的用户也可以在终端升级。

```sh
brew update
brew upgrade --cask daxiong123/tap/stratum
```

从 CloudStorage 0.6.0 迁移时，请先完成传输、备份重要文件，再单独安装 Stratum。首次启动会迁移旧账号库和设置。请核对账号、队列和钥匙串授权。

卸载 Homebrew 安装的应用可运行 `brew uninstall --cask stratum`。手动安装的应用可从「应用程序」移到废纸篓。卸载应用会保留[本机数据](#本机数据)。如需一并移除账号凭据，请在卸载前先在 Stratum 中删除对应账号。

</details>

## 快速上手

1. **添加账号。** 按 `⌘N`，或点侧栏「账号与空间」旁的 **＋**。选择服务商，填写显示名称、AccessKey 和 SecretKey。腾讯云用户在 AccessKey 栏填写 `SecretId`。SecretKey 只保存在 macOS 钥匙串。
2. **进入空间。** 单击账号展开空间（Bucket），选择空间，双击文件夹进入目标目录。双击账号可以修改账号信息。
3. **上传文件。** 从 Finder 拖入文件或文件夹，也可以按 `⌘U` 选取文件。上传前若发现同名文件，Stratum 会保留扩展名并追加编号，例如 `cover (1).png`。
4. **查看结果。** 点窗口右上角的传输图标，展开批次。1.2.0 中可在成功行点「复制链接」，或从「更多…」复制对象 Key、复制 Markdown、在云端显示实际上传的文件。

找不到某个操作时，按 `⌘K` 输入动作名称，例如「添加账号」「高级搜索」或「分享域名」。如果无法列出空间，请检查密钥和账号的空间列举权限。

## 浏览与编辑

**查找文件。** 按 `⌘F` 输入前缀并回车，搜索会查询云端尚未加载的对象。在 `docs/` 目录输入 `images/` 会查找 `docs/images/`，输入 `/images/` 则从空间根目录查找。按 `Esc` 清除搜索。搜索期间上传文件仍以面包屑显示的目录为准。

**筛选与收藏（1.2.0）。** 点搜索框旁的筛选按钮，组合使用范围、名称、前缀、扩展名、大小和修改日期。看到「尚未查完」时，可以继续搜索。点面包屑旁的星标收藏当前目录，下次从侧栏或 `⌘K` 直达。

| 想做什么 | 操作 |
| --- | --- |
| 查看属性 | 右键文件选择「详情」。1.2.0 支持按 `⌘I` 打开，可查看存储状态、响应头、自定义元数据和当前分享方式 |
| 预览文件 | 按空格或双击文件。图片支持双指缩放和拖动，PDF、Office 文档和视频可用 Quick Look 打开 |
| 编辑文本 | 在预览中修改不超过 2 MiB 的文本，按 `⌘S` 保存并上传。检测到云端变化时可先比较差异。未提交的草稿只保留在本次运行中 |
| 上传文件夹 | 拖入文件夹或从「上传」菜单选择文件夹。保留目录层级，跳过空目录和符号链接 |
| 下载文件夹 | 选中一个文件夹，点「下载」，核对扫描结果和总大小，确认后按原目录层级保存 |
| 批量操作 | 按住 `⌘` 点选多个文件，或按住 `⇧` 连选。右键已选文件可操作整个选区 |

下载时默认保留本地同名文件。单文件「另存为」可以明确选择替换。执行云端移动或删除前，请核对确认框中的完整路径，尤其是跨目录搜索到的同名文件。

## 分享链接与刷新 CDN

以下操作适用于 **1.2.0**。对象 Key 是文件在空间内的完整名称，例如 `docs/images/cover.png`。要把文件发给他人，请复制链接。脚本或 API 需要对象名称时，复制原始 Key 即可。

### 选择分享域名

进入目标空间，在工具栏打开「更多 → 分享域名…」，选择已绑定的域名和访问方式。Stratum 按账号和空间保存选择。自动发现域名需要读取 CDN 域名及回源配置的权限。

| 使用场景 | 选择与限制 |
| --- | --- |
| 公开图片、网站资源 | 确认资源允许匿名访问后，选择公开 CDN 域名。公开链接不附带过期时间 |
| 临时分享私有文件 | 七牛使用已核验的业务域名签名。OSS 和 COS 使用各自的存储端点签名 |
| 手动指定域名 | 填写 HTTPS 域名，例如 `cdn.example.com`，不带路径。仅用于公开链接，不能用于签名或刷新缓存 |

- **临时改一次有效期。** 选「复制其他链接…」，为这次签名设置 1 秒至 7 天的有效期。默认有效期为 1 小时，可在「设置 → 通用」修改。
- **批量复制。** 多选文件后右键复制链接或对象 Key，最多 500 项，按列表显示顺序逐行排列。部分链接生成失败时，可重试失败项，或明确选择只复制成功项。
- **保护剪贴板。** 默认在复制签名链接 60 秒后尝试清除原内容。期间复制了其他内容，Stratum 会保留新内容。清理剪贴板不会让已发出的链接提前失效。

### 将截图插入 Markdown

将截图复制到剪贴板，进入目标目录，在文件列表中按 `⌘V`。核对缩略图、保存位置和文件名，选择「上传」或「上传并复制 Markdown」。图片以 PNG 上传。若上传期间复制了其他内容，完成后可从传输成功行重新复制 Markdown。

已有图片也能通过右键「复制为 Markdown」插入文档。例如，使用公开域名分享 `docs/images/cover.png` 时，复制的内容如下。

```markdown
![cover](<https://cdn.example.com/docs/images/cover.png>)
```

**签名链接到期后，文档中的图片也会失效。** 长期公开的文档宜使用允许公开访问的资源。

### 刷新缓存

更新资源后，选中需要刷新的文件，右键选择「刷新 CDN 缓存…」。每次最多刷新 20 个文件 URL。核对域名、地址和配额提示后再提交。`⌘R` 只刷新文件列表。

从「更多 → CDN 刷新记录」查看本次运行的结果。「已受理」表示厂商已接收请求。结果未知时，请先在厂商控制台核对，避免重复消耗配额。退出应用后，云端任务仍可能继续执行。

## 传输与恢复

点右上角传输图标可查看批次、暂停或继续任务，切到「需处理」可查看异常。1.2.0 会显示实时速度和预计剩余时间。在「设置 → 通用」打开「在菜单栏显示传输状态」后，隐藏主窗口也能查看进度。

| 设置或操作 | 行为 |
| --- | --- |
| 并发与限速 | 在「设置 → 传输与下载」调整并发数，默认 2，范围 1–8。1.2.0 支持分别限制上传和下载总速度，同方向任务共享额度，默认不限速，可设为 1 KiB/s 至 1024 MiB/s |
| 上传大小上限 | 对本地文件、剪贴板图片和保存的文本生效。设为 0 时仅受服务商限制。云端复制、移动和改名不受此设置影响 |
| 后台通知 | 默认关闭。启用并授权后，单批实际传输累计满 30 秒且结束时窗口不在前台，才会按偏好提醒 |
| 关闭主窗口 `⌘W` | 隐藏窗口，传输继续。可从 Dock 重新打开 |
| 暂停并退出 `⌘Q` | 重新启动时恢复未完成任务。手动暂停的任务保持暂停。单次请求可能从头传输 |
| 断网或睡眠 | 任务进入等待，网络可用后再继续。遇到提交结果未知的提示，请先核对云端文件 |

传输历史只保留最近 24 小时内最多 20 个已结束批次的摘要。上传成功行的分享与定位操作仅在本次运行中可用。

## 快捷键

| 快捷键 | 操作 | 快捷键 | 操作 |
| --- | --- | --- | --- |
| `⌘K` | 打开命令面板 | `⌘,` | 打开设置 |
| `⌘N` | 添加账号 | `⌘⌥S` | 切换侧栏 |
| `⌘F` | 搜索前缀 | `⌘L` | 输入路径跳转 |
| `⌘[` / `⌘]` | 后退 / 前进 | `⌘R` | 刷新列表 |
| `⌘U` | 上传文件 | `⌘V` | 在文件列表粘贴图片（1.2.0） |
| `Space` | 预览文件 | `⌘I` | 查看对象详情（1.2.0） |
| `⌘O` | 用默认应用打开 | `⌘S` | 保存并上传文本 |
| `Return` | 行内重命名 | `⌘⌫` | 打开删除确认框 |
| `⌘A` | 全选已加载的文件 | `⇧` + 方向键 | 扩展选区 |

## 服务商限制

- **七牛 Kodo** 需要空间绑定可用的 HTTPS 下载域名才能正常下载和预览。上传使用单次请求，不支持断点续传。
- **阿里云 OSS** 使用 V4 签名，账号需能获取目标空间的地域信息。
- **腾讯云 COS** 的桶名包含 APPID 后缀。仅支持简单上传，单个文件最大 5 GB，不支持分块上传和 STS 临时凭据。

在 1.2.0 中，OSS 和 COS 仅在能确认空间从未开启版本控制时允许同桶复制、移动和改名。「移动到」会保留源文件，请核对目标后再手动删除来源。改名、移动或保存文本时，请避免其他客户端同时改写同一对象。详见[文件操作](docs/subsystems/file-operations.md)和[服务商说明](docs/subsystems/providers.md)。

## 本机数据

| 内容 | 保存位置 |
| --- | --- |
| SecretKey | macOS 钥匙串，服务名为 `io.stratum.app.credentials` |
| 账号标识、收藏、分享偏好、传输队列与摘要 | `~/Library/Application Support/Stratum/database.sqlite` |
| 应用设置 | `~/Library/Application Support/Stratum/settings.json` |
| 待上传或恢复的截图 | `~/Library/Application Support/Stratum/database.sqlite.ScreenshotSources/` |
| 文件预览副本 | 系统临时目录中的 `Stratum/preview/` |
| 更新包与版本说明缓存 | `~/Library/Caches/io.stratum.app/` |

确认上传剪贴板图片后，Stratum 会在本机私有目录保留一份图片，以便暂停或退出后恢复。上传完成或放弃任务后清理。可重试的失败项会保留到清除记录或正常退出。

双击侧栏账号，在「修改账号信息」中选择「删除账号」并确认，可移除本机账号、钥匙串凭据及关联传输记录。云端空间和文件不受影响。

## 本地开发

在 Apple Silicon Mac 上准备 Xcode 命令行工具和 Rust stable 1.100 或更高版本。项目使用 Rust 2024、GPUI、gpui-component、Tokio、reqwest 和 SQLite。工具链配置见 [rust-toolchain.toml](rust-toolchain.toml)。

在仓库根目录运行应用。

```sh
cargo run --locked -p object-storage-desktop
```

直接运行二进制时，系统通知和应用内安装更新不可用。需要验证这些功能时，运行 `./scripts/build-app.sh` 并打开 `dist/Stratum.app`。

<details>
<summary>本地检查与可选测试</summary>

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test --workspace
cargo build --release
```

默认跳过真实时钟限速测试以及需要云端凭据的两项测试。限速测试只使用本机回环网络。

```sh
cargo test -p object-storage-core --test bandwidth -- --ignored --nocapture
```

联网测试仅使用获授权的独立测试账号。通过环境变量提供七牛的 `QINIU_ACCESS_KEY`、`QINIU_SECRET_KEY` 或腾讯云的 `TENCENT_SECRET_ID`、`TENCENT_SECRET_KEY`，再执行对应命令。

```sh
cargo test -p object-storage-qiniu live_list_buckets_and_objects -- --ignored
cargo test -p object-storage-tencent live_list_buckets_and_objects -- --ignored
```

单独预览界面控件可运行以下命令。其他场景及截图参数见 [view_preview](crates/desktop/examples/view_preview.rs)。

```sh
OSM_PREVIEW_VIEW=search cargo run -p object-storage-desktop --example view_preview
```

</details>

<details>
<summary>打包与发布</summary>

[打包脚本](scripts/build-app.sh)默认构建 Release 二进制并签名。已构建时可用 `./scripts/build-app.sh --no-build` 重新打包。Developer ID 签名和公证分别使用 `CODESIGN_IDENTITY`、`NOTARY_PROFILE`。

正式版输出到 `dist/`，包括应用、ZIP 和自动更新清单 `latest.json`。本地候选版输出到 `dist/rc/<版本>/`，其中 `rc.json` 仅供验收。发布流程及版本约束见 [macOS 与发布](docs/subsystems/macos.md)。

</details>

[模块与源码索引](docs/subsystems/README.md) · [设计规范](design.md) · [组件稿](docs/design/components.html) · [工程标准](docs/code-standards.md) · [协作约定](agents.md) · [排障记录](docs/notes/lessons.md) · [平台规范](docs/spec/macos-platform-spec.md)

## 许可证

[MIT](LICENSE)
