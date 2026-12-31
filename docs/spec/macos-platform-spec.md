# macOS 平台限定规范

> 产品范围、平台能力、技术与数据安全以本规范为准。操作摘要见[项目契约](../../agents.md)。
> 界面设计以视觉对齐为最高优先级，并遵循 Apple HIG 的 macOS 指导，适用顺序和例外处理见[设计总纲](../../design.md#设计依据与优先级)。目标行为与当前版本的差异在对应分册中标明。

---

# macOS 平台限定补充与修正规范

本项目是一个：

> macOS Only · Native Rust Cloud Object Storage Manager

只支持 macOS。

当前以及可预见的未来，不考虑：

* Windows
* Linux
* Web
* iOS
* Android

不要为了理论上的跨平台能力增加任何额外架构复杂度。

---

# 1. 平台目标

唯一目标平台：

```text
macOS
```

重点支持：

```text
Apple Silicon
```

主要架构：

```text
arm64 / aarch64-apple-darwin
```

最低 macOS 版本应根据 GPUI 和依赖实际兼容情况确定。

优先考虑较新的 macOS 系统能力。

建议面向：

```text
macOS 13+
```

或者根据实际依赖能力选择：

```text
macOS 14+
```

开发前检查 GPUI 当前最低 macOS 支持版本，再做最终决定。

不需要为了 Intel Mac：

```text
x86_64-apple-darwin
```

牺牲架构设计。

如果构建成本较低，可以额外提供 Intel / Universal Binary。

但：

> Apple Silicon 是 P0 目标。

---

# 2. 技术选型原则变化

由于只支持 macOS，技术选型优先级调整为：

```text
macOS Native Experience
>
性能
>
低内存
>
开发效率
>
架构优雅
>
跨平台能力
```

跨平台能力权重为：

```text
0
```

任何第三方库如果：

```text
跨平台更强
```

但：

```text
macOS 体验更差
```

则不要选择。

---

# 3. GUI 技术栈

首选保持：

```text
Rust
+
GPUI
+
gpui-component
```

这是整个项目的默认方案。

原因：

* Rust Native
* GPU Accelerated
* GPUI 与 Zed 共享技术基础
* 非 WebView
* 非 Chromium
* 高度可定制
* 非常适合开发工具
* 非常适合两列 Workspace
* 非常适合大量 Object Table
* 非常适合 Command Palette
* 非常适合 Keyboard-first UI
* 非常适合 macOS

---

# 4. 不再考虑 Slint 作为主要候选

由于现在只支持 macOS：

除非 GPUI 存在明确且无法解决的技术阻碍，否则：

```text
不再切换到 Slint
```

项目一旦基于 GPUI 建立：

```text
Design System
Component System
Window System
Action System
```

就保持 GPUI 技术路线。

不要为了“备用方案”写 GUI abstraction layer。

不要设计：

```rust
trait GuiBackend
```

这种无实际价值的抽象。

---

# 5. 充分利用 macOS 原生能力

允许并鼓励 Rust 直接调用 macOS Framework。

可以根据需求使用：

```text
objc2
objc2-app-kit
objc2-foundation
objc2-security
```

等 Rust / Objective-C Bridge。

也可以使用其他成熟、安全的 macOS Rust Binding。

原则：

> GPUI 负责主 UI，macOS Framework 负责系统级能力。

---

# 6. AppKit 使用范围

需要时直接调用：

```text
AppKit
```

处理：

* NSWindow
* NSSavePanel
* NSOpenPanel
* NSWorkspace
* NSPasteboard
* NSApplication
* NSImage
* NSMenu
* NSStatusItem
* NSDragging
* NSNotificationCenter
* macOS Services

不要因为 Rust 而重新实现 macOS 已经提供的能力。

---

# 7. 窗口体验

遵循 [macOS 窗口惯例](https://developer.apple.com/design/human-interface-guidelines/windows)。保留原生红黄绿窗口按钮、窗口拖动、调整大小和系统全屏行为。切换活动窗口时，焦点与选择的视觉状态应能区分。

Stratum 只有一个主工作区。设置使用独立的辅助窗口，不创建第二个工作区或重复订阅传输事件。窗口关闭与应用退出分别遵循 §24。

---

# 8. Titlebar

标题栏、导航和工具栏形成统一的顶部区域。路径、前进后退、版本更新与传输入口属于窗口导航区，对象操作和前缀搜索靠近文件列表。可交互控件与窗口拖动区域分开，窄窗口优先保留当前位置和关键操作。详见[路径导航](../design/screens.md#38-路径导航)。

---

# 9. Sidebar 体验

按 [macOS 侧栏惯例](https://developer.apple.com/design/human-interface-guidelines/sidebars)支持展开、折叠和拖动调宽。折叠按钮、显示菜单和 ⌘⌥S 共用同一 Action。拖动时实时更新，目标 60 FPS。宽度与折叠栏尺寸查[尺寸与布局](../design/foundations.md#23-尺寸与布局)，账号与空间状态查[侧栏](../design/screens.md#39-侧栏)。

---

# 10. 主界面结构

主界面只保留两列结构。

主界面保持 Sidebar + Content 两列结构，对象详情、预览、打开方式与 Finder 显示通过对象菜单、命令面板或弹层承载。

不得再提供切换额外详情列的菜单项或快捷键。

---

# 11. macOS Keyboard-first

快捷键必须优先使用：

```text
Command
```

而不是 Ctrl。

例如：

```text
⌘K
Command Palette

⌘L
Focus Path

⌘F
Search

⌘U
Upload

⌘R
Refresh

⌘,
Settings

⌘[
Back

⌘]
Forward

⌘A
Select All

⌘C
Copy

⌘V
Paste

⌘W
Close Window

⌘Q
Quit
```

使用 macOS 标准符号展示：

```text
⌘
⌥
⌃
⇧
```

不要在 UI 中展示：

```text
Cmd
Option
Shift
```

作为快捷键 Badge。

例如应该显示：

```text
⌘⇧P
```

而不是：

```text
Cmd + Shift + P
```

---

# 12. Space 快速预览

按 Space 打开当前文件。常见图片和文本由应用内预览处理，不支持的类型交给 Quick Look。同一窗口内的视口稳定性和各状态见 [预览与编辑 §3.12](../design/screens.md#312-预览与编辑)。

- 图片以适应画布为 100%，双指捏合以指针为中心，在 50% 到 200% 间连续缩放。放大后双指滚动或拖动平移，双击切换适应与放大。支持 `+`、`−`、`0`。按当前显示顺序切换时重置缩放和平移。
- 关闭或切走有修改的文本时，可继续编辑、放弃更改或保留会话草稿。草稿按账号、空间、对象隔离。只有明确确认的上传任务可在暂停退出时保存私有快照，普通草稿不跨进程。
- 覆盖确认前显示云端变化和差异。确认后绑定不可变正文，执行时再次核对，变化则回到草稿。同对象的文本保存与其他上传互斥。各服务商缺少一致的原子条件覆盖能力，必须告知外部并发写入风险。

---

# 13. Quick Look

充分利用 macOS：

```text
Quick Look
```

对于：

* PDF
* Office
* 视频
* 特殊格式

等，可以根据实际技术能力使用系统 Quick Look。

这样可以避免：

```text
Chromium
PDF Engine
Video Player Engine
Office Renderer
```

导致应用体积和内存膨胀。

原则：

```text
常见格式
→ App 内预览

复杂格式
→ Quick Look / Open With
```

---

# 14. Open With

单个文件可用 ⌘O 通过 NSWorkspace 交给默认应用。远端对象先取得可验证的本地临时副本，退出或清理缓存时处理。副本身份与复用条件见[预览与缓存](../subsystems/preview.md#分流与缓存)。

「打开方式」子菜单属于后续目标。提供时只对可打开的单文件显示，列出系统支持的应用，遵循 §41。

---

# 15. Drag & Drop

macOS 是重点。

必须完整支持：

## 本地 → Cloud

用户从：

```text
Finder
Desktop
其他 App
```

拖动：

```text
File
Files
Folder
```

进入 Object Browser：

直接创建 Upload Task。

---

## Cloud → Finder

长期目标支持：

从 Object Table：

```text
拖动 Object
```

到 Finder。

如果系统 Drag Promise 实现复杂：

可以放 Phase 2。

但架构要考虑。

---

# 16. Finder Integration

未来可考虑：

```text
Show in Finder
```

针对已下载文件。

以及：

```text
Download to...
```

打开：

```text
NSSavePanel
```

目录上传：

```text
NSOpenPanel
```

不要自己做文件选择器。

实现载体：gpui 平台 API `cx.prompt_for_new_path` / `cx.prompt_for_paths`
（内部即原生面板，`beginWithCompletionHandler:` 异步回调）。禁止在事件处理器里
同步 `runModal`：模态循环会重入 gpui `App` 借用，触发
"RefCell already borrowed" 闪退（详见 docs/notes/gpui-api-notes.md「文件对话框」）。

---

# 17. 文件选择器

全部使用 macOS 原生：

```text
NSOpenPanel

NSSavePanel
```

不要使用 GPUI 自己造文件选择器。

上传文件：

```text
NSOpenPanel
allowsMultipleSelection = true
```

上传目录：

```text
canChooseDirectories = true
```

下载：

使用：

```text
NSSavePanel
```

或选择 Download Folder。

使用异步 `cx.prompt_for_new_path` 或 `cx.prompt_for_paths`。用户取消属于正常分支，事件处理器内不能调用同步 `runModal`。

- 可从工具栏或右键下载单个目录。先分页扫描，再确认目标目录、数量、大小与重名处理。保留层级和零字节文件，跳过目录占位符。扫描取消、分页异常、路径不安全或超限时，停止整批并说明原因。
- 默认保留旧文件并为新文件加编号。单文件另存为时才可单独确认替换，提交前复查文件身份。下载先写临时文件，校验完整并获得提交权后才发布。重试重新确定安全名称，不继承替换授权。
- 成功行定位 Finder 使用实际保存名和文件身份，批量任务可打开原目录。文件已移走或被替换时明确提示，禁止自动重下。

---

# 18. Credential

由于只支持 macOS：

Credential Storage 不再使用跨平台：

```text
keyring abstraction
```

作为核心设计。

直接以：

```text
macOS Keychain
```

为唯一目标。

可使用：

```text
Security.framework
```

对应 Rust Binding。

Secret 必须保存在：

```text
Keychain
```

包括：

```text
Qiniu SecretKey

Aliyun AccessKey Secret

Tencent Cloud SecretKey（COS）

STS Secret

STS Token
```

SQLite 永远不保存 Secret。

---

# 19. Keychain Service Naming

建议统一：

```text
com.<company>.<app>
```

例如：

```text
io.stratum.app
```

Keychain Item：

```text
service:
io.stratum.app.credentials

account:
<account_uuid>
```

Account UUID 而不是账号名称作为 Key。

因为：

```text
账号名称允许修改
```

---

# 20. Touch ID / 系统安全

后续高级功能可以考虑：

```text
Touch ID
```

保护敏感 Credential 管理。

例如：

修改 Secret 前：

```text
Touch ID
```

但正常上传下载不要每次要求 Touch ID。

避免破坏体验。

---

# 21. 剪贴板

使用：

```text
NSPasteboard
```

支持：

```text
Copy Object Name
Copy Key
Copy URL
Copy Signed URL
Copy Bucket
Copy Endpoint
```

签名链接和含签名的 Markdown 共用剪贴板清理设置。默认 60 秒，设为 0 关闭。仅当系统剪贴板变更代次与写入正文均匹配时清理。每次新复制操作立即使早先的待写入授权失效。多条结果一次写入，部分失败须用户明确选择。

只在主动粘贴或选择截图上传命令时读取图片，确认目标和名称后才入队。不监听剪贴板，不保存签名链接。公开 CDN 地址没有到期参数。

---

# 22. macOS Menu Bar

使用原生菜单栏，包含应用、文件、编辑、显示、对象、传输、窗口和帮助。遵循 [Apple 菜单栏指南](https://developer.apple.com/design/human-interface-guidelines/the-menu-bar)。保持各菜单命令位置稳定，当前不可用的命令置灰，显示对应快捷键。右键菜单的取舍见 §41。

菜单、快捷键、命令面板、工具栏和右键操作共用 Action 与适用条件。编辑菜单尊重文本输入的原生响应链。应用菜单保留「设置…」和 ⌘,，独立窗口行为见[设置](../design/screens.md#313-设置)。

---

# 23. Dock

支持标准 Dock 行为。

点击 Dock：

```text
重新激活主窗口
```

如果所有窗口关闭：

应用可以：

```text
继续运行
```

符合普通 macOS App 行为。

具体行为由产品定义。

---

# 24. Application 生命周期

主窗口收到 ⌘W 或点击红色关闭按钮时隐藏自身，保留任务、监视器和本次运行的草稿。Dock 重开和点击通知均唤回该窗口。⌘Q、应用菜单和 macOS 系统退出请求进入同一保护流程。

有未完成传输时将「放弃任务并退出」与「取消」「暂停并退出」分开。Esc 取消，无未保存草稿时回车默认暂停并退出。必须单独确认放弃草稿，不能从放弃任务推断授权。实现与示例见[退出保护](../design/screens.md#关闭退出与重启)。正在恢复、准备或提交的操作必须进入可安全停止的状态后再退出。队列保存失败保留工作现场并说明原因。

暂停退出保存未完成任务、每项中断时的进度和批次计数。中断进度仅作展示，重新传输应提示从头开始，不能把已发送的请求体字节当作服务端已保存的位置。手动暂停项重启后维持暂停，旧格式恢复不补发通知。恢复前检查账号归属与上传来源，队列接收成功后才能删除旧记录。

## 24.1 传输面板

系统菜单栏状态项由用户启用，查看摘要不改变激活窗口和未读状态。上下行限速各自共享，保留原有总并发限制。剪贴板图片须显式确认上传，私有副本按任务引用回收。CDN 刷新另行确认，不计入文件传输队列。

右上角为唯一常驻入口。通过菜单或 ⌘K 可操作同一临时弹出层（Popover）。浮层不挤压对象列表，焦点留在当前浮层，Esc 先收起子菜单。点击外部只关闭浮层，收起还原原焦点。任务事件不得抢焦点。

一次提交对应一个批次。单项平铺，多项可以独立展开。「需处理」只展示异常，行进入可见区域才标记已读。只允许重试有明确可恢复标记的失败。取消重试恢复原问题，清除成功项保留异常。允许单独或批量清除已结束批次的记录，不删除文件、不影响未结束批次及其补传。普通上传源变化时需先确认，再用当前源重做防覆盖检查。旧会话只展示最近 24 小时内至多 20 批只读摘要，不保存路径、文件名、原始错误或可重试材料。删除账号一并清理。

---

# 25. Sleep / Wake

MacBook 非常容易：

```text
Close Lid
Sleep
Wake
```

Transfer Engine 必须正确处理：

```text
System Sleep

Network Disconnected

System Wake

Network Reconnected
```

系统 Sleep 之后：

Transfer 不应该被错误标记：

```text
Failed
```

而应该：

```text
Waiting / Paused
```

Wake 后恢复。

这是 P0 场景。

---

# 26. 网络变化

考虑 macOS：

```text
Wi-Fi 切换
VPN
代理
Sleep
热点
```

等网络变化。

Request Layer 必须可以：

```text
重新连接
重新 DNS
重新创建连接
```

而不是永久持有已经不可用的 socket。

---

# 27. Apple Silicon 性能优化

重点针对：

```text
M1
M2
M3
M4
M5+
```

优化。

避免不必要：

```text
Rosetta
x86-only dependencies
```

所有 dependency 优先选择：

```text
Native ARM64
```

---

# 28. 编译目标

开发：

```bash
cargo build
```

Release：

```bash
cargo build --release
```

主 Target：

```text
aarch64-apple-darwin
```

如果最终需要 Universal：

额外：

```text
x86_64-apple-darwin
```

然后使用：

```text
lipo
```

生成 Universal Binary。

但不是 P0。

---

# 29. App Bundle

最终不能只是：

```text
可执行文件
```

必须构建：

```text
Stratum.app
```

标准 macOS App Bundle。

包含：

```text
Contents/

    MacOS/

    Resources/

    Info.plist
```

---

# 30. App Icon

必须提供：

```text
.icns
```

或者标准 Asset Pipeline。

需要适配：

```text
16
32
64
128
256
512
1024
```

等 macOS Icon 场景。

设计风格：

```text
简洁
工具型
Cloud/Object Storage
```

不要直接：

```text
七牛 Logo + 阿里云 Logo + 腾讯云 Logo
```

拼接。

产品应该拥有自己的视觉身份。

---

# 31. Code Signing

Release 必须考虑：

```text
Apple Developer ID
```

使用：

```text
codesign
```

正确签名：

```text
.app
```

所有嵌套 Framework / Binary 必须正确签名。

---

# 32. Notarization

正式发布必须：

```text
Apple Notarization
```

使下载后的 App 不出现：

```text
“无法验证开发者”
```

之类问题。

完整 Release Pipeline：

```text
Build

↓

Create .app

↓

Code Sign

↓

Notarize

↓

Staple

↓

Package
```

---

# 33. 分发格式

优先：

```text
DMG
```

用户打开：

```text
Stratum
        ↓
Applications
```

拖动安装。

也可以后续增加：

```text
ZIP
```

用于自动更新。

不优先 Mac App Store。

---

# 34. Sandbox

项目初期建议：

```text
非 Mac App Store Sandbox
```

原因：

本项目涉及：

```text
大量文件读写

任意目录上传

任意目录下载

临时文件

拖拽

网络访问
```

Developer ID 分发更灵活。

如果未来进入 Mac App Store：

再单独评估：

```text
App Sandbox
Security Scoped Bookmark
Entitlements
```

不要现在增加复杂度。

---

# 35. 自动更新

打包后的 Stratum 从 GitHub Release 检查版本、下载并校验大小、SHA-256、签名结构、Bundle ID 和版本号。校验通过后由用户选择安装时间。重启前再次核对安装包、队列与草稿，保护失败则中止，提供原因及重试入口。

「查看更新」呈现目标版本、可滚动的对应标签 GitHub Release 正文和固定操作栏。离线副本只用于同版，正文缺失时说明原因并保留原链接。完整日志跳转到目标版本，安装后一次性提示跳转到已装版本。「帮助」与「设置 → 通用」支持重看本版。CloudStorage 0.6.0 跨应用迁移另行引导。

---

# 36. 系统通知

使用 UserNotifications.framework。偏好默认为关闭，明确启用才申请授权。拒绝后提供系统设置入口，应用恢复前台时刷新。通知偏好与系统授权分开展示。

同一批次按实际传输时间的并集计时。排队、扫描、暂停、离线、休眠与退出期间不计。至少运行 30 秒，且结算时在后台、最小化或关窗，才按偏好提交一次结果。可选「仅异常」「完成和异常」。全取消、只有成功和取消混合、无实际传输、预览缓存和更新包均不推送。通知失败保留真实任务结果，不追发。

系统文案只含上传或下载方向和分类数量。点击唤回窗口并定位对应批次，异常优先。编辑中或确认未结束时暂缓，失效时明确提示。不切换账号，不代用户提交或重试。

---

# 37. Appearance

默认跟随 macOS 外观变化，也允许指定浅色或深色。设计目标是在两种外观下都响应增强对比度、降低透明度和减少动态效果。系统材质按实际系统版本呈现，参见[层级与动效](../design/foundations.md#24-层级与动效)。

---

# 38. Accent

优先使用系统语义色。用户指定强调色时，支持强调色的控件和选择状态尊重该选择。系统为多色时可用应用强调色。文件内容与服务商标识保留必要区分。自绘颜色参考与适配目标见[色彩](../design/foundations.md#21-色彩)。

---

# 39. Retina

macOS 设计尺寸以逻辑点（pt）表达。图标、图片、文字、画布和分隔线按窗口所在屏幕的缩放因子渲染。跨显示器移动时保持逻辑尺寸和清晰度，不假定一个逻辑点等于一个物理像素。

---

# 40. Trackpad

重点支持：

```text
Trackpad
```

滚动必须：

```text
平滑
```

特别是：

```text
Object Virtual Table
Sidebar
Preview
```

不要因为虚拟列表导致：

```text
滚动跳跃
惯性滚动丢失
```

---

# 41. Context Menu

右键操作以当前选择为目标。右键未选文件先选中该文件，右键已选集合内的文件保留多选。按相关性分组，删除置底并遵循 §43。目录下载仍需满足 §17 的扫描与确认要求。

仅显示对当前内容可用的命令。主菜单保留不可用命令并置灰。单文件、多选和目录的菜单范围见[菜单](../design/controls.md#35-菜单)。

---

# 42. Rename

单文件按 Return [在名称列改名](../design/screens.md#行内重命名)。改名、复制和移动创建目标时禁止覆盖同名对象，创建成功后才允许删除源。仅替换最后一段，保留原有名称校验、冲突拦截与错误提示。不得将云端重命名承诺为原子操作。

---

# 43. Delete

macOS 键盘推荐：

```text
⌘⌫
```

执行删除。

不要单独绑定普通：

```text
Delete
```

避免误操作。

删除远端 Object 不存在 Trash 的情况下：

必须确认。

---

# 44. Quick Look Shortcut

标准：

```text
Space
```

Preview。

再次 Space：

关闭。

Esc：

关闭。

方向键：

在当前 Selection 中切换 Object。

---

# 45. Selection

完整支持 macOS 习惯：

```text
Click
单选

⌘ Click
不连续多选

⇧ Click
连续选择

⌘A
全选
```

不能套用 Web Table 简化版 Selection。

---

# 46. macOS 交互惯例

遵循[设计依据与优先级](../../design.md#设计依据与优先级)。在 HIG 允许选择的范围内，选择、重命名、Space 预览、拖放、右键和键盘操作参考 Finder。云端操作要明确对象范围、不可撤销的后果和失败后保留的内容。

---

# 47. 系统字体

macOS 下不要捆绑 Inter 作为默认字体。

默认直接使用：

```text
SF Pro
```

通过：

```text
System Font
```

获取。

代码：

```text
SF Mono
```

或者：

```text
System Monospaced Font
```

避免额外 Font Asset。

减少 App Bundle。

用户可在设置中配置：

```text
界面字体族
界面字号缩放
代码字体族
代码字号
```

默认仍使用系统 UI 字体与 macOS 等宽字体；不捆绑第三方字体。界面字号缩放必须通过 UI token 统一生效，避免在视图里新增裸 `text_size(px(...))`。

默认下载目录仅作为默认目标体验：单/批量下载交互一致——设置了有效默认目录时先弹应用内确认 sheet（单文件：「使用默认目录/另存为…/取消」，另存为面板以默认目录为初始目录；批量：「使用默认目录/另选目录/取消」，另选受 GPUI `prompt_for_paths` 无初始目录参数限制）；未设置默认目录时直接打开面板。均不自动回写设置。

---

# 48. Symbol

原生控件、菜单等系统场景优先采用系统提供的图标和 SF Symbols。GPUI 自绘界面继续统一使用 Lucide，不并用 Material 或 Heroicons。同一操作跨入口保持语义和视觉重量一致，提供无障碍名称。详见[图标](../design/foundations.md#25-图标)。

---

# 49. Performance Target

由于只支持 Apple Silicon，可以进一步提高要求。

空闲 RSS 目标：

```text
< 60 MB
```

理想：

```text
40-50 MB
```

如果因为 GPU Framework 基础开销无法达到：

优先保持：

```text
< 80 MB
```

但必须通过 Instrument 测量。

不能凭感觉判断。

---

# 50. 启动目标

Apple Silicon：

冷启动：

```text
< 1s
```

目标。

允许网络数据：

```text
启动后异步加载
```

绝对不能：

```text
等待 ListBuckets 完成
```

之后才显示主窗口。

应该：

```text
App Window
↓
立即显示
↓
恢复 Local State
↓
异步加载 Cloud Data
```

---

# 51. Instruments

性能分析优先使用：

```text
Xcode Instruments
```

至少关注：

```text
Time Profiler

Allocations

Leaks

Network

File Activity
```

性能问题不要：

```text
猜
```

必须 Profile。

---

# 52. Energy

MacBook 应关注：

```text
Energy Impact
```

Idle CPU：

```text
接近 0%
```

不要：

```text
定时 Poll UI
持续 redraw
持续 network polling
```

Activity 更新应该：

```text
Event Driven
```

---

# 53. 图片缓存

macOS 内存很宝贵。

Thumbnail Cache：

```text
LRU
```

必须设置：

```text
最大 Entry
+
最大 Memory
```

例如：

```text
128 MB
```

应视实际 Profile 调整。

Preview 关闭后：

大图应释放。

---

# 54. 内存原则

禁止：

```text
整个大 Bucket ObjectEntry 永久驻留

整个大文件放进 Vec<u8>

整个图片原图长期缓存

整个上传文件一次读进内存
```

所有大数据：

```text
Streaming
```

---

# 55. 下载文件权限

下载完成后：

正确继承 macOS 合理：

```text
File Permission
```

默认文件不应：

```text
Executable
```

除非有明确原因。

---

# 56. Temporary Directory

使用系统：

```text
NSTemporaryDirectory
```

或 Rust 对应：

```text
std::env::temp_dir()
```

但必须建立应用自己的：

```text
temp workspace
```

例如：

```text
/tmp/<app-name>/
```

Preview 临时数据退出后：

按策略清理。

---

# 57. Cache Directory

使用：

```text
~/Library/Caches/<bundle-id>/
```

保存：

```text
Thumbnail

Preview Cache

Temporary Download Cache
```

不要乱写：

```text
~/.app/
```

---

# 58. Application Support

SQLite 等持久数据：

使用：

```text
~/Library/Application Support/<AppName>/
```

例如：

```text
database.sqlite
settings
state
```

符合 macOS 规范。

---

# 59. Logs

日志：

```text
~/Library/Logs/<AppName>/
```

或者通过：

```text
os_log
```

系统日志机制。

Credential 必须 Redact。

---

# 60. macOS Path

所有 macOS 本地路径使用：

```text
PathBuf
```

不要在 Domain 中随意：

```text
String
```

拼路径。

Cloud Object Key 则始终：

```text
String
```

使用：

```text
/
```

两者严格区别。

---

# 61. Architecture Simplification

因为没有跨平台需求：

删除所有：

```text
platform/
    macos
    windows
    linux
```

这种无必要目录。

如果存在少数系统 API：

可以：

```text
crates/platform-macos/
```

统一处理：

```text
Keychain

Notification

Open Panel

Save Panel

Workspace

Quick Look

Clipboard

Application Support
```

---

# 62. 推荐 Workspace

最终推荐：

```text
cloud-storage-manager/

Cargo.toml

crates/

    desktop/
        macOS App 入口

    app/
        Application Services

    domain/
        Domain Models

    storage-core/
        Provider abstraction

    provider-qiniu/
        Qiniu Kodo

    provider-aliyun/
        Aliyun OSS

    provider-tencent/
        Tencent Cloud COS

    transfer/
        Transfer Engine

    persistence/
        SQLite

    macos/
        macOS native integration

    preview/
        Preview

    ui/
        GPUI views/components

    common/
        small shared utilities
```

其中：

```text
macos/
```

可以直接依赖：

```text
AppKit
Foundation
Security
UserNotifications
```

相关 Binding。

---

# 63. 不需要的平台抽象

禁止设计：

```rust
trait CredentialStore {
    fn save(...)
}
```

只是为了未来：

```text
Windows Credential Manager
Linux Secret Service
```

如果抽象本身对测试有价值可以保留。

否则：

直接：

```text
MacOSCredentialStore
```

即可。

原则：

> 为真实需求抽象，不为不存在的平台抽象。

---

# 64. Release Target

CI 不再：

```text
macOS
Windows
Linux
```

三平台 Build。

只需要：

```text
macOS ARM64
```

建议 CI：

```text
cargo fmt --check

cargo clippy --all-targets

cargo test

cargo build --release

App Bundle

Code Sign

Notarize
```

---

# 65. Developer Environment

优先确保：

```text
macOS + Apple Silicon
```

开发体验最好。

例如：

```text
MacBook Pro M 系列
Mac mini M 系列
```

不需要为：

```text
Linux CI
Windows Developer
```

添加兼容 Workaround。

---

# 66. 最终产品定位修正

最终产品不是：

> Cross-platform Object Storage Browser

而是：

> A native, high-performance macOS workspace for Qiniu Kodo, Aliyun OSS, and Tencent Cloud COS.

中文：

> 一款专为 macOS 设计的高性能七牛 Kodo / 阿里云 OSS / 腾讯云 COS 对象存储工作台。

产品重点：

```text
Mac-first

Native Rust

Apple Silicon optimized

Keyboard-first

Low Memory

High Performance

Beautiful

Professional
```

---

# 67. 最终 UX 标准

让熟悉 Mac 的人可以直接用键盘、鼠标、触控板或辅助功能管理云端文件。以 Apple HIG 的 macOS 指导、系统偏好与实际任务完成情况验收，第三方产品只提供灵感。

按[界面验收清单](../code-standards.md#macos-界面验收)验证导航、传输、预览、设置和风险操作。保留凭据隔离、不可逆操作确认、草稿保护与队列恢复。

---

# 68. 最终技术标准

整个项目严格坚持：

```text
macOS only
Rust native
GPUI
gpui-component
Tokio
reqwest + rustls
SQLite
macOS Keychain
AppKit integration
Apple Silicon first
```

不引入：

```text
Electron
Chromium
WebView
React
Vue
Node.js Runtime
跨平台 GUI abstraction
跨平台 Credential abstraction
Windows compatibility code
Linux compatibility code
```

---

# 69. 开发 Agent 必须遵守

如果你是 Codex / Claude Code / Z-Code：

不要提出：

```text
为了以后支持 Windows，我们应该……
```

不要提出：

```text
为了跨平台，可以改用……
```

除非用户主动改变产品目标。

当前产品需求明确：

```text
macOS Only
```

因此所有架构判断优先服务：

```text
macOS 用户体验
+
性能
+
内存
+
维护成本
```

而不是未来不存在的跨平台需求。

---

# 70. 最终一句话原则

> Build the best Qiniu Kodo + Aliyun OSS + Tencent Cloud COS client for macOS, not the most portable one.

中文：

> 我们的目标不是做最容易跨平台的对象存储客户端，而是做 macOS 上体验最好、性能最高、最轻量的七牛 Kodo + 阿里云 OSS + 腾讯云 COS 管理工具。
