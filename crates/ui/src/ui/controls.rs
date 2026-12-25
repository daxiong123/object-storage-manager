//! 项目级通用控件（`design.md` §3 的可执行形态）。
//!
//! 视图只认这些具名形状与 `theme::app_colors` / `tokens` 的语义值：
//! - 按钮：`btn_primary` / `btn_secondary` / `btn_ghost` / `btn_danger` / `btn_danger_ghost`
//!   / `btn_text_link`（各有标准 28 与紧凑 24 两档）与 `icon_button` / `icon_button_sm`；
//! - 状态：`status_dot`（6px 圆点）与 `status_dot_label`（圆点 + 文案，取代带框药丸）；
//! - 标签：`lang_tag`（预览控制条语言微标）与 `count_pill`（侧栏传输计数胶囊）；
//! - 骨架：`modal_header` / `modal_footer` / `modal_body`、`field_label` / `field_hint` /
//!   `field_error`、`divider_h` / `divider_v`；
//! - 窗口：`window_drag_area`（标题栏拖拽 + 双击缩放）。
//!
//! 统一形状而不是各视图各写一遍，是为了让改一处触感（阴影/圆角/字号）能覆盖全应用。
//! 禁止在视图里再手写同样的颜色/高度组合。

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Stateful, Styled as _, WindowControlArea, div, px, transparent_black,
};
use gpui_component::{
    ActiveTheme as _, InteractiveElementExt as _, Sizable as _, Size, Theme, button::Button,
    button::ButtonCustomVariant, button::ButtonVariants as _, h_flex, v_flex,
};

use crate::theme;
use crate::tokens;

const BTN_H_NORMAL: f32 = 28.;
const BTN_H_SM: f32 = 24.;

fn label_div(label: SharedString, size: f32, weight: FontWeight) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(tokens::text(size))
        .font_weight(weight)
        .child(label)
}

fn button_label(label: &SharedString) -> Div {
    label_div(label.clone(), tokens::BODY, FontWeight::MEDIUM)
}

fn button_label_sm(label: &SharedString) -> Div {
    label_div(label.clone(), 12., FontWeight::MEDIUM)
}

/// 标准 Primary 按钮（中性石墨 / 象牙白 + 顶边微光，一个区域最多一个）。
pub(crate) fn btn_primary(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    let theme = cx.theme();
    let label: SharedString = label.into();
    Button::new(id)
        .primary()
        .with_size(Size::Small)
        .h(px(BTN_H_NORMAL))
        .px(px(11.))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .accessibility_label(label.clone())
        .shadow(theme::primary_shadow(theme.mode))
        .child(button_label(&label))
}

fn secondary_button(
    cx: &App,
    id: impl Into<ElementId>,
    label: SharedString,
    height: f32,
    px_pad: f32,
    compact: bool,
) -> Button {
    let theme = cx.theme();
    let c = theme::app_colors(theme.mode);
    // 图标墨色平衡（design.md 图标体系）：Secondary 默认图标走温和的 muted_foreground，
    // hover/pressed 升至 foreground——与紧邻的 Ghost 图标按钮同一套默认对比度，
    // 不再出现「新建目录」纯黑图标比「下载 / 更多」灰图标显得更粗重的错觉。
    let variant = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(c.muted_foreground)
        .hover_foreground(c.foreground)
        .hover(c.ctrl_hover)
        .active(c.ctrl_active);
    // 文字与图标分开走色：图标走 variant 的 muted_foreground → hover foreground，
    // 文字显式保持 foreground（design.md §3.1：文字 = `--fg`，只有图标 = `--fg-2`）。
    let label_el = if compact {
        div()
            .text_color(c.foreground)
            .child(button_label_sm(&label))
    } else {
        div().text_color(c.foreground).child(button_label(&label))
    };
    Button::new(id)
        .custom(variant)
        .with_size(Size::Small)
        .h(px(height))
        .px(px(px_pad))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .bg(c.ctrl_bg)
        .border_1()
        .border_color(c.input_border)
        .accessibility_label(label.clone())
        .shadow(theme::secondary_shadow(theme.mode))
        .child(label_el)
}

/// Secondary 按钮：抬起控件面 + `input` 描边 + 微投影（新建目录 / 取消 / 重试）。
pub(crate) fn btn_secondary(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    secondary_button(cx, id, label.into(), BTN_H_NORMAL, 11., false)
}

/// 紧凑 Secondary 按钮（24px 高）。
pub(crate) fn btn_secondary_sm(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    secondary_button(cx, id, label.into(), BTN_H_SM, 8., true)
}

fn ghost_button(
    cx: &App,
    id: impl Into<ElementId>,
    label: SharedString,
    height: f32,
    px_pad: f32,
    compact: bool,
) -> Button {
    let c = theme::app_colors(cx.theme().mode);
    let variant = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(c.muted_foreground)
        .hover_foreground(c.foreground)
        .hover(c.hover)
        .active(c.active);
    let label_el = if compact {
        button_label_sm(&label)
    } else {
        button_label(&label)
    };
    Button::new(id)
        .custom(variant)
        .with_size(Size::Small)
        .h(px(height))
        .px(px(px_pad))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .accessibility_label(label.clone())
        .child(label_el)
}

/// Ghost 按钮：透明底 + 次要前景，hover 浮中性底并升为主前景。
pub(crate) fn btn_ghost(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    ghost_button(cx, id, label.into(), BTN_H_NORMAL, 11., false)
}

/// 紧凑 Ghost 按钮（24px 高）。
pub(crate) fn btn_ghost_sm(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    ghost_button(cx, id, label.into(), BTN_H_SM, 8., true)
}

/// Danger 按钮：成熟深红 + 纯白文字（深浅两套都白字）。
pub(crate) fn btn_danger(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    let theme = cx.theme();
    let label: SharedString = label.into();
    Button::new(id)
        .danger()
        .with_size(Size::Small)
        .h(px(BTN_H_NORMAL))
        .px(px(11.))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .accessibility_label(label.clone())
        .shadow(theme::primary_shadow(theme.mode))
        .child(button_label(&label))
}

/// DangerGhost 按钮：透明底红字，hover `danger_soft`。
pub(crate) fn btn_danger_ghost(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    let c = theme::app_colors(cx.theme().mode);
    let label: SharedString = label.into();
    let variant = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(c.danger)
        .hover_foreground(c.danger)
        .hover(c.danger_soft)
        .active(c.danger_soft);
    Button::new(id)
        .custom(variant)
        .with_size(Size::Small)
        .h(px(BTN_H_NORMAL))
        .px(px(11.))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .accessibility_label(label.clone())
        .child(button_label(&label))
}

/// TextLink 按钮：accent 蓝字、22px 高（状态条「清除」）。
pub(crate) fn btn_text_link(
    cx: &App,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Button {
    let c = theme::app_colors(cx.theme().mode);
    let label: SharedString = label.into();
    let variant = ButtonCustomVariant::new(cx)
        .color(transparent_black())
        .foreground(c.accent)
        .hover_foreground(c.accent)
        .hover(c.accent_soft)
        .active(c.accent_soft);
    Button::new(id)
        .custom(variant)
        .with_size(Size::Small)
        .h(px(22.))
        .px(px(4.))
        .rounded(tokens::radius())
        .flex_shrink_0()
        .accessibility_label(label.clone())
        .child(
            div()
                .text_size(tokens::label())
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
}

/// 紧凑图标按钮（28×28，ghost）。tooltip 同时作为无障碍名称。
pub(crate) fn icon_button(
    id: impl Into<ElementId>,
    icon: gpui_component::Icon,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        .with_size(Size::Small)
        .size(tokens::text(28.))
        .rounded(tokens::radius())
        .tooltip(tooltip)
}

/// 紧凑图标按钮（24×24，ghost）：顶栏导航 / 顶栏折叠 / 面包屑复制。
pub(crate) fn icon_button_sm(
    id: impl Into<ElementId>,
    icon: gpui_component::Icon,
    tooltip: impl Into<SharedString>,
) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        .with_size(Size::Small)
        .size(tokens::text(24.))
        .rounded(tokens::radius())
        .tooltip(tooltip)
}

/// 无描边图标按钮（24×24）：图片预览的棋盘格开关等「纯图标 + 悬停底」场景，
/// 不叠加按钮自带的边框（避免在深色视口上出现多余外框）。
pub(crate) fn icon_button_plain(
    cx: &App,
    id: impl Into<ElementId>,
    icon: gpui_component::Icon,
    tooltip: impl Into<SharedString>,
) -> Button {
    // 与 `icon_button_sm` 的 ghost 前景色保持一致（图标色由调用点决定）。
    Button::new(id)
        .ghost()
        .text_color(cx.theme().secondary_foreground)
        .rounded(tokens::radius())
        .child(h_flex().items_center().justify_center().child(icon))
        .size(tokens::text(24.))
        .cursor_pointer()
        .tooltip(tooltip)
}

/// 状态小圆点：6px 实心（accent 传输中 / success 完成 / warning 等待 / danger 失败）。
pub(crate) fn status_dot(color: Hsla) -> Div {
    div().size(px(6.)).rounded_full().bg(color).flex_shrink_0()
}

/// 6px 状态圆点 + 12px 文案（取代带框彩色药丸，不得只靠颜色表意）。
pub(crate) fn status_dot_label(theme: &Theme, color: Hsla, text: impl Into<SharedString>) -> Div {
    h_flex()
        .items_center()
        .gap(px(6.))
        .child(status_dot(color))
        .child(
            div()
                .text_size(tokens::label())
                .text_color(theme.muted_foreground)
                .whitespace_nowrap()
                .child(text.into()),
        )
}

/// 格式语言微标（预览控制条）：等宽 11px(500)、`surface_inset` 底 + 1px 描边 + 圆角 4px。
pub(crate) fn lang_tag(theme: &Theme, label: impl Into<SharedString>) -> Div {
    let c = theme::app_colors(theme.mode);
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(1.))
        .rounded(tokens::radius_chip())
        .bg(c.surface_inset)
        .border_1()
        .border_color(c.border)
        .font_family(theme.mono_font_family.clone())
        .text_size(tokens::caption())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.foreground)
        .child(label.into())
}

/// 计数胶囊（侧栏底栏传输计数）：min 16×16、圆角 8、`surface_inset` + 描边。
pub(crate) fn count_pill(theme: &Theme, count: usize) -> Div {
    let c = theme::app_colors(theme.mode);
    div()
        .min_w(px(16.))
        .h(px(16.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(c.surface_inset)
        .border_1()
        .border_color(c.border)
        .text_size(tokens::caption())
        .font_weight(FontWeight::MEDIUM)
        .text_color(c.foreground)
        .child(count.to_string())
}

/// 弹层头部：标题（15px semibold）+ 右侧关闭按钮（由调用方传入，便于绑定自己的 busy 状态）。
pub(crate) fn modal_header(theme: &Theme, title: impl Into<SharedString>, close: Button) -> Div {
    let c = theme::app_colors(theme.mode);
    h_flex()
        .w_full()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .px(px(18.))
        .pt(px(16.))
        .pb(px(10.))
        // 头部没有独立底色（透明），但显式给顶圆角：将来若加背景也不会
        // 压出弹层卡片的 10px 圆角（与 `modal_footer` 同一纪律）。
        .rounded_tl(tokens::radius_lg())
        .rounded_tr(tokens::radius_lg())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(tokens::title())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.foreground)
                .child(title.into()),
        )
        .child(close)
}

/// 弹层主体：左右 18px 内边距，纵向 gap 14px（design.md §3.6）。
pub(crate) fn modal_body() -> gpui::Div {
    v_flex()
        .w_full()
        .px(px(18.))
        .pt(px(4.))
        .pb(px(18.))
        .gap(px(14.))
}

/// 弹层页脚：`surface_subtle` 底 + 顶发丝线 + 左右 18px / 上下 11px。
pub(crate) fn modal_footer(theme: &Theme) -> Div {
    let c = theme::app_colors(theme.mode);
    h_flex()
        .w_full()
        .items_center()
        .gap(px(10.))
        .px(px(18.))
        .py(px(11.))
        .bg(c.surface_subtle)
        .border_t_1()
        .border_color(c.border)
        // 底圆角必须显式给：GPUI 只按矩形包围盒裁切，`surface_subtle` 的实色
        // quad 会盖住 `overlay::surface` 的 10px 圆角，露出两个直角（走查 P2-2）。
        .rounded_bl(tokens::radius_lg())
        .rounded_br(tokens::radius_lg())
}

/// 字段标签（12px 次要前景）。
pub(crate) fn field_label(theme: &Theme, label: impl Into<SharedString>) -> Div {
    let c = theme::app_colors(theme.mode);
    div()
        .text_size(tokens::label())
        .text_color(c.muted_foreground)
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

/// 字段说明（11px faint，行高 1.5）。
pub(crate) fn field_hint(theme: &Theme, hint: impl Into<SharedString>) -> Div {
    let c = theme::app_colors(theme.mode);
    div()
        .text_size(tokens::caption())
        .text_color(c.faint_foreground)
        .child(hint.into())
}

/// 纵向短分隔线（工具栏 16px / 预览控制条 14px）。
pub(crate) fn divider_v(theme: &Theme, height: f32) -> Div {
    div()
        .w(px(1.))
        .h(px(height))
        .flex_shrink_0()
        .mx(px(3.))
        .bg(theme::app_colors(theme.mode).border)
}

/// 给顶部 chrome / 内容区顶栏的空白区加「窗口拖拽 + 双击缩放」。
///
/// 交互控件在其 `on_mouse_down` 里 `stop_propagation()` 之后不会触发这里的
/// `should_move`（`default_prevented()` 也为真），所以可点区与拖拽区互不打架。
pub(crate) fn window_drag_area(id: &'static str, el: Div) -> Stateful<Div> {
    let should_move = Rc::new(Cell::new(false));
    let down = Rc::clone(&should_move);
    let up = Rc::clone(&should_move);
    let mv = Rc::clone(&should_move);
    el.id(id)
        .window_control_area(WindowControlArea::Drag)
        .on_double_click(|_, window, _| window.titlebar_double_click())
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, _| {
            if !window.default_prevented() {
                down.set(true);
            }
        })
        .on_mouse_up(gpui::MouseButton::Left, move |_, _, _| up.set(false))
        .on_mouse_move(move |event: &gpui::MouseMoveEvent, window, cx| {
            if event.pressed_button != Some(gpui::MouseButton::Left) {
                mv.set(false);
                return;
            }
            if mv.get() {
                mv.set(false);
                cx.stop_active_drag(window);
                window.start_window_move();
            }
        })
}

/// 折叠箭头是否处于展开态（chevron-right → 顺时针 90°）。
///
/// gpui 的 `Div` 没有 transform/rotate，图标旋转只能靠换图标：用
/// `chevron_down` 表示展开、`chevron_right` 表示收起（同 Lucide 语义）。
pub(crate) fn chevron_icon(expanded: bool) -> gpui_component::IconName {
    if expanded {
        gpui_component::IconName::ChevronDown
    } else {
        gpui_component::IconName::ChevronRight
    }
}
