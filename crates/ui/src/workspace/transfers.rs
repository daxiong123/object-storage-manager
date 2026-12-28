//! 传输生命周期和事件订阅。读取快照、消费完成事件及写入历史都在渲染之外。
mod model;
mod notifications;
mod panel;

use super::*;
pub(super) use model::TransferPanelState;
use object_storage_transfer::{BatchCounts, BatchSummary, RetryStatus, TransferId};

pub(super) fn transfer_account_id(task: &TransferTask) -> &str {
    task.kind.account_id()
}

enum HistoryChange {
    Save(Vec<BatchSummary>),
    ClearThrough(i64),
}

impl WorkspaceView {
    pub(super) fn restore_persisted_transfers(&mut self, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let engine = self.engine.clone();
        self.transfer_panel.restoring = true;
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
                this.consume_transfers(cx);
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
                cx.notify();
            }) {
                eprintln!("[传输] 恢复结果未送达：{error}");
            }
        })
        .detach();
    }

    pub(super) fn transfer_error(&mut self, message: String) {
        eprintln!("[传输] {message}");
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
        // 除 watch 外，退出、面板操作等也会主动消费。恢复回调在装载摘要后统一处理。
        if self.transfer_panel.restoring {
            return;
        }
        let saves = self.engine.drain_terminal_saves();
        if !saves.is_empty() {
            self.observe_preview_saves(&saves, cx);
        }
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
        for summary in &events {
            self.notify_settlement(summary, cx);
        }
        if !events.is_empty() {
            self.write_history(HistoryChange::Save(events), cx);
        }
        if self.quit_prompt_open {
            self.refresh_quit_prompt(cx);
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

    fn retry_transfers(&mut self, ids: &[TransferId], cx: &mut Context<Self>) {
        let accepted = match self.engine.retry_failed(ids) {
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
mod tests;
