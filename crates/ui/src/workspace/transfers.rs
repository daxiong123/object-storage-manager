//! 传输面板与队列：持久化恢复、watch 订阅、任务条目渲染（design.md §3.11）。
//!
//! 关键修复：**每条任务是一个条目容器**，只在整条任务底部画 1px 分割线；
//! 失败原因与主行同属该容器（整块 `danger 3%` 极淡底、无行内分割线、无负 margin），
//! 左对齐文件名以 `2px danger_border` 竖线引导，完整换行不截断。

use gpui::Hsla;

use super::*;

/// 任务归属账号（删除账号时按它清掉该账号的全部传输任务）。
pub(super) fn transfer_account_id(task: &TransferTask) -> &str {
    match &task.kind {
        TransferKind::Download { account_id, .. } | TransferKind::Upload { account_id, .. } => {
            account_id
        }
    }
}

/// 活动任务 → 持久化行。
pub(super) fn persistable_from_snapshot(
    tasks: &[TransferTask],
    region_of: impl Fn(&str, &str) -> Option<String>,
) -> Vec<PersistedTransfer> {
    tasks
        .iter()
        .filter(|t| t.state.is_active())
        .map(|t| {
            let (kind, account_id, bucket, key, local) = match &t.kind {
                TransferKind::Download {
                    account_id,
                    bucket,
                    key,
                    dest,
                } => (
                    "download",
                    account_id.clone(),
                    bucket.clone(),
                    key.clone(),
                    dest.clone(),
                ),
                TransferKind::Upload {
                    account_id,
                    bucket,
                    key,
                    source,
                } => (
                    "upload",
                    account_id.clone(),
                    bucket.clone(),
                    key.clone(),
                    source.clone(),
                ),
            };
            let region = region_of(&account_id, &bucket);
            let state = if t.state == TransferState::Paused {
                "paused"
            } else {
                "queued"
            };
            PersistedTransfer {
                kind: kind.into(),
                account_id,
                bucket,
                object_key: key,
                dest: local.to_string_lossy().into_owned(),
                display_name: t.display_name.clone(),
                state: state.into(),
                region,
                enqueued_at_millis: t.enqueued_at_millis as i64,
            }
        })
        .collect()
}

/// 任务对应的对象 key（文件类型图标判据）。
fn transfer_object_key(task: &TransferTask) -> &str {
    match &task.kind {
        TransferKind::Upload { key, .. } | TransferKind::Download { key, .. } => key,
    }
}

/// 把错误文案拆成（正文, RequestId 尾段）。RequestId 用等宽字体单独呈现。
fn split_request_id(error: &str) -> (String, Option<String>) {
    if let Some(index) = error.find("RequestId") {
        let (head, tail) = error.split_at(index);
        (head.trim_end().to_string(), Some(tail.to_string()))
    } else {
        (error.to_string(), None)
    }
}

/// 状态圆点颜色（6px）：进行中 accent / 完成 success / 失败 danger / 等待 warning。
fn transfer_state_color(state: TransferState, c: crate::theme::AppColors) -> Hsla {
    match state {
        TransferState::Failed => c.danger,
        TransferState::Completed => c.success,
        TransferState::Waiting | TransferState::Paused => c.warning,
        TransferState::Queued | TransferState::Running => c.accent,
        TransferState::Cancelled => c.faint_foreground,
    }
}

impl WorkspaceView {
    pub(super) fn restore_persisted_transfers(&mut self, cx: &mut Context<Self>) {
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let taken = {
                let services = Arc::clone(&services);
                cx.background_executor()
                    .spawn(async move { services.take_transfers() })
                    .await
            };
            this.update(cx, |this, cx| {
                match taken {
                    Ok(items) if !items.is_empty() => {
                        for item in items {
                            if let Some(region) = &item.region {
                                services.remember_bucket_region(
                                    &item.account_id,
                                    &item.bucket,
                                    region,
                                );
                            }
                            let local = PathBuf::from(item.dest);
                            let id = if item.kind == "upload" {
                                this.engine.enqueue_upload(
                                    item.account_id,
                                    item.bucket,
                                    item.object_key,
                                    local,
                                    item.display_name,
                                )
                            } else {
                                this.engine.enqueue_download(
                                    item.account_id,
                                    item.bucket,
                                    item.object_key,
                                    local,
                                    item.display_name,
                                )
                            };
                            if item.state == "paused" {
                                this.engine.pause(id);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: format!("读取已保存的传输队列失败：{e}"),
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn subscribe_transfers(engine: Arc<TransferEngine>, cx: &mut Context<Self>) {
        let mut changes = engine.subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                if changes.changed().await.is_err() {
                    break;
                }
                let snapshot = engine.snapshot();
                let alive = this
                    .update(cx, |this, cx| {
                        this.transfers = snapshot;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        })
        .detach();
    }

    /// 传输抽屉（钉在 44px 顶栏下方）：汇总条 36px + 展开态任务列表 + 可选底栏。
    pub(super) fn render_transfer_panel(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let transfers = &self.transfers;
        if transfers.is_empty() {
            return div().into_any_element();
        }
        let c = crate::theme::app_colors(theme.mode);
        let active: Vec<&TransferTask> = transfers.iter().filter(|t| t.state.is_active()).collect();
        let finished: Vec<&TransferTask> =
            transfers.iter().filter(|t| t.state.is_finished()).collect();
        let total_count = transfers.len();
        let active_count = active.len();
        let total_done: u64 = transfers.iter().map(|t| t.bytes_done).sum();
        let total_size: u64 = transfers.iter().filter_map(|t| t.bytes_total).sum();
        let overall_pct = if total_size > 0 {
            (total_done as f32 / total_size as f32 * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let has_active = !active.is_empty();
        let summary_text = if active_count > 0 {
            format!("{active_count} 个传输中")
        } else {
            format!("{total_count} 个已完成")
        };

        let summary = h_flex()
            .id("transfer-summary")
            .w_full()
            .h(px(36.))
            .px(px(14.))
            .gap(px(10.))
            .items_center()
            .bg(c.surface_subtle)
            .border_b_1()
            .border_color(c.border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.transfers_expanded = !this.transfers_expanded;
                cx.notify();
            }))
            .when(has_active, |row| {
                row.child(Spinner::new().with_size(Size::XSmall))
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .whitespace_nowrap()
                    .text_size(tokens::label())
                    .text_color(c.foreground)
                    .child(summary_text)
                    .when(active_count > 0, |row| {
                        row.child(
                            div()
                                .text_color(c.muted_foreground)
                                .child(format!("· 共 {total_count} 项")),
                        )
                    }),
            )
            .child(
                div()
                    .w(px(96.))
                    .h(px(4.))
                    .rounded(px(3.))
                    .bg(c.border_strong)
                    .overflow_hidden()
                    .flex_shrink_0()
                    .child(
                        div()
                            .h_full()
                            .rounded(px(3.))
                            .bg(c.accent)
                            .w(px(96. * overall_pct / 100.)),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(tokens::label())
                    .text_color(c.muted_foreground)
                    .child(if total_size > 0 {
                        format!("{} / {}", format_size(total_done), format_size(total_size))
                    } else {
                        format_size(total_done)
                    }),
            )
            .child(div().flex_1())
            .child(
                Icon::new(if self.transfers_expanded {
                    IconName::ChevronUp
                } else {
                    IconName::ChevronDown
                })
                .flex_shrink_0()
                .text_size(tokens::text(14.))
                .text_color(c.muted_foreground),
            );

        let mut panel = v_flex()
            .w_full()
            .flex_shrink_0()
            .bg(c.background)
            .border_b_1()
            .border_color(c.border_strong)
            .child(summary);

        if self.transfers_expanded {
            let mut list = v_flex()
                .w_full()
                .max_h(tokens::text(320.))
                .overflow_y_scrollbar();
            let last = transfers.len().saturating_sub(1);
            for (ix, task) in transfers.iter().enumerate() {
                list = list.child(self.transfer_task_row(task.clone(), ix == last, theme, cx));
            }
            panel = panel.child(list);
            if !finished.is_empty() {
                panel = panel.child(
                    h_flex()
                        .w_full()
                        .justify_end()
                        .px(px(14.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(c.border)
                        .bg(c.surface_subtle)
                        .child(
                            ui::btn_ghost_sm(cx, "transfers-clear-finished", "清除已完成")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.engine.clear_finished();
                                    this.transfers = this.engine.snapshot();
                                    cx.notify();
                                })),
                        ),
                );
            }
        }

        panel.into_any_element()
    }

    /// 单条任务（`.tp-entry`）：主行 + 同容器内失败原因；只在整条任务底部画分隔线。
    pub(super) fn transfer_task_row(
        &self,
        task: TransferTask,
        is_last: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let pct = match task.bytes_total {
            Some(total) if total > 0 => {
                (task.bytes_done as f32 / total as f32 * 100.0).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };
        let bytes_label = match task.bytes_total {
            Some(total) => format!("{} / {}", format_size(task.bytes_done), format_size(total)),
            None => format_size(task.bytes_done),
        };
        let state_color = transfer_state_color(task.state, c);
        let key = transfer_object_key(&task);
        let is_error = task.state == TransferState::Failed;

        // 进度条着色：进行中 accent / 完成 success / 失败柔和 danger 短条 / 等待 warning。
        let (bar_track, bar_fill) = match task.state {
            TransferState::Completed => (c.border_strong, c.success),
            TransferState::Failed => (c.danger_soft, c.danger.opacity(0.55)),
            TransferState::Waiting | TransferState::Paused => (c.border_strong, c.warning),
            _ => (c.border_strong, c.accent),
        };
        let fill_pct = if is_error { pct.max(20.0) } else { pct };

        let mut block = v_flex()
            .id(("transfer-row", task.id.0))
            .w_full()
            .when(!is_last, |block| block.border_b_1().border_color(c.border))
            .bg(if is_error {
                c.danger.opacity(0.03)
            } else {
                c.background
            });

        let row = h_flex()
            .w_full()
            .px(px(14.))
            .when(is_error, |row| row.pb(px(5.)).pt(px(8.)))
            .when(!is_error, |row| row.py(px(8.)))
            .gap(px(14.))
            .items_center()
            .text_size(tokens::text(12.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        crate::file_type::file_type_icon(key, theme.mode)
                            .flex_shrink_0()
                            .text_size(tokens::text(14.)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(c.foreground)
                            .child(task.display_name.clone()),
                    ),
            )
            .child(
                div()
                    .w(px(76.))
                    .flex_shrink_0()
                    .h(px(4.))
                    .rounded(px(3.))
                    .bg(bar_track)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .rounded(px(3.))
                            .bg(bar_fill)
                            .w(px(76. * fill_pct / 100.)),
                    ),
            )
            .child(
                div()
                    .w(px(104.))
                    .flex_shrink_0()
                    .truncate()
                    .text_align(gpui::TextAlign::Right)
                    .text_color(c.muted_foreground)
                    .text_size(tokens::text(11.))
                    .child(bytes_label),
            )
            .child(
                h_flex()
                    .w(px(74.))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(6.))
                    .text_size(tokens::text(12.))
                    .text_color(if is_error || task.state == TransferState::Completed {
                        state_color
                    } else {
                        c.muted_foreground
                    })
                    .child(ui::status_dot(state_color))
                    .child(div().whitespace_nowrap().child(task.state.label())),
            )
            .child(
                div()
                    .w(px(52.))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .child(match task.state {
                        TransferState::Queued
                        | TransferState::Running
                        | TransferState::Waiting
                        | TransferState::Paused => {
                            ui::btn_ghost_sm(cx, ("transfer-cancel", task.id.0), "取消")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.engine.cancel(task.id);
                                    this.transfers = this.engine.snapshot();
                                    cx.notify();
                                }))
                                .into_any_element()
                        }
                        TransferState::Failed => {
                            ui::btn_secondary_sm(cx, ("transfer-resume", task.id.0), "重试")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.engine.resume(task.id);
                                    this.transfers = this.engine.snapshot();
                                    cx.notify();
                                }))
                                .into_any_element()
                        }
                        TransferState::Completed | TransferState::Cancelled => {
                            div().into_any_element()
                        }
                    }),
            );

        block = block.child(row);
        if let Some(error) = &task.error {
            let (head, request_id) = split_request_id(error);
            let mut err_box = v_flex().w_full().pl(px(36.)).pr(px(14.)).pb(px(10.));
            let mut line = v_flex()
                .flex_1()
                .min_w_0()
                .pl(px(9.))
                .py(px(2.))
                .border_l_2()
                .border_color(c.danger_border)
                .gap(px(2.))
                .text_size(tokens::label())
                .text_color(c.danger);
            if !head.is_empty() {
                line = line.child(div().min_w_0().child(head));
            }
            if let Some(tail) = request_id {
                line = line.child(
                    div()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(tokens::caption())
                        .opacity(0.88)
                        .child(tail),
                );
            }
            err_box = err_box.child(line);
            block = block.child(err_box);
        }

        block
    }
}

#[cfg(test)]
mod tests {
    use object_storage_transfer::TransferId;

    use super::*;

    fn task(id: u64, key: &str, state: TransferState, bytes_total: Option<u64>) -> TransferTask {
        TransferTask {
            id: TransferId(id),
            kind: TransferKind::Download {
                account_id: "a".into(),
                bucket: "b".into(),
                key: key.into(),
                dest: PathBuf::from("/tmp/x"),
            },
            display_name: display_name(key).to_string(),
            state,
            error: None,
            enqueued_at_millis: 0,
            finished_at_millis: None,
            bytes_done: 10,
            bytes_total,
        }
    }

    #[test]
    fn summary_counts_active_tasks_and_known_bytes() {
        let tasks = [
            task(1, "a/photo.jpg", TransferState::Running, Some(20)),
            task(2, "b/doc.pdf", TransferState::Paused, None),
            task(3, "c/x.txt", TransferState::Failed, Some(30)),
            task(4, "d/y.zip", TransferState::Completed, Some(50)),
            task(5, "e/z.bin", TransferState::Cancelled, Some(50)),
        ];
        let active = tasks.iter().filter(|t| t.state.is_active()).count();
        let finished = tasks.iter().filter(|t| t.state.is_finished()).count();
        assert_eq!((active, finished), (2, 3));
        let total_done: u64 = tasks.iter().map(|t| t.bytes_done).sum();
        let total_size: u64 = tasks.iter().filter_map(|t| t.bytes_total).sum();
        assert_eq!(total_done, 50);
        assert_eq!(total_size, 150);
    }

    #[test]
    fn file_icon_kind_follows_the_transferred_key() {
        use crate::file_type::{FileIconKind, file_icon_kind};

        let download = task(1, "dir/photo.JPG", TransferState::Running, Some(1));
        let upload = TransferTask {
            kind: TransferKind::Upload {
                account_id: "a".into(),
                bucket: "b".into(),
                key: "docs/report.md".into(),
                source: PathBuf::from("/tmp/report.md"),
            },
            ..task(2, "", TransferState::Running, Some(1))
        };
        assert_eq!(
            file_icon_kind(transfer_object_key(&download)),
            FileIconKind::Image
        );
        assert_eq!(
            file_icon_kind(transfer_object_key(&upload)),
            FileIconKind::Text
        );
        assert_eq!(transfer_account_id(&upload), "a");
    }

    #[test]
    fn request_id_is_split_for_monospace_rendering() {
        let (head, tail) = split_request_id("上传失败：403 AccessDenied RequestId=abc123");
        assert_eq!(head, "上传失败：403 AccessDenied");
        assert_eq!(tail.as_deref(), Some("RequestId=abc123"));
        assert_eq!(split_request_id("普通错误"), ("普通错误".into(), None));
    }

    #[test]
    fn failed_tasks_are_rendered_in_a_single_container() {
        // 结构约束：失败原因必须是主行的兄弟节点（同一 block），且错误块在主行之后、
        // 不在主行内部；主行不画底部分割线（只有整条任务底部画）。
        let source = include_str!("transfers.rs");
        let block_fn = source
            .split("pub(super) fn transfer_task_row")
            .nth(1)
            .and_then(|tail| tail.split("#[cfg(test)]").next())
            .expect("找不到 transfer_task_row");
        assert!(
            block_fn.contains(".when(!is_last, |block|"),
            "只在整条任务底部画 1px 分隔线"
        );
        assert!(
            block_fn.find("block = block.child(row)").unwrap()
                < block_fn.find("if let Some(error) = &task.error").unwrap(),
            "失败原因紧跟主行之后、位于同一 block 内"
        );
    }
}
