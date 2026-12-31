# Stratum 设计规范

Stratum 是面向 macOS 14+ 的对象存储工作台。界面设计遵循 Apple 人机界面指南（HIG），沿用 Mac 用户熟悉的文件操作习惯。

> **铁律：视觉对齐优先级最高。** 所有界面设计、实现与验收均以视觉对齐为第一优先级。文字看基线，图标与控件看视觉中心，标题、表头、列表和表单看共同边界与列线。几何居中与视觉居中冲突时，以人眼感知为准。默认、悬停、选中、加载和错误状态切换时，同一位置的元素不得跳动。窄窗口、放大字号及深浅外观下均须复核。

## 0. 使用方式

### 设计依据与优先级

1. 先落实本页的视觉对齐铁律，再查 [Apple HIG](https://developer.apple.com/design/human-interface-guidelines/) 和 [Designing for macOS](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos)。具体控件优先看适用系统版本的 macOS 专项说明，再看通用建议。视觉样例查 [Apple Design Resources](https://developer.apple.com/design/resources/)。
2. 指南留有选择时，文件操作参考 Finder，偏好组织参考系统设置，图片操作参考预览。
3. Stratum 分册补充对象存储场景。按下表查[视觉基础](docs/design/foundations.md)、[通用组件](docs/design/controls.md)或[页面交互](docs/design/screens.md)。
4. Zed、ChatGPT、Linear 等仅供探索视觉与效率体验，不作为验收标准。

[平台规范](docs/spec/macos-platform-spec.md)约束产品行为与数据安全。界面调整始终保留凭据隔离、远端删除确认、覆盖保护和草稿与队列恢复。确需偏离 HIG 时，在对应条款记录适用场景、原因、保留的操作方式和验证方法。

### 如何读现状和目标

本轮在 Stratum 1.0.0 基础上调整了菜单、行内改名、设置窗口、外观与退出保护。标有「目标」的条款用于后续验收。当前实现查[模块索引](docs/subsystems/README.md)。[组件稿](docs/design/components.html)在本地浏览器打开，窗口外的场景开关仅供验收。

## 1. 设计原则

- **让文件成为主角。** 侧栏贯通窗口，与内容区形成两列。窗口导航放在标题栏，对象操作紧邻列表。窗口内常驻传输入口只在右上角出现，系统菜单栏可选显示摘要。
- **尊重用户的系统设置。** 优先采用系统语义色、字体、强调色和辅助功能偏好。状态配文字或图形，错误就地显示并允许换行。
- **交互保持稳定。** 文件单击选择、双击打开，Space 预览。浮层收起时恢复焦点，同一窗口尺寸下切换预览保持视口稳定。
- **操作方式等价。** 菜单、快捷键、工具栏和命令面板对同一动作使用相同的目标和校验规则。鼠标和手势操作提供键盘路径，关键状态可由 VoiceOver 读出。
- **优先采用系统行为。** 先确定任务需要的窗口或控件，再选择外观。系统场景优先 SF Symbols，自绘界面沿用 Lucide。分册中的尺寸和色值是自绘参考，按可读性和可用空间调整。

## 2. 视觉基础

| 需要确认 | 规范 | 设计稿 |
| --- | --- | --- |
| §2.1 浅深主题、选中、状态、服务商、语法高亮 | [色彩](docs/design/foundations.md#21-色彩) | [色板](docs/design/components.html#palette) |
| §2.2 字体、字号、字重、行高、截断 | [排版](docs/design/foundations.md#22-排版) | [控件](docs/design/components.html#controls) |
| §2.3 间距、圆角、列宽、预览视口与弹层宽度 | [尺寸与布局](docs/design/foundations.md#23-尺寸与布局) | [主窗口](docs/design/components.html#main-window) |
| §2.4 层级、阴影、过渡、减少动态效果 | [层级与动效](docs/design/foundations.md#24-层级与动效) | [浮层](docs/design/components.html#overlays) |
| §2.5 图标字形、线宽与尺寸 | [图标](docs/design/foundations.md#25-图标) | [图标表](docs/design/components.html#icons) |
| §2.6 键盘、焦点与命中范围 | [键盘与可访问性](docs/design/foundations.md#26-键盘与可访问性) | [主窗口](docs/design/components.html#main-window) |
| §2.7 动作、确认、错误与空态用语 | [文案](docs/design/foundations.md#27-文案) | [确认层](docs/design/components.html#overlays) |

## 3. 组件与页面

### 通用组件

| 要调整的部分 | 规范 | 相关实现或行为 |
| --- | --- | --- |
| §3.1 主次操作、危险操作、分裂按钮 | [按钮](docs/design/controls.md#31-按钮) | [通用控件](crates/ui/src/ui/controls.rs) |
| §3.2 文本输入、搜索、路径、步进器、下拉选择 | [输入与选择](docs/design/controls.md#32-输入与选择) | [前缀搜索](docs/subsystems/objects.md#前缀搜索) |
| §3.3 复选、单选、分段、外观缩略图 | [选择控件](docs/design/controls.md#33-选择控件) | [选区规则](docs/subsystems/objects.md#选择和操作目标) |
| §3.4 快捷键、状态点、计数、语言标记 | [状态与标记](docs/design/controls.md#34-状态与标记) | [视觉实现](docs/subsystems/visuals.md) |
| §3.5 右键、下拉、原生菜单栏 | [菜单](docs/design/controls.md#35-菜单) | [菜单与焦点](docs/subsystems/workspace.md#action-和焦点) |
| §3.6 选择窗口、面板、弹出层或表单 | [通用弹层](docs/design/controls.md#36-通用弹层) | [浮层实现](docs/subsystems/visuals.md#控件与浮层) |
| §3.7 删除、覆盖、放弃与退出 | [确认层](docs/design/controls.md#37-确认层) | [确认与焦点](crates/ui/src/workspace/prompt.rs) |

### 页面交互

| 要调整的部分 | 规范 | 相关实现或行为 |
| --- | --- | --- |
| §3.8 面包屑、路径编辑、复制 | [路径导航](docs/design/screens.md#38-路径导航) | [导航历史](docs/subsystems/objects.md#列举和导航) |
| §3.9 账号树、空间、折叠栏 | [侧栏](docs/design/screens.md#39-侧栏) | [账号](docs/subsystems/accounts.md) |
| §3.10 工具栏、对象列表、行内重命名、拖放与状态条 | [对象浏览](docs/design/screens.md#310-对象浏览) | [浏览行为](docs/subsystems/objects.md) |
| §3.11 批次、异常、系统通知与退出 | [传输与通知](docs/design/screens.md#311-传输与通知) | [传输与恢复](docs/subsystems/transfers.md) |
| §3.12 图片、文本、草稿、预览异常与对象详情 | [预览与编辑](docs/design/screens.md#312-预览与编辑) | [预览状态](docs/subsystems/preview.md) |
| §3.13 设置窗口、外观与下载偏好 | [设置](docs/design/screens.md#313-设置) | [设置生效](docs/subsystems/accounts.md#设置如何生效) |
| §3.14 命令与空间跳转 | [命令面板](docs/design/screens.md#314-命令面板) | [工作区](docs/subsystems/workspace.md#action-和焦点) |
| §3.15 账号与对象表单、版本更新 | [表单与更新](docs/design/screens.md#315-表单与更新) | [更新日志](docs/subsystems/macos.md#更新日志和外链) |
| §3.16 文件夹扫描、同名处理、Finder | [下载与定位](docs/design/screens.md#316-下载与定位) | [文件操作](docs/subsystems/file-operations.md) |

## 4. 交互场景

下表可直接打开常用状态。各节还提供完整场景和异常分支。

| 功能 | 场景示例 | 查看全部 |
| --- | --- | --- |
| 传输面板 | [传输中](docs/design/components.html?scene=active#main-window) · [部分失败](docs/design/components.html?scene=mixed#main-window) | [查看与处理](docs/design/screens.md#查看与处理) |
| 传输通知 | [拒绝授权](docs/design/components.html?scene=denied#main-window) · [两批并行](docs/design/components.html?scene=parallel#main-window) | [通知](docs/design/screens.md#通知) |
| 图片预览 | [双指缩放](docs/design/components.html?scene=pinch#main-window) · [透明背景](docs/design/components.html?scene=transparent#main-window) | [图片](docs/design/screens.md#图片) |
| 文本保存 | [关闭编辑器](docs/design/components.html?scene=unsaved#main-window) · [云端冲突](docs/design/components.html?scene=cloudedit#main-window) | [文本与草稿](docs/design/screens.md#文本与草稿) |
| 文件下载 | [目录扫描](docs/design/components.html?scene=folder#main-window) · [替换确认](docs/design/components.html?scene=replace#main-window) | [下载与定位](docs/design/screens.md#316-下载与定位) |
| 版本更新 | [安装前](docs/design/components.html?scene=install#main-window) · [安装后](docs/design/components.html?scene=onboard#main-window) | [版本更新](docs/design/screens.md#版本更新) |
| 退出与恢复 | [关闭窗口](docs/design/components.html?scene=closed#main-window) · [启动恢复](docs/design/components.html?scene=resume#main-window) | [退出与重启](docs/design/screens.md#关闭退出与重启) |

## 5. 系统原生界面

关于面板、Quick Look、打开或保存文件、目录选择、通知授权与送达由 macOS 提供。系统控件和材质随系统版本及用户偏好呈现。组件稿中的系统横幅仅为示意。调用边界见 [macOS 集成](docs/subsystems/macos.md#系统能力)。

## 6. 维护与验收

- 每条规则保留一个正文出处。数值查 §2，复用控件查 §3.1–3.7，页面行为查 §3.8–3.16。任务状态、持久化和错误恢复查[模块索引](docs/subsystems/README.md)。
- 先改对应条款并链接 Apple 原文，保留编号与入口。分阶段交付时标清现状与目标，组件稿和实现验收后再更新现状。历史问题归[排障记录](docs/notes/lessons.md)。
- 组件稿、预览示例与测试夹具统一使用贴近对象存储的真实文件名、大小、路径与错误格式，不用占位假文，也不在设计稿中虚构未规划的云端能力。
- 实现前查 [GPUI 笔记](docs/notes/gpui-api-notes.md)和[视觉实现](docs/subsystems/visuals.md)。代码验证见[项目契约 §9](agents.md#9-验证)，实机复验按 [macOS 界面验收](docs/code-standards.md#macos-界面验收)执行。
