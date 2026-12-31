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

use gpui::{
    Entity, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, Theme, button::Button, button::ButtonVariants as _, input::Input,
    input::InputState, kbd::Kbd,
};

/// `gpui-kit-assets` 未提供的 Lucide 图标
/// 通过 `Icon::data` 嵌入，无需额外的 AssetSource。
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

/// 传输图标（Lucide `arrow-up-down`）：顶栏唯一传输入口 /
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

/// 高级搜索筛选图标（Lucide `funnel`）：`gpui_kit_assets::Assets` 默认子集不含此图标，
/// 必须通过 `Icon::data` 内嵌，否则运行时资产加载失败会显示为空白按钮。
pub(crate) fn funnel_icon() -> Icon {
    Icon::default().data(include_bytes!("../../assets/icons/lucide-funnel.svg"))
}

// 图标尺寸由 `.size(...)` 控制，避免使用 `.text_size(...)` 改变父级文字。
// - 12px 微型辅助符号（面包屑 `›`、下拉 `▾`、每页条数 `↕`、小错误提示）
// - 14px 标准界面图标（顶栏 / 侧栏 / 工具栏 / 菜单 / 弹层关闭）
// - 16px 列表文件类型图标
// - 28px 空态 / 预览兜底大图标
//
// `gpui-component 1.1.0` 的 `Icon::into_svg` 只读 `self.size` / `self.style.size`；
// `.text_size(...)` 只改父层文本字号，SVG 宽高会回落到父容器字号（16 / 13 / 12 乱飘）。

/// 前缀搜索：macOS `NSSearchField` 形态（内嵌左侧放大镜，右侧未输入时显示 `⌘F`）。
///
/// 宽度由工具栏分配。`Input::prefix` 中的放大镜与回车走同一提交路径。
///
/// `show_kbd_hint` 由调用方按输入框当前是否为空给出（未输入显示 `⌘F` Kbd，
/// 已输入由 `cleanable` 显示清除 `×`）。
pub fn compact_search_field(
    input: &Entity<InputState>,
    theme: &Theme,
    show_kbd_hint: bool,
    on_submit: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let c = crate::theme::app_colors(theme.mode);
    let search_icon = Icon::new(IconName::Search)
        .size(crate::tokens::text(14.))
        .text_color(c.faint_foreground);
    let search_input = input.clone();
    let submit = Button::new("object-search-submit")
        .debug_selector(|| "objects-search-submit".into())
        .ghost()
        .icon(search_icon)
        .size(px(22.))
        .tab_stop(false)
        .accessibility_label("提交前缀搜索")
        .tooltip("在当前目录搜索，输入 / 从空间根目录搜索")
        .on_click(move |event, window, cx| {
            search_input.update(cx, |state, cx| state.focus(window, cx));
            on_submit(event, window, cx);
        });
    let mut field = Input::new(input)
        .small()
        .cleanable(true)
        .bg(c.ctrl_bg)
        .rounded(crate::tokens::radius())
        .prefix(submit);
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

/// 内嵌搜索框的宽度随界面字号缩放。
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
            ("code", include_str!("../../assets/icons/lucide-code.svg")),
            (
                "sliders-vertical",
                include_str!("../../assets/icons/lucide-sliders-vertical.svg"),
            ),
            ("sun", include_str!("../../assets/icons/lucide-sun.svg")),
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
                "funnel",
                include_str!("../../assets/icons/lucide-funnel.svg"),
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
            count, 24,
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

    /// 防回归：桌面端注册的是 `gpui_kit_assets::Assets` 默认子集而非全量目录，
    /// 禁止用裸外部图标路径引用未保证打包的 SVG（缺失图标请用 `include_bytes!` 内嵌）。
    #[test]
    fn no_raw_icon_path_calls_bypassing_embedded_assets() {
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
                        if line.contains(concat!("Icon::default()", ".path(")) {
                            bad.push(format!("{}:{}: {line}", path.display(), line_ix + 1));
                        }
                    }
                }
            }
        }
        walk(&root, &mut bad);
        assert!(
            bad.is_empty(),
            "禁止用未内嵌的裸外部 SVG 路径加载图标：{bad:#?}"
        );
    }
}
