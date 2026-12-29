//! 主操作、焦点和选区跟随系统强调色。状态文字和按钮填充按所在表面分别取色。
//! 窗口与菜单使用实色，增强对比度及减少透明度独立于浅深外观。

use object_storage_macos::appearance::{DisplayObserver, DisplayPreferences};
use std::sync::{LazyLock, RwLock};

use gpui::{App, BoxShadow, Hsla, Rgba, SharedString, px, rgb};
use gpui_component::{Theme, ThemeConfig, ThemeMode, highlighter::HighlightThemeStyle};
use object_storage_domain::ProviderKind;
use object_storage_persistence::{AppearanceMode, CODE_FONT_SIZE_DEFAULT, Settings};

use crate::file_type::FileIconKind;
use crate::tokens;

#[derive(Debug, Clone)]
struct ThemePreferences {
    appearance_mode: AppearanceMode,
    ui_font_family: Option<String>,
    ui_font_scale: f32,
    code_font_family: Option<String>,
    code_font_size: u32,
}

impl Default for ThemePreferences {
    fn default() -> Self {
        Self {
            appearance_mode: AppearanceMode::System,
            ui_font_family: None,
            ui_font_scale: 1.0,
            code_font_family: None,
            code_font_size: CODE_FONT_SIZE_DEFAULT,
        }
    }
}

impl ThemePreferences {
    fn from_settings(settings: &Settings) -> Self {
        Self {
            appearance_mode: settings.appearance_mode,
            ui_font_family: settings.ui_font_family.clone(),
            ui_font_scale: settings.ui_font_scale,
            code_font_family: settings.code_font_family.clone(),
            code_font_size: settings.code_font_size,
        }
    }
}

static PREFERENCES: LazyLock<RwLock<ThemePreferences>> =
    LazyLock::new(|| RwLock::new(ThemePreferences::default()));

fn preferences() -> &'static RwLock<ThemePreferences> {
    &PREFERENCES
}

/// 两种外观共用的语义色。
///
/// 这是视图层唯一合法取色入口：`let c = crate::theme::app_colors(theme.mode);`
/// `topbar`、`toolbar`、`surface_subtle`、`surface_inset`、`code_bg` 等
/// 是 `ThemeConfig` 缺少的应用级颜色。
#[derive(Debug, Clone, Copy)]
pub struct AppColors {
    pub is_dark: bool,
    // ---- Surface ----
    pub background: Hsla,
    pub topbar: Hsla,
    pub sidebar: Hsla,
    pub toolbar: Hsla,
    pub popover: Hsla,
    pub surface_subtle: Hsla,
    pub surface_inset: Hsla,
    pub code_bg: Hsla,
    pub overlay: Hsla,
    // ---- Border ----
    pub border: Hsla,
    pub border_strong: Hsla,
    pub input_border: Hsla,
    // ---- Text ----
    pub foreground: Hsla,
    pub muted_foreground: Hsla,
    pub faint_foreground: Hsla,
    // ---- Primary CTA ----
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_active: Hsla,
    pub primary_foreground: Hsla,
    // ---- Control ----
    pub ctrl_bg: Hsla,
    pub ctrl_hover: Hsla,
    pub ctrl_active: Hsla,
    pub thumb_bg: Hsla,
    // ---- Interactive ----
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub sidebar_selection: Hsla,
    pub selection: Hsla,
    pub selection_strong: Hsla,
    pub focus_ring: Hsla,
    // ---- Status ----
    pub danger: Hsla,
    pub danger_fill: Hsla,
    pub danger_hover: Hsla,
    pub danger_active: Hsla,
    pub danger_foreground: Hsla,
    pub danger_soft: Hsla,
    pub danger_border: Hsla,
    pub warning: Hsla,
    pub warning_hover: Hsla,
    pub warning_active: Hsla,
    pub warning_foreground: Hsla,
    pub warning_soft: Hsla,
    pub warning_border: Hsla,
    pub success: Hsla,
    pub success_hover: Hsla,
    pub success_active: Hsla,
    pub success_foreground: Hsla,
    pub success_soft: Hsla,
    pub success_border: Hsla,
    // ---- Files / Providers ----
    pub folder: Hsla,
    pub file_muted: Hsla,
    pub provider_qiniu: Hsla,
    pub provider_aliyun: Hsla,
    pub provider_tencent: Hsla,
    // ---- Syntax ----
    pub syn_key: Hsla,
    pub syn_str: Hsla,
    pub syn_num: Hsla,
    pub syn_com: Hsla,
    // ---- Misc ----
    pub drag_border: Hsla,
}

fn hex(v: u32) -> Hsla {
    Hsla::from(rgb(v))
}

fn light_colors() -> AppColors {
    AppColors {
        is_dark: false,
        background: hex(0xFFFFFF),
        topbar: hex(0xFFFFFF),
        sidebar: hex(0xF4F4F6),
        toolbar: hex(0xFBFBFC),
        popover: hex(0xFFFFFF),
        surface_subtle: hex(0xF5F5F7),
        surface_inset: hex(0xECECEF),
        code_bg: hex(0xF8F8FA),
        overlay: hex(0x000000).opacity(0.26),
        border: hex(0x000000).opacity(0.08),
        border_strong: hex(0x000000).opacity(0.13),
        input_border: hex(0x000000).opacity(0.14),
        foreground: hex(0x18181B),
        muted_foreground: hex(0x54555D),
        faint_foreground: hex(0x65666E),
        primary: hex(0x0063CC),
        primary_hover: hex(0x005ABA),
        primary_active: hex(0x0051A7),
        primary_foreground: hex(0xFFFFFF),
        ctrl_bg: hex(0xFFFFFF),
        ctrl_hover: hex(0xF7F7F9),
        ctrl_active: hex(0xEFEFF2),
        thumb_bg: hex(0xFFFFFF),
        accent: hex(0x0063CC),
        accent_soft: hex(0x0063CC).opacity(0.12),
        hover: hex(0x000000).opacity(0.045),
        active: hex(0x000000).opacity(0.075),
        sidebar_selection: hex(0x0063CC).opacity(0.14),
        selection: hex(0x0063CC).opacity(0.13),
        selection_strong: hex(0x0063CC).opacity(0.18),
        focus_ring: hex(0x0063CC).opacity(0.37),
        danger: hex(0xBB252E),
        danger_fill: hex(0xBD2936),
        danger_hover: hex(0xA71D2C),
        danger_active: hex(0x921725),
        danger_foreground: hex(0xFFFFFF),
        danger_soft: hex(0xCF3438).opacity(0.08),
        danger_border: hex(0xCF3438).opacity(0.24),
        warning: hex(0x8C5200),
        warning_hover: hex(0x995F04),
        warning_active: hex(0x825002),
        warning_foreground: hex(0xFFFFFF),
        warning_soft: hex(0xB06F05).opacity(0.09),
        warning_border: hex(0xB06F05).opacity(0.24),
        success: hex(0x136E3D),
        success_hover: hex(0x17753F),
        success_active: hex(0x126237),
        success_foreground: hex(0xFFFFFF),
        success_soft: hex(0x1D8A4B).opacity(0.09),
        success_border: hex(0x1D8A4B).opacity(0.22),
        folder: hex(0x3B82D6),
        file_muted: hex(0x76767E),
        provider_qiniu: hex(0x6B6852),
        provider_aliyun: hex(0x3B6EA5),
        provider_tencent: hex(0x2F7268),
        syn_key: hex(0x274F9E),
        syn_str: hex(0x236E3B),
        syn_num: hex(0xA15206),
        syn_com: hex(0x65666E),
        drag_border: hex(0x8A8A8A),
    }
}

fn dark_colors() -> AppColors {
    AppColors {
        is_dark: true,
        background: hex(0x1A1A1D),
        topbar: hex(0x1A1A1D),
        sidebar: hex(0x141416),
        toolbar: hex(0x18181B),
        popover: hex(0x232327),
        surface_subtle: hex(0x202024),
        surface_inset: hex(0x131315),
        code_bg: hex(0x141416),
        overlay: hex(0x000000).opacity(0.54),
        border: hex(0xFFFFFF).opacity(0.075),
        border_strong: hex(0xFFFFFF).opacity(0.12),
        input_border: hex(0xFFFFFF).opacity(0.12),
        foreground: hex(0xECECEF),
        muted_foreground: hex(0xC3C3C9),
        faint_foreground: hex(0xA9ABB4),
        primary: hex(0x0063CC),
        primary_hover: hex(0x005ABA),
        primary_active: hex(0x0051A7),
        primary_foreground: hex(0xFFFFFF),
        ctrl_bg: hex(0x242428),
        ctrl_hover: hex(0x2C2C31),
        ctrl_active: hex(0x34343A),
        thumb_bg: hex(0x2C2C31),
        accent: hex(0x83BBFF),
        accent_soft: hex(0x83BBFF).opacity(0.12),
        hover: hex(0xFFFFFF).opacity(0.055),
        active: hex(0xFFFFFF).opacity(0.09),
        sidebar_selection: hex(0x83BBFF).opacity(0.14),
        selection: hex(0x83BBFF).opacity(0.13),
        selection_strong: hex(0x83BBFF).opacity(0.18),
        focus_ring: hex(0x83BBFF).opacity(0.37),
        danger: hex(0xFF8989),
        danger_fill: hex(0xBD2936),
        danger_hover: hex(0xA71D2C),
        danger_active: hex(0x921725),
        danger_foreground: hex(0xFFFFFF),
        danger_soft: hex(0xD9484C).opacity(0.13),
        danger_border: hex(0xD9484C).opacity(0.30),
        warning: hex(0xFFC368),
        warning_hover: hex(0xE0A63C),
        warning_active: hex(0xB8801F),
        warning_foreground: hex(0x141416),
        warning_soft: hex(0xD4962A).opacity(0.13),
        warning_border: hex(0xD4962A).opacity(0.28),
        success: hex(0x67E39A),
        success_hover: hex(0x44C277),
        success_active: hex(0x2A9B58),
        success_foreground: hex(0x141416),
        success_soft: hex(0x34B368).opacity(0.13),
        success_border: hex(0x34B368).opacity(0.26),
        folder: hex(0x5B9BF0),
        file_muted: hex(0x8A8A93),
        provider_qiniu: hex(0x5C5947),
        provider_aliyun: hex(0x365F8C),
        provider_tencent: hex(0x2B635A),
        syn_key: hex(0x8AB4F8),
        syn_str: hex(0x8CC99C),
        syn_num: hex(0xE0A36B),
        syn_com: hex(0xA9ABB4),
        drag_border: hex(0x8A8A8A),
    }
}

// 只在收到偏好变更时计算两套完整色板。GPUI 的主线程在绘制过程中只读快照。
thread_local! {
    static DISPLAY_PALETTES: std::cell::Cell<Option<[AppColors; 2]>> = const { std::cell::Cell::new(None) };
}

struct DisplaySubscription {
    _observer: DisplayObserver,
    _task: gpui::Task<()>,
}

impl gpui::Global for DisplaySubscription {}

fn relative_luminance(color: Hsla) -> f32 {
    let rgba: Rgba = color.into();
    let linear = |x: f32| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba.r) + 0.7152 * linear(rgba.g) + 0.0722 * linear(rgba.b)
}

fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (relative_luminance(a), relative_luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// 保留强调色色相，调整明度。留出颜色量化和邻近表面的余量。
fn contrasted(mut ink: Hsla, surface: Hsla, minimum: f32) -> Hsla {
    let step = if relative_luminance(surface) > 0.5 {
        -0.01
    } else {
        0.01
    };
    while contrast_ratio(ink, surface) < minimum {
        let next = (ink.l + step).clamp(0., 1.);
        if next == ink.l {
            break;
        }
        ink.l = next;
    }
    ink
}

fn display_palette(mut c: AppColors, prefs: DisplayPreferences) -> AppColors {
    let [r, g, b] = prefs.accent;
    let accent = Hsla::from(Rgba { r, g, b, a: 1. });
    let minimum = if prefs.increase_contrast { 7.1 } else { 4.65 };
    c.primary = contrasted(accent, c.primary_foreground, minimum);
    c.primary_hover = c.primary.blend(hex(0).opacity(0.09));
    c.primary_active = c.primary.blend(hex(0).opacity(0.18));
    c.accent = contrasted(accent, c.popover, minimum);
    c.accent_soft = c.accent.opacity(0.12);
    // 选中的分组标签和链接悬停时使用带强调色的底，反差要在合成后核算。
    let base = if c.is_dark { c.popover } else { c.sidebar };
    c.accent = contrasted(c.accent, base.blend(c.accent_soft), minimum);
    c.selection = c.accent.opacity(0.13);
    c.selection_strong = c.accent.opacity(0.18);
    c.sidebar_selection = c.accent.opacity(0.14);
    c.focus_ring = c.accent.opacity(0.37);
    if prefs.increase_contrast {
        c.muted_foreground = c.foreground;
        c.faint_foreground = c.foreground;
        c.border = c.foreground.opacity(0.5);
        c.border_strong = c.foreground.opacity(0.8);
        c.input_border = c.foreground;
        c.focus_ring = c.accent;
        c.danger = contrasted(c.danger, c.popover, minimum);
        c.success = contrasted(c.success, c.popover, minimum);
        c.warning = contrasted(c.warning, c.popover, minimum);
    }
    if prefs.reduce_transparency || prefs.increase_contrast {
        // 内容和侧栏本身为实色。在已知的底色上合成高亮，窗口遮罩保留上下文。
        c.selection = c.background.blend(c.selection);
        c.selection_strong = c.background.blend(c.selection_strong);
        c.sidebar_selection = c.sidebar.blend(c.sidebar_selection);
        c.accent_soft = c.background.blend(c.accent_soft);
        c.border = c.background.blend(c.border);
        c.border_strong = c.background.blend(c.border_strong);
        c.input_border = c.background.blend(c.input_border);
    }
    c
}

fn refresh_display_preferences() {
    match DisplayPreferences::read() {
        Ok(prefs) => DISPLAY_PALETTES.set(Some([
            display_palette(light_colors(), prefs),
            display_palette(dark_colors(), prefs),
        ])),
        Err(error) => eprintln!("[外观] 读取系统显示偏好失败，保留现有配色：{error}"),
    }
}

fn observe_display_preferences(cx: &mut App) {
    let (tx, mut rx) = tokio::sync::watch::channel(());
    let observer = DisplayObserver::new(move || {
        tx.send_replace(());
    });
    let task = cx.spawn(async move |cx| {
        while rx.changed().await.is_ok() {
            cx.update(|cx| {
                refresh_display_preferences();
                install_themes(cx);
            });
        }
    });
    cx.set_global(DisplaySubscription {
        _observer: observer,
        _task: task,
    });
    refresh_display_preferences();
}

/// 预览与离屏测试不依赖 AppKit 的主线程。
pub fn app_colors(mode: ThemeMode) -> AppColors {
    if let Some(palettes) = DISPLAY_PALETTES.get() {
        return palettes[usize::from(mode.is_dark())];
    }
    if mode.is_dark() {
        dark_colors()
    } else {
        light_colors()
    }
}

/// Hsla → ThemeConfig 需要的 `#RRGGBBAA`。
fn hex_string(color: Hsla) -> SharedString {
    let rgba: Rgba = color.into();
    let channel = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    SharedString::from(format!(
        "#{:02X}{:02X}{:02X}{:02X}",
        channel(rgba.r),
        channel(rgba.g),
        channel(rgba.b),
        channel(rgba.a)
    ))
}

fn theme_config_from(mode: ThemeMode, name: &'static str, prefs: &ThemePreferences) -> ThemeConfig {
    let c = app_colors(mode);
    // ThemeConfigColors 的字段默认构造后逐个赋值；clippy 的 field_reassign_with_default
    // 在此误报（我们只覆盖定制字段，其余保持默认）。
    #[allow(clippy::field_reassign_with_default)]
    let mut cfg = ThemeConfig::default();
    cfg.is_default = true;
    cfg.name = SharedString::from(name);
    cfg.mode = mode;
    cfg.font_size = Some(16.0 * prefs.ui_font_scale);
    cfg.font_family = prefs.ui_font_family.clone().map(SharedString::from);
    cfg.mono_font_size = Some(prefs.code_font_size as f32);
    cfg.mono_font_family = prefs.code_font_family.clone().map(SharedString::from);
    // 与 tokens.rs 的 radius() / radius_lg() 严格一致（全整数 6 / 10，测试钉住）。
    cfg.radius = Some(6);
    cfg.radius_lg = Some(10);
    cfg.highlight = Some(highlight_theme_style(mode));
    cfg.shadow = Some(false);

    let h = hex_string;
    let colors = &mut cfg.colors;
    // surface
    colors.background = Some(h(c.background));
    colors.foreground = Some(h(c.foreground));
    colors.muted = Some(h(c.surface_subtle));
    colors.muted_foreground = Some(h(c.muted_foreground));
    colors.border = Some(h(c.border));
    colors.sidebar = Some(h(c.sidebar));
    colors.sidebar_foreground = Some(h(c.foreground));
    colors.sidebar_border = Some(h(c.border));
    colors.sidebar_accent = Some(h(c.sidebar_selection));
    colors.sidebar_accent_foreground = Some(h(c.foreground));
    colors.sidebar_primary = Some(h(c.primary));
    colors.sidebar_primary_foreground = Some(h(c.primary_foreground));
    colors.popover = Some(h(c.popover));
    colors.popover_foreground = Some(h(c.foreground));
    colors.secondary = Some(h(c.surface_inset));
    colors.secondary_hover = Some(h(c.ctrl_hover));
    colors.secondary_active = Some(h(c.ctrl_active));
    colors.secondary_foreground = Some(h(c.foreground));
    colors.input = Some(h(c.input_border));
    colors.list = Some(h(c.background));
    colors.list_even = Some(h(c.background));
    colors.list_head = Some(h(c.background));
    colors.list_hover = Some(h(c.hover));
    colors.table = Some(h(c.background));
    colors.table_even = Some(h(c.background));
    colors.table_head = Some(h(c.background));
    colors.table_head_foreground = Some(h(c.muted_foreground));
    colors.table_hover = Some(h(c.hover));
    colors.table_row_border = Some(h(c.border));
    colors.title_bar = Some(h(c.topbar));
    colors.title_bar_border = Some(h(c.border));
    colors.overlay = Some(h(c.overlay));
    colors.window_border = Some(h(c.border_strong));
    colors.group_box = Some(h(c.surface_subtle));
    colors.group_box_foreground = Some(h(c.foreground));
    colors.description_list_label = Some(h(c.surface_subtle));
    colors.description_list_label_foreground = Some(h(c.foreground));
    colors.scrollbar = Some(h(c.border_strong));
    colors.scrollbar_thumb = Some(h(c.border_strong));
    colors.scrollbar_thumb_hover = Some(h(c.muted_foreground));
    colors.caret = Some(h(c.accent_foreground_or_self()));
    // 默认操作的背景色与文字单独校验对比度。
    colors.primary = Some(h(c.primary));
    colors.primary_hover = Some(h(c.primary_hover));
    colors.primary_active = Some(h(c.primary_active));
    colors.primary_foreground = Some(h(c.primary_foreground));
    colors.button_primary = Some(h(c.primary));
    colors.button_primary_hover = Some(h(c.primary_hover));
    colors.button_primary_active = Some(h(c.primary_active));
    colors.button_primary_foreground = Some(h(c.primary_foreground));
    colors.progress_bar = Some(h(c.accent));
    // interactive / selection
    // 库的 `accent` 是「hover / 选中背景」（MenuItem / 命令面板选中 / Ghost hover），
    // 映射到侧栏选中底色（`sidebar_selection`）；强调色在
    // `app_colors().accent` / `ring` / `link`。
    colors.accent = Some(h(c.sidebar_selection));
    colors.accent_foreground = Some(h(c.foreground));
    colors.ring = Some(h(c.accent));
    colors.list_active = Some(h(c.selection));
    colors.list_active_border = Some(h(c.accent));
    colors.table_active = Some(h(c.selection));
    colors.table_active_border = Some(h(c.accent));
    colors.selection = Some(h(c.selection));
    colors.link = Some(h(c.accent));
    colors.link_hover = Some(h(c.accent));
    colors.link_active = Some(h(c.accent));
    colors.drag_border = Some(h(c.drag_border));
    colors.drop_target = Some(h(c.accent_soft));
    // button 其它变体：Secondary = 抬起的控件面；Default/Ghost 沿用中性。
    colors.button = Some(h(c.ctrl_bg));
    colors.button_hover = Some(h(c.ctrl_hover));
    colors.button_active = Some(h(c.ctrl_active));
    colors.button_foreground = Some(h(c.foreground));
    colors.button_secondary = Some(h(c.ctrl_bg));
    colors.button_secondary_hover = Some(h(c.ctrl_hover));
    colors.button_secondary_active = Some(h(c.ctrl_active));
    colors.button_secondary_foreground = Some(h(c.foreground));
    // 状态与按钮背景使用不同颜色角色。
    colors.danger = Some(h(c.danger));
    colors.danger_hover = Some(h(c.danger_hover));
    colors.danger_active = Some(h(c.danger_active));
    colors.danger_foreground = Some(h(c.danger_foreground));
    colors.button_danger = Some(h(c.danger_fill));
    colors.button_danger_hover = Some(h(c.danger_hover));
    colors.button_danger_active = Some(h(c.danger_active));
    colors.button_danger_foreground = Some(h(c.danger_foreground));
    colors.warning = Some(h(c.warning));
    colors.warning_hover = Some(h(c.warning_hover));
    colors.warning_active = Some(h(c.warning_active));
    colors.warning_foreground = Some(h(c.warning_foreground));
    colors.button_warning = Some(h(c.warning));
    colors.button_warning_hover = Some(h(c.warning_hover));
    colors.button_warning_active = Some(h(c.warning_active));
    colors.button_warning_foreground = Some(h(c.warning_foreground));
    colors.success = Some(h(c.success));
    colors.success_hover = Some(h(c.success_hover));
    colors.success_active = Some(h(c.success_active));
    colors.success_foreground = Some(h(c.success_foreground));
    colors.button_success = Some(h(c.success));
    colors.button_success_hover = Some(h(c.success_hover));
    colors.button_success_active = Some(h(c.success_active));
    colors.button_success_foreground = Some(h(c.success_foreground));
    colors.info = Some(h(c.accent));
    colors.info_hover = Some(h(c.accent));
    colors.info_active = Some(h(c.accent));
    colors.info_foreground = Some(h(c.primary_foreground));
    colors.button_info = Some(h(c.primary));
    colors.button_info_hover = Some(h(c.primary_hover));
    colors.button_info_active = Some(h(c.primary_active));
    colors.button_info_foreground = Some(h(c.primary_foreground));
    cfg
}

impl AppColors {
    fn accent_foreground_or_self(&self) -> Hsla {
        self.accent
    }
}

/// 文件图标的统一色（`ThemeConfig` 没有这一位，故走模块函数，同 `image_outline`）。
pub fn file_icon_color(mode: ThemeMode) -> Hsla {
    app_colors(mode).file_muted
}

/// 分组标题、占位符和箭头使用弱化前景。
pub(crate) fn faint_foreground(theme: &Theme) -> Hsla {
    app_colors(theme.mode).faint_foreground
}

/// 目录行图标的唯一蓝（`file_folder_color`）。
pub(crate) fn file_folder_color(mode: ThemeMode) -> Hsla {
    app_colors(mode).folder
}

/// 所有文件类型的统一低饱和石板灰（一蓝一灰；类型只靠 Lucide 字形区分）。
pub(crate) fn file_type_icon_color(_kind: FileIconKind, mode: ThemeMode) -> Hsla {
    app_colors(mode).file_muted
}

/// 侧栏账号服务商角标底色（18×18 圆角 4px + 白字单字母）。
pub fn provider_badge_color(kind: ProviderKind, mode: ThemeMode) -> Hsla {
    let c = app_colors(mode);
    match kind {
        ProviderKind::Qiniu => c.provider_qiniu,
        ProviderKind::Aliyun => c.provider_aliyun,
        ProviderKind::Tencent => c.provider_tencent,
    }
}

/// 服务商角标单字母（Q / A / T）。
pub fn provider_badge_letter(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Qiniu => "Q",
        ProviderKind::Aliyun => "A",
        ProviderKind::Tencent => "T",
    }
}

// ---- 触感阴影与微光 ----

fn shadow(offset_x: f32, offset_y: f32, blur: f32, spread: f32, color: Hsla) -> BoxShadow {
    BoxShadow::new(px(offset_x), px(offset_y), color)
        .blur_radius(px(blur))
        .spread_radius(px(spread))
}

fn inset_shadow(offset_y: f32, blur: f32, color: Hsla) -> BoxShadow {
    shadow(0., offset_y, blur, 0., color).inset()
}

/// 浮层阴影：菜单 / Popover（`shadow_pop`，全整数像素）。
pub fn pop_shadow(mode: ThemeMode) -> Vec<BoxShadow> {
    if mode.is_dark() {
        vec![
            shadow(0., 18., 44., -6., hex(0x000000).opacity(0.60)),
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.07)),
            shadow(0., 0., 0., 1., hex(0xFFFFFF).opacity(0.12)),
        ]
    } else {
        vec![
            shadow(0., 12., 32., -4., hex(0x000000).opacity(0.14)),
            shadow(0., 2., 6., 0., hex(0x000000).opacity(0.06)),
            shadow(0., 0., 0., 1., hex(0x000000).opacity(0.08)),
        ]
    }
}

/// 弹层阴影：弹层 / Sheet / 命令面板（`shadow_modal`，全整数像素）。
pub fn modal_shadow(mode: ThemeMode) -> Vec<BoxShadow> {
    if mode.is_dark() {
        vec![
            shadow(0., 28., 70., -8., hex(0x000000).opacity(0.72)),
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.07)),
            shadow(0., 0., 0., 1., hex(0xFFFFFF).opacity(0.12)),
        ]
    } else {
        vec![
            shadow(0., 24., 60., -8., hex(0x000000).opacity(0.20)),
            shadow(0., 4., 14., 0., hex(0x000000).opacity(0.08)),
            shadow(0., 0., 0., 1., hex(0x000000).opacity(0.09)),
        ]
    }
}

/// 主按钮触感（`cta-shadow`）。
pub fn primary_shadow(mode: ThemeMode) -> Vec<BoxShadow> {
    if mode.is_dark() {
        vec![
            shadow(0., 1., 2., 0., hex(0x000000).opacity(0.35)),
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.60)),
        ]
    } else {
        vec![
            shadow(0., 1., 2., 0., hex(0x000000).opacity(0.14)),
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.14)),
        ]
    }
}

/// Secondary 按钮微投影（`ctrl-shadow`，全整数像素）。
pub fn secondary_shadow(mode: ThemeMode) -> Vec<BoxShadow> {
    if mode.is_dark() {
        vec![
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.06)),
            shadow(0., 1., 2., 0., hex(0x000000).opacity(0.24)),
        ]
    } else {
        vec![shadow(0., 1., 2., 0., hex(0x000000).opacity(0.05))]
    }
}

/// Segmented Control 抬起滑块（`thumb-shadow`，全整数像素）。
pub fn thumb_shadow(mode: ThemeMode) -> Vec<BoxShadow> {
    if mode.is_dark() {
        vec![
            inset_shadow(1., 0., hex(0xFFFFFF).opacity(0.08)),
            shadow(0., 1., 2., 0., hex(0x000000).opacity(0.35)),
        ]
    } else {
        vec![
            shadow(0., 1., 3., 0., hex(0x000000).opacity(0.09)),
            shadow(0., 0., 0., 1., hex(0x000000).opacity(0.05)),
        ]
    }
}

/// 图片描边：`img()` 用的 1px 内描边取色（中性纯黑/纯白 10%）。
pub fn image_outline(mode: ThemeMode) -> Hsla {
    if mode.is_dark() {
        hex(0xFFFFFF).opacity(0.10)
    } else {
        hex(0x000000).opacity(0.10)
    }
}

/// 代码高亮分别使用键、字符串、数字和注释的语义色。
fn highlight_theme_style(mode: ThemeMode) -> HighlightThemeStyle {
    let c = app_colors(mode);
    let h = hex_string;
    let plain = c.foreground;
    let json = serde_json::json!({
        "editor.background": h(c.code_bg).as_ref(),
        "editor.foreground": h(plain).as_ref(),
        "editor.active_line.background": h(c.selection_strong).as_ref(),
        "editor.line_number": h(c.faint_foreground).as_ref(),
        "editor.active_line_number": h(c.foreground).as_ref(),
        "syntax": {
            "keyword": { "color": h(c.syn_key).as_ref() },
            "string": { "color": h(c.syn_str).as_ref() },
            "comment": { "color": h(c.syn_com).as_ref() },
            "comment.doc": { "color": h(c.syn_com).as_ref() },
            "number": { "color": h(c.syn_num).as_ref() },
            "boolean": { "color": h(c.syn_num).as_ref() },
            "constant": { "color": h(c.syn_num).as_ref() },
            "function": { "color": h(c.syn_key).as_ref() },
            "type": { "color": h(c.syn_key).as_ref() },
            "variable": { "color": h(plain).as_ref() },
            "property": { "color": h(c.syn_key).as_ref() },
            "operator": { "color": h(plain).as_ref() },
            "punctuation": { "color": h(c.muted_foreground).as_ref() },
        },
    });
    serde_json::from_value(json)
        .unwrap_or_else(|error| panic!("内置高亮主题 JSON 必须合法: {error}"))
}

/// 亮/暗两套主题配置。
pub fn theme_configs() -> Vec<ThemeConfig> {
    theme_configs_for_preferences(&ThemePreferences::default())
}

fn theme_configs_for_preferences(prefs: &ThemePreferences) -> Vec<ThemeConfig> {
    vec![
        theme_config_from(ThemeMode::Light, "Stratum Light", prefs),
        theme_config_from(ThemeMode::Dark, "Stratum Dark", prefs),
    ]
}

fn sync_dock_icon(mode: ThemeMode) {
    #[cfg(not(test))]
    {
        let _ = object_storage_macos::set_application_icon(crate::app_icon_png(mode.is_dark()));
    }
    #[cfg(test)]
    let _ = mode;
}

/// 把应用主题写入全局 Theme。
pub fn init(cx: &mut App) {
    if !cx.is_test() {
        observe_display_preferences(cx);
    }
    install_themes(cx);
}

fn install_themes(cx: &mut App) {
    use std::rc::Rc;

    let prefs = preferences()
        .read()
        .unwrap_or_else(|poisoned| panic!("主题偏好锁已毒化: {poisoned}"))
        .clone();
    let configs = theme_configs_for_preferences(&prefs);
    let appearance = cx.window_appearance();
    let mode = effective_theme_mode(prefs.appearance_mode, ThemeMode::from(appearance));
    {
        let theme = Theme::global_mut(cx);
        for config in configs {
            if config.mode.is_dark() {
                theme.dark_theme = Rc::new(config);
            } else {
                theme.light_theme = Rc::new(config);
            }
        }
    }
    Theme::change(mode, None, cx);
    sync_dock_icon(mode);
}

/// 窗口外观变化时同步主题（外观默认跟随 System；设置为 Light/Dark 时忽略系统外观事件）。
pub fn observe_appearance(window: &mut gpui::Window, cx: &mut App) {
    if preferences()
        .read()
        .unwrap_or_else(|poisoned| panic!("主题偏好锁已毒化: {poisoned}"))
        .appearance_mode
        != AppearanceMode::System
    {
        return;
    }
    let appearance = window.appearance();
    let mode = ThemeMode::from(appearance);
    if Theme::global(cx).mode != mode {
        Theme::change(mode, Some(window), cx);
        sync_dock_icon(mode);
    }
}

pub fn apply_settings(settings: &Settings, window: Option<&mut gpui::Window>, cx: &mut App) {
    let prefs = ThemePreferences::from_settings(settings);
    tokens::set_ui_font_scale(prefs.ui_font_scale);
    {
        let mut guard = preferences()
            .write()
            .unwrap_or_else(|poisoned| panic!("主题偏好锁已毒化: {poisoned}"));
        *guard = prefs.clone();
    }

    // 原生控件的外观随应用偏好一起改变。切回「跟随系统」时，要清掉 AppKit
    // 的覆盖，再读 App 的有效外观。Window::appearance() 由异步回调更新，可能还是切换前的值。
    cx.set_window_appearance(match prefs.appearance_mode {
        AppearanceMode::System => None,
        AppearanceMode::Light => Some(gpui::WindowAppearance::Light),
        AppearanceMode::Dark => Some(gpui::WindowAppearance::Dark),
    });
    let mode = effective_theme_mode(
        prefs.appearance_mode,
        ThemeMode::from(cx.window_appearance()),
    );
    let configs = theme_configs_for_preferences(&prefs);
    {
        use std::rc::Rc;
        let theme = Theme::global_mut(cx);
        for config in configs {
            if config.mode.is_dark() {
                theme.dark_theme = Rc::new(config);
            } else {
                theme.light_theme = Rc::new(config);
            }
        }
    }
    Theme::change(mode, window, cx);
    sync_dock_icon(mode);
}

fn effective_theme_mode(preference: AppearanceMode, system_mode: ThemeMode) -> ThemeMode {
    match preference {
        AppearanceMode::System => system_mode,
        AppearanceMode::Light => ThemeMode::Light,
        AppearanceMode::Dark => ThemeMode::Dark,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::WindowAppearance;

    fn all_modes() -> [(ThemeMode, AppColors); 2] {
        [
            (ThemeMode::Light, light_colors()),
            (ThemeMode::Dark, dark_colors()),
        ]
    }

    fn to_rgba(c: Hsla) -> (f32, f32, f32, f32) {
        let v: Rgba = c.into();
        (v.r, v.g, v.b, v.a)
    }

    fn rgb_delta(a: Hsla, b: Hsla) -> f32 {
        let (ar, ag, ab, _) = to_rgba(a);
        let (br, bg, bb, _) = to_rgba(b);
        (ar - br).abs().max((ag - bg).abs()).max((ab - bb).abs())
    }

    fn is_gray(c: Hsla) -> bool {
        // 低饱和冷灰（石板灰）在 RGB 通道上有 ±几/255 的微小差；
        // 用 0.05（≈13/255）作为「看起来是灰」的阈值。
        let (r, g, b, _) = to_rgba(c);
        (r - g).abs() < 0.05 && (g - b).abs() < 0.05 && (r - b).abs() < 0.05
    }

    #[test]
    fn surface_anchors_match_design_tokens() {
        let l = light_colors();
        let d = dark_colors();
        assert_eq!(hex_string(l.background), "#FFFFFFFF");
        assert_eq!(hex_string(l.sidebar), "#F4F4F6FF");
        assert_eq!(hex_string(l.popover), "#FFFFFFFF");
        assert_eq!(hex_string(l.surface_inset), "#ECECEFFF");
        assert_eq!(hex_string(l.code_bg), "#F8F8FAFF");
        assert_eq!(hex_string(d.background), "#1A1A1DFF");
        assert_eq!(hex_string(d.sidebar), "#141416FF");
        assert_eq!(hex_string(d.popover), "#232327FF");
        assert_eq!(hex_string(d.toolbar), "#18181BFF");
        assert_eq!(hex_string(d.surface_subtle), "#202024FF");
    }

    #[test]
    fn system_tints_and_status_text_stay_readable_in_either_appearance() {
        for (_, base) in all_modes() {
            for accent in [
                [0.0, 0.48, 1.0],
                [0.8, 0.5, 1.0],
                [1.0, 0.24, 0.6],
                [1.0, 0.84, 0.0],
                [0.0, 0.8, 0.32],
                [0.6; 3],
                [0.0; 3],
                [1.0; 3],
            ] {
                for increase_contrast in [true, false] {
                    for reduce_transparency in [true, false] {
                        let c = display_palette(
                            base,
                            DisplayPreferences {
                                accent,
                                increase_contrast,
                                reduce_transparency,
                            },
                        );
                        for text in [
                            c.accent,
                            c.muted_foreground,
                            c.faint_foreground,
                            c.success,
                            c.warning,
                            c.danger,
                        ] {
                            assert!(
                                contrast_ratio(text, c.popover) >= 4.5,
                                "文字对比度过低 {text:?}"
                            );
                        }
                        let selected_tab = c.sidebar.blend(c.accent_soft);
                        assert!(
                            contrast_ratio(c.accent, selected_tab) >= 4.5,
                            "设置选中标签反差不足 {accent:?} {selected_tab:?}"
                        );
                        for fill in [
                            c.primary,
                            c.primary_hover,
                            c.primary_active,
                            c.danger_fill,
                            c.danger_hover,
                            c.danger_active,
                        ] {
                            assert!(
                                contrast_ratio(c.primary_foreground, fill) >= 4.5,
                                "按钮对比度过低 {fill:?}"
                            );
                        }
                        if increase_contrast {
                            assert_eq!(c.foreground, c.muted_foreground);
                            assert_eq!(c.focus_ring.a, 1.);
                        }
                        if reduce_transparency {
                            assert_eq!(c.selection.a, 1.);
                            assert_eq!(c.sidebar_selection.a, 1.);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn system_accent_changes_primary_action_and_selection_together() {
        for (_, base) in all_modes() {
            let c = display_palette(
                base,
                DisplayPreferences {
                    accent: [0.28, 0.76, 0.46],
                    increase_contrast: false,
                    reduce_transparency: false,
                },
            );
            assert_ne!(base.primary, c.primary);
            assert_eq!(c.primary.h, c.accent.h);
            assert_eq!(c.selection.h, c.accent.h);
            assert_eq!(c.sidebar_selection.h, c.accent.h);
            assert_eq!(base.foreground, c.foreground);
        }
    }

    #[test]
    fn selection_is_light_blue_tint_and_visible_against_surface() {
        for (mode, c) in all_modes() {
            assert!(
                rgb_delta(c.selection, c.accent) < 0.05,
                "{mode:?}: selection 应是 accent 的淡染色"
            );
            let visible = c.selection.a * rgb_delta(c.selection, c.background);
            assert!(
                visible >= 0.015,
                "{mode:?}: selection 叠加后与背景差别过小（{visible:.3}）"
            );
            assert!(
                c.selection_strong.a > c.selection.a,
                "{mode:?}: selection_strong 必须比 selection 更明显"
            );
        }
    }

    #[test]
    fn danger_foreground_is_white_in_both_modes() {
        for (mode, c) in all_modes() {
            assert_eq!(
                hex_string(c.danger_foreground),
                "#FFFFFFFF",
                "{mode:?}: Danger 按钮文字必须为白色"
            );
        }
    }

    #[test]
    fn status_hues_are_mutually_distinguishable() {
        for (mode, c) in all_modes() {
            let hues = [c.danger.h * 360., c.warning.h * 360., c.success.h * 360.];
            for (i, a) in hues.iter().enumerate() {
                for b in hues.iter().skip(i + 1) {
                    let raw = (a - b).abs();
                    let diff = raw.min(360. - raw);
                    assert!(diff >= 30., "{mode:?}: 状态色相太接近（{diff:.0}°）");
                }
            }
        }
    }

    #[test]
    fn neutral_surfaces_are_grays() {
        for (mode, c) in all_modes() {
            for (name, v) in [
                ("background", c.background),
                ("sidebar", c.sidebar),
                ("popover", c.popover),
                ("surface_subtle", c.surface_subtle),
                ("surface_inset", c.surface_inset),
                ("code_bg", c.code_bg),
                ("foreground", c.foreground),
                ("muted_foreground", c.muted_foreground),
                ("faint_foreground", c.faint_foreground),
                ("border", c.border),
            ] {
                assert!(is_gray(v), "{mode:?}: 中性面 {name} 带了色相");
            }
        }
    }

    #[test]
    fn file_icons_are_one_blue_one_gray() {
        for (mode, c) in all_modes() {
            assert!(!is_gray(c.folder), "{mode:?}: 目录图标必须保留文件夹蓝");
            assert!(is_gray(c.file_muted), "{mode:?}: 所有文件图标统一石板灰");
            for kind in [
                FileIconKind::Generic,
                FileIconKind::Text,
                FileIconKind::Code,
                FileIconKind::Image,
                FileIconKind::Video,
                FileIconKind::Audio,
                FileIconKind::Archive,
                FileIconKind::Spreadsheet,
                FileIconKind::Font,
            ] {
                let got = file_type_icon_color(kind, mode);
                assert!(
                    rgb_delta(got, c.file_muted) < 1e-4,
                    "{mode:?}: {kind:?} 不应再有彩虹类型色"
                );
            }
        }
    }

    #[test]
    fn provider_badges_are_muted_but_distinct() {
        for (mode, _) in all_modes() {
            let q = provider_badge_color(ProviderKind::Qiniu, mode);
            let a = provider_badge_color(ProviderKind::Aliyun, mode);
            let t = provider_badge_color(ProviderKind::Tencent, mode);
            assert!(rgb_delta(q, a) > 0.1 && rgb_delta(a, t) > 0.1 && rgb_delta(q, t) > 0.1);
            assert_eq!(provider_badge_letter(ProviderKind::Qiniu), "Q");
            assert_eq!(provider_badge_letter(ProviderKind::Aliyun), "A");
            assert_eq!(provider_badge_letter(ProviderKind::Tencent), "T");
        }
    }

    #[test]
    fn theme_configs_cover_both_modes() {
        let configs = theme_configs();
        assert_eq!(configs.len(), 2);
        assert!(configs.iter().any(|t| t.mode == ThemeMode::Light));
        assert!(configs.iter().any(|t| t.mode == ThemeMode::Dark));
        for theme in &configs {
            assert!(theme.is_default);
            let primary = theme
                .colors
                .primary
                .as_ref()
                .map(|s| s.as_ref())
                .expect("primary 必须设置");
            assert_eq!(primary.len(), 9, "8 位 hex + #：{primary}");
            assert_eq!(theme.radius, Some(6));
            assert_eq!(theme.radius_lg, Some(10));
            assert_eq!(theme.shadow, Some(false));
        }
    }

    #[test]
    fn appearance_maps_to_mode() {
        assert_eq!(ThemeMode::from(WindowAppearance::Light), ThemeMode::Light);
        assert_eq!(
            ThemeMode::from(WindowAppearance::VibrantDark),
            ThemeMode::Dark
        );
        assert_eq!(ThemeMode::from(WindowAppearance::Dark), ThemeMode::Dark);
    }

    #[test]
    fn appearance_preference_overrides_system_mode() {
        assert_eq!(
            effective_theme_mode(AppearanceMode::System, ThemeMode::Dark),
            ThemeMode::Dark
        );
        assert_eq!(
            effective_theme_mode(AppearanceMode::Light, ThemeMode::Dark),
            ThemeMode::Light
        );
        assert_eq!(
            effective_theme_mode(AppearanceMode::Dark, ThemeMode::Light),
            ThemeMode::Dark
        );
    }

    #[test]
    fn theme_config_applies_font_preferences() {
        let prefs = ThemePreferences {
            appearance_mode: AppearanceMode::System,
            ui_font_family: Some("PingFang SC".into()),
            ui_font_scale: 1.15,
            code_font_family: Some("SF Mono".into()),
            code_font_size: 15,
        };
        let configs = theme_configs_for_preferences(&prefs);
        for config in configs {
            assert_eq!(
                config.font_family.as_ref().map(|s| s.as_ref()),
                Some("PingFang SC")
            );
            assert_eq!(config.font_size, Some(18.4));
            assert_eq!(
                config.mono_font_family.as_ref().map(|s| s.as_ref()),
                Some("SF Mono")
            );
            assert_eq!(config.mono_font_size, Some(15.0));
        }
    }

    #[test]
    fn image_outline_is_neutral_black_or_white() {
        let light = image_outline(ThemeMode::Light);
        let (r, g, b, a) = to_rgba(light);
        assert!(r == 0. && g == 0. && b == 0.);
        assert!((a - 0.10).abs() < 1e-6);
        let dark = image_outline(ThemeMode::Dark);
        let (r, g, b, a) = to_rgba(dark);
        assert!(r == 1. && g == 1. && b == 1.);
        assert!((a - 0.10).abs() < 1e-6);
    }

    #[test]
    fn shadows_include_inset_highlight_in_dark_mode() {
        assert!(
            modal_shadow(ThemeMode::Dark).iter().any(|s| s.inset),
            "深色弹层需要顶边微光"
        );
        assert!(
            primary_shadow(ThemeMode::Light).iter().any(|s| s.inset),
            "浅色主按钮需要内高光"
        );
    }

    #[test]
    fn hsl_channel_conversion_produces_expected_hex() {
        assert_eq!(hex_string(hex(0x000000)), "#000000FF");
        assert_eq!(hex_string(hex(0xFFFFFF).opacity(0.5)), "#FFFFFF80");
    }
}
