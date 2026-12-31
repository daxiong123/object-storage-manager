//! 应用内浮层共用的遮罩、卡片和进场动画。
//!
//! - `mask`：全窗遮罩（overlay 色）+ 居中 + `pad_stage` 四周安全边距；
//! - `sheet_mask`：与 `mask` 共用居中与安全边距，但拦截背景点击，防止表单误丢输入；
//! - `surface`：弹层卡片（`popover` 面、圆角 10、`shadow_modal`、高度不超遮罩可用区、阻断两相冒泡）；
//! - `popover_surface`：锚定菜单卡片（圆角 9、`shadow_pop`、`p_4`）；
//! - `fade_in`：进场淡入（180ms，退场即时）。

use gpui::{
    AnimationExt as _, Div, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    Styled as _, px,
};
use gpui_component::{Theme, v_flex};

use crate::theme;
use crate::tokens;
use crate::ui::motion;

/// 浮层遮罩：铺满父容器（父容器需 `relative`）、居中承载卡片。
pub(crate) fn mask(theme: &Theme) -> Div {
    v_flex()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(tokens::pad_stage())
        .bg(theme::app_colors(theme.mode).overlay)
}

/// 窗口附属表单与任务遮罩：与 `mask` 共用居中定位和四周安全边距，
/// 但拦截背景点击，只有表单中的明确操作或 Esc 能关闭它。
pub(crate) fn sheet_mask(theme: &Theme) -> Div {
    mask(theme)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// 弹层卡片表面：`popover` 底、圆角 `radius_lg()`、`shadow_modal`，
/// 默认限制高度不超过遮罩可用区（视口扣除四周 `pad_stage` 安全边距），并阻断两相冒泡。
pub(crate) fn surface(theme: &Theme) -> Div {
    v_flex()
        .min_h_0()
        .max_h(gpui::relative(1.0))
        .bg(theme::app_colors(theme.mode).popover)
        .rounded(tokens::radius_lg())
        .shadow(theme::modal_shadow(theme.mode))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// 锚定菜单卡片表面：`popover` 底、圆角 9、`shadow_pop`、内距 4px。
pub(crate) fn popover_surface(theme: &Theme) -> Div {
    v_flex()
        .bg(theme::app_colors(theme.mode).popover)
        .rounded(tokens::radius_menu())
        .shadow(theme::pop_shadow(theme.mode))
        .p(px(4.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// 给**已装配完成**的浮层加进场淡入（必须在链式装配最后一步调用）。
///
/// 只做进场不做退场：浮层状态清空即卸载；时长/曲线在 `motion`。
/// `reduce_motion` 由 gpui 的 `with_animation` 自行尊重。
pub(crate) fn fade_in(
    id: impl Into<ElementId>,
    el: impl IntoElement + gpui::Styled + 'static,
) -> impl IntoElement {
    el.with_animation(id, motion::overlay_enter(), |this, delta| {
        this.opacity(delta)
    })
}
