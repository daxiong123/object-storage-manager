# Stratum

**一款专为 macOS 打造的原生对象存储工作台** —— 一个窗口里管好七牛 Kodo、阿里云 OSS 与腾讯云 COS。

用 Rust + GPUI 从头构建，不含 Electron / Chromium / WebView。键盘优先、启动即用、内存占用低，把 Finder 的操作习惯搬到云端对象存储上，其余系统能力（Keychain、Quick Look、剪贴板、系统外观、文件面板）直接交给 macOS。

| | |
|---|---|
| 平台 | macOS 14 (Sonoma) 及以上，Apple Silicon (arm64) |
| 版本 | 稳定版 1.0.0 · 本地候选版 1.1.0-rc.2 |
| 支持的服务商 | 七牛 Kodo、阿里云 OSS、腾讯云 COS |
| 技术栈 | Rust 2024（stable ≥ 1.100） · GPUI 0.3.0 (`gpui` + `gpui_platform`) · gpui-component 1.1.0 · gpui-kit-assets 1.1.0 · Tokio · reqwest + rustls · SQLite |

> 1.1.0 已冻结功能，正在进行[本地 RC 验收](docs/qa/1.1.0-rc.2.md)。下文描述当前工作树，新增功能见[候选版更新说明](crates/app/src/release-v1.1.0-rc.2.md)。GitHub Releases 和 Homebrew 仍提供 1.0.0。

## 安装

### Homebrew（推荐）

```bash
brew install --cask daxiong123/tap/stratum
```

升级：

```bash
brew update
brew upgrade --cask daxiong123/tap/stratum
```

### 手动下载

从 [GitHub Releases](https://github.com/daxiong123/object-storage-manager/releases) 下载 `Stratum-v<版本>-macos-arm64.zip`，解压后把 `Stratum.app` 拖进「应用程序」。

### 首次启动被 Gatekeeper 拦下

当前发布包是 **ad-hoc 签名、尚未经过 Apple 公证**。两种处理方式，任选其一：

- 在「系统设置 → 隐私与安全性」中点击「仍要打开」；或
- 只移除本应用的隔离属性：

```bash
xattr -dr com.apple.quarantine "/Applications/Stratum.app"
```

请只对通过上面两个渠道获取的安装包执行该命令。

### 卸载

```bash
brew uninstall --cask stratum   # 只卸载应用
brew zap stratum                # 连配置与缓存一起清理
```

应用数据默认保留在 `~/Library/Application Support/Stratum/`（首次从旧版 `CloudStorage` 升级会自动迁移账号库与设置）。

## 快速上手

1. 点侧栏「账户」分组里的 **+ 添加账号**（也可 ⌘N 或 ⌘K 搜索「添加账号」），选服务商（七牛 Kodo / 阿里云 OSS / 腾讯云 COS），填入 Access Key 与 Secret Key。
2. 选中账号，侧栏下半段列出空间（Bucket）；选中空间，右侧列出对象。
3. **双击目录下钻、双击文件预览**；⌘U 上传，选中后 ⌘⌫ 删除，Return 重命名。
4. 记不住快捷键就按 ⌘K —— 菜单、工具栏、右键菜单里的动作都能在命令面板里找到。

Secret 只写入 macOS Keychain，SQLite 里只有账号元数据。

## 功能

### 账号与凭据

- 七牛 Kodo、阿里云 OSS 与腾讯云 COS 可混用多账号，侧栏一键切换
- 账号元数据（含 Access Key）存 SQLite，Secret Key 只存 macOS Keychain
- 修改账号信息：**双击账号行**（或文件菜单「修改账号信息…」/ 命令面板）打开编辑弹层；双击只编辑、不切换当前选中账号；单击在系统双击间隔后选中（键盘 Enter/Space 立即选中）；可改显示名、服务商、AccessKey，SecretKey 留空保持不变（填写则只更新 Keychain）
- 删除账号：在「修改账号信息」弹层左下角「删除账号」→ 二次确认；删除 SQLite 元数据、Keychain Secret 与该账号的传输任务，云端资源不受影响（账号行右键菜单已移除）
- 创建账号时先写 Keychain 再写 SQLite，写库失败会回滚 Keychain 条目；删除幂等
- SK 在会话内缓存，钥匙串授权弹窗只在「选中账号后的第一次操作」出现
- 子账号没有 `ListBuckets` 权限时，可手动输入空间名进入

### 浏览对象

- 前缀下钻 + 面包屑导航，长路径中段自动折叠成 `…`
- 桶内前进 / 后退（⌘[ / ⌘]）；⌘L 直接输入路径跳转
- **服务端前缀搜索**支持查找尚未加载的对象。⌘F 聚焦搜索框，回车或点击放大镜搜索当前目录，输入以 `/` 开头的前缀可从空间根目录搜索。清空输入或按 Esc 回到原目录
- 排序：原序 / 名称 / 大小 / 修改时间，**目录恒排在文件前**（Finder 语义）
- 分页：每页 50 / 100 / 200 / 500 条可选，底部「加载更多」续取
- 虚拟列表：只渲染可见区间，几十万对象的 Bucket 也不会把整表驻留内存

### 选择与交互

- 完整的 macOS 选择语义：单击、⌘Click 增删、⇧Click 范围、⌘A 全选已加载的文件
- 单击文件只选中该文件，行高亮和复选框同步。双击文件打开预览
- 方向键移动当前行并自动滚进视野；⇧ + 方向键范围选择
- 右键已选文件保留多选，右键未选文件只操作该文件。单击或勾选文件夹可单独下载，双击进入目录
- 单击空白处清空选择

### 对象操作

- 上传文件（⌘U，可多选）、上传文件夹（递归入队）
- 上传/拖放目标目录已有同名对象时自动改名为 `name (1).ext`（与复制/移动同一规则），不再静默覆盖
- 从 Finder 拖入文件或目录直接上传（拖入时显示虚线框提示）
- 下载多个文件时可选目标目录。已有同名文件默认保留，新文件加编号。单文件「另存为」可以明确选择替换，落盘前再次检查原件
- 选中一个目录后点工具栏「下载」或右键「下载文件夹…」，先查看扫描结果和总大小，再按原层级保存。取消扫描不会下载文件
- 重命名：Return 打开弹层，只改最后一段路径，校验即时反馈
- 复制 / 移动：选择目标前缀后在本桶内完成
- 新建目录、删除（⌘⌫ 确认后执行；批量删除逐项报告结果，失败不中断）
- 复制签名下载链接（有效期可配，可设置复制后自动清空剪贴板）

### 传输

- 流式上传下载，字节级进度；并发数可在设置里调整（1–8）
- 读写停滞 60 秒超时（下载用 HTTP 读超时；上传用进展看门狗，不会误杀长上传）
- 点击右上角的传输图标，展开批次或切到「需处理」。可暂停、继续、取消、重试可恢复的失败项，也可以在 Finder 中显示下载结果。点击外部或按 Esc 收起，文件列表位置和选择不变
- 过去 24 小时最多保留 20 条已结束批次的只读摘要，隐藏文件名、本地路径和具体错误。删除账号时同步删除对应记录
- 在「更多」中选择「清除已结束记录」可批量清除成功、失败、取消和跳过的批次。异常或取消批次也可以单独点 × 清除。清理记录不会删除文件或中止传输
- 上传源发生变化时，先核对当前文件和原目标，再点「重新上传…」确认。不会覆盖同名对象
- 在「设置 → 传输与下载」选择「仅异常」或「完成和异常」并允许系统通知。默认关闭。单批实际传输累计满 30 秒，且结束时窗口不在前台才提醒。系统通知只含方向和计数，点击可回到该批次
- 睡眠或断网时自动等待，网络恢复后继续。⌘W 收起窗口，后台任务继续。⌘Q 可选择暂停并退出，重启恢复未完成项，手动暂停的任务保持暂停。暂停时保留已传字节与比例。单请求继续时从头传输，面板分别显示上次中断位置和本次进度

### 预览与打开

- 图片默认完整显示。在画布上双指缩放，放大后拖动或双指滚动查看细节。也可以用 `+`、`−` 和 `0` 缩放或复位，双击切换适应与放大
- 文本用 ⌘S 保存并上传。云端内容变更时可比较差异，再决定是否覆盖。关闭前可继续编辑、放弃修改，或保留本次运行的草稿。草稿不会自动上传，退出前请处理未保存内容
- PDF、Office、视频等交给系统 Quick Look
- ⌘O 用默认应用打开、在 Finder 中显示（需要时先下载到缓存目录）
- 对象详情：大小、类型、ETag、上传时间

### 设置（⌘,）

签名链接有效期、剪贴板自动清除秒数、外观模式（跟随系统 / 浅色 / 深色）、界面字体族与字号缩放、代码字体族与字号、传输并发数、默认下载目录、上传大小上限。

**上传大小上限**限制的是**本地文件上传**（⌘U 上传文件、上传文件夹、Finder 拖放、⌘S 保存编辑后的文本）：超过上限的文件不会被加入队列，状态条会点名是哪些文件。`0` 表示不限制（默认）。云端复制 / 移动 / 重命名不受此限制。可设置的最大值是 **5119 MB**——必须小于 5 GB，因为 5 GB 是腾讯云 COS 简单上传的硬性上限。

设置写入 `~/Library/Application Support/Stratum/settings.json`；文件损坏会显式报错，不会静默重置。

### 自动更新

- 打包成 `.app` 运行即启用（含 ad-hoc 签名、未公证构建，不要求 Developer ID）；开发期直接运行 `cargo run` 的二进制不在 bundle 内，自动检查关闭、手动检查提示不可用
- 启动 5 秒后自动检查，之后每 30 分钟检查一次；应用菜单「检查更新…」或命令面板可手动检查
- 更新源是 GitHub Releases 的 `latest.json`（`releases/latest/download/latest.json`），避开 GitHub API 限流
- 后台流式下载更新包，校验大小、SHA-256、`codesign --verify`、Bundle ID 与版本号匹配；ad-hoc 签名可通过签名结构校验（与 FlClash 相同：信任来源是 GitHub Release HTTPS + 清单 SHA-256）
- 校验通过后，点击标题栏的「查看更新」阅读对应版本的 GitHub Release 正文。「稍后」保留已校验的安装包。确认安装时会检查草稿并保存传输队列，失败则停止安装。安装程序在进程退出后替换应用并重启
- 「完整更新日志」直达待安装版的 GitHub 页面。更新成功后首次启动的「查看本版更新」打开已安装版页面。「帮助」和「设置 → 通用」也可以重看本版说明。离线只使用同版副本
- 旧版 CloudStorage 0.6.0 需要单独下载安装 Stratum。迁移前建议完成传输并备份重要文件，迁移后检查账号、队列与钥匙串授权
- 大小、SHA-256、Bundle ID、版本或签名结构任一不符都会拒绝安装（fail closed）；不会静默自动安装

### 原生集成

- 统一标题栏：侧栏开关、前进后退、当前位置、聚合传输进度
- 命令面板、菜单栏、右键菜单、工具栏、快捷键共享同一套 Action
- 原生文件选择面板、Quick Look、`NSWorkspace` 打开与 Finder 显示
- 外观跟随系统，可手动固定；窗口缩放实时 60 FPS

## 快捷键

| 快捷键 | 操作 |
|---|---|
| `⌘K` | 命令面板 |
| `⌘N` | 添加账号 |
| `⌘F` | 聚焦前缀搜索框（回车提交，`Esc` 清空） |
| `⌘L` | 输入路径跳转 |
| `⌘U` | 上传文件… |
| `⌘S` | 保存并上传（文本预览编辑中） |
| `⌘O` | 用默认应用打开选中对象 |
| `⌘A` | 全选已加载的文件（不含文件夹） |
| `⌘⌫` | 删除选中对象（需确认） |
| `⌘R` | 刷新当前视图 |
| `⌘[` / `⌘]` | 后退 / 前进 |
| `⌘⌥S` | 切换侧栏 |
| `⌘,` | 设置 |
| `⌘W` / `⌘Q` | 关闭窗口 / 退出应用 |
| `Space` | 预览选中对象（再按一次或 `Esc` 关闭） |
| `Return` | 重命名选中对象 |
| `↑` `↓` `←` `→` | 移动当前行（`⇧` + 方向键为范围选择） |
| 双击行 | 打开文件 / 进入目录 |

## 已知边界

- **签名与公证**：发布包目前是 ad-hoc 签名，尚未用 Developer ID 签名与公证
- **已定稿 Bundle ID** `io.stratum.app`（Keychain service 名为 `io.stratum.app.credentials`，从旧版 `CloudStorage` 升级会自动兼容迁移）
- 系统通知需从 `Stratum.app` 运行且已获授权。直接 `cargo run` 时，系统通知与应用内安装不可用
- 保存文本会核对云端内容，其他客户端仍可能在复核后至写入前修改对象。版本控制也会影响[阿里云 OSS](https://help.aliyun.com/zh/oss/developer-reference/putobject/) 和[腾讯云 COS](https://cloud.tencent.com/document/product/436/7749) 的禁止覆盖请求头。多人同时操作同一文件时，建议先保留副本
- `crates/preview` 与 `crates/common` 目前是占位 crate，尚无实现
- 七牛：**断点续传明确不做**；上传域名已按 Bucket 解析；拖出到 Finder 未做
- 腾讯云 COS：**分块上传明确不做**，单个对象超过 5 GB（简单上传上限）会直接报错；暂不支持 STS 临时凭证
- 仓库暂无 CI 工作流，验证在本地执行（见「本地开发」）

## 项目结构

```text
crates/
  desktop/          macOS App 入口（二进制名 Stratum，含菜单栏定义）
  ui/               GPUI 视图、设计 token、主题、Action 与快捷键
  app/              Application Services：账号编排与 Provider 构建
  domain/           Domain Models（Account / Bucket / CloudObject / ListingEntry）
  storage-core/     StorageProvider trait 与共享类型
  provider-qiniu/   七牛 Kodo 实现（V2 签名、区域上传域名解析）
  provider-aliyun/  阿里云 OSS 实现（V1 签名）
  provider-tencent/ 腾讯云 COS 实现（签名 v5）
  transfer/         传输引擎：队列、状态机、并发上限、watch 事件订阅
  persistence/      SQLite（账号 / 传输队列 / 批次摘要）与 settings.json
  macos/            Keychain、系统事件、Quick Look、剪贴板、关于面板
  preview/          预览能力（占位）
  common/           小型共享工具（占位）

docs/
  design/                       视觉基础、通用组件、页面交互与可视化组件稿
  code-standards.md             工程标准与验证边界
  subsystems/README.md          按任务查模块、源码和测试
  notes/lessons.md              按症状查排障记录
  spec/macos-platform-spec.md   完整平台规范（70 节）
  notes/gpui-api-notes.md       已在源码核实过的 GPUI API 事实与陷阱
  notes/qiniu-api-notes.md      七牛签名、上传域名与 API 行为
  notes/aliyun-api-notes.md     阿里云 OSS 签名、域名与 API 行为
  notes/tencent-cos-api-notes.md 腾讯云 COS 签名 v5、端点、错误码与目录语义

scripts/build-app.sh            构建 + 打包 .app + 生成 icns + 签名 + 出 zip
Casks/stratum.rb                Homebrew cask 定义
```

主 UI 用 GPUI 与 gpui-component；Keychain、Quick Look、`NSWorkspace`、系统事件等系统级能力直接调用 macOS 框架，不重复实现。上传下载全程流式，大文件不进 `Vec<u8>`。

## 本地开发

需要 macOS 14+ 与 Apple Silicon（主目标 `aarch64-apple-darwin`，最低系统版本在 `.cargo/config.toml` 固定为 14.0）。

```bash
cargo run -p object-storage-desktop     # 运行应用
cargo build --release                   # 发布构建
```

提交前跑完整验证闸门（CI 尚未接入，目前靠本地执行）：

```bash
cargo fmt --check
cargo clippy --all-targets
cargo test --workspace
cargo build --release
```

`cargo test --workspace` 默认跳过七牛和腾讯云 COS 的两条真实凭据用例。可用独立测试账号单独运行。

```bash
QINIU_ACCESS_KEY=xxx QINIU_SECRET_KEY=yyy \
  cargo test -p object-storage-qiniu -- --ignored --nocapture

TENCENT_SECRET_ID=xxx TENCENT_SECRET_KEY=yyy \
  cargo test -p object-storage-tencent -- --ignored --nocapture
```

UI 的单个视图可以离屏渲染后截图做视觉验收，不影响当前前台应用：

```bash
OSM_PREVIEW_VIEW=search cargo run -p object-storage-desktop --example view_preview
# OSM_PREVIEW_VIEW = search（默认）/ provider / dropframe / rename
# OSM_PREVIEW_DARK=1 切暗色，OSM_PREVIEW_FOCUS=1 让输入框带焦点
```

## 打包与发布

本地候选版输出到 `dist/rc/<版本>/`，包含应用、ZIP 和仅供核对的 `rc.json`。不要将候选包上传到正式更新渠道。下文中的 `dist/latest.json` 和 Homebrew 流程仅适用于正式版。

```bash
./scripts/build-app.sh              # release 构建 + 打包
./scripts/build-app.sh --no-build   # 用现有二进制重新打包
```

脚本会组装 `dist/Stratum.app`（Info.plist + 由 `app-icon-light.png` / `app-icon-dark.png` 编译的浅/深双模 `Assets.car` 与 `AppIcon.icns`）、做代码签名、打成 `dist/Stratum-v<版本>-macos-arm64.zip`，并生成自动更新清单 `dist/latest.json`（同时输出 sha256 供 cask 使用）。有证书时设置 `CODESIGN_IDENTITY` 与 `NOTARY_PROFILE` 走 Developer ID 签名 + 公证 + Staple；默认不设环境变量时仍为 ad-hoc 签名，但 zip 与 `latest.json` 照常产出，应用内自动更新可用（不要求 Developer ID；首次启动可能被 Gatekeeper 拦下，见上），cask 不声明 `auto_updates`。发布 GitHub Release 时上传 zip、`latest.json` 与 cask 所需资产。cask 定义在 [`Casks/stratum.rb`](Casks/stratum.rb)，通过 `daxiong123/homebrew-tap` 分发。

## 数据与安全

| 内容 | 位置 |
|---|---|
| 账号元数据、传输队列、批次摘要、`settings.json` | `~/Library/Application Support/Stratum/` |
| 缩略图、预览、临时下载与发布说明缓存 | `~/Library/Caches/io.stratum.app/` |
| Secret Key | macOS Keychain（`service = io.stratum.app.credentials`，`account = <账号 UUID>`） |

- SQLite 表里**没有** Secret 列，并有回归测试把守；日志与错误信息不输出 Secret
- Keychain 条目缺失时报错暴露，不静默降级
- 下载下来的文件默认不带可执行权限

## 文档

- [项目操作契约](agents.md)保留核心约束和按任务阅读入口
- [模块索引](docs/subsystems/README.md)按功能定位实现、关键决策、失败路径和测试
- [工程标准](docs/code-standards.md)说明性能、验证和交付要求，[排障记录](docs/notes/lessons.md)按症状列出原因与复验办法
- [设计总纲](design.md)按任务指向[视觉基础](docs/design/foundations.md)、[通用组件](docs/design/controls.md)和[页面交互](docs/design/screens.md)
- [组件稿](docs/design/components.html)可在本地浏览器切换浅色和深色，也可从[交互场景](design.md#4-交互场景)直接打开特定状态
- [`docs/spec/macos-platform-spec.md`](docs/spec/macos-platform-spec.md)：完整 macOS 平台规范（与契约冲突时以规范为准）
- [`docs/notes/gpui-api-notes.md`](docs/notes/gpui-api-notes.md)：GPUI / gpui-component 已验证的 API 事实与踩坑记录
- [`docs/notes/qiniu-api-notes.md`](docs/notes/qiniu-api-notes.md)、[`docs/notes/aliyun-api-notes.md`](docs/notes/aliyun-api-notes.md)、[`docs/notes/tencent-cos-api-notes.md`](docs/notes/tencent-cos-api-notes.md)：三家服务商的签名与接口行为

## License

[MIT](LICENSE)
