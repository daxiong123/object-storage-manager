# 工作区与事件

[模块索引](README.md) · [视觉与组件](visuals.md) · [GPUI 笔记](../notes/gpui-api-notes.md)

## 启动与归属

[桌面入口](../../crates/desktop/src/main.rs)组装 `AppServices`，初始化 GPUI 组件、菜单和键位，创建由 `Root` 包裹的 [WorkspaceView](../../crates/ui/src/workspace/mod.rs)。先显示窗口，云数据异步加载。主窗口、系统事件订阅和传输引擎保持单实例。[设置窗口](accounts.md#设置如何生效)可以与主窗口并存。Dock 重开按主窗口句柄定位，关窗与重开见[传输与生命周期](transfers.md)。

- `workspace/mod.rs` 管全局状态、装配、事件注册和渲染顺序。业务按功能拆在 `workspace/`，继续用 `impl WorkspaceView`。复杂功能的局部状态和测试放同名子目录。
- 子模块可用 `use super::*` 访问父模块私有字段。兄弟模块共用的条目按需用 `pub(super)` 并由父模块引入。只有固有方法的模块无需重新导入，也无需专为拆文件增加 getter。
- [基础控件](../../crates/ui/src/ui/mod.rs)只收纳两个以上视图复用、语义明确的形状，如 `icon_button`、紧凑搜索、菜单项和弹层表面。具体业务布局留在功能模块。

## 后台工作与回写

[AppServices](../../crates/app/src/services.rs)持有运行时、账号和服务商构建逻辑。rusqlite 连接不能跨线程并发共享，使用 `Mutex<AccountService>` 串行访问。锁中毒显式失败，缩短锁作用域，禁止跨网络等待持锁或在渲染中获取阻塞锁。

普通请求从 `cx.spawn` 进入 `background_executor().spawn` 调服务层的阻塞入口。服务层负责 `runtime.block_on`，视图不直接调用服务商。传输 runner 已在 Tokio 上运行，走异步路径，不能在其中嵌套阻塞运行时。

发请求前捕获账号、地域、桶、对象和代号。返回时校验 `bucket_gen`、`object_gen`、`preview_gen` 或 `copy_move_gen`，过期回调不得覆盖当前状态。只在有效回写后通知刷新。账号弹层的完成与关闭由工作区观察回收，保存中不能关闭。

## 窗口和对象区

- [侧栏](../../crates/ui/src/workspace/sidebar.rs)与内容区组成两列，不加详情列。自建侧栏配 `h_resizable`，避免组件内置宽度与设计冲突。展开宽度由 `SIDEBAR_MIN`、`SIDEBAR_DEFAULT`、`SIDEBAR_MAX` 控制，折叠使用 `RAIL_WIDTH`。⌘⌥S 切换，底部设置留在滚动区域外。
- [标题栏](../../crates/ui/src/workspace/titlebar.rs)处理窗口导航、面包屑、路径框和右上角传输入口。深路径可折叠祖先段，复制路径后给出反馈。[拖动区域](../../crates/ui/src/ui/controls.rs)在空白处收到原始左键按下事件时立即交给 AppKit，双击由系统标题栏偏好决定行为。按钮和路径输入框在按下时阻止事件穿透。
- [对象工具栏](../../crates/ui/src/workspace/object_list.rs)在列表上方，左侧上传分裂按钮、新建目录、下载、更多，右侧搜索与刷新。[菜单](../../crates/ui/src/workspace/menus.rs)用 `ToolbarMenu` 保证两个下拉互斥，`topmost_menu` 决定 Esc 先收哪一层。方向键循环跳过不可用项，Return 或 Space 执行高亮项，删除置底。无菜单时 Space 仍可预览文件。

## Action 和焦点

[actions.rs](../../crates/ui/src/actions.rs)是共享 Action 与 `bind_keys` 的注册点。界面使用 ⌘、⌥、⌃、⇧ 符号。[系统菜单](../../crates/ui/src/app_menu.rs)和[运行时菜单状态](../../crates/ui/src/workspace/app_menus.rs)共用 `build_app_menus`。编辑命令走 `MenuItem::os_action`，禁止全局截获 ⌘X、⌘C、⌘V、⌘A。对象全选仅在 Workspace 上下文生效，编辑器和输入框保留原生行为。

主窗口折叠侧栏等布局变化移除了当前焦点时，浏览焦点回到仍在窗口内的上级控件。有弹层时由弹层管理焦点。应用菜单「设置…」与 ⌘, 可在没有活动窗口时送达主工作区，共用已有设置窗口及保存保护。遇到待处理的确认框，先完成或取消当前确认。

[命令面板](../../crates/ui/src/command_palette.rs)由 GPUI Kit 的 `Command`、`CommandState` 处理过滤、虚拟列表和方向键。[工作区适配](../../crates/ui/src/workspace/palette.rs)提供共享 Action 与动态空间跳转。按命令、空间分组，用 `IndexPath` 的 section 和 row 映射确认结果。不要另写一套键盘导航。

[确认层](../../crates/ui/src/workspace/prompt.rs)使用 `focus_trap`、`cancel_index` 和 oneshot。Esc、⌘. 或点遮罩走取消分支。处理迟到的第二个请求时保留第一个选择。新浮层先标记需要焦点，等节点挂载后再聚焦，防止同一次鼠标事件夺走焦点。关闭时回到原列表或下层弹层，不能让删除等动作穿透。

## 验证

```sh
cargo test -p object-storage-ui --lib command_palette
cargo test -p object-storage-ui --lib workspace::prompt
cargo test -p object-storage-ui --lib topmost_menu
```

复验输入框内 ⌘A、动态空间过滤后回车、禁用项跳过、Esc 逐层返回和聚焦恢复。窄窗口与折叠侧栏也要可用。

## 分享与剪贴板

[分享入口](../../crates/ui/src/workspace/sharing.rs)固定账号身份、空间及地域、选中的原始键和显示顺序。普通翻页不扩大选择，导航、取消、选区替换或换身份会使旧回调失效。上传成功行固定原任务目标，已知路径变化后仍可复制原始 Key。⌘V 只在对象浏览区触发，侧栏、编辑框和弹层不截获。

- [生成链接](../../crates/ui/src/workspace/sharing/links.rs)按批核验域名，最多 500 项。候选在会话内缓存 15 分钟，缓存命中不续期。单次有效期和域名查询失败后的临时选择不写回偏好。逐条复核最终签名截止时间，最早一项过期时停止整批写入。
- 新复制指令撤销早先的写入资格，包括等待截图完成的自动复制。写入前复查系统变更代次。只在签名正文与写入代次都没变化时清理剪贴板。图片处理和恢复见[截图上传](transfers.md)。
- [刷新记录](../../crates/ui/src/workspace/sharing/purge.rs)在当前会话中按身份隔离。仅明确确认后提交具体文件 URL。按原 URL 与回执编号关联结果，缺失或歧义需核对控制台。关闭面板不撤销请求，提交未返回时阻止退出。
