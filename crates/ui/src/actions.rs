//! 应用级 Action 与快捷键定义。
//!
//! 菜单、快捷键、工具栏与右键菜单共用同一 Action。
//! 本模块统一注册 Action 和键位。

use gpui::{App, KeyBinding, actions};

/// 带数据的 Action：跳转到指定 Bucket（命令面板动态命令用）。
/// `no_json`：仅进程内分发，不需要 schema 反序列化。
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = cloud_storage, no_json)]
pub struct SelectBucketByName(pub String);

actions!(
    cloud_storage,
    [
        Quit,
        CloseWindow,
        ToggleSidebar,
        OpenCommandPalette,
        // 侧栏与命令面板共用添加账号入口。
        AddAccount,
        // 修改当前选中账号信息（文件菜单 / 命令面板；侧栏账号行双击同入口）
        EditAccount,
        // 下载选中对象：「对象」菜单 / 命令面板入口共享
        DownloadObject,
        // 上传本地文件到当前空间：⌘U / 「对象」菜单 / 命令面板
        UploadFiles,
        // 上传本地目录（递归文件入队）：菜单 / 命令面板
        UploadFolder,
        // 有空间时刷新对象，否则刷新空间或账号。
        Refresh,
        // 删除选中远端对象：⌘⌫ / 「对象」菜单 / 命令面板，必须确认
        DeleteObject,
        // 预览选中对象：Space / 命令面板
        PreviewObject,
        // 复制选中对象的签名下载链接：菜单 / 命令面板
        CopyObjectUrl,
        CopyOtherLink,
        CopyObjectKey,
        RefreshCdn,
        CopyMarkdown,
        ObjectDetails,
        LocateObject,
        ShareDomains,
        AddFavorite,
        CdnHistory,
        AdvancedSearch,
        PasteScreenshot,
        DismissSharing,
        // 保存文本编辑并覆盖上传：⌘S（Workspace 上下文）
        SaveTextObject,
        SaveSettings,
        // 文本编辑器内格式化代码：⇧⌥F（Overlay ObjectPreview 上下文）
        FormatCode,
        // 全选当前对象列表：⌘A（仅 Workspace 上下文，不吞文本输入的原生响应链）
        SelectObjectAll,
        // 对象列表键盘导航：↑↓ / ←→ 移动主选；⇧ 扩选（仅 Workspace / Overlay）
        PreviewZoomIn,
        PreviewZoomOut,
        PreviewZoomFit,
        SelectObjectPrev,
        SelectObjectNext,
        SelectObjectPrevRange,
        SelectObjectNextRange,
        // 重命名：Return（仅 Workspace 上下文）
        RenameObject,
        // 聚焦前缀搜索框：⌘F（仅 Workspace 上下文）
        FocusObjectSearch,
        // 打开设置：⌘,（菜单 / 快捷键共享）
        OpenSettings,
        // 打开关于弹窗：菜单（设置上方）/ 命令面板共享
        OpenAbout,
        // 检查更新：应用菜单 / 命令面板共享（自动检查另走 Workspace 定时任务）
        CheckForUpdates,
        OpenReleaseNotes,
        // ⌘[ 与 ⌘] 在桶内的前缀历史中后退和前进。
        NavigateBack,
        NavigateForward,
        // ⌘L 打开路径输入框，回车跳转。
        FocusPath,
        // 下载到临时目录后交给 NSWorkspace 打开。
        OpenObject,
        // 在 Finder 中显示选中对象的本地副本。
        RevealInFinder,
        // 系统级应用动作（App 菜单）：隐藏本应用 / 隐藏其他 / 全部显示。
        // 对应 `App::hide` / `hide_other_apps` / `unhide_other_apps`。
        HideApp,
        HideOtherApps,
        ShowAllApps,
        // 窗口级动作（窗口菜单）：最小化 / 缩放（`Window::minimize_window` / `zoom_window`）。
        MinimizeWindow,
        ZoomWindow,
        // 传输菜单：「显示 / 隐藏传输面板」（与标题栏传输胶囊开关同一状态）。
        OpenTransferDrawer,
        // 传输菜单：批量暂停 / 继续（桌面图标的 ⌘ 级操作之外的第二入口）。
        PauseAllTransfers,
        ResumeAllTransfers,
    ]
);

// 自建模态（添加账号等）的关闭：仅通过 context "AccountModal" 生效。
// 输入框未处理 Esc 时会 propagate 到这里（与命令面板同一机制）。
actions!(cloud_storage, [DismissModal]);

// 命令面板必须一按 Esc 就关闭，覆盖 Command 默认的「有查询时先清空」。
actions!(cloud_storage, [DismissCommandPalette]);

// 应用内确认层（ConfirmSheet）的 Esc 取消：context "Prompt"。
actions!(cloud_storage, [DismissPrompt, ConfirmSafeExit]);

// 行内重命名的取消（Esc）：仅通过 context "Renaming" 生效。rename 输入框
// 未设 clean_on_escape，Esc 由 Input escape() propagate 到这里。
actions!(cloud_storage, [DismissRename]);

// 前缀搜索框的 Esc（清空）与 ⌘L 路径框关闭：context "ObjectFilter"。
actions!(cloud_storage, [DismissFilter]);

// 无文本输入弹层（对象详情/预览）的统一关闭（Esc）：仅通过 context
// "Overlay" 生效。这些弹层没有 Input 组件，Esc 不会被输入组件拦截，
// 直接落到此绑定（弹层卡片上 on_action 注册 handler）。
actions!(
    cloud_storage,
    [
        UnifiedDismiss,
        /// 弹出菜单（对象右键 / 上传 / 更多）内的键盘导航：↑ ↓ Enter Esc。
        ///
        /// 菜单只在 Workspace context 下绑定，因此天然只在主界面生效；
        /// 菜单是否真的打开由 handler 自己判断（关闭态下什么也不做）。
        MenuSelectPrev,
        MenuSelectNext,
        MenuConfirm,
        MenuDismiss
    ]
);

// Edit 菜单专用：通过 `MenuItem::os_action` 触发 macOS 原生编辑行为。
//
// 注意：不绑定全局按键——文本输入场景的 ⌘X/⌘C/⌘V 由输入组件与系统响应链处理，
// 全局绑定会吞掉按键、破坏原生行为。
actions!(cloud_storage, [Undo, Redo, Cut, Copy, Paste, SelectAll]);

/// 注册全局快捷键。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-i", ObjectDetails, Some("Workspace && !Input")),
        KeyBinding::new(
            "cmd-v",
            PasteScreenshot,
            Some("ObjectBrowser && !Input && !ObjectPreview && !Renaming && !ObjectFilter"),
        ),
        KeyBinding::new("escape", DismissSharing, Some("Sharing")),
        KeyBinding::new("cmd-.", DismissSharing, Some("Sharing")),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        // ⌘⌥S 切换侧栏。
        KeyBinding::new("cmd-alt-s", ToggleSidebar, None),
        // 添加账号：仅 Workspace context 生效，避免模态/Input 聚焦时误触。
        KeyBinding::new("cmd-n", AddAccount, Some("Workspace")),
        // 命令面板内部过滤、↑↓/Enter 由 GPUI Kit Command 负责；Esc 见下方覆盖绑定。
        KeyBinding::new("cmd-u", UploadFiles, None),
        KeyBinding::new("cmd-r", Refresh, None),
        // 仅绑定 ⌘⌫，避免单按 Delete 误删。面板打开时由处理器拦截。
        KeyBinding::new("cmd-backspace", DeleteObject, Some("Workspace && !Input")),
        KeyBinding::new(
            "space",
            PreviewObject,
            Some("Workspace && !ObjectPreview && !Input"),
        ),
        KeyBinding::new("space", PreviewObject, Some("ImagePreview")),
        KeyBinding::new("=", PreviewZoomIn, Some("ImagePreview")),
        // AppKit 的特殊字符键以实际字符上报，Shift + = 会被规范为 "+"。
        KeyBinding::new("+", PreviewZoomIn, Some("ImagePreview")),
        KeyBinding::new("shift-=", PreviewZoomIn, Some("ImagePreview")),
        KeyBinding::new("-", PreviewZoomOut, Some("ImagePreview")),
        KeyBinding::new("0", PreviewZoomFit, Some("ImagePreview")),
        KeyBinding::new("cmd-s", SaveTextObject, Some("Workspace")),
        // ⇧⌥F 只在预览上下文格式化代码。
        KeyBinding::new("shift-alt-f", FormatCode, Some("ObjectPreview")),
        // ⌘A 的对象全选仅绑定 Workspace 上下文，
        // 命令面板/输入框聚焦时按键由组件原生响应链处理，不会被吞。
        KeyBinding::new("cmd-a", SelectObjectAll, Some("Workspace")),
        KeyBinding::new(
            "cmd-a",
            gpui_component::input::SelectAll,
            Some("ObjectPreview"),
        ),
        // 对象列表：↑↓/←→ 移动主选，⇧ 扩选。Workspace 上下文，避免抢 Input。
        // Overlay 再绑一套：预览获得焦点后仍能切对象（⇧ 在预览里等同移动，不扩选）。
        KeyBinding::new("up", SelectObjectPrev, Some("Workspace")),
        KeyBinding::new("down", SelectObjectNext, Some("Workspace")),
        KeyBinding::new("left", SelectObjectPrev, Some("Workspace")),
        KeyBinding::new("right", SelectObjectNext, Some("Workspace")),
        KeyBinding::new("shift-up", SelectObjectPrevRange, Some("Workspace")),
        KeyBinding::new("shift-down", SelectObjectNextRange, Some("Workspace")),
        KeyBinding::new("shift-left", SelectObjectPrevRange, Some("Workspace")),
        KeyBinding::new("shift-right", SelectObjectNextRange, Some("Workspace")),
        KeyBinding::new("up", SelectObjectPrev, Some("Overlay")),
        KeyBinding::new("down", SelectObjectNext, Some("Overlay")),
        KeyBinding::new("left", SelectObjectPrev, Some("Overlay")),
        KeyBinding::new("right", SelectObjectNext, Some("Overlay")),
        KeyBinding::new("shift-up", SelectObjectPrev, Some("Overlay")),
        KeyBinding::new("shift-down", SelectObjectNext, Some("Overlay")),
        KeyBinding::new("shift-left", SelectObjectPrev, Some("Overlay")),
        KeyBinding::new("shift-right", SelectObjectNext, Some("Overlay")),
        // Return 在 Workspace 上下文启动行内重命名。
        // 单行 InputState::enter 会调用 cx.propagate()，这里保留 Workspace 级绑定以吸收
        // 冒泡的回车（防止 GPUI 回落为文本输入删掉选区），并在 handle_rename_object 内
        // 排除搜索框、路径框与弹层聚焦态。
        KeyBinding::new("enter", RenameObject, Some("Workspace")),
        // ⌘F 聚焦前缀搜索框。在 Workspace 上下文绑定，输入框聚焦时
        // 不触发（输入组件原生响应链优先）。
        KeyBinding::new("cmd-f", FocusObjectSearch, Some("Workspace")),
        // ⌘[ 与 ⌘] 只在当前桶内导航。
        KeyBinding::new("cmd-[", NavigateBack, None),
        KeyBinding::new("cmd-]", NavigateForward, None),
        // ⌘L 聚焦路径输入框。
        KeyBinding::new("cmd-l", FocusPath, None),
        // 系统标准窗口/应用键位（App 菜单 / 窗口菜单项的快捷键）。
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-alt-h", HideOtherApps, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        // ⌘, 打开设置。
        KeyBinding::new("cmd-,", OpenSettings, None),
        // ⌘O 用默认应用打开选中对象。
        KeyBinding::new("cmd-o", OpenObject, None),
        KeyBinding::new("cmd-k", OpenCommandPalette, None),
        // ui::init 晚于 gpui_component::init，后注册的同 context 绑定优先。
        KeyBinding::new("escape", DismissCommandPalette, Some("Command")),
        KeyBinding::new("escape", DismissModal, Some("AccountModal")),
        KeyBinding::new("cmd-.", DismissModal, Some("AccountModal")),
        KeyBinding::new("cmd-.", DismissModal, Some("SettingsModal")),
        KeyBinding::new("cmd-.", DismissRename, Some("Renaming")),
        // 设置窗口与添加账号共用 DismissModal action，context 不同：
        // 保存进行中由 SettingsModal::close 自身拒绝关闭。
        KeyBinding::new("escape", DismissModal, Some("SettingsModal")),
        KeyBinding::new("cmd-s", SaveSettings, Some("SettingsModal")),
        KeyBinding::new("escape", DismissRename, Some("Renaming")),
        KeyBinding::new("escape", DismissFilter, Some("ObjectFilter")),
        KeyBinding::new("escape", DismissPrompt, Some("Prompt")),
        KeyBinding::new("cmd-.", DismissPrompt, Some("Prompt")),
        KeyBinding::new("enter", ConfirmSafeExit, Some("QuitPrompt")),
        KeyBinding::new("escape", UnifiedDismiss, Some("Overlay")),
        KeyBinding::new("escape", UnifiedDismiss, Some("ActivityPanel")),
        // 弹出菜单的键盘导航。**在 Esc 的 Workspace 绑定之前**
        // 注册：同 depth 下后注册者优先，所以菜单打开时 Esc 走 MenuDismiss
        // （否则搜索框之类的 DismissFilter 会先吃掉事件，菜单永远关不掉）。
        KeyBinding::new("up", MenuSelectPrev, Some("Workspace")),
        KeyBinding::new("down", MenuSelectNext, Some("Workspace")),
        KeyBinding::new("enter", MenuConfirm, Some("Workspace")),
        KeyBinding::new(
            "space",
            MenuConfirm,
            Some("Workspace && !ObjectPreview && !Input"),
        ),
        KeyBinding::new("escape", MenuDismiss, Some("Workspace")),
    ]);
}
