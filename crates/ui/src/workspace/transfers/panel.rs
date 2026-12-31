//! 右上角传输浮层。列表使用可变行高，失败说明与 RequestId 不截断。
use super::*;
use crate::theme::AppColors;
use gpui::{FontWeight, Hsla, ListSizingBehavior};
use model::{Group, Row, may_retry, problem};

fn direction(op: TransferOp) -> &'static str {
    match op {
        TransferOp::Download => "下载",
        TransferOp::Upload => "上传",
    }
}

fn counts_text(counts: BatchCounts, active: usize) -> String {
    [
        ("进行中", active),
        ("成功", counts.completed),
        ("失败", counts.failed),
        ("跳过", counts.skipped),
        ("取消", counts.cancelled),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(label, n)| format!("{label} {n}"))
    .collect::<Vec<_>>()
    .join(" · ")
}

fn split_request_id(error: &str) -> (&str, Option<&str>) {
    if let Some(index) = error.find("RequestId") {
        let (head, tail) = error.split_at(index);
        (head.trim_end(), Some(tail))
    } else {
        (error, None)
    }
}

fn state_color(state: TransferState, c: AppColors) -> Hsla {
    match state {
        TransferState::Failed => c.danger,
        TransferState::Completed => c.success,
        TransferState::Waiting | TransferState::Paused | TransferState::Skipped => c.warning,
        TransferState::Queued | TransferState::Running => c.accent,
        TransferState::Cancelled => c.muted_foreground,
    }
}

fn byte_progress(done: u64, total: u64) -> String {
    format!(
        "{} / {} · {:.0}%",
        format_size(done),
        format_size(total),
        100. * done.min(total) as f64 / total as f64
    )
}

fn task_size(task: &TransferTask) -> Option<String> {
    match task.state {
        state if state.is_active() && task.bytes_total.is_some_and(|n| n > 0) => {
            let total = task.bytes_total.expect("已知大小");
            Some(byte_progress(task.bytes_done, total))
        }
        TransferState::Completed => Some(format_size(task.bytes_done)),
        _ => task
            .bytes_total
            .map(format_size)
            .or_else(|| (task.bytes_done > 0).then(|| format_size(task.bytes_done))),
    }
}

fn restart_hint(task: &TransferTask) -> Option<String> {
    let previous = task.interrupted?;
    let op = direction(task.kind.op());
    match task.state {
        TransferState::Running if !task.committing => {
            let last = match previous.total {
                Some(total) if total > 0 => byte_progress(previous.done, total),
                _ => format_size(previous.done),
            };
            Some(format!("本次从头{op} · 上次中断于 {last}"))
        }
        TransferState::Paused | TransferState::Waiting | TransferState::Queued => {
            Some(format!("继续时将从头{op}"))
        }
        _ => None,
    }
}

fn op_icon(op: TransferOp) -> Icon {
    match op {
        TransferOp::Download => ui::download_icon(),
        TransferOp::Upload => ui::upload_icon(),
    }
}

impl WorkspaceView {
    pub(in crate::workspace) fn render_transfer_panel(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let panel = &mut self.transfer_panel;
        if panel.more && panel.menu_focus.is_none() {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            panel.menu_focus = Some(focus);
            panel.needs_focus = false;
        } else if !panel.more && (panel.menu_focus.take().is_some() || panel.needs_focus) {
            panel.needs_focus = false;
            window.focus(&panel.focus, cx);
        }
        if !panel.unread.is_empty()
            && panel.foreground
            && !panel.more
            && self.pending_prompt.is_none()
            && self.palette.is_none()
        {
            let view = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if window.is_window_active()
                        && window.is_visible()
                        && this.transfers_expanded
                        && this.pending_prompt.is_none()
                        && this.palette.is_none()
                        && !this.transfer_panel.more
                        && this.transfer_panel.read_visible(&this.transfers)
                    {
                        this.sync_status(cx);
                        cx.notify();
                    }
                });
            });
        }
        let viewport = window.viewport_size();
        let width = tokens::layout(424.).min(viewport.width - px(24.));
        let height = px(492.).min(viewport.height - px(66.));
        let panel = &self.transfer_panel;
        let problems = panel.problems_only;
        let header = h_flex()
            .w_full()
            .h(px(46.))
            .flex_shrink_0()
            .items_center()
            .pl(tokens::pad_list_x())
            .pr(tokens::pad_ctrl())
            .gap(tokens::gap_compact())
            .border_b_1()
            .border_color(c.border)
            .child(
                div()
                    .flex_1()
                    .text_size(tokens::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .map(|el| {
                        let text = "传输";
                        #[cfg(test)]
                        let el = crate::workspace::test_ui::observe(el, text);
                        el.child(text)
                    }),
            )
            .child(
                h_flex()
                    .rounded(tokens::radius())
                    .bg(c.surface_inset)
                    .p(tokens::pad_slot())
                    .gap(tokens::gap_micro())
                    .children([(false, "全部"), (true, "需处理")].into_iter().map(
                        |(flag, label)| {
                            div()
                                .rounded(tokens::radius_nested(px(2.)))
                                .when(problems == flag, |el| el.bg(c.popover).shadow_sm())
                                .child(
                                    ui::btn_ghost_sm(
                                        cx,
                                        ("transfer-filter", usize::from(flag)),
                                        label,
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.transfer_panel.problems_only = flag;
                                            this.transfer_panel.rebuild(&this.transfers, true);
                                            cx.notify();
                                        },
                                    )),
                                )
                        },
                    )),
            )
            .child(
                ui::btn_ghost_sm(cx, "transfer-more", "⋯")
                    .accessibility_label("更多传输操作")
                    .aria_expanded(panel.more)
                    .tooltip("更多传输操作")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.transfer_panel.more = !this.transfer_panel.more;
                        cx.notify();
                    })),
            )
            .child(
                ui::icon_button_sm("transfer-close", Icon::new(IconName::Close), "关闭传输面板")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.dismiss_transfers(window, cx)),
                    ),
            );
        let mut card = v_flex()
            .debug_selector(|| "transfer-card".into())
            .absolute()
            .top(px(48.))
            .right(px(12.))
            .w(width)
            .max_h(height)
            .min_h_0()
            .bg(c.popover)
            .rounded(tokens::radius_lg())
            .shadow(crate::theme::pop_shadow(theme.mode))
            .border_1()
            .border_color(c.border)
            .overflow_hidden()
            .occlude()
            .text_size(tokens::text(12.))
            .text_color(c.foreground)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(header);
        if panel.activity.active > 0
            || self.settings.upload_limit_kib > 0
            || self.settings.download_limit_kib > 0
        {
            let [up, down] = panel.rate_text(&self.transfers, std::time::Instant::now());
            let line = |label: String, kib: u32| {
                let limit = if kib == 0 {
                    "不限速".to_owned()
                } else if kib.is_multiple_of(1024) {
                    format!("上限 {} MiB/s", kib / 1024)
                } else {
                    format!("上限 {kib} KiB/s")
                };
                h_flex()
                    .gap(tokens::gap_compact())
                    .w_full()
                    .items_center()
                    .child(div().min_w_0().flex_1().child(label))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(c.muted_foreground)
                            .child(limit),
                    )
            };
            card = card.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .flex_shrink_0()
                    .px(tokens::pad_list_x())
                    .py(tokens::pad_ctrl_sm())
                    .gap(tokens::gap_item())
                    .bg(c.surface_inset)
                    .border_b_1()
                    .border_color(c.border)
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .text_size(tokens::text(11.))
                            .gap(tokens::gap_micro())
                            .child(line(up, self.settings.upload_limit_kib))
                            .child(line(down, self.settings.download_limit_kib)),
                    )
                    .child(
                        ui::btn_ghost_sm(cx, "transfer-bandwidth", "限速…")
                            .accessibility_label("设置上传与下载总限速")
                            .on_click(
                                cx.listener(|this, _, w, cx| this.open_bandwidth_settings(w, cx)),
                            ),
                    ),
            );
        }
        if let Some(message) = panel
            .restore_error
            .clone()
            .or_else(|| panel.message.clone())
        {
            card = card.child(
                h_flex()
                    .flex_shrink_0()
                    .w_full()
                    .gap(tokens::gap_item())
                    .px(tokens::pad_list_x())
                    .py(tokens::pad_ctrl_sm())
                    .bg(c.warning_soft)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(c.warning)
                            .child(message),
                    )
                    .when(panel.restore_error.is_some(), |el| {
                        el.child(
                            ui::btn_secondary_sm(cx, "restore-retry", "重试")
                                .disabled(panel.restoring)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.restore_persisted_transfers(cx)
                                })),
                        )
                    })
                    .when(panel.restore_error.is_none(), |el| {
                        el.child(
                            ui::icon_button_sm(
                                "dismiss-transfer-message",
                                Icon::new(IconName::Close),
                                "关闭提示",
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.transfer_panel.message = None;
                                cx.notify();
                            })),
                        )
                    }),
            );
        }
        if panel.notice.offer
            && !self.settings.notification_offer_dismissed
            && self.settings_modal.is_none()
            && !self.settings_window.opening
        {
            card = card.child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px(tokens::pad_list_x())
                    .py(tokens::pad_ctrl_sm())
                    .gap(tokens::gap_tight())
                    .bg(c.surface_subtle)
                    .child(div().flex_1().child("离开窗口后提醒我"))
                    .child(
                        ui::btn_ghost_sm(cx, "skip-notice", "不用了")
                            .disabled(panel.notice.saving)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.answer_notice_offer(false, cx)),
                            ),
                    )
                    .child(
                        ui::btn_secondary_sm(cx, "enable-notice", "开启通知")
                            .disabled(panel.notice.saving)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.answer_notice_offer(true, cx)),
                            ),
                    ),
            );
        } else if self.show_permission_link() {
            card = card.child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .px(tokens::pad_list_x())
                    .py(tokens::pad_ctrl_sm())
                    .gap(tokens::gap_item())
                    .bg(c.warning_soft)
                    .child(
                        div()
                            .flex_1()
                            .text_color(c.warning)
                            .child("macOS 已阻止通知"),
                    )
                    .child(
                        ui::btn_ghost_sm(cx, "notification-settings", "打开系统设置…").on_click(
                            |_, _, cx| {
                                cx.open_url(object_storage_macos::notifications::SETTINGS_URL)
                            },
                        ),
                    ),
            );
        }
        if panel.rows.is_empty() {
            let label = if panel.restoring {
                "正在恢复传输…"
            } else if problems {
                "没有需要处理的传输"
            } else {
                "暂无传输"
            };
            card = card.child(
                v_flex()
                    .w_full()
                    .py(tokens::pad_stage())
                    .items_center()
                    .gap(tokens::gap_item())
                    .text_color(c.muted_foreground)
                    .child(ui::transfer_icon().size(tokens::text(20.)))
                    .child(label),
            );
        } else {
            card = card.child(
                gpui::list(
                    panel.list.clone(),
                    cx.processor(|this, ix, _, cx| {
                        let theme = cx.theme().clone();
                        let last = ix + 1 == this.transfer_panel.rows.len();
                        match this.transfer_panel.rows[ix] {
                            Row::Summary(group) => {
                                this.batch_row(group, last, &theme, cx).into_any_element()
                            }
                            Row::Task { index, nested } => this
                                .transfer_task_row(&this.transfers[index], nested, last, &theme, cx)
                                .into_any_element(),
                        }
                    }),
                )
                .with_sizing_behavior(ListSizingBehavior::Infer)
                .w_full()
                .min_h_0()
                .max_h(height - px(48.)),
            );
        }
        let mut layer = div()
            .absolute()
            .inset_0()
            .occlude()
            .tab_group()
            .focus_trap("activity-popover", &panel.focus)
            .key_context("ActivityPanel")
            .on_action(cx.listener(|this, _: &UnifiedDismiss, window, cx| {
                if this.transfer_panel.more {
                    this.transfer_panel.more = false;
                    cx.notify();
                } else if this.transfer_panel.upload_menu.take().is_some() {
                    cx.notify();
                } else {
                    this.dismiss_transfers(window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_transfers(window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.dismiss_transfers(window, cx);
                }),
            )
            .child(card);
        if let Some(focus) = panel.menu_focus.as_ref() {
            let can_clear = panel.groups.iter().any(Group::has_success);
            let can_clear_ended = !panel.restoring
                && panel.restore_error.is_none()
                && !self.exit_busy
                && panel.groups.iter().any(|group| group.active.is_empty());
            let menu = ui::menu::popup_with_width(theme, px(152.))
                .absolute()
                .right(px(54.))
                .top(px(88.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    ui::btn_ghost_sm(cx, "pause-all", "暂停全部")
                        .w_full()
                        .justify_start()
                        .disabled(panel.activity.pausable == 0)
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.handle_pause_all_transfers(&PauseAllTransfers, w, cx)
                        })),
                )
                .child(
                    ui::btn_ghost_sm(cx, "resume-all", "继续全部")
                        .w_full()
                        .justify_start()
                        .disabled(panel.activity.paused == panel.activity.confirm)
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.handle_resume_all_transfers(&ResumeAllTransfers, w, cx)
                        })),
                )
                .child(ui::menu::separator(theme))
                .child(
                    ui::btn_ghost_sm(cx, "clear-success", "清除成功项")
                        .w_full()
                        .justify_start()
                        .disabled(!can_clear)
                        .on_click(cx.listener(|this, _, _, cx| this.clear_successes(cx))),
                )
                .child(
                    ui::btn_ghost_sm(cx, "clear-ended", "清除已结束记录")
                        .w_full()
                        .justify_start()
                        .tooltip("清除已结束批次的成功、失败、跳过与取消记录，不删除文件")
                        .disabled(!can_clear_ended)
                        .on_click(cx.listener(|this, _, _, cx| this.clear_ended(None, cx))),
                );
            layer = layer.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .tab_group()
                    .focus_trap("activity-menu", focus)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.transfer_panel.more = false;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            cx.stop_propagation();
                            this.transfer_panel.more = false;
                            cx.notify();
                        }),
                    )
                    .child(menu),
            );
        }
        layer
    }

    fn batch_row(
        &self,
        ix: usize,
        last: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let group = &self.transfer_panel.groups[ix];
        let expanded = self.transfer_panel.expanded.contains(&group.id);
        let name = format!("{} {} 项", direction(group.op), group.total());
        let counts = counts_text(group.counts, group.active.len());
        let id = group.id.clone();
        let mut row = v_flex()
            .id(("transfer-batch", ix))
            .w_full()
            .px(tokens::pad_list_x())
            .py(tokens::pad_ctrl())
            .gap(tokens::gap_compact())
            .when(!last, |el| el.border_b_1().border_color(c.border));
        let mut heading = h_flex()
            .w_full()
            .items_center()
            .gap(tokens::gap_item())
            .child(
                op_icon(group.op)
                    .size(tokens::text(15.))
                    .text_color(c.muted_foreground),
            )
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(tokens::text(13.))
                    .child(name.clone()),
            );
        if let Some(time) = group.history_time {
            let label = chrono::DateTime::from_timestamp_millis(time).map(|ts| {
                ts.with_timezone(&chrono::Local)
                    .format("%m/%d %H:%M")
                    .to_string()
            });
            heading = heading.child(div().text_color(c.muted_foreground).child(match label {
                Some(t) => format!("历史摘要 · {t}"),
                None => "历史摘要 · 时间无效".into(),
            }));
            row = row.child(heading);
        } else if !group.can_expand(self.transfer_panel.problems_only) {
            row = row.child(heading);
        } else {
            heading = heading.child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(tokens::text(14.))
                .text_color(c.muted_foreground),
            );
            row = row.child(
                Button::new(("expand-batch", ix))
                    .ghost()
                    .with_size(Size::Small)
                    .w_full()
                    .px(px(0.))
                    .h(px(24.))
                    .accessibility_label(format!("{name}，{counts}"))
                    .aria_expanded(expanded)
                    .child(heading)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.transfer_panel.expanded.remove(&id) {
                            this.transfer_panel.expanded.insert(id.clone());
                        }
                        this.transfer_panel.rebuild(&this.transfers, false);
                        cx.notify();
                    })),
            );
        }
        let mut sub = h_flex()
            .w_full()
            .items_center()
            .gap(tokens::gap_tight())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(tokens::text(11.))
                    .text_color(if group.counts.has_issues() {
                        c.warning
                    } else {
                        c.muted_foreground
                    })
                    .child(counts),
            );
        if !self.transfer_panel.problems_only
            && let Some(index) = group.saved
            && group.active.is_empty()
        {
            let task = self.transfers[index].clone();
            sub = sub.child(
                ui::icon_button_sm(
                    ("reveal-batch", ix),
                    Icon::new(IconName::FolderOpen),
                    "打开下载目录",
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.reveal_download(&task, true, window, cx)
                })),
            );
        }
        if !group.retry.is_empty() {
            let batch_id = group.id.clone();
            sub = sub.child(
                ui::btn_secondary_sm(
                    cx,
                    ("retry-batch", ix),
                    format!("重试 {} 项", group.retry.len()),
                )
                .tooltip("只重试可恢复的失败项，上传前再次核对目标")
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(group) =
                        this.transfer_panel.groups.iter().find(|g| g.id == batch_id)
                    {
                        this.retry_transfers(&group.retry.clone(), cx);
                    }
                })),
            );
        }
        if group.cancellable && !self.transfer_panel.problems_only {
            let batch_id = group.id.clone();
            sub = sub.child(
                ui::btn_ghost_sm(cx, ("cancel-batch", ix), "取消剩余").on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(group) =
                            this.transfer_panel.groups.iter().find(|g| g.id == batch_id)
                        {
                            this.engine.cancel_many(&group.active);
                        }
                        this.consume_transfers(cx);
                    },
                )),
            );
        }
        if group.active.is_empty() && !group.success_only() {
            let batch_id = group.id.clone();
            sub = sub.child(
                ui::icon_button_sm(
                    ("clear-batch", ix),
                    Icon::new(IconName::Close),
                    "清除此批记录，不删除文件",
                )
                .disabled(
                    self.transfer_panel.restoring
                        || self.transfer_panel.restore_error.is_some()
                        || self.exit_busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| this.clear_ended(Some(&batch_id), cx))),
            );
        }
        row = row.child(sub);
        let prior = if group.history() {
            group.counts
        } else {
            group.prior
        };
        if prior.has_issues() {
            row = row.child(
                div()
                    .text_size(tokens::text(11.))
                    .text_color(c.muted_foreground)
                    .child(format!(
                        "上次运行的 {} 项异常只保留了摘要。如需重试，请重新提交原文件。",
                        prior.failed + prior.skipped
                    )),
            );
        }
        row
    }

    fn transfer_task_row(
        &self,
        task: &TransferTask,
        nested: bool,
        last: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let op = task.kind.op();
        let id = task.id;
        let is_problem = problem(task);
        let color = state_color(task.state, c);
        let state = if task.needs_name_confirmation {
            "待确认名称"
        } else if task.committing {
            if op == TransferOp::Upload {
                "等待云端确认"
            } else {
                "正在保存"
            }
        } else if task.state == TransferState::Queued
            && self.transfer_panel.status.running.len()
                >= self.settings.transfer_concurrency as usize
        {
            "等待并发空位"
        } else if task.state == TransferState::Waiting {
            "等待网络"
        } else {
            task.state.label()
        };
        let name = task
            .downloaded
            .as_ref()
            .and_then(|(path, _)| path.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or(&task.display_name)
            .to_string();
        let mut block = v_flex()
            .id(("transfer-row", id.0))
            .debug_selector(move || format!("transfer-item-{}", id.0))
            .w_full()
            .pl(if nested {
                px(36.)
            } else {
                tokens::pad_list_x()
            })
            .pr(tokens::pad_list_x())
            .py(tokens::pad_ctrl_sm())
            .gap(tokens::gap_compact())
            .when(!last, |el| el.border_b_1().border_color(c.border))
            .when(is_problem, |el| el.bg(color.opacity(0.035)));
        let label = match task_size(task) {
            Some(size) => format!("{} · {size}", direction(op)),
            None => direction(op).to_owned(),
        };
        let mut row = h_flex()
            .w_full()
            .items_center()
            .gap(tokens::gap_item())
            .child(
                op_icon(op)
                    .size(tokens::text(15.))
                    .text_color(c.muted_foreground)
                    .flex_shrink_0(),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(tokens::gap_micro())
                    .child(
                        div()
                            .truncate()
                            .text_size(tokens::text(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(name),
                    )
                    .child(
                        div()
                            .text_color(c.muted_foreground)
                            .text_size(tokens::text(11.))
                            .child(label),
                    ),
            )
            .child(ui::status_dot_label(theme, color, state).flex_shrink_0());
        if task.state.is_active() && !task.committing {
            let paused = task.state == TransferState::Paused;
            let confirm = task.needs_name_confirmation;
            row = row
                .child(
                    ui::btn_ghost_sm(
                        cx,
                        ("pause-transfer", id.0),
                        if confirm {
                            "确认名称…"
                        } else if paused {
                            "继续"
                        } else {
                            "暂停"
                        },
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if confirm {
                            if let Some(task) = this
                                .transfers
                                .iter()
                                .find(|task| task.id == id && task.needs_name_confirmation)
                                .cloned()
                            {
                                this.confirm_screenshot_retry(&task, window, cx);
                            }
                            return;
                        }
                        if paused {
                            this.engine.resume(id);
                        } else {
                            this.engine.pause(id);
                        }
                        this.consume_transfers(cx);
                    })),
                )
                .child(
                    ui::icon_button_sm(
                        ("cancel-transfer", id.0),
                        Icon::new(IconName::Close),
                        "取消这项传输",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.engine.cancel(id);
                        this.consume_transfers(cx);
                    })),
                );
        } else if model::may_resubmit(&self.services, task) {
            let task = task.clone();
            row = row.child(
                ui::btn_secondary_sm(cx, ("resubmit-upload", id.0), "重新上传…")
                    .tooltip("核对当前文件后，重新上传到原目标")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.confirm_resubmit_upload(task.clone(), w, cx)
                    })),
            );
        } else if may_retry(task) {
            row = row.child(
                ui::btn_secondary_sm(cx, ("retry-transfer", id.0), "重试")
                    .tooltip("重试前会再次核对来源与目标")
                    .on_click(cx.listener(move |this, _, _, cx| this.retry_transfers(&[id], cx))),
            );
        } else if task.state == TransferState::Completed && task.downloaded.is_some() {
            let task = task.clone();
            row = row.child(
                ui::icon_button_sm(
                    ("reveal-transfer", id.0),
                    Icon::new(IconName::FolderOpen),
                    "在 Finder 中显示",
                )
                .on_click(
                    cx.listener(move |this, _, w, cx| this.reveal_download(&task, false, w, cx)),
                ),
            );
        } else if task.is_text_save && self.can_open_failed_text_draft(task) {
            let task = task.clone();
            row = row.child(
                ui::btn_ghost_sm(cx, ("draft-transfer", id.0), "查看草稿").on_click(cx.listener(
                    move |this, _, w, cx| {
                        this.dismiss_transfers(w, cx);
                        this.open_failed_text_draft(&task, w, cx);
                    },
                )),
            );
        }
        if !nested && task.state.is_finished() && task.state != TransferState::Completed {
            row = row.child(
                ui::icon_button_sm(
                    ("clear-record", id.0),
                    Icon::new(IconName::Close),
                    "清除记录，不删除文件",
                )
                .disabled(
                    self.transfer_panel.restoring
                        || self.transfer_panel.restore_error.is_some()
                        || self.exit_busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let batch = this
                        .transfer_panel
                        .groups
                        .iter()
                        .find(|g| {
                            g.total() == 1
                                && g.members.iter().any(|&ix| this.transfers[ix].id == id)
                        })
                        .map(|g| g.id.clone());
                    if let Some(batch) = batch {
                        this.clear_ended(Some(&batch), cx);
                    }
                })),
            );
        }
        block = block.child(row);
        let indent = tokens::text(15.) + tokens::gap_item();
        if task.state == TransferState::Completed && task.uploaded.is_some() {
            block = block.child(
                div()
                    .ml(indent)
                    .child(self.upload_success_actions(task, cx)),
            );
        }
        if task.state == TransferState::Running && !task.committing {
            block = block.child(
                div()
                    .ml(indent)
                    .text_color(c.muted_foreground)
                    .text_size(tokens::text(11.))
                    .map(|el| {
                        let text = status::task_rate(task, std::time::Instant::now());
                        #[cfg(test)]
                        let el = crate::workspace::test_ui::observe(el, &text);
                        el.child(text)
                    }),
            );
        }
        if task.state.is_active()
            && let Some(total) = task.bytes_total
            && total > 0
        {
            let ratio = task.bytes_done.min(total) as f32 / total as f32;
            block = block.child(
                div()
                    .ml(indent)
                    .h(px(3.))
                    .rounded_full()
                    .bg(c.surface_inset)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(c.accent)
                            .w(gpui::relative(ratio)),
                    ),
            );
        }
        if let Some(hint) = restart_hint(task) {
            block = block.child(
                div()
                    .ml(indent)
                    .text_color(c.muted_foreground)
                    .text_size(tokens::text(11.))
                    .child(hint),
            );
        }
        if let Some(error) = &task.error {
            let (text, request_id) = split_request_id(error);
            block = block.child(
                v_flex()
                    .ml(indent)
                    .pl(tokens::pad_ctrl_sm())
                    .border_l_2()
                    .border_color(if task.state == TransferState::Skipped {
                        c.warning_border
                    } else {
                        c.danger_border
                    })
                    .text_size(tokens::text(12.))
                    .text_color(color)
                    .gap(tokens::gap_micro())
                    .when(!text.is_empty(), |el| el.child(text.to_string()))
                    .when(
                        task.source_issue && model::is_screenshot_upload(&self.services, task),
                        |el| el.child("截图副本不可用，请重新粘贴原图。"),
                    )
                    .when_some(request_id, |el, id| {
                        el.child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .text_size(tokens::text(11.))
                                .map(|el| {
                                    let text = id.to_string();
                                    #[cfg(test)]
                                    let el = crate::workspace::test_ui::observe(el, &text);
                                    el.child(text)
                                }),
                        )
                    }),
            );
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_positions_and_restarts_distinguish_old_and_new_attempts() {
        let mut task = super::super::tests::item(7, "demo", TransferState::Paused);
        task.interrupted = Some(object_storage_transfer::InterruptedProgress {
            done: 34,
            total: Some(100),
        });
        assert!(task_size(&task).unwrap().contains("34%"));
        assert_eq!(restart_hint(&task).as_deref(), Some("继续时将从头下载"));
        task.state = TransferState::Running;
        task.bytes_done = 2;
        assert!(task_size(&task).unwrap().contains("2%"));
        assert!(restart_hint(&task).unwrap().contains("34%"));
        task.state = TransferState::Completed;
        assert!(restart_hint(&task).is_none());
    }

    #[test]
    fn request_id_and_terminal_counts_are_rendered_once() {
        assert_eq!(
            split_request_id("上传失败：403 AccessDenied RequestId=abc123"),
            ("上传失败：403 AccessDenied", Some("RequestId=abc123"))
        );
        assert_eq!(split_request_id("普通错误"), ("普通错误", None));
        assert_eq!(
            counts_text(
                BatchCounts {
                    completed: 7,
                    failed: 1,
                    skipped: 2,
                    cancelled: 3
                },
                0
            ),
            "成功 7 · 失败 1 · 跳过 2 · 取消 3"
        );
    }
}
