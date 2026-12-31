//! 授权、结算投递及通知定位。只有明确更改偏好的操作才能请求授权。
use super::*;
use object_storage_macos::notifications::{self as native, Permission};
use object_storage_persistence::TransferNotifications;

#[derive(Default)]
pub(in crate::workspace) struct NoticeState {
    pub offer: bool,
    pub saving: bool,
    permission: Permission,
    error: Option<String>,
    generation: u64,
    requesting: bool,
}

impl NoticeState {
    fn label(&self) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        match self.permission {
            Permission::Checking => "正在检查系统授权…",
            Permission::Unavailable => "请从 Stratum.app 启动以使用系统通知",
            Permission::Denied => "macOS 未允许 Stratum 发送通知",
            Permission::NotRequested => "尚未请求 macOS 授权",
            Permission::Allowed => "macOS 已允许通知",
        }
        .into()
    }
    pub fn blocked(&self) -> bool {
        self.permission == Permission::Denied
    }
}

fn eligible(pref: TransferNotifications, foreground: bool, permission: Permission) -> bool {
    !foreground && permission == Permission::Allowed && pref != TransferNotifications::Off
}

impl WorkspaceView {
    pub(in crate::workspace) fn sync_notification_foreground(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let foreground =
            (window.is_window_active() && window.is_visible()) || self.settings_in_front(cx);
        let entered = foreground && !self.transfer_panel.foreground;
        self.transfer_panel.foreground = foreground;
        native::set_window_foreground(foreground);
        if entered {
            self.refresh_notification_permission(false, cx);
            cx.notify();
        }
    }

    pub(in crate::workspace) fn attach_notifications(
        &mut self,
        inbox: Option<native::Inbox>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.configure_status_item(window, cx);
        self.transfer_panel.foreground = window.is_window_active() && window.is_visible();
        native::set_window_foreground(self.transfer_panel.foreground);
        self.refresh_notification_permission(false, cx);
        cx.observe_window_activation(window, |this, w, cx| {
            if this
                .transfer_panel
                .status
                .window_changed(w.is_window_active())
            {
                cx.notify();
            }
            this.sync_notification_foreground(w, cx);
        })
        .detach();
        cx.observe_window_visibility(window, |this, _, w, cx| {
            if this.transfer_panel.status.window_changed(w.is_visible()) {
                cx.notify();
            }
            this.sync_notification_foreground(w, cx);
        })
        .detach();
        if let Some(mut inbox) = inbox {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(id) = inbox.next_batch().await {
                    if let Err(e) = this.update_in(cx, |view, window, cx| {
                        window.activate_window();
                        cx.activate(true);
                        view.transfer_panel.pending_target = Some(id);
                        cx.notify();
                    }) {
                        eprintln!("[通知] 无法唤回窗口：{e}");
                        break;
                    }
                }
            })
            .detach();
        }
    }

    pub(in crate::workspace) fn sync_notice_settings(&self, cx: &mut Context<Self>) {
        if let Some(modal) = &self.settings_modal {
            let state = &self.transfer_panel.notice;
            modal.update(cx, |modal, cx| {
                modal.set_notification_status(state.label(), state.blocked(), cx)
            });
        }
    }

    pub(in crate::workspace) fn refresh_notification_permission(
        &mut self,
        request: bool,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.transfer_panel.notice;
        if state.requesting {
            return;
        }
        state.requesting = request;
        state.generation += 1;
        let generation = state.generation;
        cx.spawn(async move |this, cx| {
            let result = native::permission(request).await;
            if let Err(err) = this.update(cx, |this, cx| {
                let state = &mut this.transfer_panel.notice;
                if generation != state.generation {
                    return;
                }
                state.requesting = false;
                state.error = None;
                match result {
                    Ok(status) => state.permission = status,
                    Err(e) => {
                        eprintln!("[通知] 读取授权失败：{e}");
                        state.permission = Permission::Unavailable;
                        state.error = Some(format!("读取授权失败：{e}"));
                    }
                }
                if request && state.permission == Permission::Unavailable {
                    this.transfer_panel.message = Some(state.label());
                }
                this.sync_notice_settings(cx);
                cx.notify();
            }) {
                eprintln!("[通知] 无法更新系统授权：{err}");
            }
        })
        .detach();
    }

    pub(super) fn show_permission_link(&self) -> bool {
        self.settings.transfer_notifications != TransferNotifications::Off
            && self.transfer_panel.notice.blocked()
    }

    pub(super) fn answer_notice_offer(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.settings_window.opening
            || self.settings_modal.is_some()
            || self.transfer_panel.notice.saving
        {
            return;
        }
        let mut settings = self.settings.clone();
        settings.notification_offer_dismissed = true;
        if enable {
            settings.transfer_notifications = TransferNotifications::All;
        }
        let path = self.settings_path.clone();
        self.transfer_panel.notice.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { settings.save_at(path).map(|_| settings) })
                .await;
            if let Err(err) = this.update(cx, |this, cx| {
                this.transfer_panel.notice.saving = false;
                match result {
                    Ok(settings) => {
                        this.settings = settings;
                        this.transfer_panel.notice.offer = false;
                        this.transfer_panel.message = None;
                        if enable {
                            this.refresh_notification_permission(true, cx);
                        }
                    }
                    Err(e) => this.transfer_panel.message = Some(format!("通知偏好未保存：{e}")),
                }
                cx.notify();
            }) {
                eprintln!("[通知] 无法回填通知偏好：{err}");
            }
        })
        .detach();
    }

    pub(super) fn notify_settlement(&mut self, summary: &BatchSummary, cx: &mut Context<Self>) {
        if !summary.should_notify(false) {
            return;
        }
        let pref = self.settings.transfer_notifications;
        if pref == TransferNotifications::Off && !self.settings.notification_offer_dismissed {
            self.transfer_panel.notice.offer = true;
        }
        if !eligible(
            pref,
            self.transfer_panel.foreground,
            self.transfer_panel.notice.permission,
        ) || !summary.should_notify(pref == TransferNotifications::Problems)
        {
            return;
        }
        let counts = summary.counts;
        let notice = native::TransferNotice {
            upload: summary.op == TransferOp::Upload,
            completed: counts.completed,
            failed: counts.failed,
            skipped: counts.skipped,
            cancelled: counts.cancelled,
        };
        let id = summary.batch_id.clone();
        let account_id = summary.account_id.clone();
        cx.spawn(async move |this, cx| {
            let result = notice.post(&id).await;
            if let Err(error) = this.update(cx, |this, cx| {
                if let Err(error) = result {
                    eprintln!("[通知] 批次 {id} 提交失败：{error}");
                    this.transfer_panel.message =
                        Some(format!("系统通知未送达：{error}。传输结果未受影响。"));
                    this.refresh_notification_permission(false, cx);
                    cx.notify();
                } else if !this
                    .transfers
                    .iter()
                    .any(|t| t.batch_id == id && t.kind.account_id() == account_id)
                {
                    native::remove(&[id]);
                }
            }) {
                eprintln!("[通知] 提交回调未送达：{error}");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_requires_all_gates() {
        for pref in [
            TransferNotifications::Off,
            TransferNotifications::All,
            TransferNotifications::Problems,
        ] {
            for auth in [
                Permission::Checking,
                Permission::Unavailable,
                Permission::NotRequested,
                Permission::Denied,
                Permission::Allowed,
            ] {
                assert!(!eligible(pref, true, auth));
                assert_eq!(
                    eligible(pref, false, auth),
                    pref != TransferNotifications::Off && auth == Permission::Allowed
                );
            }
        }
    }
}
