//! 应用内确认层包含标题、后果说明和操作按钮。退出警告使用当前外观的应用图标。
//!
//! - 常规确认使用紧凑卡片，分离危险操作或并排比较文本时加宽。
//! - 内容按标题、说明和可选明细排列。明细可显示任务数或警告。
//! - 主操作在右，放弃草稿等危险操作与主操作分开。
//! - Esc / 点遮罩 = `cancel_index` 对应回调；oneshot 交回原异步流程。

use super::*;

fn alert_icon(dark: bool) -> Img {
    // 内嵌图片按外观各创建一次。任务进度更新不反复复制和计算整张 PNG 的标识。
    thread_local! {
        static ICONS: [std::cell::OnceCell<Arc<gpui::Image>>; 2] = Default::default();
    }
    let icon = ICONS.with(|icons| {
        icons[usize::from(dark)]
            .get_or_init(|| {
                Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Png,
                    crate::app_icon_png(dark).to_vec(),
                ))
            })
            .clone()
    });
    img(icon)
        .size(px(44.))
        .flex_shrink_0()
        .object_fit(ObjectFit::Contain)
        .debug_selector(|| "decision-icon".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptTone {
    Info,
    Warning,
    Danger,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptButtonStyle {
    Ghost,
    Outline,
    Primary,
    Danger,
    DangerGhost,
}

#[derive(Clone)]
pub(super) struct PromptButtonSpec {
    pub label: SharedString,
    pub style: PromptButtonStyle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptNoteTone {
    Neutral,
    Warning,
}

#[derive(Clone)]
pub(super) struct PromptNote {
    pub tone: PromptNoteTone,
    pub text: SharedString,
}

pub(super) struct PendingPrompt {
    pub id: SharedString,
    pub title: SharedString,
    pub detail: SharedString,
    pub note: Option<PromptNote>,
    pub comparison: Option<super::preview::TextComparison>,
    pub buttons: Vec<PromptButtonSpec>,
    pub cancel_index: usize,
    previous_focus: Option<FocusHandle>,
    pub responder: Option<futures_channel::oneshot::Sender<usize>>,
}

impl PromptButtonSpec {
    pub(super) fn new(label: impl Into<SharedString>, style: PromptButtonStyle) -> Self {
        Self {
            label: label.into(),
            style,
        }
    }
}

impl PromptNote {
    pub(super) fn new(tone: PromptNoteTone, text: impl Into<SharedString>) -> Self {
        Self {
            tone,
            text: text.into(),
        }
    }
}

impl WorkspaceView {
    /// 打开应用内确认层，返回选择索引（与旧 `window.prompt` 的 oneshot 用法一致）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prompt_sheet(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        id: &'static str,
        _tone: PromptTone,
        _icon: Icon,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        note: Option<PromptNote>,
        buttons: Vec<PromptButtonSpec>,
        cancel_index: usize,
    ) -> futures_channel::oneshot::Receiver<usize> {
        let (tx, rx) = futures_channel::oneshot::channel();
        // 晚到的后台确认不能顶掉正在操作的确认层，也不能串用它的响应或焦点。
        if let Some(active) = self.pending_prompt.as_ref() {
            eprintln!("[确认] 仍在等待 {}，取消后到的 {id}", active.id);
            tx.send(cancel_index).expect("刚创建的确认接收端必须存在");
            return rx;
        }
        self.pending_prompt = Some(PendingPrompt {
            previous_focus: window.focused(cx),
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            note,
            comparison: None,
            buttons,
            cancel_index,
            responder: Some(tx),
        });
        window.focus(&self.prompt_focus, cx);
        cx.notify();
        rx
    }

    pub(super) fn resolve_prompt(
        &mut self,
        answer: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(mut prompt) = self.pending_prompt.take() {
            // GPUI 不会自动将焦点还给已经卸载的确认层下方的控件。
            // 在唤醒下一步之前归还，否则连续弹出的下一层会记住旧的 prompt_focus。
            if let Some(previous) = prompt.previous_focus {
                window.focus(&previous, cx);
            } else {
                self.restore_workspace_focus(window, cx);
            }
            if let Some(tx) = prompt.responder.take() {
                let _ = tx.send(answer);
            }
            cx.notify();
        }
    }

    pub(super) fn cancel_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self
            .pending_prompt
            .as_ref()
            .map(|prompt| prompt.cancel_index)
        {
            self.resolve_prompt(index, window, cx);
        }
    }

    pub(super) fn render_prompt_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(prompt) = self.pending_prompt.as_ref() else {
            return div().into_any_element();
        };
        let c = crate::theme::app_colors(theme.mode);
        let quit_queue = matches!(prompt.id.as_ref(), "quit-prompt" | "quit-with-drafts");
        let app_alert = quit_queue
            || matches!(
                prompt.id.as_ref(),
                "quit-draft-prompt" | "exit-blocked" | "install-draft" | "preview-unsaved"
            );
        let fade_id = prompt.id.clone();
        let title = prompt.title.clone();
        let detail = prompt.detail.clone();
        let note = prompt.note.clone();
        let buttons = prompt.buttons.clone();

        let copy = v_flex()
            .min_w_0()
            .gap(px(if app_alert { 7. } else { 10. }))
            .child(
                div()
                    .text_size(tokens::title())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c.foreground)
                    .child(title),
            )
            .child(
                div()
                    .text_size(tokens::body())
                    .line_height(gpui::DefiniteLength::Fraction(1.6))
                    .text_color(c.muted_foreground)
                    .child(detail),
            );
        let header = if app_alert {
            h_flex()
                .w_full()
                .items_start()
                .gap(tokens::pad_card())
                .child(alert_icon(theme.mode.is_dark()))
                .child(copy.flex_1())
        } else {
            copy.w_full()
        };
        let mut content = v_flex()
            .w_full()
            .p(tokens::pad_sheet())
            .gap(tokens::gap_group())
            .child(header);
        if let Some(note) = note {
            let lines: Vec<String> = note.text.lines().map(str::to_string).collect();
            let (bg, border, fg) = match note.tone {
                PromptNoteTone::Neutral => (c.surface_subtle, c.border, c.foreground),
                PromptNoteTone::Warning => (c.warning_soft, c.warning_border, c.warning),
            };
            content = content.child(
                v_flex()
                    .w_full()
                    .p(tokens::pad_ctrl())
                    .gap(tokens::gap_compact())
                    .rounded(px(7.))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .text_size(tokens::text(12.))
                    .text_color(fg)
                    .children(
                        lines
                            .into_iter()
                            .map(|line| div().min_w_0().text_size(tokens::text(12.)).child(line)),
                    ),
            );
        }

        if let Some(comparison) = &prompt.comparison {
            content = content.child(render_text_comparison(comparison, theme));
        }

        let mut footer = h_flex()
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(tokens::gap_item())
            .px(tokens::pad_sheet())
            .py(tokens::pad_ctrl())
            .border_t_1()
            .border_color(c.border);
        let mut trailing = h_flex()
            .min_w_0()
            .flex_wrap()
            .gap(px(8.))
            .justify_end()
            .debug_selector(|| "decision-actions".into());
        let separate_destructive = buttons.len() == 3
            && buttons
                .first()
                .is_some_and(|button| button.style == PromptButtonStyle::DangerGhost);
        for (ix, spec) in buttons.into_iter().enumerate() {
            if quit_queue
                && ix == 0
                && prompt.cancel_index == 1
                && self.transfer_panel.activity.active == 0
            {
                continue;
            }
            let label = spec.label.clone();
            let button = match spec.style {
                PromptButtonStyle::Ghost => ui::btn_ghost(cx, ("prompt-button", ix), label),
                PromptButtonStyle::Outline => ui::btn_secondary(cx, ("prompt-button", ix), label),
                PromptButtonStyle::Primary => ui::btn_primary(cx, ("prompt-button", ix), label),
                PromptButtonStyle::Danger => ui::btn_danger(cx, ("prompt-button", ix), label),
                PromptButtonStyle::DangerGhost => {
                    ui::btn_danger_ghost(cx, ("prompt-button", ix), label)
                }
            };
            let button = button.on_click(
                cx.listener(move |this, _, window, cx| this.resolve_prompt(ix, window, cx)),
            );
            if separate_destructive && ix == 0 {
                footer = footer.child(button).child(div().flex_1());
            } else {
                trailing = trailing.child(button);
            }
        }

        let card = overlay::surface(theme)
            .id("workspace-decision")
            .debug_selector(|| "decision-card".into())
            .role(if prompt.comparison.is_some() {
                gpui::Role::Dialog
            } else {
                gpui::Role::AlertDialog
            })
            .accessibility_id(prompt.id.clone())
            .aria_label(prompt.title.clone())
            .aria_description(match &prompt.note {
                Some(note) => format!("{} {}", prompt.detail, note.text).into(),
                None => prompt.detail.clone(),
            })
            .w_full()
            .max_w(px(if prompt.comparison.is_some() {
                636.
            } else if separate_destructive {
                474.
            } else {
                400.
            }))
            .overflow_hidden()
            .child(content)
            .child(footer.child(trailing));

        overlay::fade_in(
            fade_id,
            overlay::mask(theme)
                .occlude()
                .key_context(if prompt.id.as_ref() == "quit-prompt" {
                    "Prompt QuitPrompt"
                } else {
                    "Prompt"
                })
                .on_action(
                    cx.listener(|this, _: &crate::actions::ConfirmSafeExit, window, cx| {
                        if let Some(prompt) = this.pending_prompt.as_ref()
                            && prompt.id.as_ref() == "quit-prompt"
                            && this.prompt_focus.is_focused(window)
                            && !this.has_unsaved_preview_drafts(cx)
                            && let Some(ix) = prompt
                                .buttons
                                .iter()
                                .position(|b| b.style == PromptButtonStyle::Primary)
                        {
                            this.resolve_prompt(ix, window, cx);
                        } else {
                            cx.propagate();
                        }
                    }),
                )
                .tab_group()
                .focus_trap("workspace-prompt", &self.prompt_focus)
                .on_action(
                    cx.listener(|this, _: &DismissPrompt, window, cx| {
                        this.cancel_prompt(window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.cancel_prompt(window, cx);
                    }),
                )
                .child(card),
        )
        .into_any_element()
    }
}

/// 两边各自按需渲染可见行，2 MiB 文本也不会在一次 render 内生成全部节点。
fn render_text_comparison(
    comparison: &super::preview::TextComparison,
    theme: &Theme,
) -> impl IntoElement {
    let colors = crate::theme::app_colors(theme.mode);
    let mono = theme.mono_font_family.clone();
    let columns = [
        (
            "preview-cloud-lines",
            "云端最新版本",
            comparison.remote.clone(),
            comparison.draft.clone(),
            comparison.widest_remote,
        ),
        (
            "preview-draft-lines",
            "本地草稿",
            comparison.draft.clone(),
            comparison.remote.clone(),
            comparison.widest_draft,
        ),
    ];
    h_flex()
        .w_full()
        .gap(tokens::gap_group())
        .children(
            columns
                .into_iter()
                .map(|(id, label, lines, other, widest)| {
                    let mono = mono.clone();
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(tokens::gap_item())
                        .child(
                            div()
                                .text_size(tokens::body())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(label),
                        )
                        .child(
                            gpui::uniform_list(
                                id,
                                lines.len().max(other.len()),
                                move |range, _, _| {
                                    range
                                        .map(|index| {
                                            let line = lines.get(index);
                                            let changed = line != other.get(index);
                                            div()
                                                .h(tokens::text(22.))
                                                .line_height(tokens::text(22.))
                                                .px(px(8.))
                                                .text_size(tokens::label())
                                                .font_family(mono.clone())
                                                .text_color(colors.foreground)
                                                .when(changed, |row| row.bg(colors.warning_soft))
                                                .child(line.cloned().unwrap_or_default())
                                                .whitespace_nowrap()
                                        })
                                        .collect()
                                },
                            )
                            .h(px(166.))
                            .w_full()
                            .with_horizontal_sizing_behavior(
                                gpui::ListHorizontalSizingBehavior::Unconstrained,
                            )
                            .with_width_from_item(widest)
                            .rounded(tokens::radius())
                            .bg(colors.surface_subtle)
                            .border_1()
                            .border_color(colors.border),
                        )
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn late_confirmation_does_not_steal_focus_or_replace_the_first_choice(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |view, cx| {
                view.restore_workspace_focus(w, cx);
                let buttons = vec![
                    PromptButtonSpec::new("返回", PromptButtonStyle::Ghost),
                    PromptButtonSpec::new("确认", PromptButtonStyle::Primary),
                ];
                let mut original = view.prompt_sheet(
                    w,
                    cx,
                    "first",
                    PromptTone::Info,
                    ui::download_icon(),
                    "下载",
                    "先确认",
                    None,
                    buttons.clone(),
                    0,
                );
                let mut late = view.prompt_sheet(
                    w,
                    cx,
                    "late",
                    PromptTone::Info,
                    ui::download_icon(),
                    "另一个确认",
                    "稍后",
                    None,
                    buttons,
                    0,
                );
                assert_eq!(late.try_recv(), Ok(Some(0)));
                assert_eq!(original.try_recv(), Ok(None));
                assert!(view.prompt_focus.is_focused(w));
                assert_eq!(view.pending_prompt.as_ref().unwrap().id.as_ref(), "first");
                view.resolve_prompt(1, w, cx);
                assert_eq!(original.try_recv(), Ok(Some(1)));
                assert!(view.focus_handle.is_focused(w));
            })
        });
    }

    #[gpui::test]
    fn dismissing_a_sheet_restores_the_list_or_the_underlying_panel(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |view, cx| view.restore_workspace_focus(w, cx));
            _ = w.draw(cx);
        });
        for nested in [false, true] {
            if nested {
                cx.dispatch_action(OpenTransferDrawer);
                cx.update(|w, cx| {
                    _ = w.draw(cx);
                });
            }
            let mut answer = cx.update(|w, cx| {
                let result = workspace.update(cx, |view, cx| {
                    if nested {
                        assert!(view.transfer_panel.focus.is_focused(w));
                    } else {
                        assert!(view.focus_handle.is_focused(w));
                    }
                    view.prompt_sheet(
                        w,
                        cx,
                        "download-confirm",
                        PromptTone::Info,
                        ui::download_icon(),
                        "确认下载",
                        "下载所选文件？",
                        None,
                        vec![
                            PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                            PromptButtonSpec::new("下载", PromptButtonStyle::Primary),
                        ],
                        0,
                    )
                });
                _ = w.draw(cx);
                result
            });
            cx.simulate_keystrokes("escape");
            cx.update(|w, cx| {
                _ = w.draw(cx);
                let view = workspace.read(cx);
                assert_eq!(answer.try_recv().unwrap(), Some(0));
                assert!(view.pending_prompt.is_none());
                if nested {
                    assert!(view.transfers_expanded && view.transfer_panel.focus.is_focused(w));
                } else {
                    assert!(view.focus_handle.is_focused(w));
                }
            });
        }
        cx.simulate_keystrokes("escape");
        assert!(!workspace.read_with(cx, |view, _| view.transfers_expanded));
    }
}
