//! 跨视图复用的 UI 基础件（项目级组件层）。
//!
//! - `controls`：按钮 / 图标按钮 / 状态圆点 / 语言微标 / 计数胶囊 / 弹层骨架 /
//!   窗口拖拽区等**全部具名形状**；
//! - `menu`：锚定菜单卡片（`popover` + 圆角 9 + `shadow_pop`）与条目；
//! - `overlay`：遮罩 / 弹层表面（`popover` + 圆角 10 + `shadow_modal`）/ 淡入；
//! - `motion`：动效常量。
//!
//! 业务视图一律从这里取形状，不各自手写按钮颜色/高度/圆角。

pub(crate) mod controls;
pub(crate) mod menu;
pub(crate) mod motion;
pub(crate) mod overlay;

pub(crate) use controls::*;

use gpui::{Entity, IntoElement, ParentElement as _, Styled as _, div, px};
use gpui_component::{
    Icon, IconName, Sizable as _, Theme, input::Input, input::InputState, kbd::Kbd,
};

/// 设计稿用到、但不在 `gpui-kit-assets` 默认图标集合里的 Lucide 图标：
/// 按 AGENTS §5.7 走 `Icon::data` 嵌入，不另维护 AssetSource。
pub(crate) fn database_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-database.svg"))
}

pub(crate) fn folder_plus_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-folder-plus.svg"))
}

pub(crate) fn link_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-link.svg"))
}

pub(crate) fn download_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-download.svg"))
}

pub(crate) fn upload_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-upload.svg"))
}

pub(crate) fn align_left_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-align-left.svg"))
}

pub(crate) fn minimize_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-minimize-2.svg"))
}

pub(crate) fn wrap_text_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-wrap-text.svg"))
}

pub(crate) fn checkerboard_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-grid-2x2.svg"))
}

/// 前缀搜索：macOS `NSSearchField` 形态（内嵌左侧放大镜，右侧未输入时显示 `⌘F`）。
///
/// **宽度由调用方给（212px），本控件铺满它**。`Input::prefix` 承载放大镜，
/// 不再有框外独立按钮；回车与 Esc（`ObjectFilter` → `DismissFilter`）语义不变。
///
/// `show_kbd_hint` 由调用方按输入框当前是否为空给出（未输入显示 `⌘F` Kbd，
/// 已输入由 `cleanable` 显示清除 `×`）。
pub fn compact_search_field(
    input: &Entity<InputState>,
    theme: &Theme,
    show_kbd_hint: bool,
    _on_submit: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let c = crate::theme::app_colors(theme.mode);
    let search_icon = Icon::new(IconName::Search)
        .text_size(px(14.))
        .text_color(c.faint_foreground);
    let mut field = Input::new(input)
        .small()
        .cleanable(true)
        .bg(c.ctrl_bg)
        .rounded(crate::tokens::radius())
        .prefix(search_icon);
    if show_kbd_hint {
        field = field.suffix(
            Kbd::label("⌘F")
                .outline()
                .text_size(px(10.))
                .h(px(18.))
                .min_w(px(18.)),
        );
    }
    div().w_full().min_w_0().child(
        gpui::Styled::h(field, px(28.))
            .text_size(crate::tokens::body())
            .border_color(c.input_border),
    )
}

/// 内嵌搜索框的宽度（design.md §2.3 / §3.10：212px）。
pub fn search_field_width() -> gpui::Pixels {
    crate::tokens::text(212.)
}
