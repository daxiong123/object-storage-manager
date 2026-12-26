# CloudStorage 设计规范

> **版本**：2026-12（v2.2 · Refined macOS Native · 全整数、GPUI 与 Apple HIG Menus 对齐）
> **平台**：macOS 14+ / Apple Silicon（`aarch64-apple-darwin`）
> **技术栈**：Rust 2024 · gpui 0.3.0 · gpui_platform 0.3.0 · gpui-component 1.1.0 · gpui-kit-assets 1.1.0
> **规范地位**：本文件是界面设计的**唯一事实来源**；可视化定稿对照见 [`docs/design/components.html`](docs/design/components.html)（含浅/深双模切换与全组件交互预览，不是第二套标准）。
> **相关文档**：操作契约与工程纪律见 `agents.md`；gpui 实测 API 事实与踩坑见 `docs/notes/gpui-api-notes.md`；平台规格见 `docs/spec/macos-platform-spec.md`。

---

## 0. 使用方式

1. **先查规范再动手**：新增/修改 UI 前，先在本文找到对应语义 token、布局指标与组件条款。
2. **token 优先**：颜色从 `crates/ui/src/theme.rs` 的语义字段与派生函数取；尺寸/字号/圆角/行高从 `crates/ui/src/tokens.rs` 取。视图代码禁止硬编码 hex / hsla / 新字号。
3. **组件优先**：能用 `gpui-component`（`Button` / `Input` / `Checkbox` / `Radio` / `Kbd` / `Icon` / `Command` 等）就不自建；仅当与 macOS 桌面体验或产品约束冲突时手写（贯通手风琴侧栏、虚拟对象列表、纯排版 ConfirmSheet、轻量面包屑、外观缩略图选择器）。
4. **三处同步**：规范（本文件）→ 可视化设计稿（`docs/design/components.html`）→ 代码实现（`theme.rs` / `tokens.rs` / `crates/ui/src/**`）。
5. **验证闭环**：改动代码后跑 `cargo fmt --check`、`cargo clippy --all-targets`、`cargo test --workspace`、`cargo build --release`，再按 `agents.md` §5.8 做视觉与交互验收。

---

## 1. 设计原则

1. **克制、静谧的 macOS 14+ 桌面工作台**：以中性石墨与纯净画布为主轴，不把品牌色大面积涂满界面；浅色通透明亮，深色采用温润石墨而非死黑。
2. **主操作与系统交互严格分权**：主操作（Primary CTA）采用高对比单色（浅色深石墨 `#1C1C1F` / 深色象牙白 `#EDEDF0`），沉稳不抢文件数据；克制的 macOS 蓝（`#186FE8` / `#4D90F0`）**仅**用于勾选框、进度条、焦点环、少量链接、文件夹图标与选中微指示，**禁止**大面积电光蓝涂色（如实心蓝侧栏条、亮蓝主按钮）。
3. **Full-Height 贯通侧栏，轻量壳层**：侧栏贯通至窗口顶边承载红黄绿灯（macOS 14+ HIG Source List），内容区以 44px 顶栏 + 40px 轻量工具栏取代厚重双层栏；1px 半透明发丝线划界，不做浮起卡片堆叠、不做斑马纹。
4. **真实桌面触感，拒绝 AI 模板装饰**：Secondary 按钮、抬起滑块、菜单与弹层使用极轻投影（浅色）或顶边 1px 微光（深色）建立层次；**取消** ConfirmSheet 的 36px 彩色半透明图标方块、**取消** 9 色彩虹文件图标、**取消** 带框彩色状态药丸、**取消** 蓝底塞对勾的分段控件、**取消** 星星魔法棒类图标。
5. **信息与视口稳定**：预览家族（图片预览 / 文本编辑器 / Quick Look 兜底 / 错误态）共用统一宽度与 **316px 固定视口高度**，切换对象、格式化/压缩代码或出现内联诊断条时弹层高度 0px 跳动。
6. **状态不只靠颜色，可预期可恢复**：选中/成功/警告/失败必须配文字、图标、圆点或字重；错误留在发生处且完整可换行；不可逆动作统一走 ConfirmSheet。
7. **不重造系统能力**：关于面板、Quick Look、打开/保存/目录选择器直接调用 macOS 原生能力。

---

## 2. 基础 Foundation

### 2.1 色彩系统

**亮/暗双模同构**（全部经 `theme.rs` 语义字段下发，视图禁止写 hex/rgba）：

| 语义组 | 语义字段 | 浅色（Light） | 深色（Dark） | 用途 |
|---|---|---|---|---|
| **Surface** | `background` / `topbar` | `#FFFFFF` | `#1A1A1D` | 内容工作面、内容区顶栏 |
| | `sidebar` | `#F4F4F6` | `#141416` | Full-Height 贯通侧栏、设置左导航 |
| | `toolbar` | `#FBFBFC` | `#18181B` | 内容区 40px 轻量工具栏 |
| | `popover` | `#FFFFFF` | `#232327` | 菜单、浮层、弹层/Sheet 卡片底 |
| | `surface_subtle` | `#F5F5F7` | `#202024` | 弹层页脚、编辑器工具条、明细框底、传输汇总条 |
| | `surface_inset` | `#ECECEF` | `#131315` | 分段控件凹槽、语言标签、传输计数胶囊 |
| | `code_bg` | `#F8F8FA` | `#141416` | 代码编辑器与图片预览视口底 |
| | `overlay` | `rgba(0,0,0,.26)` | `rgba(0,0,0,.54)` | 弹层全窗遮罩 |
| **Border** | `border` | `rgba(0,0,0,.08)` | `rgba(255,255,255,.075)` | 1px 发丝分隔线 |
| | `border_strong` | `rgba(0,0,0,.13)` | `rgba(255,255,255,.12)` | 浮层描边、Kbd 边框、进度条底轨 |
| | `input`（控件边框） | `rgba(0,0,0,.14)` | `rgba(255,255,255,.12)` | 输入框、复选框、Secondary 按钮描边 |
| **Text** | `foreground` | `#18181B` | `#ECECEF` | 正文、文件名、标题、激活文字 |
| | `muted_foreground` | `#636369` | `#8F8F96` | 次要文案、祖先面包屑、元数据（大小/时间） |
| | `faint_foreground` | `#96969E` | `#5E5E66` | 分组标题、占位符、快捷键尾标、箭头图标 |
| **Primary CTA** | `primary` | `#1C1C1F` | `#EDEDF0` | 唯一主动作按钮（上传/保存/创建/暂停并退出） |
| | `primary_hover` / `active` | `#2C2C30` / `#101012` | `#FFFFFF` / `#DCDCE0` | 主按钮悬停 / 按下 |
| | `primary_foreground` | `#FFFFFF` | `#141416` | 主按钮反向文字 |
| **Control** | `ctrl_bg` / `hover` | `#FFFFFF` / `#F7F7F9` | `#242428` / `#2C2C31` | Secondary 按钮、输入框、步进器面 |
| | `thumb_bg` | `#FFFFFF` | `#2C2C31` | Segmented Control 抬起滑块面 |
| **Interactive** | `accent` | `#186FE8` | `#4D90F0` | **克制 macOS 蓝**：勾选、进度条、焦点环、链接、外观选中环、活动指示点 |
| | `accent_soft` | `rgba(24,111,232,.11)` | `rgba(77,144,240,.15)` | 活动点外环、文本链接 hover 底 |
| | `hover` / `active` | `rgba(0,0,0,.045)` / `.075` | `rgba(255,255,255,.055)` / `.09` | 中性行悬停、Ghost 按钮悬停 |
| | `sidebar_selection` | `rgba(0,0,0,.068)`（合成 `#E4E4E7`） | `rgba(255,255,255,.085)`（合成 `#27272B`） | 侧栏 Bucket 选中、设置导航选中、命令面板当前项 |
| | `selection` / `strong` | `rgba(24,111,232,.09)` / `.135` | `rgba(77,144,240,.16)` / `.22` | 对象列表选中行 / 选中行悬停、代码当前行高亮 |
| | `focus_ring` | `rgba(24,111,232,.28)` | `rgba(77,144,240,.34)` | 控件聚焦外环（对齐 `gpui-component` 原生 `FocusRing`：`1px accent` 边 + `3px` 半透明外环） |
| **Status** | `danger` / `hover` / `fg` | `#CF3438` / `#B8292D` / `#FFFFFF` | `#D9484C` / `#E5585C` / `#FFFFFF` | 破坏性按钮（深浅均配白字）、错误文案与图标 |
| | `danger_soft` / `border` | `rgba(207,52,56,.08)` / `.24` | `rgba(217,72,76,.13)` / `.30` | 失败行微底、语法错误内联诊断条 |
| | `warning` / `soft` / `border` | `#B06F05` / `.09` / `.24` | `#D4962A` / `.13` / `.28` | 未保存修改圆点、覆盖/重启警告条 |
| | `success` / `soft` / `border` | `#1D8A4B` / `.09` / `.22` | `#34B368` / `.13` / `.26` | 已完成圆点、已保存提示、复制路径勾选 |

**文件图标与服务商角标（去彩虹化）**：

- **目录**：唯一蓝 `file_folder_color` —— 浅 `#3B82D6` / 深 `#5B9BF0`。
- **所有文件类型**：统一使用静谧低饱和石板灰 `file_muted` —— 浅 `#76767E` / 深 `#8A8A93`（仅靠 Lucide 图标字形区分图片/代码/文档/归档/音视频等；不再使用 9 色彩虹图标）。
- **侧栏账号服务商角标**（`18×18` 圆角 `4px` 低饱和底 + `#FFFFFF` 单字母）：
  - 七牛 Kodo `Q`：浅 `#6B6852` / 深 `#5C5947`
  - 阿里云 OSS `A`：浅 `#3B6EA5` / 深 `#365F8C`
  - 腾讯云 COS `T`：浅 `#2F7268` / 深 `#2B635A`

**代码语法高亮（仅用于文本预览与编辑器）**：

| Token | 浅色 | 深色 |
|---|---|---|
| `syn_key`（键/属性） | `#274F9E` | `#8AB4F8` |
| `syn_str`（字符串） | `#236E3B` | `#8CC99C` |
| `syn_num`（数值/布尔） | `#A15206` | `#E0A36B` |
| `syn_com`（注释） | `#8E8E96` | `#6C6C74` |

**用色硬约束**：
- **禁止**把 `accent` 或 `primary` 用作侧栏 Bucket 实心蓝条；侧栏选中一律用 `sidebar_selection` 中性底 + 左侧 `accent` 小圆点。
- **禁止**深色模式下把 `danger` 按钮前景写成黑字（深浅模式均配 `#FFFFFF` 保证威严与对比度）。
- **禁止**用带框彩色小药丸表达状态；状态反馈一律用 **6px 圆点 + 文案**（失败/成功可配对应文字色）。
- 对比度基线：正文 ≥ 4.5:1、图标/边框图形 ≥ 3:1；`theme.rs` 单测需同步锁定本节六族色板与一蓝一灰文件图标纪律。

### 2.2 排版

- **界面字体族**：`-apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", "Helvetica Neue", sans-serif`（`Settings.ui_font_family` 可覆盖，默认系统默认）。
- **代码/技术字段字体族**：`ui-monospace, "SF Mono", Menlo, monospace`（对象 Key、ETag、RequestId、代码编辑器、语言微标）。
- **字号阶梯**（`tokens.rs` 基准值 × `ui_font_scale` `0.85–1.40`，禁止新增第 9 档）：

| token | 基准 | 用途 |
|---|---|---|
| `caption` | 11px | 分组标题、Kbd、语言微标、字节数、错误原因、缩略图标签 |
| `label` | 12px | 元数据（大小/时间/状态条）、表头、字段标签、紧凑按钮、菜单项 |
| `body` | 13px | 正文、对象名、面包屑、输入框、命令面板条目、设置项 |
| `heading` | 15px | 空态标题、预览兜底标题 |
| `title` | 15px | 弹层 / ConfirmSheet / 设置页标题（Semibold `600`） |
| `display` | 20px | 关于面板应用名 / 大标题 |
| `icon_sm` / `icon_lg` | 24–28px / 42px | 空态与兜底居中图标 |

- **字重（严格对齐 GPUI `FontWeight` 整百档）**：`400` 正文（`NORMAL`）、`500` Medium（选中项、字段标题、主按钮、Bucket 入口）、`600` Semibold（弹层标题、当前面包屑段）。禁止非百位中间字重（如 `480 / 540 / 590`）与 `700+` 粗体。
- **字距与行高**：GPUI 0.3.0 不提供 `letter-spacing`，全部沿用系统默认字距；行高一律用整数像素（`18 / 20 / 22 / 30px`）。
- **数字与截断**：大小、时间、行数、进度、缩放百分比一律 `tabular-nums` 且表内右对齐；除传输失败原因与诊断条可换行外，其余单行 `truncate`（`…`）。
- **快捷键符号**：仅用 `⌘ ⌥ ⌃ ⇧ ↵ ⌫ Esc`，不写 `Cmd+Shift+F`。

### 2.3 间距、圆角与壳层几何

- **间距刻度**：4px 基准，全部整数（常用 `2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 24`）。
- **圆角刻度**（全部整数，对齐 `gpui-component` `ThemeConfig.radius: Option<usize>`）：
  - `radius_chip()` = `4px`（服务商角标、语言微标、Kbd；`Checkbox` 为 `radius / 2 = 3px`）
  - `radius()` = `6px`（按钮、输入、列表行、侧栏行、菜单项；与 `ThemeConfig.radius = 6` 一致）
  - `radius_menu()` = `9px`（弹出菜单、外观缩略图卡片；预览视口盒为 `8px`）
  - `radius_lg()` = `10px`（弹层/Sheet/命令面板卡片；与 `ThemeConfig.radius_lg = 10` 一致）
  - `radius_win()` = `12px`（主窗口外框）
  - `radius_nested(inset) = radius_lg() − inset`（同心圆角规则）

**壳层几何指标**（固定架构指标；文字相关列宽与行高走 `tokens::text`）：

| 区域 | 尺寸 | 构成 |
|---|---|---|
| **Full-Height 贯通侧栏** | 默认 `226px`（可拖 `180–360px`），折叠 Rail `50–52px` | 顶 `44px`（红黄绿灯 + 侧栏折叠按钮）→ 滚动树区（账号头行 `30px` / 嵌套 Bucket 行 `29px` / `+ 添加账号` `28px`）→ 常驻底栏（传输 + 设置） |
| **内容区顶栏** | `44px` 高 | 与侧栏顶齐平；左 `← →` 导航（`24×24`）→ 中无胶囊面包屑（flex 1）→ 右传输触发胶囊 / 更新条目 |
| **内容区轻量工具栏** | `40px` 高 | 左：`上传 ▾`（Primary Split）→ `新建目录`（Secondary）→ 16px 竖线 → `下载`（Ghost）→ `更多 ▾`（Ghost）；右：`212px` 内嵌图标搜索框 + 刷新按钮（`28×28`） |
| **对象表头** | `30–34px`（`object_header_height()`） | 列：`28–30 / 1fr / 90–96 / 144–148`（随字号缩放），左右对齐行内边距 |
| **对象行** | `30–31px`（`row_height()`） | `uniform_list` 固定行高 + `row_line_height()`；圆角 `6px`；无逐行分隔线、无斑马纹、无行内悬停按钮 |
| **状态条** | `30–34px` 高 | 顶部 1px 发丝线；左总项数 + 排序，中操作反馈或「已选 N 项 · 清除」，右 `每页条数` 选择框（`22–24px` 高）与「加载更多」 |
| **弹层宽矩阵** | `380–400` / `440–460` / `520` / `560–580` / `600` / `820` / `820–880` | ConfirmSheet / 账号与目录表单 / 对象详情 / 命令面板 / 复制移动 / **图片与文本预览（固定视口 `316px`）** / 设置 |

- **响应约束**：弹层一律 `w_full().max_w(px(N))`，最小窗口 `720×520` 下不溢出、可滚动。

### 2.4 层级、触感阴影与动效

- **层级（自下而上）**：壳层（侧栏/顶栏/工作区）→ 传输抽屉 → 对象详情 / 重命名 / 新建目录 → 预览（图片/文本）→ 复制/移动 → 设置 → 命令面板 → **ConfirmSheet（最顶）**。同一时刻仅允许一个菜单展开。
- **物理触感阴影**：
  - 壳层平铺，无阴影。
  - **控件微触感（全整数像素阴影，无 `0.5px` 亚像素扩散）**：浅色 Secondary 按钮 `0 1px 2px rgba(0,0,0,.05)`、Primary 按钮 `0 1px 2px rgba(0,0,0,.14) + inset 0 1px 0 rgba(255,255,255,.14)`、分段滑块 `0 1px 3px rgba(0,0,0,.09) + 0 0 0 1px rgba(0,0,0,.05)`；深色控件与菜单/弹层统一加顶边 `inset 0 1px 0 rgba(255,255,255,.07)` 微光。输入框与复选框保持纯平 `1px` 描边（对齐 `gpui-component` 原生实现）。
  - **浮层阴影**：`shadow_pop`（菜单/Popover）与 `shadow_modal`（弹层/Sheet/命令面板），细边均用整数 `0 0 0 1px`；全应用不使用 `backdrop-filter` 毛玻璃（GPUI 0.3.0 不支持通用背景模糊）。
- **动效**（`ui/motion.rs`，全整数毫秒）：
  - 浮层入场：`OVERLAY_ENTER_MILLIS = 180`（`cubic-bezier(0.2, 0, 0, 1)`，经 `overlay::fade_in`），退场即时移除。
  - 交互过渡：`80–150ms`；手风琴展开/收起切换 `chevron-right` / `chevron-down` 图标（GPUI `Div` 不支持 CSS `transform: rotate`）；复制成功反馈保持 `1300ms` 复原。
  - 传输进度按 `100ms` 节流回写，事件驱动无轮询；严格尊重 `App::reduce_motion()`。

### 2.5 图标体系（单一 Lucide · 统一线宽与尺寸）

- **唯一图标体系**：全部统一使用 **Lucide 24×24、`stroke-width = 2`（整数）、圆头圆角（`round`）、`currentColor`**（来源：`gpui-kit-assets` 默认 Lucide 集 + `crates/ui/assets/icons/lucide-*.svg` 内嵌，单测锁死所有内嵌 SVG 均为 `viewBox="0 0 24 24"` 与 `stroke-width="2"`）。
- **严禁混入非 Lucide / 异线宽图标**：**禁止**使用 `IconName::WindowClose`（`stroke-width="1"` 非 Lucide 细线，关闭统一用 `IconName::Close`）；**禁止** `1.85` 等小数线宽；**禁止**使用星星/魔法棒（`sparkles`）表示代码格式化（统一用 `align-left`）；**禁止** ConfirmSheet 36px 彩色方块图标；**禁止** Segmented Control 对勾图标。
- **GPUI 尺寸铁律**：`gpui-component` `Icon::into_svg` **不读取 `.text_size(...)`**（仅认 `.size(...)` 或 `.with_size(Size::Size(...))`）。所有图标必须显式调用 `.size(...)` / `.with_size(...)`，禁止对 `Icon` 使用 `.text_size(...)`（否则尺寸回落到父级 `font_size`，造成同一套图标被缩放到不同物理粗细）。
- **严格 4 档整数尺寸**（跟随 `tokens::text` 缩放）：

| 档位 | 基准尺寸 | 用途 |
|---|---|---|
| **微型辅助** | `12px`（勾选勾 `10px`） | 面包屑分隔 `›`、每页条数 `↕`、按钮下拉 `▾`、字段小错误图标 |
| **标准界面** | `14px`（`Size::Small`） | **全应用常规交互图标唯一档**：顶栏导航/面包屑 `database` 与 `link`、侧栏折叠/`+`/展开箭头/底栏传输与设置、工具栏上传/新建目录/下载/刷新/搜索前缀、5 类弹出菜单、设置左导航、预览工具条、弹层关闭按钮 |
| **列表对象** | `16px` | 对象列表行内的目录图标与文件类型图标 |
| **空态兜底** | `28px`（`tokens::icon_sm()`） | 空态、加载失败、不支持预览兜底居中大图标 |

- **全应用同义动作唯一字形映射**（同一动作在工具栏 / 菜单 / 侧栏 / 设置中必须共用同一 Lucide 字形）：

| 语义动作 | 唯一 Lucide 图标 | 禁止混用 |
|---|---|---|
| 上传文件 | `upload` | — |
| 新建目录 / 上传文件夹 | `folder-plus` | `folder` |
| 下载 | `download`（带托盘） | `arrow-down`（光秃箭头） |
| 传输 / 传输与下载 | `arrow-up-down` | `chevrons-up-down`、`arrow-down` |
| 刷新 / 重试 | `refresh-cw` | `rotate-cw` |
| 获取地址 / 复制路径 | `link` | `external-link` |
| 重命名 | `pencil` | `replace` |
| 移动到 | `arrow-right` | `folder` |
| 复制 / 复制到 | `copy` | — |
| 删除 | `trash-2`（`IconName::Delete`） | — |
| 关闭 | `x`（`IconName::Close`） | `window-close`（1px 非 Lucide） |
| 折叠/展开侧栏 | `panel-left-close` / `panel-left-open` | — |
| Pop-up 选择器（每页条数） | `chevrons-up-down` | `chevron-down` |
| 格式化 / 压缩 / 换行 / 棋盘格 | `align-left` / `minimize-2` / `wrap-text` / `grid-2x2` | `sparkles` |

- **图标墨色平衡**：为消除高反差导致的“黑图标显粗、灰图标显细”视觉差，Secondary 按钮（如「新建目录」）与 Ghost 图标默认统一使用温和的 `muted_foreground`（悬停/按下升至 `foreground`）；仅 Primary 反色主按钮（「上传」白/黑）与激活态/语义色图标（目录蓝、危险红、成功绿）使用全对比色。

### 2.6 可访问性与键盘

- **焦点环（对齐 `gpui-component` 1.1.0 `FocusRing`）**：所有交互控件可见焦点统一采用 `1px accent` 边 + `3px` 半透明外环（`FOCUS_RING_WIDTH = 3px`）；`track_focus` 完整覆盖。
- **命中区**：常规按钮与图标按钮 `28×28`（紧凑/顶栏导航 `24×24`）。
- **核心快捷键**（集中在 `crates/ui/src/actions.rs`）：

| 键 | 动作 | 键 | 动作 |
|---|---|---|---|
| `⌘K` | 命令面板 | `⌘L` | 面包屑路径编辑 |
| `⌘F` | 聚焦前缀搜索框 | `⌘U` | 上传文件 |
| `⌘R` | 刷新列表 | `⌘,` | 打开设置 |
| `⌘[` / `⌘]` | 后退 / 前进 | `⌘⌥S` | 折叠/展开侧栏 |
| `⌘Q` | 退出（有活动传输走确认层） | `⌘W` | 关闭窗口（禁用 close 动画） |
| `⌘A` | 全选对象（Workspace context） | `⌘⌫` | 删除对象（确认层） |
| `Space` | 打开/关闭预览 | `Return` | 重命名弹层 |
| `←` / `→` | 预览内切换相邻对象 | `↑` / `↓` | 列表/菜单/命令面板导航 |
| `⇧⌥F` | 文本编辑器内格式化代码 | `⌘S` | 保存并上传（仅 dirty） |
| `Esc` | 关闭当前浮层 / 取消编辑 | `Tab` / `⇧Tab` | 焦点遍历 |

- **上下文隔离**：输入框内不抢 `⌘C/⌘V/⌘X/⌘A`；ConfirmSheet 打开时切换 `PromptRoot` 屏蔽底层工作区键位。

### 2.7 文案规范

- 中文为主，领域术语保留原文（Bucket、Object Key、ETag、Quick Look、AccessKey/SecretKey、RequestId、JSON/XML/YAML 等）。
- 按钮用简洁动词（2–6 字）；确认层标题直接写明动作与对象/数量（「永久删除这 3 个对象？」「有 2 个传输任务尚未完成」）；错误文案 `<动作>失败：<原因>` 并保留 `RequestId`；空态给下一步引导，空闲时隐藏传输入口与提示。

---

## 3. 组件规范

> 所有样本与交互态均可在 [`docs/design/components.html`](docs/design/components.html) 直接点击核对。

### 3.1 Button（`gpui-component Button`）
- **变体**：
  - `Primary`：中性石墨黑（浅）/ 象牙白（深），带顶边内高光与微阴影，一个区域最多一个。
  - `Secondary`：白面/炭灰面 + `input` 描边 + 微投影，用于次级重要动作（如「新建目录」「取消」「重试」「下载」）。
  - `Ghost`：透明底 + `muted_foreground`，hover 浮中性底并升为主前景色（工具栏轻操作、关闭）。
  - `Danger`：成熟深红（`#CF3438` / `#D9484C`）+ 纯白文字，仅用于真正不可逆确认主按钮。
  - `DangerGhost`：透明底红字，hover `danger_soft`（编辑账号左下「删除账号」、退出确认「立即退出」）。
  - `TextLink`：`accent` 蓝字，高 `22px`（状态条「清除」）。
  - `Split`（上传）：左侧 Primary 主段 + `1px` 低透分隔线 + 右侧 `24px` Primary caret 段，两段独立可点。
- **尺寸**：标准高 `28px`（`px 11`，圆角 `6px`，字号 `13px`）；紧凑 `sm` 高 `24px`（`px 8`，圆角 `6px`，字号 `12px`）；图标按钮 `28×28`（紧凑 `24×24`）。
- **状态**：default / hover / active / focus-visible / disabled（`opacity .42`）/ loading（同位置 spinner + 「保存中…」，禁用并保持宽度）。

### 3.2 Input / 内嵌前缀搜索 / ⌘L 路径框 / Stepper / Select
- **文本输入**（`Input::new(state).small()`，表单/搜索显式 `h 28px`，行内重命名保持 `24px`）：圆角 `6px`、`ctrl_bg` + 纯平 `1px input` 边（无内阴影）；聚焦 `1px accent` 边 + `3px focus_ring`；校验错误 `1px danger` 边 + `3px danger_soft` 环 + 字段下 `12px` 红字与 `alert-triangle` 图标；只读 `surface_subtle` + `border`（区别于禁用 `opacity .48`）。
- **内嵌图标前缀搜索框**（取代旧版框外独立放大镜按钮）：宽 `212px`、高 `28px`，采用 macOS `NSSearchField` 形态——**搜索图标内嵌在输入框左侧**（`Input::prefix(...)`），右侧未输入时显示轻量 `⌘F` Kbd（输入后显清除 `×`）；回车提交**服务端前缀搜索**，Esc 清空/退出。
- **`⌘L` 路径编辑框**：原地替换顶栏面包屑，高 `26px`、最大宽 `420px`，左侧 `database` 微图标，右侧行内提示 `↵ 跳转  Esc 取消`。
- **数字步进器（Stepper）**：宽 `128–140px`、高 `28px`，圆角 `6px`，左数值 `tabular-nums`，右侧 `−` / `+` 按钮各 `26px` 并以 `1px border` 分隔。
- **Select**：高 `28px`、宽 `240px`，右侧 `chevron-down`，点击展开锚定菜单。

### 3.3 Checkbox / Radio / Segmented / 外观模式缩略图选择器
- **Checkbox**（对齐 `gpui-component Checkbox`）：`16×16px`、圆角 `3px`（`radius / 2`）、`1px` 边框，勾选为纯平 `accent` 蓝底 + 白勾。**行高亮与复选框严格 1:1 绑定（单一选择真源）**：普通单击整行替换选择为 `[该行]`（同步高亮并勾选），点击复选框或 `⌘Click` 增量切换，⇧Click 范围选中，`⌘A` 全选；右键未选中行先收敛选择为 `[该行]`，右键已多选行保持多选集合。
- **Radio**（对齐 `gpui-component Radio`）：`16×16px` 圆环、`1px` 边框，选中为 `accent` 填充 + `6×6px` 内白圆点。
- **Segmented Control（macOS 抬起滑块）**：容器 `surface_inset` + `1px border` + 圆角 `8px` + 内距 `2px`；选中项为抬起纯色滑块 `thumb_bg` + `thumb_shadow` + `500` 字重；**禁止蓝底、禁止对勾图标**。用于账号弹层「服务商选择」三等分。
- **外观模式视觉缩略图选择器（Settings → 外观）**：替代纯文字单选/分段——横向并排三张 `84×56px`（圆角 `9px`，`1px` 默认描边）迷你 CloudStorage 窗口缩略图：
  1. **跟随系统**：两个 `42px` 宽 `overflow: hidden` 裁剪容器（左 `left: 0` 浅色、右 `left: -42px` 深色，不依赖 CSS `clip-path`），无缝拼合同一套迷你窗口；
  2. **浅色**：浅灰外框 + 白底迷你侧栏/对象列表；
  3. **深色**：深炭外框 + 石墨底迷你侧栏/对象列表。
  - 选中态带 `1px accent` 边 + `2px accent` 外环，下方居中 `12px` 标签（「跟随系统」「浅色」「深色」）同步升为 `foreground` `500`。全部由 GPUI 原生 `div()` 以整数像素绘制，零图片资源。

### 3.4 Kbd / 状态圆点 / 计数胶囊 / 语言微标
- **Kbd**：`min 20×20px`、圆角 `4px`（库默认 `radius/2 = 3px`）、`surface_subtle` + `1px border_strong`、`11px` `muted_foreground`。
- **状态小圆点（Status Dot）**：`6px` 实心圆点（`accent` 传输中 / `success` 已完成 / `warning` 等待网络或未保存 / `danger` 失败）+ `6px` gap + `12px` 文字；彻底取代带框彩色药丸。
- **计数胶囊（侧栏底栏传输计数）**：`min 16×16px`、圆角 `8px`、`surface_inset` + `1px border`、`11px` `tabular-nums`，仅活跃数 > 0 时显示。
- **格式语言微标（预览控制条）**：等宽 `11px`（`JSON` / `PNG` / `PDF` 等），`surface_inset` + `1px border` + 圆角 `4px`。

### 3.5 右键菜单、下拉浮层与原生菜单栏（对齐 Apple HIG · Menus）
- **统一形状**（`ui::menu::popup / item / separator`）：`popover` 底、圆角 `9px`、内距 `4px`、`shadow_pop`（深色带顶边微光）；组标题 `11px` `500` `faint_foreground`；条目高 `27–28px`、圆角 `6px`、图标槽 `14px` + 文案 `13px` **Regular `400`**（仅每页条数当前勾选态与组标题用 `500`）；危险项置底前置分隔线，`danger` 色 + 高亮 `danger_soft`；禁用项 `faint_foreground` 不可点。**不设菜单底部教学提示条**（移除 `ui::menu::footer`）。
- **Apple HIG 通用菜单规则**：
  - **省略号（`…`）唯一准则**：凡需要用户输入或二次确认才能完成的动作一律带 `…`（`下载…`、`重命名…`、`复制到…`、`移动到…`、`删除…`、`新建目录…`、`上传文件…`、`上传文件夹…`、`添加账号…`、`修改账号信息…`、`设置…`、`命令面板…`、`跳转路径…`）；立即无弹窗执行的动作不带 `…`（`详情`、`获取地址`、`检查更新`、`关于 CloudStorage`、`刷新`、`隐藏/显示边栏`、`保存并上传`）。
  - **对勾/图标基线对齐**：当菜单中任意项包含勾选标记（`✓`）或图标时，同级无图标项必须在左侧保留等宽 `14px` 空白占位槽，保证全部文案对齐在同一垂直基线上。
  - **Pull-down vs Pop-up 触发图标**：动作下拉菜单（`上传 ▾`、`更多 ▾`）用单向下箭头 `chevron-down`；互斥状态选择菜单（状态条「每页条数」）用双向上下箭头 `chevrons-up-down`。
  - **单焦点高亮联动**：同一时刻最多仅有一项高亮；鼠标移入（`on_hover`）同步更新键盘高亮索引 `menu_highlight` 并共用单一高亮底色，禁止鼠标悬停与键盘高亮同时亮两行。
- **全应用 5 类弹出菜单**：
  1. **对象右键菜单**（窗口坐标锚定，自动边缘夹紧；不显示顶部冗余对象名标题行、**不显示右侧键盘快捷键**）：按功能语义分组，固定 7 项：`详情` → 分隔线 → `获取地址`、`下载…` → 分隔线 → `重命名…`、`复制到…`、`移动到…` → 分隔线 → `删除…`（danger）。多选对象时「详情」「获取地址」「重命名…」置灰禁用；目录行禁用不适用项。遵循 Finder 右键语义：右键未选中行先收敛到该行；右键多选集合内行保持多选批量操作；再右键同行收起。
  2. **上传下拉菜单（`上传 ▾`）**：`上传文件… ⌘U`、`上传文件夹…`。
  3. **工具栏更多菜单（`更多 ▾`）**：`新建目录…` → 分隔线 → `复制到…`、`移动到…` → 分隔线 → `删除… ⌘⌫`（danger）；无选中对象时对象类条目置灰禁用。
  4. **每页条数 Pop-up 菜单**（按钮配 `chevrons-up-down`）：`50 / 100 / 200 / 500 条/页`，当前项左侧显示 `accent` 对勾并 `500` 加粗，未选中项保留 `14px` 空白占位槽对齐文本。
  5. **面包屑折叠上级菜单（`…` 锚定）**：标题「折叠的上级目录」→ 被折叠祖先列表（`folder` 蓝图标 + 名称），无底部教学文案。
- **macOS 原生顶部菜单栏（`crates/desktop/src/main.rs`）**：
  - **App 菜单**：`关于 CloudStorage`、`检查更新`（不带 `…`）→ 分隔线 → `设置…` → 分隔线 → 标准系统隐藏项（`隐藏 CloudStorage ⌘H`、`隐藏其他 ⌥⌘H`、`全部显示`，若 gpui 支持对应 OsAction/原生桥接则接入）→ 分隔线 → `退出 CloudStorage ⌘Q`。
  - **显示菜单**：侧栏开关项随当前状态动态切换文案为 **「隐藏边栏」/「显示边栏」**（禁用静态「切换边栏」）。
  - **传输菜单**：不与「对象」「显示」重复列上传/刷新；仅放置传输队列专属动作（动态切换「显示传输面板 / 隐藏传输面板」、以及「暂停全部传输」「继续全部传输」）。
  - **窗口菜单**：包含标准 macOS 窗口命令（`最小化 ⌘M`、`缩放`、`前置全部窗口`），不再仅孤立重复「关闭窗口」。
- **行为**：同一时刻只展开一个菜单；点击外部或 `Esc` 关闭并归还工作区焦点；键盘 `↑↓` 自动跳过禁用项、`Enter / Space` 触发高亮项。

### 3.6 Modal（通用弹层）
- **骨架**：`overlay::mask` → `overlay::surface`（`popover` 底、圆角 `10px`、`shadow_modal`、阻断鼠标冒泡）→ Header（`p 16 18 10`，标题 `15px` `600` + 右侧 `24×24` 关闭）→ Body（`p 4 18 18`，gap `14px`）→ Footer（`surface_subtle` 底、顶 1px 发丝线、`p 11 18`，左状态/辅助信息，右动作按钮「取消在左、主动作在右」）。
- **状态**：busy（保存/删除/上传/复制中）禁用关闭（X / Esc / 遮罩 / 取消）并显示按钮 loading；所有校验与系统错误留在弹层内原地呈现。

### 3.7 ConfirmSheet（纯排版原生确认层，`workspace/prompt.rs`）
- **视觉去模板化**：**移除 36px 彩色半透明圆角图标方块**，回归纯排版 macOS Sheet（宽 `380–400px`）：
  - 内容区（`p 20 20 16`，gap `10px`）：标题（`15px` `600`，问句或明确事实）→ 后果说明（`13px` `muted_foreground`，行高 `20px`）→ 可选柔和明细框（`surface_subtle` + `1px border` + 圆角 `7px`，列最多 3 个对象或任务进度；安装更新/删除账号带活动传输时使用 `warning_soft` + `warning_border` 提示条）。
  - 底部按钮区（顶 1px 线，`p 11 18`，右对齐）：2 或 3 按钮（取消 `Secondary/Ghost` → 可选次动作 `Outline/DangerGhost` → 唯一主动作 `Primary/Danger`）。
- **覆盖范围**：⌘Q 退出确认、删除对象、删除账号（账号弹层内）、保存文本覆盖、安装更新、默认下载目录确认；视图代码禁止 `window.prompt`。

### 3.8 面包屑 Breadcrumb（`workspace/titlebar.rs`）
- **无胶囊轻量形态**：容器透明无凹陷槽，贴内容宽度；**移除 Bucket 厚灰胶囊与 `/` 文本斜杠**：
  - Bucket 入口：`14px database` 图标 + Bucket 名（`500`，非根时 `muted_foreground` 可点回根，根目录时为当前段 `foreground 600` 不可点）；
  - 分隔符：`12px chevron-right`（`›`，`faint_foreground` 65% 透明）；
  - 祖先段：`26px` 高透明文字按钮，hover 浮中性 `hover` 底；
  - 当前段：`foreground 600`，不可点；
  - 尾部复制按钮：`24×24` `link` 图标，默认 opacity 55%，悬停路径区 100%，点击复制 `bucket/prefix/` 后 1300ms 内变 `success` 绿色对勾。
- **折叠与拖拽**：路径 > 4 段折叠为「首段 › … › 父段 › 当前段」，`…` 弹出折叠上级菜单；容器空白处不阻断鼠标，保留标题栏拖拽与双击缩放。

### 3.9 侧栏 Sidebar（账号-空间展开/收起树）与 Rail（`workspace/sidebar.rs`）
- **Full-Height 贯通布局**：侧栏顶至窗口上缘，顶部 `44px` 区放 macOS 红黄绿灯与右侧 `24×24` 侧栏折叠按钮（`⌘⌥S`）。
- **手风琴展开/收起树（替代旧版上下分离两段）**：
  - 顶部微标头「账号与空间」+ 右侧 `+` 按钮（添加账号）。
  - 每个账号为独立 `.acct-group`（组间 `6px` 间距）：
    - **账号头行（`30px`）**：`18×18` 圆角 `4px` 低饱和服务商角标（`Q` / `A` / `T`）+ 账号名称（`13px` `500`）+ 右侧 `14px` 折叠箭头（收起 `chevron-right` / 展开 `chevron-down`，不依赖 CSS 旋转）。单击展开/收起下属空间（按需懒加载并缓存），双击编辑账号凭证（经 `doubleClickInterval` 仲裁）。
    - **嵌套 Bucket 行（`29px`）**：直接缩进嵌套在展开账号下方；左 `6px` 指示圆点（默认 `border_control` 灰点）+ 空间名（单行截断）。选中态为 **`sidebar_selection` 中性圆角底 + `foreground 500` + 左侧 `accent` 蓝点与 `3px accent_soft` 微环**。支持多账号同时展开，跨账号 1 次点击切换空间。
    - **加载 / 失败 / 空态**：加载中在账号下方同缩进展示 `11px spinner + 正在加载空间…`；失败原地展示 `danger` 文案 + 点击重试（账号缺少 `ListBuckets` / `cos:GetService` 权限时即落在这一态，文案直接点名缺的权限）；已加载但列表为空时展示轻量「暂无空间」（`faint_foreground`，`12px`）。空间只能来自列表，不提供手填入口。
  - 树末尾提供 `+ 添加账号` 轻量入口；底栏固定滚动区外，左「传输 + 计数胶囊」、右「设置」。
- **折叠 Rail（`50–52px`）**：居中展示服务商角标、细分隔线、已加载空间图标与底部传输/设置图标。

### 3.10 工具栏 Toolbar 与对象列表 Table / Status Bar
- **40px 轻量工具栏**（`workspace/object_list.rs`）：左组 `上传 ▾`（Primary Split）→ `新建目录`（Secondary）→ 16px 竖线 → `下载`（Ghost）→ `更多 ▾`（Ghost）；右组 `212px` 内嵌搜索图标前缀搜索框（`⌘F`）+ `28×28` 刷新按钮。
- **对象列表**：`uniform_list` 固定行高（`30–31px`），列宽 `28–30 / 1fr / 90–96 / 144–148`（随字号缩放）；目录用 `file_folder_color` 蓝图标，文件统一用 `file_muted` 石板灰图标；悬停 `hover` 中性底，选中 `selection` 淡蓝底；支持单击/双击/多选/右键菜单/Finder 拖放（拖入提示为 `2px` 虚线框，不加彩色底色）。
- **状态条**：高 `30–34px`，左总数与排序，中优先操作结果（成功绿/失败红）否则「已选 N 项 · 清除」，右 `每页条数` 选择框与「加载更多」。

### 3.11 传输面板与标题栏胶囊（`workspace/transfers.rs`）
- **标题栏胶囊**：仅活跃任务 > 0 时出现，`26px` 高，图标 +「N 项传输中」+ `40×3px` 进度条，点击展开/收起传输抽屉；空闲完全隐藏。
- **传输抽屉**：钉在内容顶栏下方，汇总条 `36px`（spinner + 计数 + 总进度条 + 字节 + 收起箭头）。
- **任务条目容器（`.tp-entry` — 严禁行内割裂）**：
  - 每条任务整体包裹在单个条目容器内，**只在整条任务底部画 1px 分隔线**（最后一条无）。
  - 主行网格：`minmax(0, 1fr) 76px 104px 74px 52px`，列间距 `14px`，内距 `8px 14px`；进度条按状态着色（进行中 `accent`、已完成 `success`、失败 `danger` 柔和短条）；状态列用 `6px` 圆点 + 文案；活动态操作 `Ghost sm`「取消」、失败态操作 `Secondary sm`「重试」、终态无操作。
  - **失败原因**：紧跟在同一 `.tp-entry.is-error` 容器内（整块给 `danger 3%` 极淡底色，主行下无分隔线、不用负 margin），左对齐文件名（`36px`）并以 `2px danger_border` 左侧竖线引导，`12px danger` 全宽换行不截断，`RequestId` 用等宽字体。
  - 仅存在终态任务时显示底栏「清除已完成」。

### 3.12 预览家族：图片预览 / 文本代码格式化编辑器 / 兜底 / 对象详情（`workspace/preview.rs`）
- **统一骨架与固定视口**：图片预览、文本编辑器、不支持/超大兜底、加载/失败态共用 **`820px` 宽弹层**与 **`316px` 固定视口高度（`min-height === max-height`）**，左右 `← / →` 在不同类型对象间连续切换、编辑器执行格式化/压缩或弹出诊断条时，弹层高度 **0px 跳动**。
- **公共 Header**：左文件图标 + 文件名 + 序号或编辑状态圆点；右 `← / →` 相邻对象切换按钮 + 竖线 + 关闭按钮。
- **图片预览**：
  - `38px` 顶部控制条：左格式微标（`PNG` / `JPG` / `WEBP` 等）+ `宽 × 高 · 体积 · MIME`；右 `−` `100%` `+` `适应` + 竖线 + `透明棋盘格开关`（`grid` 图标，透明 PNG 默认开启）。
  - 画布区默认等比完整居中显示（`max_w_full / max_h_full` + Contain，不用 `size_full`），缩放范围 `50%–200%`（步长 `25%`，按目标整数宽高缩放，不依赖 CSS `transform`）；透明棋盘格以 `16×16px` 整数网格按需绘制；**不放冗余「系统预览」按钮**。
  - Footer：左对象 Key（mono 单行截断），右 `复制链接`（Ghost）+ `下载`（Secondary）。
- **文本预览与代码格式化编辑器**：
  - `38px` 顶部控制条：左语言微标（`JSON` / `XML` / `YAML` / `TOML` / `CSS` / `SQL` / `HTML` 等）+ `行数 · 体积 · UTF-8`；右动作组：
    - **`格式化 ⇧⌥F`**（`Secondary sm`，图标 `align-left`，禁用 AI 星星图标）：支持常见结构化文本一键本地格式化——**`JSON`、`XML / HTML / SVG`、`YAML`、`TOML`、`CSS`、`SQL`**；普通纯文本（`.txt` / `.log` / `.md` 等）自动隐藏该按钮，保持工具栏纯净。
    - **`压缩`**（`Ghost sm`，`minimize-2` 图标）：仅 `JSON / XML` 等支持单行压缩的格式显示。
    - 竖线分隔 + **`自动换行`**（`24×24` toggle 按钮，`wrap-text`）+ **`复制全文`**（`24×24` 按钮，点击 1.3s 变绿勾）。
  - **安全编辑与保存闭环**：代码区在 `316px` 固定盒内垂直/水平滚动；点击格式化或压缩仅修改本地编辑缓冲并标记 `● 已格式化 · 未保存`，不直接覆盖云端对象；内容相对原文无改动时「保存并上传」保持禁用（`⌘S` 做同一 dirty 校验）；保存触发 ConfirmSheet 覆盖确认。
  - **语法错误内联诊断（对齐 `gpui-component Editor` 能力）**：格式化解析失败时**不弹窗、不丢弃编辑内容**，在固定 `316px` 代码盒底部显示内联诊断条（`danger_soft` 底 + 顶 `danger_border` + `alert-triangle` + 行列号与原因），顶部 Header 同步切为红色圆点「● 语法错误 · 未保存」；代码滚动区自动让位，弹层总高度不变；继续编辑清除旧诊断。因 `gpui-component` 多行 `Editor` 不支持单行背景/行号标红，设计稿与实现均不绘制单行红底。
  - Footer：左对象 Key（mono），右 `下载`（Ghost）+ `复制链接`（Ghost）+ `保存并上传`（Primary）。
- **超大文本（> 2 MiB）与不支持预览（PDF / Office / 视频等）**：在 `316px` 固定视口内居中展示 `eye` 图标 + 标题 + 一行说明 + Primary「使用系统预览（Quick Look）」；Footer 保留复制链接与下载。
- **加载与失败态**：加载中居中 spinner +「正在准备预览…」；失败居中 `alert-triangle` +「预览加载失败」+ 完整原因（含 RequestId）+ `Secondary sm`「重试」。
- **对象详情弹层（`520px`）**：只读键值表（名称、对象 Key、大小、文件类型、ETag、上传时间），Key / ETag 等宽截断，无多余操作按钮。

### 3.13 设置弹层（`settings_modal.rs`）
- 宽 `820–880px`：左导航 `184–196px`（`sidebar` 底，四项「通用 / 外观 / 代码字体 / 传输与下载」+ 底部「打开配置文件」，选中态用 `sidebar_selection` 中性底），右内容区可滚动。
- 字段行：左列 `170–180px`（标题 + 11px 说明），右列控件；**外观模式使用 §3.3 的三态视觉缩略图选择器**；底部 Footer 左下以 6px 圆点 + 文案原位呈现「已保存，立即生效」或校验失败原因，右「关闭 Secondary / 保存 Primary」。

### 3.14 命令面板 Command Palette（`command_palette.rs`）
- 宽 `560–580px`（视口两侧 24px gutter 夹紧，无内边距透明遮罩），顶部搜索输入 + `Esc` Kbd，底部 `↑↓ 选择 · ↵ 执行 · Esc 关闭`。
- 使用 `gpui-component` `CommandGroup` 分两组：**「命令」**（内置 Action）与**「空间」**（动态「跳转：{bucket}」，无空间时不渲染），查询非空时组标题追加 `· N 项匹配`；选中行使用 `sidebar_selection` 中性底。

### 3.15 其他弹层与标题栏更新条目
- **账号弹层（`440–460px`）**：顶部服务商 Segmented（抬起滑块，无蓝底与对勾）+ 账号名称 / AccessKey / SecretKey（编辑态留空不改）；编辑态 Footer 左下「删除账号」（DangerGhost）→ 弹层内 ConfirmSheet 确认。
- **新建目录 / 重命名（`440–460px`）**、**复制 / 移动到（`600px`）**：沿用统一 Modal 骨架与校验规则。
- **标题栏更新条目（`workspace/update.rs`，对齐 `components.html` `#updates`）**：仅更新状态非 `Idle` 时出现在顶栏右侧，与传输胶囊并排（`gap 4`），统一 `26px` 高、`px 9`、圆角 `6px`、`12px / 500`，点击/按下阻断标题栏拖拽：
  - `Checking { manual: true }` / `Downloading { version }`：Ghost loading（`12px spinner` +「检查更新…」/「正在下载更新 vX…」，`muted_foreground`，不可点）；自动检查静默不渲染。
  - `Ready { version }`：唯一使用 **Primary CTA**（浅 `#1C1C1F` 白字 / 深 `#EDEDF0` 黑字，`14px download` 图标 +「更新到 vX」），tooltip「下载并校验完成，点击安装并重启」，点击弹纯排版安装确认 ConfirmSheet（标题「安装新版本 vX？」+ SHA-256 与签名校验说明 + 活跃传输时显示 `warning_soft` 提示条 +「稍后 Ghost / 立即重启并安装 Primary」）。
  - `UpToDate`：`success_soft` 柔底 + **6px `success` 圆点** + `success` 文字「已是最新版本」（不再用对勾图标），点击关闭回 `Idle`。
  - `Failed`：`danger_soft` 柔底 + **6px `danger` 圆点** + `danger` 文字「检查更新失败」（不再用感叹号图标），悬停 tooltip 显示完整原因，点击立即重试。

---

## 4. 界面与弹层清单

> 以下全部视图与状态均以本规范和 [`docs/design/components.html`](docs/design/components.html) 为准：

| 分组 | 页面 / 弹层 / 状态 | 实现落点 |
|---|---|---|
| 01 壳层与侧栏 | Full-Height 贯通主窗口、账号-空间展开/收起树（展开/收起/加载/失败/空态）、50px 折叠 Rail | `workspace/mod.rs`, `sidebar.rs`, `titlebar.rs` |
| 02 对象列表 | 轻量 40px 工具栏（内嵌搜索框）、对象表、空态/加载/失败/加载更多失败、拖入虚线框、状态条 | `workspace/object_list.rs`, `objects.rs`, `upload.rs` |
| 03 菜单与导航 | 无胶囊面包屑（根目录/长路径折叠菜单/⌘L 路径编辑）、对象右键 7 项菜单、上传/更多/分页下拉菜单 | `workspace/titlebar.rs`, `menus.rs`, `ui/menu.rs` |
| 04 账号与对象操作 | 添加/编辑账号（抬起滑块服务商）、新建目录、重命名、复制/移动到、对象详情 | `account_modal.rs`, `folder.rs`, `rename.rs`, `copy_move.rs`, `menus.rs` |
| 05 预览家族（固定 316px 视口） | 图片预览（缩放/适应/透明棋盘格/←→切换）、文本预览与代码格式化编辑器（格式化/压缩/换行/内联诊断）、超大/不支持 Quick Look、加载/失败态 | `workspace/preview.rs` |
| 06 确认层 | 纯排版 ConfirmSheet（删除对象、删除账号、⌘Q 退出、覆盖保存、安装更新、默认下载目录） | `workspace/prompt.rs`, `delete.rs`, `quit.rs`, `download.rs`, `update.rs` |
| 07 命令与设置 | 分组命令面板（命令/空间）、设置弹层（含外观模式三态视觉缩略图） | `command_palette.rs`, `settings_modal.rs` |
| 08 传输与更新 | 顶栏传输胶囊、传输抽屉（`.tp-entry` 整块失败归属与左红竖线）、更新条目 | `workspace/transfers.rs`, `update.rs` |

---

## 5. 系统原生界面（不重绘）

- **关于**：`NSApplication.orderFrontStandardAboutPanelWithOptions:`（自动跟随系统语言与深浅外观）。
- **Quick Look**：`object_storage_macos::quick_look`（PDF / Office / 视频 / 超大文本）；不内嵌 WebView。
- **文件/保存/目录选择器**：gpui 平台 API `cx.prompt_for_paths` / `cx.prompt_for_new_path`；禁止同步 `runModal`。
- **系统通知（UserNotifications）**：尚未实现，规范不预造 UI。

---

## 6. 治理、代码映射与落地约束

**代码映射**：
- 色板与文件图标色：`crates/ui/src/theme.rs`
- 字号/圆角/行高/列宽/视口常量：`crates/ui/src/tokens.rs`
- 基础件：`crates/ui/src/ui/{mod.rs, overlay.rs, menu.rs, motion.rs}`
- 业务视图：`crates/ui/src/workspace/*.rs`、`account_modal.rs`、`settings_modal.rs`、`command_palette.rs`
- 可视化定稿：`docs/design/components.html`

**从旧版实现迁移到本规范时的必改检查点**：
1. `theme.rs`：替换旧电光蓝 `#4C6EF5` 主轴为中性石墨主轴（`#1C1C1F` / `#EDEDF0`）+ 克制 macOS 蓝 `accent`（`#186FE8` / `#4D90F0`）；深色 `danger_foreground` 改为 `#FFFFFF`；文件图标收敛为一蓝一灰；**同步更新 `theme.rs` 色板纪律单测**。
2. `workspace/mod.rs` + `sidebar.rs` + `titlebar.rs`：实现 Full-Height 贯通侧栏（透明标题栏 + 红黄绿灯落侧栏顶）、账号-空间手风琴树（支持多账号展开与懒加载缓存）、无胶囊 `›` 面包屑。
3. `workspace/object_list.rs` + `ui/mod.rs`：工具栏收紧为 `40px`，搜索框改为内嵌左侧图标的 `Input::prefix(...)`。
4. `workspace/transfers.rs`：将失败原因与主行合并为同一任务容器，消除行内分隔线割裂，失败原因左对齐文件名配 2px 左竖线。
5. `workspace/prompt.rs`：移除 ConfirmSheet 36px 彩色图标方块，改为纯排版 Sheet。
6. `account_modal.rs` + `settings_modal.rs`：分段控件改为内凹槽 + 抬起滑块（去蓝底对勾）；外观模式改为纯 GPUI 绘制的三态迷你窗口缩略图选择器。
7. `workspace/preview.rs`：统一图片与文本预览为 `820px` 宽 + `316px` 固定视口高度；补齐图片缩放/透明棋盘格/相邻切换，并接入常见格式（JSON/XML/HTML/SVG/YAML/TOML/CSS/SQL）本地代码格式化、单行压缩与内联语法错误诊断条。

**交付门禁**：每次代码改动均须通过 `cargo fmt --check`、`cargo clippy --all-targets`、`cargo test --workspace`、`cargo build --release`，以及深/浅双模视觉验收。

---

*本规范与 [`docs/design/components.html`](docs/design/components.html) 一并构成 CloudStorage 的完整设计依据；后续迭代一律先改规范与设计稿，再落代码。*
