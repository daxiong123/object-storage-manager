//! 传输生命周期和事件订阅。读取快照、消费完成事件及写入历史都在渲染之外。
mod model;
mod notifications;
mod panel;
mod status;

use super::*;
pub(super) use model::TransferPanelState;
use object_storage_transfer::{BatchCounts, BatchSummary, RetryStatus, TransferId};

pub(super) fn transfer_account_id(task: &TransferTask) -> &str {
    task.kind.account_id()
}

enum HistoryChange {
    Save(Vec<BatchSummary>),
    ClearThrough(i64),
    ClearBatches(Vec<String>),
}

impl WorkspaceView {
    pub(super) fn restore_persisted_transfers(&mut self, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let engine = self.engine.clone();
        self.transfer_panel.restoring = true;
        self.sync_status(cx);
        cx.spawn(async move |this, cx| {
            let (history, restored) = cx
                .background_executor()
                .spawn(async move {
                    let history = services.transfer_history();
                    let restored = match &history {
                        Ok(records) => {
                            services.restore_transfer_queue_with_history(&engine, records)
                        }
                        // 只读历史加载失败在前台单独说明，不能据此阻止活动队列恢复。
                        Err(_) => services.restore_transfer_queue(&engine),
                    };
                    (history, restored)
                })
                .await;
            if let Err(error) = this.update(cx, |this, cx| {
                this.transfer_panel.restoring = false;
                match history {
                    Ok(entries) => {
                        this.transfer_panel.history = entries;
                    }
                    Err(error) => this.transfer_error(format!("无法读取最近的传输摘要：{error}")),
                }
                let restored_queue = restored.is_ok();
                match restored {
                    Ok(count) => {
                        if this.transfer_panel.message == this.transfer_panel.restore_error {
                            this.transfer_panel.message = None;
                        }
                        this.transfer_panel.restore_error = None;
                        if count > 0 {
                            this.download_message = Some(DownloadMessage {
                                is_error: false,
                                text: format!("已恢复 {count} 项传输，手动暂停的任务仍保持暂停"),
                            });
                        }
                    }
                    Err(error) => {
                        let message = format!("无法恢复传输，原队列已保留：{error}");
                        this.transfer_panel.restore_error = Some(message.clone());
                        this.transfer_error(message);
                    }
                }
                this.consume_transfer_changes(restored_queue, cx);
            }) {
                eprintln!("[传输] 恢复结果未送达：{error}");
            }
        })
        .detach();
    }

    #[track_caller]
    pub(super) fn transfer_error(&mut self, message: String) {
        let caller = std::panic::Location::caller();
        eprintln!(
            "[transfer] event=action_failed source={} line={}",
            caller.file().rsplit('/').next().expect("源文件名"),
            caller.line()
        );
        self.transfer_panel.message = Some(message.clone());
        self.download_message = Some(DownloadMessage {
            text: message,
            is_error: true,
        });
    }

    /// 单写者按引擎事件顺序执行。退出先等待最后一笔，清除操作不会越过结算写入。
    fn write_history(&mut self, change: HistoryChange, cx: &mut Context<Self>) {
        let previous = self.transfer_panel.history_writes.take();
        let services = self.services.clone();
        self.transfer_panel.history_writes = Some(cx.spawn(async move |this, cx| {
            if let Some(previous) = previous {
                previous.await;
            }
            let errors = cx
                .background_executor()
                .spawn(async move {
                    let mut errors = Vec::new();
                    match change {
                        HistoryChange::Save(entries) => {
                            for entry in entries {
                                if let Err(error) = services.save_transfer_summary(&entry) {
                                    errors.push(format!(
                                        "批次 {} 的摘要保存失败：{error}",
                                        entry.batch_id
                                    ));
                                }
                            }
                        }
                        HistoryChange::ClearBatches(ids) => {
                            if let Err(error) = services.clear_transfer_batches(&ids) {
                                errors.push(format!(
                                    "清除本地历史失败，重新打开应用后记录可能再次出现：{error}"
                                ));
                            }
                        }
                        HistoryChange::ClearThrough(cutoff) => {
                            if let Err(error) = services.clear_completed_history_before(cutoff) {
                                errors.push(format!("无法清除成功摘要：{error}"));
                            }
                        }
                    }
                    errors
                })
                .await;
            if !errors.is_empty() {
                for error in &errors {
                    eprintln!("[传输] {error}");
                }
                if let Err(error) = this.update(cx, |view, cx| {
                    view.transfer_error(errors.join("；"));
                    cx.notify();
                }) {
                    eprintln!("[传输] 历史操作失败，无法回填：{error}");
                }
            }
        }));
    }

    pub(super) fn subscribe_transfers(engine: Arc<TransferEngine>, cx: &mut Context<Self>) {
        let mut changes = engine.subscribe();
        cx.spawn(async move |this, cx| {
            while changes.changed().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        // 等历史基数装载完毕再消费恢复队列的快速终态，避免被旧摘要覆盖。
                        if this.transfer_panel.restoring {
                            return;
                        }
                        if let Some(changes) = this.engine.take_progress() {
                            if changes.is_empty() {
                                return;
                            }
                            if this
                                .transfer_panel
                                .apply_progress(&mut this.transfers, changes)
                            {
                                this.sync_status(cx);
                                cx.notify();
                                return;
                            }
                            eprintln!("[传输] 进度对应的任务已变化，重新读取完整队列");
                        }
                        this.consume_transfers(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn consume_transfers(&mut self, cx: &mut Context<Self>) {
        self.consume_transfer_changes(false, cx);
    }

    fn consume_transfer_changes(&mut self, restored_queue: bool, cx: &mut Context<Self>) {
        // 除 watch 外，退出、面板操作等也会主动消费。恢复回调在装载摘要后统一处理。
        if self.transfer_panel.restoring {
            return;
        }
        let uploads = self.engine.drain_uploaded_objects();
        let saves = self.engine.drain_text_save_results();
        self.record_upload_settlements(&uploads);
        // 和普通上传分开排空，不能根据队列 ID 推断同键文本保存与上传的先后。
        for save in saves
            .iter()
            .map(|result| &result.task)
            .filter(|task| task.state == TransferState::Completed)
        {
            if let TransferKind::Upload {
                account_id,
                bucket,
                key,
                ..
            } = &save.kind
            {
                self.record_uploaded_paths_replaced(account_id, bucket, std::slice::from_ref(key));
            }
        }
        for uploaded in &uploads {
            self.on_shared_upload(uploaded, cx);
        }
        for save in &saves {
            self.observe_preview_saves(std::slice::from_ref(&save.task), cx);
        }
        self.observe_transfer_writes(uploads, &saves, cx);
        let events = self.engine.drain_settled();
        // 跨重启恢复的重试可能只有上一会话摘要。与 SQLite 同步修正，避免
        // 用户刚看到补传成功，切回「需处理」仍旧看到原批失败。
        for event in &events {
            if event.is_retry
                && event.retry_successes > 0
                && let Some(entry) = self.transfer_panel.history.iter_mut().find(|entry| {
                    entry.account_id == event.account_id
                        && entry.op == event.op
                        && event.retry_sources.contains(&entry.batch_id)
                })
            {
                let fixed = event.retry_successes.min(entry.counts.failed);
                entry.counts.failed -= fixed;
                entry.counts.completed += fixed;
            }
        }
        self.transfers = self.engine.take_snapshot();
        self.transfer_panel.update(&self.transfers);
        self.sync_status(cx);
        for summary in &events {
            self.notify_settlement(summary, cx);
        }
        if !events.is_empty() {
            self.write_history(HistoryChange::Save(events), cx);
        }
        if self.quit_prompt_open {
            self.refresh_quit_prompt(cx);
        }
        if self.transfer_panel.restore_error.is_none()
            && (self.engine.take_source_cleanup_due() || restored_queue)
        {
            self.schedule_screenshot_cleanup(cx);
        }
        cx.notify();
    }

    pub(super) fn remove_account_transfers(&mut self, account_id: &str) {
        let mut ids = self.engine.remove_account(account_id);
        self.transfer_panel.history.retain(|entry| {
            if entry.account_id != account_id {
                return true;
            }
            ids.push(entry.batch_id.clone());
            false
        });
        object_storage_macos::notifications::remove(&ids);
        self.transfers
            .retain(|t| transfer_account_id(t) != account_id);
        self.transfer_panel.update(&self.transfers);
    }

    fn clear_successes(&mut self, cx: &mut Context<Self>) {
        self.transfer_panel.more = false;
        self.consume_transfers(cx);
        let cutoff = chrono::Utc::now().timestamp_millis();
        let ids: Vec<_> = self
            .transfer_panel
            .groups
            .iter()
            .filter(|g| g.success_only())
            .map(|g| g.id.clone())
            .collect();
        self.engine.clear_completed();
        self.transfer_panel
            .history
            .retain(|entry| entry.counts.completed != entry.counts.total());
        self.write_history(HistoryChange::ClearThrough(cutoff), cx);
        object_storage_macos::notifications::remove(&ids);
        self.consume_transfers(cx);
    }

    fn clear_ended(&mut self, only: Option<&str>, cx: &mut Context<Self>) {
        self.transfer_panel.more = false;
        if self.transfer_panel.restoring
            || self.transfer_panel.restore_error.is_some()
            || self.exit_busy
        {
            self.transfer_error("请先完成队列恢复或保存，再清除记录。".into());
            cx.notify();
            return;
        }
        self.consume_transfers(cx);
        let selected: Vec<_> = self
            .transfer_panel
            .groups
            .iter()
            .filter(|g| g.active.is_empty() && only.is_none_or(|id| id == g.id))
            .map(|g| g.id.clone())
            .collect();
        match self.engine.clear_ended_batches(&selected) {
            Err(error) => self.transfer_error(error),
            Ok(ids) if ids.is_empty() => {
                self.transfer_panel.message = Some("没有可以清除的已结束记录。".into());
            }
            Ok(ids) => {
                self.transfer_panel
                    .history
                    .retain(|entry| ids.binary_search(&entry.batch_id).is_err());
                self.transfer_panel
                    .expanded
                    .retain(|id| ids.binary_search(id).is_err());
                if !cfg!(test) {
                    object_storage_macos::notifications::remove(&ids);
                }
                self.write_history(HistoryChange::ClearBatches(ids), cx);
            }
        }
        self.consume_transfers(cx);
    }

    fn confirm_resubmit_upload(
        &mut self,
        task: TransferTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let TransferKind::Upload {
            source,
            bucket,
            key,
            ..
        } = task.kind
        else {
            return;
        };
        let id = task.id;
        let path = source.clone();
        cx.spawn_in(window, async move |this, cx| {
            let metadata = cx
                .background_executor()
                .spawn(async move { std::fs::symlink_metadata(path) })
                .await;
            let sheet = this.update_in(cx, |view, w, cx| {
                if !view.transfers_expanded
                    || view.pending_prompt.is_some()
                    || view.exit_busy
                    || !view
                        .transfers
                        .iter()
                        .any(|t| t.id == id && model::may_resubmit(&view.services, t))
                {
                    return None;
                }
                let metadata = match metadata {
                    Ok(meta) if meta.is_file() => meta,
                    Ok(_) => {
                        view.transfer_error("原路径已不是普通文件，请重新选择上传文件。".into());
                        cx.notify();
                        return None;
                    }
                    Err(error) => {
                        view.transfer_error(format!("无法读取当前源文件，请核对后重试：{error}"));
                        cx.notify();
                        return None;
                    }
                };
                if upload::upload_exceeds_cap(metadata.len(), view.settings.max_upload_size_mb) {
                    view.transfer_error("当前文件超过上传大小上限，请先检查传输设置。".into());
                    cx.notify();
                    return None;
                }
                view.dismiss_transfers(w, cx);
                let rx = view.prompt_sheet(
                    w,
                    cx,
                    "resubmit-upload",
                    PromptTone::Warning,
                    Icon::new(IconName::TriangleAlert),
                    "重新上传当前文件？",
                    "源文件可能已更改。确认后将重新检查文件和原上传目标，不会覆盖同名对象。",
                    Some(PromptNote::new(
                        PromptNoteTone::Neutral,
                        format!(
                            "文件：{}（{}）\n目标：{bucket}/{key}",
                            source.display(),
                            format_size(metadata.len())
                        ),
                    )),
                    vec![
                        PromptButtonSpec::new("取消", PromptButtonStyle::Outline),
                        PromptButtonSpec::new("重新上传", PromptButtonStyle::Primary),
                    ],
                    0,
                );
                Some((rx, metadata))
            });
            let (rx, metadata) = match sheet {
                Ok(Some(pair)) => pair,
                Ok(None) => return,
                Err(error) => {
                    eprintln!("[传输] 无法打开重新上传确认：{error}");
                    return;
                }
            };
            let confirmed = rx.await == Ok(1);
            if let Err(error) = this.update_in(cx, |view, w, cx| {
                if confirmed {
                    let accepted = view.engine.resubmit_upload(id, &metadata);
                    view.show_retry_result(accepted, cx);
                }
                if !view.any_overlay_open() {
                    view.open_transfers(w, cx);
                }
            }) {
                eprintln!("[传输] 无法处理重新上传确认：{error}");
            }
        })
        .detach();
    }

    fn retry_transfers(&mut self, ids: &[TransferId], cx: &mut Context<Self>) {
        let result = self.engine.retry_failed(ids);
        self.show_retry_result(result, cx);
    }

    fn show_retry_result(
        &mut self,
        result: Result<Vec<TransferId>, String>,
        cx: &mut Context<Self>,
    ) {
        let accepted = match result {
            Ok(accepted) => accepted,
            Err(error) => {
                self.transfer_error(error);
                cx.notify();
                return;
            }
        };
        self.transfer_panel.message = if accepted.is_empty() {
            Some("这些任务的状态已改变，没有可以重试的任务。".into())
        } else {
            self.transfer_panel.problems_only = false;
            None
        };
        self.consume_transfers(cx);
    }

    pub(super) fn toggle_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transfers_expanded {
            self.dismiss_transfers(window, cx);
        } else if !self.any_overlay_open() {
            self.open_transfers(window, cx);
        }
    }

    fn open_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open_menu().is_some() {
            self.close_all_menus(window, cx);
        }
        if !self.transfers_expanded {
            self.transfer_panel.previous = window.focused(cx);
        }
        self.transfers_expanded = true;
        self.transfer_panel.needs_focus = true;
        self.transfer_panel.more = false;
        let cutoff = chrono::Utc::now().timestamp_millis() - 86_400_000;
        let history = &mut self.transfer_panel.history;
        let n = history.len();
        history.retain(|entry| entry.finished_at_millis >= cutoff);
        if n != history.len() {
            self.transfer_panel.update(&self.transfers);
        }
        if self.transfer_panel.problems_only && self.transfer_panel.rows.is_empty() {
            self.transfer_panel.problems_only = false;
            self.transfer_panel.rebuild(&self.transfers, true);
        }
        cx.notify();
    }

    pub(super) fn dismiss_transfers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.transfers_expanded = false;
        self.transfer_panel.menu_focus = None;
        self.transfer_panel.needs_focus = false;
        self.transfer_panel.more = false;
        self.transfer_panel.upload_menu = None;
        if let Some(previous) = self.transfer_panel.previous.take() {
            window.focus(&previous, cx);
        } else {
            self.restore_workspace_focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn follow_pending_notification(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blocked =
            self.transfer_panel.restoring || (!self.transfers_expanded && self.any_overlay_open());
        if self
            .transfer_panel
            .status
            .take_open_request(window.is_window_active() && window.is_visible(), blocked)
            && !self.transfers_expanded
        {
            self.open_transfers(window, cx);
        }
        if self.transfer_panel.pending_target.is_none()
            || self.transfer_panel.restoring
            || self.pending_prompt.is_some()
            || self.palette.is_some()
            || (!self.transfers_expanded && self.any_overlay_open())
        {
            return;
        }
        let Some(id) = self.transfer_panel.pending_target.take() else {
            return;
        };
        self.open_transfers(window, cx);
        self.transfer_panel.locate(&id, &self.transfers);
    }
}
#[cfg(test)]
pub(in crate::workspace) mod tests;
