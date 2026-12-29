//! 下拉菜单、右键菜单和面包屑菜单共用的弹出面与菜单项。
//!
//! 统一：`popover` 底、圆角 9px、内距 4px、`shadow_pop`；条目高 27px、圆角 6px、
//! 图标 14px + 13px 文案（Regular 400）+ 右侧 11px 快捷键；破坏性操作单独置底并在执行前确认；
//! 禁用项 `faint_foreground` 且不可点。
//!
//! **单一高亮**（Apple HIG）：条目不挂自己的 `:hover` 底色，鼠标悬停与 `↑ / ↓` 都写
//! `WorkspaceView::menu_highlight`，任何时刻至多一行高亮。

use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _, Pixels,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Theme, h_flex};

use crate::theme;
use crate::tokens;
use crate::ui::overlay;

/// 菜单卡片默认宽度。
fn default_width() -> Pixels {
    px(192.)
}

/// 菜单卡片：`popover_surface` + 默认宽度 + `occlude`。
pub(crate) fn popup(theme: &Theme) -> Div {
    popup_with_width(theme, default_width())
}

/// 指定宽度的菜单卡片（右键菜单 208px / 面包屑折叠菜单 214px）。
pub(crate) fn popup_with_width(theme: &Theme, width: Pixels) -> Div {
    overlay::popover_surface(theme).w(width).occlude()
}

/// 菜单组标题（11px faint）。
pub(crate) fn header(theme: &Theme, text: impl Into<gpui::SharedString>) -> Div {
    div()
        .px(tokens::pad_ctrl_sm())
        .pt(tokens::gap_compact())
        .pb(tokens::pad_menu())
        .text_size(tokens::caption())
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::app_colors(theme.mode).faint_foreground)
        .child(text.into())
}

/// 图标槽宽度：图标 14px，未放图标时保留同宽空白，保证同组文字左缘严格对齐。
pub(crate) const ICON_SLOT: f32 = 14.;

/// 菜单条目的图标槽：图标 14px。
fn menu_icon(theme: &Theme, icon: gpui_component::Icon, color: Hsla) -> Div {
    let _ = theme;
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(icon.size(tokens::text(ICON_SLOT)).text_color(color))
}

/// 无图标时的等宽占位槽（「每页条数」4 项对齐用）。
pub(crate) fn icon_slot_spacer() -> Div {
    div()
        .w(tokens::text(ICON_SLOT))
        .flex_shrink_0()
        .h(tokens::text(ICON_SLOT))
}

/// 带键盘高亮的普通条目：`highlighted` = `↑ / ↓` 当前命中的那一项（背景 accent 档）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn item_highlighted(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon: Option<gpui_component::Icon>,
    label: impl Into<gpui::SharedString>,
    shortcut: Option<&'static str>,
    interactive: bool,
    highlighted: bool,
) -> Stateful<Div> {
    let c = theme::app_colors(theme.mode);
    let icon_color = if interactive {
        c.muted_foreground
    } else {
        c.faint_foreground
    };
    item_with_icon_color(
        theme,
        id,
        icon.map(|i| (i, icon_color)),
        label,
        shortcut,
        interactive,
        highlighted,
    )
}

/// 菜单条目（可指定图标色）：`page limit` 当前项的 accent 对勾等使用。
///
/// `highlighted` 是键盘高亮（`↑ / ↓` 命中的那一项）；不再单独提供「无高亮」包装函数，
/// 调用点显式传 `false`，避免多出一个只有一层转发的同义 API。
#[allow(clippy::too_many_arguments)]
pub(crate) fn item_with_icon_color(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon: Option<(gpui_component::Icon, Hsla)>,
    label: impl Into<gpui::SharedString>,
    shortcut: Option<&'static str>,
    interactive: bool,
    highlighted: bool,
) -> Stateful<Div> {
    item_with_weight(
        theme,
        id,
        icon,
        label,
        shortcut,
        interactive,
        highlighted,
        FontWeight::NORMAL,
    )
}

/// 同上，但文案字重由调用方决定（「每页条数」当前项 500，其余 400）。
///
/// 字重必须写进**内层文本 `div`**：外层的 `.font_weight(...)` 会被内层显式字重覆盖，
/// 所以不要再在调用点往 `row` 上挂 `.font_weight`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn item_with_weight(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon: Option<(gpui_component::Icon, Hsla)>,
    label: impl Into<gpui::SharedString>,
    shortcut: Option<&'static str>,
    interactive: bool,
    highlighted: bool,
    label_weight: FontWeight,
) -> Stateful<Div> {
    let c = theme::app_colors(theme.mode);
    let color = if interactive {
        c.foreground
    } else {
        c.faint_foreground
    };
    let label: gpui::SharedString = label.into();
    let mut row = h_flex()
        .id(id)
        .role(gpui::Role::MenuItem)
        .aria_label(label.clone())
        .aria_selected(interactive && highlighted)
        .h(px(27.))
        .px(px(8.))
        .gap(px(8.))
        .items_center()
        .rounded(tokens::radius())
        .text_size(tokens::body())
        .text_color(color);
    if highlighted && interactive {
        row = row.aria_active_descendant().bg(c.sidebar_selection);
    }
    row = match icon {
        Some((icon, icon_color)) => row.child(menu_icon(theme, icon, icon_color)),
        // 无图标也保留等宽槽：同组条目文字左缘严格对齐。
        None => row.child(icon_slot_spacer()),
    };
    row = row.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(label_weight)
            .child(label),
    );
    if let Some(shortcut) = shortcut {
        row = row.child(
            div()
                .flex_shrink_0()
                .ml_auto()
                .text_size(tokens::caption())
                .text_color(c.faint_foreground)
                .child(shortcut),
        );
    }
    row
}

/// 菜单分组之间的分隔线（1px，左右 4px，上下 4px）。
pub(crate) fn separator(theme: &Theme) -> Div {
    div()
        .mx(px(4.))
        .my(px(4.))
        .h(px(1.))
        .bg(theme::app_colors(theme.mode).border)
}
