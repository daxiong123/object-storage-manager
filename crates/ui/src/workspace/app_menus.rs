//! 原生菜单栏的 Workspace 侧：状态快照、去重同步、系统/传输菜单 handler。
//!
//! 菜单构造在 `crate::app_menu`（纯函数，单测锁死）；这里只做「把视图状态搬到
//! `AppMenuState`」和「状态变了才重建」。**去重是硬要求**：`cx.set_menus` 会把整张
//! 菜单表重新推给平台，每次 redraw 都推一次没必要，也会让菜单在打开时闪。

use crate::app_menu;

use super::*;

impl WorkspaceView {
    pub(super) fn bind_window_commands(&self, window: &mut Window, cx: &mut Context<Self>) {
        // 侧栏切换等布局更新可能卸载当前控件。让仍在工作区的上一级接续键盘操作。
        cx.on_focus_lost(window, |this, window, cx| {
            if !this.any_overlay_open()
                && let Some(target) = window.focus_lost_restore_target(cx)
                && this.focus_handle.contains(&target, window)
            {
                window.focus(&target, cx);
                window.defer(cx, |window, _| window.refresh());
            }
        })
        .detach();

        // 菜单校验也会在应用没有活动窗口时执行。通过主工作区定位同一份设置。
        let workspace = cx.weak_entity();
        App::on_action(cx, move |_: &OpenSettings, cx| {
            let workspace = workspace.clone();
            // 快捷键派发期间主窗口可能正在借用，派发结束后再进入它。
            cx.defer(move |cx| {
                if let Err(error) = workspace.update_in(cx, |this, window, cx| {
                    this.handle_open_settings(&OpenSettings, window, cx)
                }) {
                    eprintln!("[设置] 无法向主窗口送达打开请求：{error}");
                }
            });
        });
    }

    /// 当前影响菜单栏的状态（判等去重用）。
    ///
    /// `text_dirty` 要读 `EditorState`，所以需要 `cx`。
    pub(super) fn app_menu_state(&self, cx: &Context<Self>) -> app_menu::AppMenuState {
        let targets = self.selected_object_keys_vec();
        let one_file = matches!(targets.as_slice(), [key] if object_key_exists(&self.entries, key));
        let workspace_active = !self.settings_in_front(cx);
        let can_browse = workspace_active && !self.any_overlay_open() && !self.renaming_busy;
        let text_dirty = workspace_active
            && one_file
            && self.preview_overlay_open
            && self.preview_text_dirty(cx)
            && !self.preview_save_in_progress()
            && !self.save_prompt_open;
        app_menu::AppMenuState {
            sidebar_collapsed: self.sidebar_collapsed,
            transfers_expanded: self.transfers_expanded,
            has_accounts: workspace_active && !self.accounts.is_empty(),
            has_bucket: can_browse && self.selected_bucket.is_some(),
            can_select_all_files: can_browse
                && self.selected_bucket.is_some()
                && self
                    .entries
                    .iter()
                    .any(|e| matches!(e, ListingEntry::Object(_))),
            has_selection: can_browse && !targets.is_empty(),
            file_count: if can_browse && !targets.iter().any(|key| key.ends_with('/')) {
                targets.len()
            } else {
                0
            },
            single_file: can_browse && one_file,
            has_file_selection: can_browse && self.can_download_selection(),
            text_dirty,
            // Paused 不算「进行中」：暂停后「暂停全部」应自动置灰、「继续全部」点亮。
            has_active_transfers: workspace_active && self.transfer_panel.activity.pausable > 0,
            has_paused_transfers: workspace_active && self.transfer_panel.activity.paused > 0,
        }
    }

    /// 菜单状态若变化则重建菜单栏（零多余 `set_menus`）。
    pub(super) fn sync_app_menus(&mut self, cx: &mut Context<Self>) {
        let state = self.app_menu_state(cx);
        if self.last_app_menu_state == Some(state) {
            return;
        }
        self.last_app_menu_state = Some(state);
        app_menu::apply_app_menus(cx, state);
    }

    pub(super) fn handle_hide_app(&mut self, _: &HideApp, _: &mut Window, cx: &mut Context<Self>) {
        cx.hide();
    }

    pub(super) fn handle_hide_other_apps(
        &mut self,
        _: &HideOtherApps,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.hide_other_apps();
    }

    pub(super) fn handle_show_all_apps(
        &mut self,
        _: &ShowAllApps,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.unhide_other_apps();
    }

    pub(super) fn handle_minimize_window(
        &mut self,
        _: &MinimizeWindow,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.minimize_window();
    }

    pub(super) fn handle_zoom_window(
        &mut self,
        _: &ZoomWindow,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.zoom_window();
    }

    /// 「显示 / 隐藏传输面板」：与标题栏传输入口同一状态位。
    pub(super) fn handle_open_transfer_drawer(
        &mut self,
        _: &OpenTransferDrawer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_transfers(window, cx);
    }

    pub(super) fn handle_pause_all_transfers(
        &mut self,
        _: &PauseAllTransfers,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.engine.pause_all();
        self.transfer_panel.more = false;
        cx.notify();
    }

    pub(super) fn handle_resume_all_transfers(
        &mut self,
        _: &ResumeAllTransfers,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.engine.resume_paused();
        self.transfer_panel.more = false;
        cx.notify();
    }
}
