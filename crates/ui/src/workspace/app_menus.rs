//! 原生菜单栏的 Workspace 侧：状态快照、去重同步、系统/传输菜单 handler。
//!
//! 菜单构造在 `crate::app_menu`（纯函数，单测锁死）；这里只做「把视图状态搬到
//! `AppMenuState`」和「状态变了才重建」。**去重是硬要求**：`cx.set_menus` 会把整张
//! 菜单表重新推给平台，每次 redraw 都推一次没必要，也会让菜单在打开时闪。

use crate::app_menu;

use super::*;

impl WorkspaceView {
    /// 当前影响菜单栏的状态（判等去重用）。
    ///
    /// `text_dirty` 要读 `EditorState`，所以需要 `cx`。
    pub(super) fn app_menu_state(&self, cx: &Context<Self>) -> app_menu::AppMenuState {
        let text_dirty = self
            .text_editor
            .as_ref()
            .zip(self.preview_text.as_deref())
            .is_some_and(|(editor, original)| editor.read(cx).value().as_ref() != original);
        // 「单文件」判据与右键菜单同源（`object_menu_enabled`）：恰一个目标且不是目录。
        let targets = self.selected_object_keys_vec();
        let enabled = object_menu_enabled(&targets, &self.entries);
        let flag_of = |item: ObjectMenuItem| {
            enabled
                .get(
                    object_menu_items()
                        .iter()
                        .position(|candidate| *candidate == item)
                        .unwrap_or(0),
                )
                .copied()
                .unwrap_or(false)
        };
        let single_file = flag_of(ObjectMenuItem::Details);
        // 批量下载：单文件或多选含文件都可用（与右键菜单「下载…」同源）。
        let has_file_selection = flag_of(ObjectMenuItem::Download);
        app_menu::AppMenuState {
            sidebar_collapsed: self.sidebar_collapsed,
            transfers_expanded: self.transfers_expanded,
            has_accounts: !self.accounts.is_empty(),
            has_bucket: self.selected_bucket.is_some(),
            has_selection: !self.selected_object_keys_vec().is_empty(),
            single_file,
            has_file_selection,
            text_dirty,
            // Paused 不算「进行中」：暂停后「暂停全部」应自动置灰、「继续全部」点亮。
            has_active_transfers: self
                .transfers
                .iter()
                .any(|task| task.state.is_active() && !matches!(task.state, TransferState::Paused)),
            has_paused_transfers: self
                .transfers
                .iter()
                .any(|task| matches!(task.state, TransferState::Paused)),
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

    /// 「显示 / 隐藏传输面板」：与标题栏传输胶囊同一状态位。
    pub(super) fn handle_open_transfer_drawer(
        &mut self,
        _: &OpenTransferDrawer,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() {
            return;
        }
        self.transfers_expanded = !self.transfers_expanded;
        cx.notify();
    }

    pub(super) fn handle_pause_all_transfers(
        &mut self,
        _: &PauseAllTransfers,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<object_storage_transfer::TransferId> = self
            .transfers
            .iter()
            .filter(|task| task.state.is_active() && !matches!(task.state, TransferState::Paused))
            .map(|task| task.id)
            .collect();
        for id in ids {
            self.engine.pause(id);
        }
        self.transfers = self.engine.snapshot();
        cx.notify();
    }

    pub(super) fn handle_resume_all_transfers(
        &mut self,
        _: &ResumeAllTransfers,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids: Vec<object_storage_transfer::TransferId> = self
            .transfers
            .iter()
            .filter(|task| matches!(task.state, TransferState::Paused))
            .map(|task| task.id)
            .collect();
        for id in ids {
            self.engine.resume(id);
        }
        self.transfers = self.engine.snapshot();
        cx.notify();
    }
}
