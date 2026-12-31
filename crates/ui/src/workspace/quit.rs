//! ⌘W/红色关闭按钮只隐藏主窗口。⌘Q 和更新安装共享同一套队列保护。
#![allow(unexpected_cfgs)]
use super::*;
use object_storage_app::{PreparedUpdate, release_notes};
use object_storage_macos::notifications::{self, Inbox};

pub(super) enum ExitAction {
    Save,
    Discard,
    Install(PreparedUpdate),
}

fn queue_title(active: usize) -> String {
    if active == 0 {
        "所有传输已结束，退出 Stratum？".into()
    } else {
        format!("还有 {active} 项传输未完成")
    }
}

fn queue_detail(active: usize, discarding_drafts: bool) -> String {
    let mut detail = if active > 0 {
        "暂停并退出后，下次启动会继续传输。手动暂停的任务仍保持暂停。".to_owned()
    } else {
        "无需保存队列。".to_owned()
    };
    if discarding_drafts {
        detail.push_str("退出时将放弃已确认的草稿，取消则保留草稿和任务。");
    }
    detail
}

fn queue_buttons(discarding_drafts: bool) -> Vec<PromptButtonSpec> {
    use PromptButtonStyle::*;
    vec![
        PromptButtonSpec::new("放弃任务并退出", DangerGhost),
        PromptButtonSpec::new("取消", if discarding_drafts { Primary } else { Outline }),
        PromptButtonSpec::new(
            "暂停并退出",
            if discarding_drafts { Outline } else { Primary },
        ),
    ]
}

impl WorkspaceView {
    /// 仅桌面应用主窗口调用。gpui 的预览/测试窗口不能安装全局委托或拦截关闭。
    pub fn attach_window(
        &mut self,
        inbox: Option<Inbox>,
        mut termination: tokio::sync::mpsc::UnboundedReceiver<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bind_window_commands(window, cx);
        self.attach_notifications(inbox, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while termination.recv().await.is_some() {
                if let Err(error) = this.update_in(cx, |this, w, cx| this.handle_quit(&Quit, w, cx))
                {
                    eprintln!("[退出] 无法送达系统退出请求：{error}");
                    break;
                }
            }
        })
        .detach();
        let workspace = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let workspace = workspace.clone();
            window.defer(cx, move |window, cx| {
                if let Err(err) = workspace.update(cx, |this, cx| {
                    this.handle_close_window(&CloseWindow, window, cx)
                }) {
                    eprintln!("[窗口] 无法处理关闭请求：{err}");
                }
            });
            false
        });
        // 没有 key window 时，Dock 与菜单栏的 ⌘Q 也必须经过相同确认。
        let workspace = cx.weak_entity();
        let handle = window.window_handle();
        App::on_action(cx, move |_: &Quit, cx| {
            if let Err(error) = handle.update(cx, |_, window, cx| {
                if let Err(error) =
                    workspace.update(cx, |this, cx| this.handle_quit(&Quit, window, cx))
                {
                    eprintln!("[窗口] 无法检查退出条件：{error}");
                }
            }) {
                eprintln!("[窗口] 无法定位主窗口：{error}");
            }
        });
    }

    pub(super) fn exit_blocker(&self, cx: &App) -> Option<&'static str> {
        if let Some(reason) = self.settings_exit_blocker(cx) {
            return Some(reason);
        }
        if self
            .account_modal
            .as_ref()
            .is_some_and(|m| m.read(cx).has_changes(cx))
        {
            return Some("请先保存或放弃账号修改，再继续。");
        }
        if self.transfer_panel.restoring {
            return Some("正在恢复上次的传输队列，请稍后重试。");
        }
        if self.preview_recovery_in_progress() {
            return Some("正在恢复未上传的文本，请稍后重试。");
        }
        if self.transfers.iter().any(|task| task.committing) {
            return Some("正在确认传输的最终结果，请稍后重试。");
        }
        if self.purge_submitting() {
            return Some("正在等待 CDN 刷新回执，请在返回结果或超时后退出。");
        }
        if self.uploading
            || self.upload_scans > 0
            || self.downloading
            || self.renaming_busy
            || self.creating_folder
            || self.copy_move_busy
            || self.deleting
            || (self.preview_save_in_progress()
                && !self
                    .transfers
                    .iter()
                    .any(|t| t.is_text_save && t.state.is_active()))
        {
            return Some("仍有文件操作正在准备或提交，请完成或取消操作后重试。");
        }
        if self
            .account_modal
            .as_ref()
            .is_some_and(|m| m.read(cx).saving())
            || self.transfer_panel.notice.saving
        {
            return Some("正在保存设置或账号，请稍后重试。");
        }
        None
    }

    pub(super) fn handle_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.exit_busy {
            return;
        }
        if !window.is_window_active() || !window.is_visible() {
            window.activate_window();
            cx.activate(true);
        }
        if self.pending_prompt.is_some() || self.quit_prompt_open {
            return;
        }
        if self.release.open() {
            self.close_release(window, cx);
        }
        if self.transfers_expanded {
            self.dismiss_transfers(window, cx);
        }
        self.consume_transfers(cx);
        if let Some(message) = self.exit_blocker(cx) {
            self.show_exit_error(message.to_string(), window, cx);
            return;
        }
        if self.purge_tracked() && !self.sharing.quit_reminded {
            let rx=self.prompt_sheet(window,cx,"cdn-exit",PromptTone::Warning,Icon::new(IconName::TriangleAlert),
                "退出后将不再跟踪 CDN 刷新","请先保存可用的任务编号。退出不会取消云端刷新，重启后请在控制台核对，避免重复消耗配额。",None,
                vec![PromptButtonSpec::new("取消",PromptButtonStyle::Primary),PromptButtonSpec::new("继续退出",PromptButtonStyle::Outline)],0);
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(1) = rx.await
                    && let Err(e) = this.update_in(cx, |v, w, cx| {
                        v.sharing.quit_reminded = true;
                        v.handle_quit(&Quit, w, cx);
                        v.sharing.quit_reminded = false;
                    })
                {
                    eprintln!("[cdn] event=exit_dialog_error {e}")
                }
            })
            .detach();
            return;
        }
        if let Some(drafts) = self.exit_drafts(cx) {
            self.confirm_quit_drafts(drafts, window, cx);
        } else if self.transfer_panel.activity.active > 0 {
            self.confirm_quit_queue(None, None, window, cx);
        } else {
            self.begin_exit(ExitAction::Save, None, window, cx);
        }
    }

    fn confirm_quit_drafts(
        &mut self,
        drafts: preview::ExitDrafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use PromptButtonStyle::*;
        self.quit_prompt_open = true;
        let queued = self.transfer_panel.activity.active > 0;
        let rx = self.prompt_sheet(
            window,
            cx,
            "quit-draft-prompt",
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            format!("退出前要放弃 {} 份未上传的草稿吗？", drafts.count()),
            if queued {
                "退出后草稿无法恢复。下一步可选择如何处理传输。取消退出会保留草稿和任务。"
            } else {
                "退出后草稿无法恢复。如需保留更改，请返回编辑器保存并上传。"
            },
            None,
            vec![
                PromptButtonSpec::new(
                    if queued {
                        "放弃草稿…"
                    } else {
                        "放弃草稿并退出"
                    },
                    DangerGhost,
                ),
                PromptButtonSpec::new("取消", Outline),
                PromptButtonSpec::new("返回编辑器", Primary),
            ],
            1,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await;
            if let Err(error) = this.update_in(cx, |this, w, cx| {
                this.quit_prompt_open = false;
                match answer {
                    Ok(0) => {
                        // 只传递本次选择，不清空编辑器或已保留的草稿。
                        this.consume_transfers(cx);
                        if let Some(reason) = this.exit_blocker(cx) {
                            this.show_exit_error(reason.into(), w, cx);
                        } else if this.exit_drafts(cx).as_ref() != Some(&drafts) {
                            this.show_exit_error("草稿已变化，请重新核对后再退出。".into(), w, cx);
                        } else if queued || this.transfer_panel.activity.active > 0 {
                            this.confirm_quit_queue(Some(drafts), None, w, cx);
                        } else {
                            this.begin_exit(ExitAction::Save, Some(drafts), w, cx);
                        }
                    }
                    Ok(1) => {}
                    Ok(2) => this.return_to_preview_draft(w, cx),
                    result => eprintln!("[退出] 无效草稿确认结果：{result:?}"),
                }
            }) {
                eprintln!("[退出] 无法送达草稿选择：{error}");
            }
        })
        .detach();
    }

    fn confirm_quit_queue(
        &mut self,
        approved: Option<preview::ExitDrafts>,
        failure: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.transfer_panel.activity.active;
        let discarding = approved.is_some();
        let mut buttons = queue_buttons(discarding);
        let note = if let Some(reason) = failure {
            buttons[2].label = "重试并退出".into();
            Some(PromptNote::new(
                PromptNoteTone::Warning,
                format!("{reason}。未退出，请重试。"),
            ))
        } else {
            (count > 0).then(|| {
                PromptNote::new(
                    PromptNoteTone::Warning,
                    "放弃任务会丢弃未完成的传输，已完成的文件不受影响。",
                )
            })
        };
        self.quit_prompt_open = true;
        let rx = self.prompt_sheet(
            window,
            cx,
            if discarding {
                "quit-with-drafts"
            } else {
                "quit-prompt"
            },
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            queue_title(count),
            queue_detail(count, discarding),
            note,
            buttons,
            1,
        );
        self.refresh_quit_prompt(cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await;
            if let Err(error) = this.update_in(cx, |this, w, cx| {
                this.quit_prompt_open = false;
                match answer {
                    Ok(0) => this.begin_exit(ExitAction::Discard, approved, w, cx),
                    Ok(1) => {}
                    Ok(2) => this.begin_exit(ExitAction::Save, approved, w, cx),
                    result => eprintln!("[退出] 无效队列确认结果：{result:?}"),
                }
            }) {
                eprintln!("[退出] 无法送达队列选择：{error}");
            }
        })
        .detach();
    }

    pub(super) fn refresh_quit_prompt(&mut self, _cx: &App) {
        if let Some(prompt) = self.pending_prompt.as_mut()
            && matches!(prompt.id.as_ref(), "quit-prompt" | "quit-with-drafts")
        {
            let count = self.transfer_panel.activity.active;
            let discarding = prompt.id.as_ref() == "quit-with-drafts";
            prompt.title = queue_title(count).into();
            prompt.detail = queue_detail(count, discarding).into();
            // 保持原索引和取消语义，即使传输恰好在两次选择之间结束。
            if count == 0 {
                prompt.note = None;
                prompt.buttons[2] = if discarding {
                    PromptButtonSpec::new("放弃草稿并退出", PromptButtonStyle::DangerGhost)
                } else {
                    PromptButtonSpec::new("退出 Stratum", PromptButtonStyle::Primary)
                };
            }
        }
    }

    fn show_exit_error(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        eprintln!("[退出] {message}");
        drop(self.prompt_sheet(
            window,
            cx,
            "exit-blocked",
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            "未能退出 Stratum",
            message,
            None,
            vec![PromptButtonSpec::new("知道了", PromptButtonStyle::Primary)],
            0,
        ));
    }

    pub(super) fn begin_exit(
        &mut self,
        action: ExitAction,
        approved: Option<preview::ExitDrafts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.exit_busy {
            return;
        }
        self.engine.hold_for_exit();
        self.consume_transfers(cx);
        let installing = matches!(action, ExitAction::Install(_));
        let saving = matches!(action, ExitAction::Save);
        let active = self.transfer_panel.activity.active;
        // 冻结并消费最后一批事件以后，再核对编辑器与异步恢复的草稿。
        let current = self.exit_drafts(cx);
        let error = if current.is_some() && (installing || current != approved) {
            Some("存在尚未确认的草稿，请先返回编辑器处理或重新退出。")
        } else if self.transfer_panel.restore_error.is_some() && (active > 0 || installing) {
            Some("上次的队列尚未恢复。请先在传输面板重试，避免覆盖原队列。")
        } else {
            self.exit_blocker(cx)
        };
        if let Some(error) = error {
            self.engine.release_exit_hold();
            self.show_exit_error(error.into(), window, cx);
            return;
        }
        if let Err(reason) = self.close_settings_for_exit(cx) {
            self.engine.release_exit_hold();
            self.show_exit_error(reason, window, cx);
            return;
        }
        self.cancel_pending_copy();
        self.exit_busy = true;
        let previous_focus = window.focused(cx);
        window.blur(cx);
        cx.notify();
        let engine = self.engine.clone();
        let services = self.services.clone();
        let flush = self.transfer_panel.history_writes.take();
        cx.spawn_in(window, async move |this, cx| {
            if let Some(flush) = flush {
                flush.await;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    finish_exit(&services, &engine, action)?;
                    Ok(services.clean_screenshots(&engine, true))
                })
                .await;
            match result {
                Ok(cleanup) => {
                    // 队列保存或放弃已经提交，不能把清理失败误作队列失败并重新启动任务。
                    if let Err(reason)=cleanup {
                        eprintln!("[screenshot] event=exit_cleanup_failed retry=after_restore");
                        let message=format!("部分本机私有图片可能仍然保留。下次启动时会先核对队列，再尝试清理。{reason}");
                        let answer=cx.update(|w,cx|{
                            w.activate_window();
                            w.prompt(gpui::PromptLevel::Warning,"截图副本清理未完成",Some(&message),&[gpui::PromptButton::ok("知道了，退出")],cx)
                        }).expect("主窗口应在退出完成前保持有效");
                        if answer.await.is_err(){eprintln!("[screenshot] event=cleanup_warning_dismissed");}
                    }
                    cx.update(|_, app| {
                        object_storage_macos::termination::approve_once();
                        app.quit()
                    }).expect("主窗口应在退出完成前保持有效")
                },
                Err(error) => {
                    if let Err(err) = this.update_in(cx, |this, w, cx| {
                        this.exit_busy = false;
                        if let Some(focus) = previous_focus {
                            w.focus(&focus, cx);
                        }
                        this.engine.release_exit_hold();
                        this.consume_transfers(cx);
                        let error = match error {
                            ExitFailure::Queue(reason)
                                if saving
                                    && this.transfer_panel.activity.active > 0
                                    && this.exit_drafts(cx) == approved =>
                            {
                                eprintln!("[退出] {reason}");
                                this.confirm_quit_queue(approved, Some(reason), w, cx);
                                return;
                            }
                            ExitFailure::Queue(reason) => reason,
                            ExitFailure::Install(reason) => {
                                this.update_state = UpdateState::Failed {
                                    message: reason.clone(),
                                };
                                this.release.invalidate_package();
                                reason
                            }
                        };
                        let reason = if installing {
                            format!("更新未安装。{error}")
                        } else {
                            error
                        };
                        this.show_exit_error(reason, w, cx);
                    }) {
                        eprintln!("[退出] 无法显示退出错误：{err}");
                    }
                }
            }
        })
        .detach();
    }

    pub(super) fn handle_close_window(
        &mut self,
        _: &CloseWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() || self.quit_prompt_open || self.exit_busy {
            return;
        }
        if self.transfers_expanded {
            self.dismiss_transfers(window, cx);
        }
        if self.sharing.open() {
            self.close_share(window, cx)
        }
        // orderOut 保留唯一的 WorkspaceView、任务订阅、网络监视器和会话草稿。
        // 窗口通过 Dock 或通知调用 makeKeyAndOrderFront 恢复。
        use objc::{msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let raw = window.window_handle().expect("主窗口缺少原生句柄").as_raw();
        let RawWindowHandle::AppKit(handle) = raw else {
            unreachable!("仅支持 AppKit")
        };
        self.transfer_panel.foreground = self.settings_in_front(cx);
        notifications::set_window_foreground(self.transfer_panel.foreground);
        // SAFETY: 来自当前主线程 gpui Window 的 NSView，仅在本次调用中借用。
        unsafe {
            let view = handle.ns_view.as_ptr() as *mut objc::runtime::Object;
            let win: *mut objc::runtime::Object = msg_send![view, window];
            assert!(!win.is_null(), "NSView 未绑定窗口");
            let _: () = msg_send![win, orderOut: std::ptr::null::<objc::runtime::Object>()];
        }
    }
}

enum ExitFailure {
    Queue(String),
    Install(String),
}

fn finish_exit(
    services: &AppServices,
    engine: &TransferEngine,
    action: ExitAction,
) -> Result<(), ExitFailure> {
    let active = engine
        .snapshot()
        .into_iter()
        .filter(|task| task.state.is_active())
        .collect::<Vec<_>>();
    // 删号时隐藏的任务可能仍在提交。即使可见队列为空，也要确认引擎已完全停止。
    // 有活动项且需要保存的分支由 save_transfer_queue 在读取快照时执行同一检查。
    if active.is_empty() || matches!(action, ExitAction::Discard) {
        engine.checkpoints().map_err(ExitFailure::Queue)?;
    }
    if matches!(action, ExitAction::Discard) {
        services
            .clear_transfers()
            .map_err(|e| ExitFailure::Queue(format!("无法清除队列：{e}")))?;
        if let Err(reason) = preview::cleanup_text_save_snapshots(&active) {
            // 用户已明确放弃，队列已清空，部分临时快照可能已移除。不能恢复这些任务。
            engine.cancel_many(&active.iter().map(|task| task.id).collect::<Vec<_>>());
            return Err(ExitFailure::Queue(format!(
                "已放弃传输，但未能清理全部临时文本。{reason}"
            )));
        }
        return Ok(());
    }
    if !active.is_empty() {
        services
            .save_transfer_queue(engine)
            .map_err(|e| ExitFailure::Queue(format!("保存传输队列失败：{e}")))?;
    }
    if let ExitAction::Install(prepared) = action {
        let install = (|| {
            release_notes::mark_install(&prepared.version)?;
            if let Err(err) = services.install_prepared_update(&prepared) {
                let mut message = format!("无法启动安装：{err}");
                if let Err(error) = release_notes::cancel_install(&prepared.version) {
                    message.push_str(&format!("。撤销更新标记失败：{error}"));
                }
                return Err(message);
            }
            Ok(())
        })();
        if let Err(mut error) = install {
            if !active.is_empty()
                && let Err(cleanup) = services.clear_transfers()
            {
                error.push_str(&format!("。撤销队列快照失败：{cleanup}"));
            }
            return Err(ExitFailure::Install(error));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destructive_exit_is_separated_and_never_default() {
        let buttons = queue_buttons(false);
        assert!(buttons[0].style == PromptButtonStyle::DangerGhost);
        assert_eq!(buttons[1].label, "取消");
        assert_eq!(buttons[2].label, "暂停并退出");
        let buttons = queue_buttons(true);
        assert!(buttons[0].style == PromptButtonStyle::DangerGhost);
        assert!(buttons[1].style == PromptButtonStyle::Primary);
        assert_eq!(buttons[1].label, "取消");
        assert!(buttons[2].style == PromptButtonStyle::Outline);
        assert!(queue_detail(1, true).contains("取消则保留"));
    }
}
