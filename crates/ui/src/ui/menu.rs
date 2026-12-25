//! 锚定菜单（下拉 / 右键菜单 / 面包屑折叠菜单）的共用形状（design.md §3.5）。
//!
//! 统一：`popover` 底、圆角 9px、内距 4.5px、`shadow_pop`；条目高 27px、圆角 5.5px、
//! 图标 14px + 12.5px 文案 + 右侧 11px 快捷键；危险项 `danger` + hover `danger_soft`；
//! 禁用项 `faint_foreground` 且不可点。

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Div, ElementId, FontWeight, Hsla, InteractiveElement as _, ParentElement as _, Pixels,
    Stateful, Styled as _, div, px,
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
        .px(px(8.))
        .pt(px(4.))
        .pb(px(5.))
        .text_size(tokens::caption())
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::app_colors(theme.mode).faint_foreground)
        .child(text.into())
}

/// 菜单条目的图标槽：图标 14px。
fn menu_icon(theme: &Theme, icon: gpui_component::Icon, color: Hsla) -> Div {
    let _ = theme;
    div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .child(icon.text_size(tokens::text(14.)).text_color(color))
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
    let c = theme::app_colors(theme.mode);
    let color = if interactive {
        c.foreground
    } else {
        c.faint_foreground
    };
    let label: gpui::SharedString = label.into();
    let mut row = h_flex()
        .id(id)
        .h(px(27.))
        .px(px(8.))
        .gap(px(8.))
        .items_center()
        .rounded(tokens::radius())
        .text_size(tokens::body())
        .text_color(color)
        .when(interactive, |row| row.hover(move |row| row.bg(c.hover)));
    if highlighted && interactive {
        row = row.bg(c.sidebar_selection);
    }
    if let Some((icon, icon_color)) = icon {
        row = row.child(menu_icon(theme, icon, icon_color));
    }
    row = row.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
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

/// 危险菜单条目：`danger` 文案/图标，hover / 键盘高亮 `danger_soft`；置底前置分隔线。
///
/// `highlighted` 由 `↑ / ↓` 驱动（见 `WorkspaceView::menu_highlight`）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn danger_item_highlighted(
    theme: &Theme,
    id: impl Into<ElementId>,
    icon: Option<gpui_component::Icon>,
    label: impl Into<gpui::SharedString>,
    shortcut: Option<&'static str>,
    interactive: bool,
    highlighted: bool,
) -> Stateful<Div> {
    let c = theme::app_colors(theme.mode);
    let color = if interactive {
        c.danger
    } else {
        c.faint_foreground
    };
    let label: gpui::SharedString = label.into();
    let mut row = h_flex()
        .id(id)
        .h(px(27.))
        .px(px(8.))
        .gap(px(8.))
        .items_center()
        .rounded(tokens::radius())
        .text_size(tokens::body())
        .text_color(color)
        .when(highlighted && interactive, |row| row.bg(c.danger_soft))
        .when(interactive, |row| {
            row.hover(move |row| row.bg(c.danger_soft))
        });
    if let Some(icon) = icon {
        row = row.child(menu_icon(theme, icon, color));
    }
    row = row.child(
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .child(label),
    );
    if let Some(shortcut) = shortcut {
        row = row.child(
            div()
                .flex_shrink_0()
                .ml_auto()
                .text_size(tokens::caption())
                .text_color(if interactive {
                    c.danger.opacity(0.75)
                } else {
                    c.faint_foreground
                })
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

/// 菜单底部说明（11px faint，顶上发丝线）。
pub(crate) fn footer(theme: &Theme, text: impl Into<gpui::SharedString>) -> Div {
    let c = theme::app_colors(theme.mode);
    div()
        .mx(px(4.))
        .mt(px(3.))
        .pt(px(5.))
        .px(px(8.))
        .border_t_1()
        .border_color(c.border)
        .text_size(tokens::caption())
        .text_color(c.faint_foreground)
        .child(text.into())
}
