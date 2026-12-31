# macOS 集成与发布

[模块索引](README.md) · [平台规范](../spec/macos-platform-spec.md) · [传输与生命周期](transfers.md)

## 系统能力

[桌面入口](../../crates/desktop/src/main.rs)负责窗口、应用生命周期和菜单初始化。[系统集成模块](../../crates/macos/src/lib.rs)封装系统调用。项目仅支持 macOS，按原生能力划分接口，避免为其他平台预建抽象。

| 入口 | 边界和原因 |
| --- | --- |
| 打开与保存面板 | 使用 GPUI 的 `cx.prompt_for_paths` 和 `cx.prompt_for_new_path`，异步接收结果。禁止在事件处理器中同步 `runModal`，它会重入 GPUI 的 App 借用并触发闪退。用户取消与系统错误要区别处理。 |
| [剪贴板](../../crates/macos/src/clipboard.rs) | `NSPasteboard` 写入前核对变更代次，签名链接超时后仅当代次和原文都匹配才清理。同文再次复制也会撤销旧清理。显式读取截图时核对单项、多表示、类型和大小，读取前后均核对代次。测试使用独立命名的剪贴板。 |
| [Quick Look](../../crates/macos/src/quicklook.rs) | 先取得匹配的[预览副本](preview.md)，系统预览、`NSWorkspace` 默认应用打开和 Finder 定位分别使用各自的原生接口。 |
| [关于](../../crates/macos/src/about.rs) | `show_about_panel` 调 `orderFrontStandardAboutPanelWithOptions:`，显式给出产品名、版本和图标，让没有 Info.plist 的开发二进制也能展示信息。 |
| [显示偏好](../../crates/macos/src/appearance.rs) | 主线程读取系统强调色、增强对比度和减少透明度。监听系统颜色及辅助显示选项变更，由 [UI 主题](visuals.md#颜色和外观)更新色板。 |
| [菜单栏传输状态](../../crates/macos/src/status.rs) | 「设置 → 通用」默认关闭。主线程创建并持有一个原生 NSStatusItem，使用单色 SF Symbols 和原生菜单，关闭偏好后立即移除。无需通知权限，隐藏主窗保留图标。 |
| [系统通知](../../crates/macos/src/notifications.rs) | UserNotifications 需要有效的应用身份。保留委托及其接收端，回调只解析受支持的批次 ID，及时完成系统回调。权限、计时与点击行为见[通知规则](transfers.md#系统通知)。 |
| [终止请求](../../crates/macos/src/termination.rs) | 在主线程给当前 GPUI 委托补充缺失的 `applicationShouldTerminate:`，禁止覆盖已有实现。先取消请求，交给工作区完成退出保护，再由 `approve_once` 放行一次。升级 GPUI 后复查此接口。 |

红色关闭按钮与 ⌘W 在主窗口隐藏工作区，在[设置窗口](accounts.md#设置如何生效)触发独立的关闭检查。Dock 重开走 `on_reopen`，按主窗口句柄唤回，不能重复初始化监视器。⌘Q 与安装更新使用同一套[退出保护](../../crates/ui/src/workspace/quit.rs)。睡眠和网络变化从[系统事件](../../crates/macos/src/system_events.rs)进入引擎。

## 菜单栏事件

[状态摘要](../../crates/ui/src/workspace/transfers/status.rs)按传输队列事件与样本过期更新。上传、下载运行数与总速率分别计算，排队、系统等待、手动暂停、待确认和未读异常分开计数。恢复错误优先展示，摘要不含账号、路径和对象名。打开原生菜单不激活工作区，不影响未读和系统通知。只有主状态变化才更新辅助功能名称。

「打开传输面板」和「设置」通过消息发送至已有主窗口，避免在 AppKit 回调中重入 GPUI。已有传输面板保持展开。主窗口有确认层时，「打开传输面板」延后执行，多次点击只保留一次请求。主窗口隐藏、失去激活或关闭菜单栏偏好时取消该请求。「设置」可直接打开或复用独立窗口，保留未保存的编辑和主窗口的确认层。主窗口快捷键 ⌘, 仍需等确认层关闭后才生效。

## 自动更新

1. [更新检查](../../crates/ui/src/workspace/update.rs)在打包应用启动 5 秒后首次运行，之后每 30 分钟检查。`update_unavailable_reason` 排除非 `.app` 的开发运行。未公证的 ad-hoc 应用仍可检查更新。
2. [更新器](../../crates/app/src/updater.rs)通过 GitHub Releases 的 `releases/latest/download/latest.json` 获取版本，按仓库、版本标签和资产名构造下载地址。后台下载后校验大小、SHA-256、`codesign --verify`、Bundle ID `io.stratum.app` 和版本号。失败必须拒绝安装并允许重新检查。当前校验不要求 Developer ID、TeamIdentifier 或公证。`latest.json` 带 `minimum_system_version` 时，系统版本不足返回不兼容，不进入下载。候选版与正式版使用同一短版本，因此还需核对完整版本和构建号。旧包没有完整版本字段时，只接受短版本等于清单版本的稳定版，若有构建号也须相同。
3. [更新表单](../../crates/ui/src/workspace/update/dialog.rs)只允许已校验且仍匹配目标版本的包进入安装。有未上传草稿时可取消或返回编辑器，处理后需重新发起安装。保存队列失败不得退出。原进程退出后由外部 helper 替换 `.app` 并重启。安装排查先看 `~/Library/Logs/Stratum/updater.log` 和 `~/Library/Caches/io.stratum.app/updates/`。

## 更新日志和外链

[版本说明](../../crates/app/src/release_notes.rs)与安装资格分开。请求固定仓库的对应 `v{version}`，拒绝跳转、错版、草稿、空正文和过大响应。[正文显示](../../crates/ui/src/workspace/update/notes.rs)只渲染受支持的静态内容，禁止执行 HTML、加载外部图片或使用正文指定安装或按钮地址。

无法获取公开版本说明时，界面会标明原因，优先读同版缓存。缓存不可用时可读取随包提供的[1.0.0 说明](../../crates/app/src/release-v1.0.0.md)、[1.1.0 说明](../../crates/app/src/release-v1.1.0.md)或[1.2.0 说明](../../crates/app/src/release-v1.2.0.md)，只使用与目标版本一致的正文。弹层的“完整更新日志”和安装后的“查看本版更新”直达对应 GitHub 标签页。安装标记与实际运行版本匹配才消费一次。

本地 1.1.0-rc.3 直接读取[随包说明](../../crates/app/src/release-v1.1.0-rc.3.md)，不请求未发布的 Release。“查看本版更新”打开本地面板，面板不显示 GitHub 外链。候选版说明不能给其他版本使用。

## 打包与发布

[打包脚本](../../scripts/build-app.sh)读取 [Cargo.toml](../../Cargo.toml) 中的工作区版本，组装 [Info.plist](../../scripts/Info.plist.in)、图标和签名。完整版本写入 `StratumVersion`，短版本写入 `CFBundleShortVersionString`，构建号写入 `CFBundleVersion`。

- 正式版 `x.y.z` 的三个版本字段相同。脚本生成 `dist/Stratum.app`、`dist/Stratum-v<版本>-macos-arm64.zip` 和 `dist/latest.json`。[Homebrew Cask](../../Casks/stratum.rb) 的版本、URL、文件名和摘要要与正式产物一致。
- 本地候选版 `x.y.z-rc.N` 的序号为 1–255。例如 1.1.0-rc.3 的短版本为 1.1.0，构建号为 1.1.0fc3。产物写入 `dist/rc/1.1.0-rc.3/`，`rc.json` 仅供[验收](../qa/1.1.0-rc.3.md)校验，不上传到自动更新渠道。

当前默认 ad-hoc，正式 Developer ID 签名、公证与 Staple 需独立验收。

## 验证

```sh
cargo test -p object-storage-ui --lib workspace::transfers::status
cargo test -p object-storage-macos --lib termination
cargo test -p object-storage-app --lib updater
cargo test -p object-storage-app --lib release_notes
cargo test -p object-storage-ui --lib workspace::update
```

自动化可以覆盖签名检查、同版离线内容、安装标记和退出放行。系统权限、后台通知、真实跨版本替换与恢复需要带 Bundle ID 的应用在隔离环境复验，不能用单测替代。

菜单栏需在真机依次验证启停、⌘W 后查看摘要、唤回原面板、确认层下切走取消延后打开，以及 VoiceOver 读取状态。
