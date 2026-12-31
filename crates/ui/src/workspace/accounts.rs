//! 账号数据加载/选择，以及账号模态（添加 / 双击修改 / 弹层内删除）的接线。

use super::*;

impl WorkspaceView {
    /// 拉取账号列表（SQLite，快）。启动时与添加账号成功后调用。
    pub(super) fn load_accounts(&mut self, cx: &mut Context<Self>) {
        self.accounts_state = AsyncState::Loading;
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.list_accounts() })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(accounts) => {
                        let removed: Vec<_> = this
                            .accounts
                            .iter()
                            .filter(|a| !accounts.iter().any(|present| present.id == a.id))
                            .map(|a| a.id.clone())
                            .collect();
                        for id in removed {
                            this.on_account_deleted(&id, cx);
                        }
                        this.accounts = accounts;
                        this.load_favorites(cx);
                        this.accounts_state = AsyncState::Idle;
                        // 权威列表里已经没有当前选中账号（例如删除只在 SQLite 成功后
                        // Keychain 报错）时，清掉悬空选择，避免继续展示旧账号的桶/对象。
                        if let Some(selected) = this.selected_account_id.clone()
                            && !this.accounts.iter().any(|a| a.id == selected)
                        {
                            this.on_account_deleted(&selected, cx);
                        }
                    }
                    Err(e) => this.accounts_state = AsyncState::Failed(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn handle_open_add_modal(
        &mut self,
        _: &AddAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.account_modal.is_some() {
            return;
        }
        let services = Arc::clone(&self.services);
        let modal = cx.new(|cx| AccountModal::new(services, window, cx));
        self.show_account_modal(modal, window, cx);
    }

    /// 应用菜单 / 命令面板「修改账号信息…」：作用于当前选中账号。
    /// 侧栏账号行双击也走同一个 `edit_account_by_id` 入口。
    pub(super) fn handle_open_edit_account(
        &mut self,
        _: &EditAccount,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.account_modal.is_some() {
            return;
        }
        let Some(account_id) = self.selected_account_id.clone() else {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选中一个账号再修改".into(),
            });
            cx.notify();
            return;
        };
        self.edit_account_by_id(&account_id, window, cx);
    }

    pub(super) fn edit_account_by_id(
        &mut self,
        account_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.account_modal.is_some() {
            return;
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|account| account.id == account_id)
            .cloned()
        else {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "账号不存在，可能已被删除".into(),
            });
            cx.notify();
            return;
        };
        let active_transfers = self
            .transfers
            .iter()
            .filter(|task| {
                task.state.is_active() && transfer_account_id(task) == account.id.as_str()
            })
            .count();
        let services = Arc::clone(&self.services);
        let protect = self.has_account_preview_drafts(&account.id, cx)
            || self.transfers.iter().any(|task| {
                task.state.is_active()
                    && task.is_text_save
                    && transfer_account_id(task) == account.id
            });
        let modal = cx.new(|cx| {
            let mut modal = AccountModal::edit(services, &account, active_transfers, window, cx);
            if protect {
                modal.protect_drafts(&account);
            }
            modal
        });
        self.show_account_modal(modal, window, cx);
    }

    fn show_account_modal(
        &mut self,
        modal: Entity<AccountModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.observe_in(&modal, window, Self::handle_account_modal_changed)
            .detach();
        modal.update(cx, |modal, cx| modal.focus_first(window, cx));
        self.account_modal = Some(modal);
        cx.notify();
    }

    /// 模态观察：置 done（保存/删除成功）或 closed（取消）后丢弃实体。
    pub(super) fn handle_account_modal_changed(
        &mut self,
        modal: Entity<AccountModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (closed, done, delete_result, reload_accounts_on_close, edit_result) = {
            let m = modal.read(cx);
            (
                m.closed(),
                m.done(),
                m.delete_result().map(str::to_string),
                m.reload_accounts_on_close(),
                m.edit_result().cloned(),
            )
        };
        if !closed && !done {
            return; // saving / deleting / error 等常规通知，不处理
        }
        self.account_modal = None;
        window.focus(&self.focus_handle, cx);
        if done {
            if let Some(deleted_id) = delete_result {
                self.on_account_deleted(&deleted_id, cx);
            } else {
                match edit_result {
                    Some(update) => {
                        if let Some(existing) = self
                            .accounts
                            .iter_mut()
                            .find(|account| account.id == update.account.id)
                        {
                            *existing = update.account.clone();
                        } else {
                            self.accounts.push(update.account.clone());
                        }
                        if update.credentials_changed {
                            self.invalidate_favorites(&update.account.id, false, cx);
                            self.invalidate_sharing(&update.account.id, cx);
                        }
                        if update.credentials_changed
                            && self.selected_account_id.as_deref()
                                == Some(update.account.id.as_str())
                        {
                            self.reload_selected_account_after_credential_change(cx);
                        }
                    }
                    None => self.load_accounts(cx),
                }
            }
        } else if reload_accounts_on_close {
            // 删除失败但 SQLite 可能已先删掉（Keychain 清理报错）：以权威列表刷新
            self.load_accounts(cx);
        }
        cx.notify();
    }

    /// 服务商 / AK / Secret 改了：旧桶列表与对象来自旧凭据，清掉后按当前账号重载。
    fn reload_selected_account_after_credential_change(&mut self, cx: &mut Context<Self>) {
        self.buckets.clear();
        self.buckets_state = AsyncState::Loading;
        if let Some(account_id) = self.selected_account_id.clone() {
            let node = self.node_mut(&account_id);
            node.buckets.clear();
            node.state = AsyncState::Loading;
            node.loaded = false;
            node.expanded = true;
        }
        self.clear_bucket_selection();
        self.preview_overlay_open = false;
        self.details_overlay_open = false;
        self.preview_needs_focus = false;
        self.start_bucket_load(cx);
    }

    /// 删除账号成功/发现账号失效后：清任务、当前选择与桶/对象/预览状态。
    fn on_account_deleted(&mut self, account_id: &str, cx: &mut Context<Self>) {
        self.invalidate_favorites(account_id, true, cx);
        self.invalidate_sharing(account_id, cx);
        self.remove_account_transfers(account_id);
        self.forget_account_preview_drafts(account_id);
        if self.selected_account_id.as_deref() == Some(account_id) {
            self.selected_account_id = None;
            self.reset_account_workspace();
        }
        self.account_nodes.remove(account_id);
        self.accounts.retain(|account| account.id != account_id);
        self.accounts_state = AsyncState::Idle;
    }

    /// 清空当前账号下的全部视图状态（删除当前账号 / 列表发现选择失效时）。
    fn reset_account_workspace(&mut self) {
        self.bucket_gen += 1;
        self.buckets.clear();
        self.buckets_state = AsyncState::Idle;
        self.clear_bucket_selection();
        self.preview_overlay_open = false;
        self.details_overlay_open = false;
        self.preview_needs_focus = false;
    }

    /// 账号表单遮罩：居中承载并在背景拦截点击，只有表单内操作或 Esc 可关闭。
    pub(super) fn render_account_modal_overlay(
        &self,
        modal: &Entity<AccountModal>,
        theme: &Theme,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mask = overlay::sheet_mask(theme)
            .tab_group()
            .focus_trap("account-sheet", &self.overlay_focus)
            .child(modal.clone());
        overlay::fade_in("account-modal-overlay", mask)
    }
}
