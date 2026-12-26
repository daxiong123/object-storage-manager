//! 应用内确认层（design.md §3.7）：纯排版 macOS Sheet，**没有 36px 彩色图标方块**。
//!
//! - 宽 380–400px，`popover` 面 + 圆角 10 + `shadow_modal`；
//! - 内容区：标题（14 semibold）→ 说明（13 muted，行高 1.6）→ 可选明细框
//!   （`surface_subtle` 或 `warning_soft` 提示条，圆角 7px）；
//! - 底部：顶 1px 发丝线，右对齐动作按钮（取消在左、主动作在右）；
//! - Esc / 点遮罩 = `cancel_index` 对应回调；oneshot 交回原异步流程。

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PromptTone {
    Info,
    Warning,
    Danger,
    Success,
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
    pub buttons: Vec<PromptButtonSpec>,
    pub cancel_index: usize,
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
        self.pending_prompt = Some(PendingPrompt {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            note,
            buttons,
            cancel_index,
            responder: Some(tx),
        });
        window.focus(&self.prompt_focus, cx);
        cx.notify();
        rx
    }

    pub(super) fn resolve_prompt(&mut self, answer: usize, cx: &mut Context<Self>) {
        if let Some(mut prompt) = self.pending_prompt.take() {
            if let Some(tx) = prompt.responder.take() {
                let _ = tx.send(answer);
            }
            cx.notify();
        }
    }

    pub(super) fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self
            .pending_prompt
            .as_ref()
            .map(|prompt| prompt.cancel_index)
        {
            self.resolve_prompt(index, cx);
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
        let fade_id = prompt.id.clone();
        let title = prompt.title.clone();
        let detail = prompt.detail.clone();
        let note = prompt.note.clone();
        let buttons = prompt.buttons.clone();

        // 纯排版内容区：标题 → 说明 → 可选明细框。
        let mut content = v_flex()
            .w_full()
            .px(px(20.))
            .pt(px(20.))
            .pb(px(16.))
            .gap(px(10.))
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
        if let Some(note) = note {
            let lines: Vec<String> = note.text.lines().map(str::to_string).collect();
            let (bg, border, fg) = match note.tone {
                PromptNoteTone::Neutral => (c.surface_subtle, c.border, c.foreground),
                PromptNoteTone::Warning => (c.warning_soft, c.warning_border, c.warning),
            };
            content = content.child(
                v_flex()
                    .w_full()
                    .px(px(11.))
                    .py(px(9.))
                    .gap(px(5.))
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

        let mut footer = h_flex()
            .w_full()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .px(px(18.))
            .py(px(11.))
            .border_t_1()
            .border_color(c.border);
        for (ix, spec) in buttons.into_iter().enumerate() {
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
            footer = footer.child(
                button.on_click(cx.listener(move |this, _, _, cx| this.resolve_prompt(ix, cx))),
            );
        }

        let card = overlay::surface(theme)
            .w_full()
            .max_w(px(400.))
            .overflow_hidden()
            .child(content)
            .child(footer);

        overlay::fade_in(
            fade_id,
            overlay::mask(theme)
                .occlude()
                .key_context("Prompt")
                .track_focus(&self.prompt_focus)
                .on_action(cx.listener(|this, _: &DismissPrompt, _, cx| this.cancel_prompt(cx)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.cancel_prompt(cx);
                    }),
                )
                .child(card),
        )
        .into_any_element()
    }
}
