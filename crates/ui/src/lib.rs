pub mod account_modal;
pub mod actions;
pub mod app_menu;
pub mod command_palette;
pub mod file_type;
pub mod settings_modal;
pub mod theme;
pub mod tokens;
mod ui;
mod workspace;

// 紧凑搜索控件的唯一对外导出：`ui` 层保持私有，只把这一条具名形状公开出来，
// 好让桌面的离屏预览程序（`crates/desktop/examples/search_field_preview.rs`）
// 渲染**生产代码本身**做视觉验收，而不是照抄一份。
pub use ui::compact_search_field;
// 同上：重命名弹层的外观（离屏预览用）。
pub use workspace::{RenameDialogCallback, rename_dialog};

use gpui::{Bounds, Pixels, TitlebarOptions, WindowOptions, point, px};

/// 离屏预览用：默认设置值（避免 desktop 直接依赖 persistence crate）。
pub fn preview_settings_default() -> object_storage_persistence::Settings {
    object_storage_persistence::Settings::default()
}

pub use account_modal::AccountModal;
pub use command_palette::{CommandKind, PaletteCommand, PaletteHandler};
pub use settings_modal::SettingsModal;
pub use theme::observe_appearance;
pub use workspace::WorkspaceView;

/// 应用图标（1024px 浅色/深色双模 PNG，构建期嵌入）。
/// 「关于」弹层与运行时 Dock 图标按当前外观模式共用同一来源。
pub const APP_ICON_LIGHT_PNG: &[u8] = include_bytes!("../assets/app-icon-light.png");
pub const APP_ICON_DARK_PNG: &[u8] = include_bytes!("../assets/app-icon-dark.png");

/// 按当前外观模式返回对应应用图标 PNG 字节。
pub fn app_icon_png(is_dark: bool) -> &'static [u8] {
    if is_dark {
        APP_ICON_DARK_PNG
    } else {
        APP_ICON_LIGHT_PNG
    }
}

/// 应用初始化（在 gpui_component::init 之后调用）。
pub fn init(cx: &mut gpui::App) {
    // 全局快捷键（⌘Q / ⌘W / ⌘⌥S）。
    actions::bind_keys(cx);
    // 应用主题（OpenChamber 设计基调）：必须在 gpui_component::init 之后、
    // 窗口创建之前写入，首帧即是我们的视觉身份。
    theme::init(cx);
}

/// 主窗口配置：Full-Height 贯通侧栏（透明标题栏 + FullSizeContentView，
/// Traffic Lights 落在侧栏顶部 44px 区；窗口拖拽由 `ui::window_drag_area` 自管）。
pub fn window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: None,
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(16.))),
        }),
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        app_owns_titlebar_drag: true,
        ..Default::default()
    }
}
