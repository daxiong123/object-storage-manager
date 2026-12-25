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

/// 传输图标（Lucide `arrow-up-down`）：侧栏底栏 / Rail / 顶栏传输胶囊 /
/// 设置「传输与下载」页统一用它，不再混用 `ChevronsUpDown` 或 `ArrowDown`。
pub(crate) fn transfer_icon() -> Icon {
    Icon::default().data(include_bytes!(
        "../../assets/icons/lucide-arrow-up-down.svg"
    ))
}

/// 重命名图标（Lucide `pencil`）：对象右键菜单「重命名…」统一用它。
pub(crate) fn pencil_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-pencil.svg"))
}

// 统一图标尺寸档位（design.md 图标体系），一律用 `.size(...)` 而非 `.text_size(...)`：
// - 12px 微型辅助符号（面包屑 `›`、下拉 `▾`、每页条数 `↕`、小错误提示）
// - 14px 标准界面图标（顶栏 / 侧栏 / 工具栏 / 菜单 / 弹层关闭）
// - 16px 列表文件类型图标
// - 28px 空态 / 预览兜底大图标
//
// `gpui-component 1.1.0` 的 `Icon::into_svg` 只读 `self.size` / `self.style.size`；
// `.text_size(...)` 只改父层文本字号，SVG 宽高会回落到父容器字号（16 / 13 / 12 乱飘）。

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
        .size(crate::tokens::text(14.))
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

#[cfg(test)]
mod icon_system_tests {
    /// 图标体系：`crates/ui/assets/icons/*.svg` 必须全部是官方 Lucide 规格
    /// （`viewBox="0 0 24 24"` + `stroke-width="2"`），禁止混入 1 / 1.85 等细线图标。
    #[test]
    fn embedded_lucide_svgs_use_a_single_stroke_width() {
        const ICONS: &[(&str, &str)] = &[
            (
                "align-left",
                include_str!("../../assets/icons/lucide-align-left.svg"),
            ),
            (
                "arrow-up-down",
                include_str!("../../assets/icons/lucide-arrow-up-down.svg"),
            ),
            (
                "database",
                include_str!("../../assets/icons/lucide-database.svg"),
            ),
            (
                "download",
                include_str!("../../assets/icons/lucide-download.svg"),
            ),
            (
                "file-archive",
                include_str!("../../assets/icons/lucide-file-archive.svg"),
            ),
            (
                "file-code",
                include_str!("../../assets/icons/lucide-file-code.svg"),
            ),
            (
                "file-image",
                include_str!("../../assets/icons/lucide-file-image.svg"),
            ),
            (
                "file-spreadsheet",
                include_str!("../../assets/icons/lucide-file-spreadsheet.svg"),
            ),
            (
                "file-text",
                include_str!("../../assets/icons/lucide-file-text.svg"),
            ),
            (
                "file-type",
                include_str!("../../assets/icons/lucide-file-type.svg"),
            ),
            (
                "file-volume",
                include_str!("../../assets/icons/lucide-file-volume.svg"),
            ),
            ("film", include_str!("../../assets/icons/lucide-film.svg")),
            (
                "folder-plus",
                include_str!("../../assets/icons/lucide-folder-plus.svg"),
            ),
            (
                "grid-2x2",
                include_str!("../../assets/icons/lucide-grid-2x2.svg"),
            ),
            ("link", include_str!("../../assets/icons/lucide-link.svg")),
            (
                "minimize-2",
                include_str!("../../assets/icons/lucide-minimize-2.svg"),
            ),
            (
                "music-2",
                include_str!("../../assets/icons/lucide-music-2.svg"),
            ),
            (
                "pencil",
                include_str!("../../assets/icons/lucide-pencil.svg"),
            ),
            (
                "upload",
                include_str!("../../assets/icons/lucide-upload.svg"),
            ),
            (
                "wrap-text",
                include_str!("../../assets/icons/lucide-wrap-text.svg"),
            ),
        ];
        for (name, svg) in ICONS {
            assert!(
                svg.contains("viewBox=\"0 0 24 24\""),
                "{name}.svg 必须是 24×24 Lucide viewBox"
            );
            assert!(
                svg.contains("stroke-width=\"2\""),
                "{name}.svg 必须是 Lucide 标准 stroke-width=2"
            );
        }
    }

    /// 投递仓库里的全部 Lucide SVG 文件数量与上面的清单一致（防漏登记）。
    #[test]
    fn icon_directory_has_no_unlisted_svgs() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        let count = std::fs::read_dir(&dir)
            .expect("读取 assets/icons 失败")
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "svg"))
            .count();
        assert_eq!(
            count, 20,
            "assets/icons 的 SVG 数量与 icon_system_tests 清单不一致"
        );
    }
}

#[cfg(test)]
mod icon_regression_tests {
    /// 防回归：`window-close` 那个 IconName 在 `gpui-kit-assets` 里是 stroke-width=1 的非 Lucide
    /// 细线图标，全仓禁止再出现（统一用标准 Lucide `Close`）。
    #[test]
    fn no_window_close_icon_anywhere() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut bad = Vec::new();
        fn walk(dir: &std::path::Path, bad: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, bad);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let Ok(source) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    for (line_ix, line) in source.lines().enumerate() {
                        // 用拼接避免本测试自身命中字面量（文件里只有这一个测试字符串）。
                        if line.contains(concat!("IconName::Window", "Close")) {
                            bad.push(format!("{}:{}: {line}", path.display(), line_ix + 1));
                        }
                    }
                }
            }
        }
        walk(&root, &mut bad);
        assert!(bad.is_empty(), "禁止再使用 window-close 细线图标：{bad:#?}");
    }
}
