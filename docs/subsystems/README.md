# 模块与源码索引

从[协作入口](../../agents.md)按要改的行为进入相应页面。先看状态归谁管理，再沿源码追到调用方和测试。下表按用户能观察到的行为分组，一个行为可能跨多个 crate。

| 要解决的问题 | 主文档 | 主要入口 |
| --- | --- | --- |
| 账号编辑、凭据失效、数据迁移、偏好没生效 | [账号与设置](accounts.md) | [AccountService](../../crates/app/src/account_service.rs) · [Settings](../../crates/persistence/src/settings.rs) |
| 某家云签名失败、地域错误、列表缺页、读写停滞 | [存储服务商](providers.md) | [StorageProvider](../../crates/storage-core/src/lib.rs) · [BuiltProvider](../../crates/app/src/provider.rs) |
| 空间、路径、前缀搜索、多选、排序、虚拟列表 | [对象浏览](objects.md) | [对象列举](../../crates/ui/src/workspace/objects.rs) · [选择](../../crates/ui/src/workspace/selection.rs) |
| 域名选择、批量复制、签名到期、截图上传与缓存刷新 | [工作区与事件](workspace.md#分享与剪贴板) · [云端核验](providers.md#分享属性与缓存刷新) | [分享入口](../../crates/ui/src/workspace/sharing.rs) · [云服务](../../crates/app/src/cloud.rs) |
| 文件夹扫描、重名、拖放、上传下载、改名、复制移动和删除 | [文件操作](file-operations.md) | [上传](../../crates/ui/src/workspace/upload.rs) · [下载](../../crates/ui/src/workspace/download.rs) |
| 批次、重试、通知、休眠、关闭窗口与重启恢复 | [传输与生命周期](transfers.md) | [引擎](../../crates/transfer/src/lib.rs) · [面板](../../crates/ui/src/workspace/transfers.rs) |
| 手势、预览缓存、编辑器、草稿、远端版本冲突 | [预览与编辑](preview.md) | [预览](../../crates/ui/src/workspace/preview.rs) · [文本保存](../../crates/ui/src/workspace/preview/text.rs) |
| 窗口布局、线程、菜单、快捷键、焦点、命令面板 | [工作区与事件](workspace.md) | [WorkspaceView](../../crates/ui/src/workspace/mod.rs) · [Action](../../crates/ui/src/actions.rs) |
| 主题、图标、字体、尺寸、弹层、可访问性 | [视觉与组件](visuals.md) | [设计总纲](../../design.md) · [主题](../../crates/ui/src/theme.rs) · [尺寸](../../crates/ui/src/tokens.rs) |
| 原生面板、剪贴板、系统集成、自动更新、发布包 | [macOS 与发布](macos.md) | [应用入口](../../crates/desktop/src/main.rs) · [更新器](../../crates/app/src/updater.rs) |

## 跨模块问题

- 下载完成后找不到文件。先查文件操作中的实际落盘路径和身份，再查传输成功行到 Finder 的调用。
- 保存文本后又修改了内容。先查编辑器快照，再查引擎对同一对象的互斥和最终回调。不要只改按钮禁用态。
- 安装更新时仍有传输。先查更新包是否可用，再查退出冻结、队列事务和重启恢复。安装失败要能回到可操作状态。
- 界面行为与预期不符。先按[排障记录](../notes/lessons.md)找相近现象，再读对应模块和 [GPUI API 笔记](../notes/gpui-api-notes.md) 中的有关段落。

## 能力边界

- `crates/preview` 和 `crates/common` 尚无业务实现。预览由 UI 和 macOS 集成负责。暂未支持把对象拖出到 Finder。
- 七牛断点续传、腾讯云 COS 分块上传和 STS 临时凭据不在范围内。恢复未完成任务不承诺从已传字节继续。
- 系统通知授权、后台送达与冷启动点击，睡眠后网络恢复，正式版本间安装并恢复队列，都需要真机证据。当前使用 ad-hoc 签名，尚未完成 Developer ID 公证发布流程。

## 怎样维护

只在职责、接口、状态转换、失败行为或兼容性改变时同步相应说明。每个细节保留一个正文出处，其他页面链接过去。新增模块要写清入口、数据归属、失败路径和验证办法，再补上表。拟议行为留在需求或 PR，避免混入现行契约。

结构参考 Magpie 的[协作入口](https://github.com/yetone/magpie/blob/abbe69d7ee5dcd922328745d8811a90b88544da0/AGENTS.md)、[模块索引](https://github.com/yetone/magpie/blob/abbe69d7ee5dcd922328745d8811a90b88544da0/docs/subsystems/README.md)、[工程标准](https://github.com/yetone/magpie/blob/abbe69d7ee5dcd922328745d8811a90b88544da0/docs/code-standards.md)和[经验记录](https://github.com/yetone/magpie/blob/abbe69d7ee5dcd922328745d8811a90b88544da0/LESSONS.md)。项目规则以本仓库为准。
