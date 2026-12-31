# Stratum 项目操作契约

动手前读完本页。查看当前分支和工作树，保留已有改动。大规模重构或实验先切新分支。
按 §5 查本次涉及的模块，沿链接核对源码与调用方。跨模块再查[模块索引](docs/subsystems/README.md)，无需通读整个 `docs/`。

## 1. 产品定位

Stratum 是七牛 Kodo、阿里云 OSS、腾讯云 COS 的原生对象存储工作台。产品、技术和数据安全以 [macOS 规范](docs/spec/macos-platform-spec.md) 为准。界面决策遵循 §7。使用说明见 [README](README.md)。

## 2. 平台与资源

仅 macOS 14+，优先 Apple Silicon（`aarch64-apple-darwin`）。不引入其他平台兼容层。优先原生体验、性能和低内存。大文件流式传输，大桶分页列举、列表虚拟化。

## 3. 技术边界

Rust 2024，stable ≥ 1.100。主界面用 GPUI 与 gpui-component，系统能力优先用 macOS 框架。异步用 Tokio，网络用 reqwest + rustls，本地数据用 SQLite（rusqlite）。版本看 [Cargo.toml](Cargo.toml) 和 [Cargo.lock](Cargo.lock)。
禁止引入 Electron、Chromium、WebView、React、Vue 或 Node.js 运行时。保留 GPUI 技术路线，不建跨平台 GUI 或凭据抽象层。

## 4. 代码归属

`desktop` 启动，`ui` 组织交互，`app` 编排服务，`domain` 定义模型，`storage-core` 与 `provider-*` 负责云接口，`transfer` 管任务，`persistence` 管持久化，`macos` 接系统能力。预览在 `ui` 与 `macos`，`preview` 和 `common` 仍为占位。

## 5. 按任务读取

| 任务 | 先查 |
| --- | --- |
| 5.1 账号、Keychain、SQLite、偏好与迁移 | [账号与设置](docs/subsystems/accounts.md) |
| 5.2 云服务、签名、地域、分页、超时 | [存储服务商](docs/subsystems/providers.md) |
| 5.3 Transfer 队列、重试、通知、退出与恢复 | [传输与生命周期](docs/subsystems/transfers.md) |
| 5.4 图片手势、文本草稿、Quick Look、系统集成、更新与打包 | [预览与编辑](docs/subsystems/preview.md) · [macOS 与发布](docs/subsystems/macos.md) |
| 5.5 AppServices 组装、线程、窗口、Action、焦点 | [工作区与事件](docs/subsystems/workspace.md) |
| 5.6 选择、⌘F、B6 空白点击、排序、导航、上传下载与远端操作 | [对象浏览](docs/subsystems/objects.md) · [文件操作](docs/subsystems/file-operations.md) |
| 5.7 主题、尺寸、控件、弹层 | [视觉与组件](docs/subsystems/visuals.md) |
| 5.8 UI 冒烟边界、测试与调试 | [工程标准](docs/code-standards.md) · [按症状排查](docs/notes/lessons.md) |

## 6. 数据与安全

Secret 仅允许持久化到 Keychain，严禁进入 SQLite、设置、日志、错误和通知。本地路径用 `PathBuf`，对象键用 `String` 和 `/`。下载默认不可执行，禁止静默覆盖。远端删除必须确认。断网或睡眠进入等待，手动暂停不得自动恢复。

## 7. 界面约束

界面设计以视觉对齐为最高优先级，并遵循 Apple HIG 的 macOS 指导。按[设计总纲](design.md#设计依据与优先级)查对应分册，偏离时记录原因和验证方法。先更新条款，再同步[组件稿](docs/design/components.html)与实现。写 UI 前查 [GPUI 笔记](docs/notes/gpui-api-notes.md)。
统一标题栏，侧栏与内容区保持两列。窗口内常驻传输入口只放右上角。系统菜单栏可选显示传输状态。系统场景优先 SF Symbols，GPUI 自绘图标统一用 Lucide。单击选择、双击打开。各入口共用 Action，支持键盘和辅助功能。

## 8. 性能

`render_*` 及调用链禁止 I/O、阻塞锁、同步 IPC 和子进程。后台任务按事件更新，禁止轮询刷新。性能结论用 Instruments 实测。

## 9. 验证

代码改动完成后、提交前在本地执行，仓库未接入 CI。

```sh
cargo fmt --check
cargo clippy --all-targets
cargo test --workspace
cargo build --release
```

UI 改动提供简短复验步骤，由用户确认实际交互。禁止合成全局键鼠事件或用用户真实账号测试。未验证项明确列出。

## 10. 范围

不做七牛断点续传。腾讯云 COS 不做分块上传或 STS 临时凭据。未落地与待实机核验项见[模块索引](docs/subsystems/README.md)。

## 11. 工程纪律

先复现并定位根因。错误必须可见，关键节点可追溯，日志脱敏。证据不足就说明缺口。代码改动与审查按[工程标准](docs/code-standards.md)核对影响范围与验证结果。
行为或兼容性变化同步维护对应模块页。技术栈或产品方向变化同步本页与平台规范。排障经验写入 `docs/notes/`，根文件只留共用规则和入口。

文档可以链接源码。源码、测试、配置和资源中不得引用项目规范文件的名称、路径或章节号，注释也遵守此规则。就地说明约束与原因，必要时指向代码符号。
