# 视觉与组件

[模块索引](README.md) · [设计总纲](../../design.md) · [组件稿](../design/components.html) · [GPUI 笔记](../notes/gpui-api-notes.md) · [视觉验收](../code-standards.md#ui-冒烟边界)

本页说明如何把设计落到 GPUI。颜色和尺寸查[视觉基础](../design/foundations.md)，可复用控件查[通用组件](../design/controls.md)，用户操作和界面状态查[页面交互](../design/screens.md)。

## 颜色和外观

- [AppKit 外观监听](../../crates/macos/src/appearance.rs)在系统颜色或辅助显示选项变化时发信号。[theme.rs](../../crates/ui/src/theme.rs) 在主线程重新读取偏好，生成浅深两套色板并同步组件库。绘制时 `app_colors` 只读取本地色板。业务视图使用语义字段和派生函数，禁止硬编码 hex 或 hsla。
- 默认按钮填充、链接和选区使用系统强调色，按实际底色分别调整明度。错误文字和危险按钮填充分开取色。增强对比度时加深文字与边界的明暗差异，减少透明度时按背景合成选区和分隔线。固定浅色或深色仍响应这些偏好。应用外观同时通过 `set_window_appearance` 作用于 AppKit，恢复跟随系统时清除覆盖。设置窗口用透明标题栏和 32 pt 高的居中组名，系统保留窗口标题语义与原生按钮。
- [工作区](../../crates/ui/src/workspace/mod.rs)将 `watch_window_appearance` 的订阅保存在 `appearance_subscription`。局部变量析构会立即退订，系统切换外观后窗口就不会更新。
- 在实际背景上检查透明选区。结合主题测试的 RGB 差异和离屏截图采样，仅比较 HSL 明度会漏掉色相差异。

## 字体与图标

- [tokens.rs](../../crates/ui/src/tokens.rs)统一提供字阶、间距、圆角和列宽。视觉对齐优先，名称与辅助文字共用左边界，表头和列表共用列线。应用窗口在同一 UI 线程读取字号与主题偏好，独立测试线程各自保存缩放，避免在点击过程中改变其他窗口的命中区域。`text` 缩放后保留 10 pt 字号下限，`layout` 缩放布局尺寸，代码字段读取代码字体设置。紧贴的内轮廓用 `radius_nested`。表头和行共用列宽，虚拟行用配套的 `row_height`、`row_line_height`，避免大字号裁切或撑高单行。
- 系统界面优先 SF Symbols，自绘控件统一使用 Lucide。[文件类型](../../crates/ui/src/file_type.rs)按扩展名选字形。组件库缺少的图标用[内嵌 Lucide SVG](../../crates/ui/assets/icons)经 `include_bytes!` 和 `Icon::data` 加载，测试校验视框和描边。应用图标单独维护。
- `Icon::into_svg` 不读取 `.text_size(...)`。显式用 `.size(...)` 或 `.with_size(...)`，避免回落到父元素字号。关闭用 `IconName::Close`，`WindowClose` 的线宽与[图标体系](../design/foundations.md#25-图标)不一致。

## 控件与浮层

- 优先用 Button、Input、Checkbox、Radio、Kbd、Icon、Command 等标准控件。[通用控件](../../crates/ui/src/ui/controls.rs)复用按钮形状，[紧凑搜索](../../crates/ui/src/ui/mod.rs)使用 Input 的前缀槽。[账号服务商](../../crates/ui/src/account_modal.rs)与[外观缩略图](../../crates/ui/src/settings_modal.rs)保留专用绘制。只有可操作的元素才有悬停反馈。
- [浮层外壳](../../crates/ui/src/ui/overlay.rs)的 `mask` 与 `sheet_mask` 依赖相对定位的全窗父容器，统一在窗口内居中并保留四周 24 pt 安全边距；`surface` 默认限制最大高度不超过遮罩可用高度，并与 `popover_surface` 一样阻断鼠标按下与抬起。账号、新建目录、复制移动、版本说明、高级搜索和分享系列弹层走 `sheet_mask`，只阻断所属窗口，点击背景保留输入。对象详情与预览走 `mask`，支持点击背景关闭。工作区的重要决定走[确认层](../../crates/ui/src/workspace/prompt.rs)，独立设置窗口的离开确认由[设置窗口](accounts.md#设置如何生效)负责。
- 内部长列表设置高度边界和 `min_h_0`。窄窗口按可用宽度收缩。[命令面板](../../crates/ui/src/command_palette.rs)用视口减两侧 `CARD_GUTTER` 后限制 `CARD_WIDTH`，避免在已扣内距的布局里再次偏移。
- [对象区](../../crates/ui/src/workspace/object_list.rs)按内容区实际宽度布局。工具栏空间不足时搜索框与刷新按钮一起换行。大小列和时间列保留字号缩放后的宽度上限，窄区同时分别限制为行内可用宽度的 20% 和 35%。表头和各类对象行共用这套布局，剩余宽度留给名称。
- [菜单](../../crates/ui/src/ui/menu.rs)共享弹出面、条目和分隔线。对象行右键使用点击点的窗口坐标，交给 `deferred`、`anchored` 和窗口边距定位。滚动行的局部原点可能把菜单放到侧栏。
- 进场淡入放在元素装配的最后一步，退场按状态卸载。时长和曲线集中在 [motion.rs](../../crates/ui/src/ui/motion.rs)，装饰动画检查 `cx.reduce_motion()`。

## 验证

```sh
cargo test -p object-storage-ui --lib theme::tests
cargo test -p object-storage-ui --lib tokens::tests
cargo test -p object-storage-ui --lib embedded_lucide
cargo test -p object-storage-ui --lib watch_window_appearance
```

浅色和深色分别检查默认、悬停、按下、选中、禁用、错误和键盘焦点。自建交互用 `track_focus`、Tab 顺序与 `focus_visible`，按控件类型支持方向键、Home/End、Enter/Space 和 Esc。兼顾 Retina、字号缩放、触控板滚动惯性与[命中范围](../design/foundations.md#26-键盘与可访问性)。

复验对象区时用 720×520 pt 的窗口、最大侧栏宽度和 140% 字号检查搜索、刷新、文件名列与翻页入口。再拉宽窗口，确认工具栏恢复一行。

真机另验系统强调色、增强对比度和减少透明度切换时两个窗口同步刷新。用 VoiceOver 检查传输入口和批次展开状态、改名错误、退出警告的名称与说明。
