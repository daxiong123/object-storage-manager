//! macOS 原生菜单栏。启动与工作区状态更新共用同一份菜单定义。
//!
//! 菜单是**状态的纯函数**：`build_app_menus(state)` 只按传入的 `AppMenuState`
//! 决定文案（`隐藏边栏` / `显示边栏`、`显示传输面板` / `隐藏传输面板`）与 `.disabled(...)`。
//! `crates/desktop` 启动时用 `WorkspaceView::app_menu_state()` 构建一次，
//! `WorkspaceView::sync_app_menus` 在状态变化时重建并 `cx.set_menus(...)`
//! （用 `AppMenuState` 判等去重，状态没变就不碰菜单，避免多余重建）。
//!
//! 省略号（`…`）准则：需要输入或二次确认的动作带 `…`；立即执行的（详情 / 获取地址 /
//! 检查更新 / 关于 / 刷新 / 保存并上传）不带。

use gpui::{Menu, MenuItem, OsAction};
use gpui_component::ActiveTheme as _;

use crate::actions::{
    AddAccount, CheckForUpdates, CloseWindow, Copy, CopyObjectUrl, Cut, DeleteObject,
    DownloadObject, EditAccount, FocusPath, HideApp, HideOtherApps, MinimizeWindow, NavigateBack,
    NavigateForward, OpenAbout, OpenCommandPalette, OpenObject, OpenReleaseNotes, OpenSettings,
    OpenTransferDrawer, Paste, PauseAllTransfers, PreviewObject, Quit, Redo, Refresh, RenameObject,
    ResumeAllTransfers, RevealInFinder, SaveTextObject, SelectAll, SelectObjectAll, ShowAllApps,
    ToggleSidebar, Undo, UploadFiles, UploadFolder, ZoomWindow,
};

/// 菜单栏依赖的全部应用状态。只放**影响菜单显示**的位（判等去重由此成立）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AppMenuState {
    pub sidebar_collapsed: bool,
    /// 传输面板当前是否展开（决定「显示/隐藏传输面板」文案）。
    pub transfers_expanded: bool,
    pub has_accounts: bool,
    pub has_bucket: bool,
    pub can_select_all_files: bool,
    pub has_selection: bool,
    /// 选中对象恰为一个文件（非目录、非多选）。
    pub single_file: bool,
    /// 选中对象里至少有一个文件（多选时「下载…」可批量下载）。
    pub has_file_selection: bool,
    /// 文本预览里有未保存的编辑（决定「保存并上传」可用）。
    pub text_dirty: bool,
    pub has_active_transfers: bool,
    pub has_paused_transfers: bool,
}

/// 侧栏开关的菜单文案。
pub fn sidebar_toggle_label(collapsed: bool) -> &'static str {
    if collapsed {
        "显示边栏"
    } else {
        "隐藏边栏"
    }
}

/// 传输面板开关的菜单文案。
pub fn transfer_drawer_label(expanded: bool) -> &'static str {
    if expanded {
        "隐藏传输面板"
    } else {
        "显示传输面板"
    }
}

/// 构建完整菜单栏（App / 文件 / 编辑 / 显示 / 对象 / 传输 / 窗口 / 帮助）。
pub fn build_app_menus(state: AppMenuState, app_name: &str) -> Vec<Menu> {
    let quit = format!("退出 {app_name}");
    let hide = format!("隐藏 {app_name}");
    vec![
        Menu::new(app_name.to_string()).items([
            MenuItem::action(format!("关于 {app_name}"), OpenAbout),
            MenuItem::action("检查更新", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("设置…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action(hide, HideApp),
            MenuItem::action("隐藏其他", HideOtherApps),
            MenuItem::action("全部显示", ShowAllApps),
            MenuItem::separator(),
            MenuItem::action(quit, Quit),
        ]),
        Menu::new("文件").items([
            MenuItem::action("添加账号…", AddAccount),
            MenuItem::action("修改账号信息…", EditAccount).disabled(!state.has_accounts),
            MenuItem::separator(),
            MenuItem::action("关闭窗口", CloseWindow),
        ]),
        Menu::new("编辑").items([
            MenuItem::os_action("撤销", Undo, OsAction::Undo),
            MenuItem::os_action("重做", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("剪切", Cut, OsAction::Cut),
            MenuItem::os_action("拷贝", Copy, OsAction::Copy),
            MenuItem::os_action("粘贴", Paste, OsAction::Paste),
            MenuItem::separator(),
            MenuItem::os_action("全选", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("显示").items([
            MenuItem::action("命令面板…", OpenCommandPalette),
            MenuItem::separator(),
            MenuItem::action("后退", NavigateBack),
            MenuItem::action("前进", NavigateForward),
            MenuItem::action("跳转路径…", FocusPath),
            MenuItem::separator(),
            MenuItem::action("刷新", Refresh),
            MenuItem::separator(),
            MenuItem::action(sidebar_toggle_label(state.sidebar_collapsed), ToggleSidebar),
        ]),
        Menu::new("对象").items([
            MenuItem::action("打开", OpenObject).disabled(!state.single_file),
            MenuItem::action("预览", PreviewObject).disabled(!state.single_file),
            MenuItem::action("在 Finder 中显示", RevealInFinder).disabled(!state.single_file),
            MenuItem::separator(),
            MenuItem::action("复制链接", CopyObjectUrl).disabled(!state.single_file),
            MenuItem::action("下载…", DownloadObject).disabled(!state.has_file_selection),
            MenuItem::action("上传文件…", UploadFiles).disabled(!state.has_bucket),
            MenuItem::action("上传文件夹…", UploadFolder).disabled(!state.has_bucket),
            MenuItem::separator(),
            MenuItem::action("全选", SelectObjectAll).disabled(!state.can_select_all_files),
            MenuItem::action("重命名…", RenameObject).disabled(!state.single_file),
            MenuItem::action("保存并上传", SaveTextObject).disabled(!state.text_dirty),
            MenuItem::separator(),
            MenuItem::action("删除…", DeleteObject).disabled(!state.has_selection),
        ]),
        Menu::new("传输").items([
            MenuItem::action(
                transfer_drawer_label(state.transfers_expanded),
                OpenTransferDrawer,
            ),
            MenuItem::separator(),
            MenuItem::action("暂停全部传输", PauseAllTransfers)
                .disabled(!state.has_active_transfers),
            MenuItem::action("继续全部传输", ResumeAllTransfers)
                .disabled(!state.has_paused_transfers),
        ]),
        Menu::new("窗口").items([
            MenuItem::action("最小化", MinimizeWindow),
            MenuItem::action("缩放", ZoomWindow),
            MenuItem::separator(),
            MenuItem::action("关闭窗口", CloseWindow),
        ]),
        Menu::new("帮助").items([
            MenuItem::action("命令面板…", OpenCommandPalette),
            MenuItem::action("本版本更新内容", OpenReleaseNotes),
        ]),
    ]
}

/// 应用当前菜单栏（启动与状态变化共用）。
pub fn set_app_menus(cx: &mut gpui::App, state: AppMenuState, app_name: &str) {
    cx.set_menus(build_app_menus(state, app_name));
}

/// 应用名：取 bundle 名（`Stratum`），测试/预览下回退到同一常量。
pub const APP_NAME: &str = "Stratum";

/// 传输面板/侧栏开关这类「纯 UI 状态」变化也需要重建菜单；
/// 该函数把当前状态映射成菜单并写入，调用方负责判等去重。
pub fn apply_app_menus(cx: &mut gpui::App, state: AppMenuState) {
    let _ = cx.theme(); // 菜单不随主题重建；保留读取以便将来做主题感知的菜单项。
    set_app_menus(cx, state, APP_NAME);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Action as _, MenuItem};

    fn names(menu: &Menu) -> Vec<String> {
        menu.items
            .iter()
            .map(|item| match item {
                MenuItem::Separator => "—".to_string(),
                MenuItem::Action { name, .. } => name.to_string(),
                MenuItem::Submenu(sub) => sub.name.to_string(),
                MenuItem::SystemMenu(os) => os.name.to_string(),
            })
            .collect()
    }

    fn find<'a>(menus: &'a [Menu], name: &str) -> &'a Menu {
        menus
            .iter()
            .find(|menu| menu.name == name)
            .expect("菜单组必须存在")
    }

    fn disabled_of(menus: &[Menu], menu: &str, item: &str) -> Option<bool> {
        find(menus, menu)
            .items
            .iter()
            .find_map(|entry| match entry {
                MenuItem::Action { name, disabled, .. } if name == item => Some(*disabled),
                _ => None,
            })
    }

    fn action_names(menus: &[Menu], menu: &str) -> Vec<String> {
        find(menus, menu)
            .items
            .iter()
            .filter_map(|entry| match entry {
                MenuItem::Action { name, .. } => Some(name.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn menu_bar_has_the_eight_standard_groups() {
        let menus = build_app_menus(AppMenuState::default(), APP_NAME);
        let got: Vec<String> = menus.iter().map(|m| m.name.to_string()).collect();
        assert_eq!(
            got,
            [
                "Stratum", "文件", "编辑", "显示", "对象", "传输", "窗口", "帮助"
            ]
        );
    }

    #[test]
    fn sidebar_toggle_label_follows_collapsed_state() {
        assert_eq!(sidebar_toggle_label(false), "隐藏边栏");
        assert_eq!(sidebar_toggle_label(true), "显示边栏");
        let expanded = build_app_menus(AppMenuState::default(), APP_NAME);
        assert!(action_names(&expanded, "显示").contains(&"隐藏边栏".to_string()));
        let collapsed = build_app_menus(
            AppMenuState {
                sidebar_collapsed: true,
                ..Default::default()
            },
            APP_NAME,
        );
        assert!(action_names(&collapsed, "显示").contains(&"显示边栏".to_string()));
        assert!(!action_names(&collapsed, "显示").contains(&"隐藏边栏".to_string()));
    }

    #[test]
    fn transfer_menu_toggles_drawer_and_gates_pause_resume() {
        assert_eq!(transfer_drawer_label(false), "显示传输面板");
        assert_eq!(transfer_drawer_label(true), "隐藏传输面板");

        let idle = build_app_menus(AppMenuState::default(), APP_NAME);
        assert_eq!(
            disabled_of(&idle, "传输", "暂停全部传输"),
            Some(true),
            "没有进行中的传输时「暂停全部传输」必须禁用"
        );
        assert_eq!(disabled_of(&idle, "传输", "继续全部传输"), Some(true));
        assert!(
            !action_names(&idle, "传输").contains(&"刷新".to_string()),
            "传输菜单不再重复「对象/显示」里的上传与刷新"
        );

        let busy = build_app_menus(
            AppMenuState {
                transfers_expanded: true,
                has_active_transfers: true,
                has_paused_transfers: true,
                ..Default::default()
            },
            APP_NAME,
        );
        assert_eq!(disabled_of(&busy, "传输", "暂停全部传输"), Some(false));
        assert_eq!(disabled_of(&busy, "传输", "继续全部传输"), Some(false));
        assert!(action_names(&busy, "传输").contains(&"隐藏传输面板".to_string()));
    }

    #[test]
    fn object_menu_disables_items_without_targets() {
        let empty = build_app_menus(AppMenuState::default(), APP_NAME);
        for item in [
            "打开",
            "预览",
            "在 Finder 中显示",
            "复制链接",
            "下载…",
            "重命名…",
            "保存并上传",
            "删除…",
        ] {
            assert_eq!(
                disabled_of(&empty, "对象", item),
                Some(true),
                "无选中时「{item}」必须禁用"
            );
        }
        // 没有空间就不能上传 / 全选。
        assert_eq!(disabled_of(&empty, "对象", "上传文件…"), Some(true));
        assert_eq!(disabled_of(&empty, "对象", "全选"), Some(true));

        let file = build_app_menus(
            AppMenuState {
                has_accounts: true,
                has_bucket: true,
                can_select_all_files: true,
                has_selection: true,
                single_file: true,
                has_file_selection: true,
                text_dirty: false,
                ..Default::default()
            },
            APP_NAME,
        );
        assert_eq!(disabled_of(&file, "对象", "下载…"), Some(false));
        assert_eq!(disabled_of(&file, "对象", "全选"), Some(false));
        assert_eq!(disabled_of(&file, "对象", "删除…"), Some(false));
        assert_eq!(disabled_of(&file, "对象", "上传文件…"), Some(false));
        // 没有未保存编辑时「保存并上传」保持禁用。
        assert_eq!(disabled_of(&file, "对象", "保存并上传"), Some(true));

        let dirty = build_app_menus(
            AppMenuState {
                has_accounts: true,
                has_bucket: true,
                has_selection: true,
                single_file: true,
                has_file_selection: true,
                text_dirty: true,
                ..Default::default()
            },
            APP_NAME,
        );
        assert_eq!(disabled_of(&dirty, "对象", "保存并上传"), Some(false));

        // 多选文件：批量下载可用，但详情/预览/重命名这类单文件动作禁用。
        let multi = build_app_menus(
            AppMenuState {
                has_accounts: true,
                has_bucket: true,
                has_selection: true,
                single_file: false,
                has_file_selection: true,
                ..Default::default()
            },
            APP_NAME,
        );
        assert_eq!(disabled_of(&multi, "对象", "下载…"), Some(false));
        assert_eq!(disabled_of(&multi, "对象", "重命名…"), Some(true));
        assert_eq!(disabled_of(&multi, "对象", "预览"), Some(true));
    }

    #[test]
    fn account_items_require_an_existing_account() {
        let none = build_app_menus(AppMenuState::default(), APP_NAME);
        assert_eq!(disabled_of(&none, "文件", "修改账号信息…"), Some(true));
        assert_eq!(disabled_of(&none, "文件", "添加账号…"), Some(false));

        let some = build_app_menus(
            AppMenuState {
                has_accounts: true,
                ..Default::default()
            },
            APP_NAME,
        );
        assert_eq!(disabled_of(&some, "文件", "修改账号信息…"), Some(false));
    }

    #[test]
    fn ellipsis_marks_actions_that_ask_for_input() {
        let menus = build_app_menus(AppMenuState::default(), APP_NAME);
        // 需要输入 / 二次确认：带 …
        for (group, item) in [
            ("文件", "添加账号…"),
            ("文件", "修改账号信息…"),
            ("显示", "命令面板…"),
            ("显示", "跳转路径…"),
            ("对象", "下载…"),
            ("对象", "重命名…"),
            ("对象", "上传文件…"),
            ("对象", "上传文件夹…"),
            ("对象", "删除…"),
            ("Stratum", "设置…"),
        ] {
            assert!(
                action_names(&menus, group).contains(&item.to_string()),
                "「{group} / {item}」必须带省略号"
            );
        }
        // 立即执行：不带 …（尤其「检查更新」）
        for (group, item) in [
            ("Stratum", "检查更新"),
            ("显示", "刷新"),
            ("对象", "保存并上传"),
        ] {
            assert!(
                action_names(&menus, group).contains(&item.to_string()),
                "「{group} / {item}」不应带省略号"
            );
        }
        assert!(names(&menus[0]).contains(&"关于 Stratum".to_string()));
    }

    #[test]
    fn app_menu_follows_apple_order() {
        let menus = build_app_menus(AppMenuState::default(), APP_NAME);
        assert_eq!(
            names(&menus[0]),
            [
                "关于 Stratum",
                "检查更新",
                "—",
                "设置…",
                "—",
                "隐藏 Stratum",
                "隐藏其他",
                "全部显示",
                "—",
                "退出 Stratum",
            ]
        );
        assert_eq!(
            names(find(&menus, "窗口")),
            ["最小化", "缩放", "—", "关闭窗口"]
        );
        assert_eq!(
            action_names(&menus, "帮助"),
            ["命令面板…", "本版本更新内容"]
        );
    }

    #[test]
    fn window_shortcut_actions_are_distinct_types() {
        // 防止把 ⌘H / ⌘M 接到同一个 Action 上（再注册键位就会互相顶掉）。
        assert_ne!(
            HideApp::name(&HideApp),
            HideOtherApps::name(&HideOtherApps),
            "隐藏 / 隐藏其他必须是不同 Action"
        );
        assert_ne!(
            MinimizeWindow::name(&MinimizeWindow),
            ZoomWindow::name(&ZoomWindow)
        );
    }
}
