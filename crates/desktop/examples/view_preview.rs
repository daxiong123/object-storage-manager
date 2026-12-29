//! 视图预览工具：把**生产代码里的**某个视图渲染到一个屏幕外、**不抢焦点**的窗口里，
//! 再用窗口号抓图，用于视觉验收。
//!
//! 直接挂载待验收视图，避免用全局键鼠事件打开界面。
//! 这样即使前台另有应用，也能按窗口号单独抓取预览。
//!
//! 加 `--features visual-tests` 构建并设置 `OSM_PREVIEW_PNG` 时，直接从 GPUI 的
//! 绘制结果导出 PNG 文件后退出，无需系统录屏权限。
//! 交互预览用法：
//! ```bash
//! OSM_PREVIEW_VIEW=search nohup ./target/debug/examples/view_preview > /tmp/preview.log 2>&1 &
//! PID=$(pgrep -f examples/view_preview | head -1)
//! # 按 pid 取 CGWindowNumber（窗口坐标会被系统夹回屏幕内，不能靠 -10000 判断）
//! screencapture -x -o -l <窗口号> /tmp/view.png
//! ```
//!
//! 可用的 `OSM_PREVIEW_VIEW`：
//! - `search`（默认）：对象搜索控件，`object_storage_ui::compact_search_field`；
//!   加 `OSM_PREVIEW_FOCUS=1` 让输入框带焦点（看聚焦边框）。
//! - `provider`：「添加账号」弹层，直接渲染整个 `AccountModal`。
//! - `edit`：「修改账号信息」弹层（编辑模式，含左下角「删除账号」）。
//! - `dropframe`：拖入提示框的边框样式（灰色虚线），用于确认 gpui 的虚线渲染。
//! - `rename`：行内重命名，设置 `OSM_PREVIEW_FOCUS=1` 查看选区，`OSM_PREVIEW_ERROR=1` 查看冲突提示。
//! - `settings`：独立设置窗口。`OSM_PREVIEW_SECTION` 可选 general、appearance、font 或 transfer。
//!
//! `OSM_PREVIEW_DARK=0` 或 `1` 指定浅色或深色，不指定时跟随系统。

use std::sync::Arc;

use gpui::*;
use gpui_component::{ActiveTheme as _, Root, Theme, ThemeMode, h_flex, input::InputState, v_flex};
use object_storage_app::AppServices;
use object_storage_domain::{Account, ProviderKind};

/// 搜索控件：只画这一条控件，四周留白以便量边框。
struct SearchHarness {
    input: Entity<InputState>,
}

/// 以固定高度的列表行检查输入、选区和冲突提示。
struct RenameHarness {
    editor: Entity<InputState>,
    error: bool,
}

impl Render for RenameHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .size_full()
            .p_3()
            .justify_center()
            .bg(theme.background)
            .child(
                h_flex()
                    .h(object_storage_ui::tokens::row_height())
                    .items_center()
                    .px_2()
                    .gap_2()
                    .rounded(object_storage_ui::tokens::radius())
                    .bg(theme.selection)
                    .child(object_storage_ui::inline_rename_field(
                        &theme,
                        "avatar.jpg",
                        &self.editor,
                        self.error.then_some("已存在同名项目"),
                        false,
                    )),
            )
    }
}

/// 拖入提示框的**边框样式**：与 `with_file_drop` 的 `drag_over` 写同一组调用
/// （`border_2` + `border_dashed` + `theme.drag_border`）。
///
/// 这里只能验这一层：离屏窗口里没法触发真实文件拖拽（拖拽由系统会话驱动），
/// 所以「虚线画不画得出来、间距如何、颜色对不对」看这张图，「拖入时是否真的应用」
/// 只能人肉拖一次文件确认。
struct DropFrameHarness;

impl Render for DropFrameHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex().size_full().bg(theme.background).p_3().child(
            div()
                .size_full()
                .border_2()
                .border_dashed()
                .border_color(theme.drag_border),
        )
    }
}

impl Render for SearchHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // 父链必须与工具栏里一致：`render_object_search` 是一条 `h_flex().w(220).items_center()`，
        // 控件是它的 flex 子项。**别改成给控件套一个定宽 div** —— 那样子项会撑满，
        // 「控件在内容尺寸的 flex 行里塌成一条缝」这类 bug 就被预览掩盖了（踩过一次）。
        v_flex()
            .size_full()
            .justify_center()
            .items_center()
            .bg(theme.background)
            .child(
                h_flex()
                    .w(object_storage_ui::tokens::text(220.))
                    .items_center()
                    .child(object_storage_ui::compact_search_field(
                        &self.input,
                        &theme,
                        true,
                        |_, _, _| {},
                    )),
            )
    }
}

fn main() {
    let view = std::env::var("OSM_PREVIEW_VIEW").unwrap_or_else(|_| "search".to_string());
    let mode = std::env::var("OSM_PREVIEW_DARK")
        .ok()
        .map(|value| match value.as_str() {
            "1" => ThemeMode::Dark,
            "0" => ThemeMode::Light,
            _ => panic!("请用 0 或 1 指定预览外观"),
        });
    let focus = std::env::var("OSM_PREVIEW_FOCUS").is_ok();

    let app = gpui_platform::application().with_assets(gpui_kit_assets::Assets);

    app.run(move |cx| {
        gpui_component::init(cx);
        object_storage_ui::init(cx);
        if let Some(mode) = mode {
            cx.set_window_appearance(Some(if mode.is_dark() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            }));
            Theme::change(mode, None, cx);
        }

        use object_storage_ui::settings_modal::SettingsSection;
        let section = match std::env::var("OSM_PREVIEW_SECTION").as_deref() {
            Ok("appearance") => SettingsSection::Appearance,
            Ok("font") => SettingsSection::CodeFont,
            Ok("transfer") => SettingsSection::Transfer,
            Ok("general") | Err(_) => SettingsSection::General,
            Ok(other) => panic!("未知设置分组 {other}"),
        };
        let size = match view.as_str() {
            "provider" => size(px(520.), px(660.)),
            "edit" => size(px(520.), px(760.)),
            "dropframe" => size(px(420.), px(240.)),
            "rename" => size(px(560.), px(96.)),
            "settings" => section.window_size(),
            _ => size(px(260.), px(80.)),
        };
        let bounds = Bounds {
            origin: point(px(-10000.), px(-10000.)),
            size,
        };
        let options = if view == "settings" {
            section.window_options(bounds, None)
        } else {
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            }
        };
        cx.spawn(async move |cx| {
            let handle = cx
                .open_window(
                    WindowOptions {
                        // 不抢用户前台焦点。窗口坐标会被系统夹回屏幕内，所以抓图要按窗口号找。
                        focus: false,
                        show: !cfg!(feature = "visual-tests")
                            || std::env::var_os("OSM_PREVIEW_PNG").is_none(),
                        ..options
                    },
                    {
                        let view = view.clone();
                        move |window, cx| match view.as_str() {
                            "provider" => {
                                // 弹层渲染期不碰 services（只有保存才用），指向临时库即可。
                                let db = std::env::temp_dir().join("osm-view-preview.sqlite");
                                let services = Arc::new(
                                    AppServices::open_at(&db).expect("打开预览用的临时数据库失败"),
                                );
                                let modal = cx.new(|cx| {
                                    object_storage_ui::AccountModal::new(services, window, cx)
                                });
                                cx.new(|cx| Root::new(modal, window, cx))
                            }
                            "edit" => {
                                let db = std::env::temp_dir().join("osm-view-preview.sqlite");
                                let services = Arc::new(
                                    AppServices::open_at(&db).expect("打开预览用的临时数据库失败"),
                                );
                                let account = Account {
                                    id: "preview-account".into(),
                                    name: "生产工作账号".into(),
                                    provider: ProviderKind::Qiniu,
                                    access_key: "LTAI5t******EXAMPLE".into(),
                                    created_at_millis: 0,
                                };
                                let modal = cx.new(|cx| {
                                    object_storage_ui::AccountModal::edit(
                                        services, &account, 0, window, cx,
                                    )
                                });
                                cx.new(|cx| Root::new(modal, window, cx))
                            }
                            "rename" => {
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .default_value("avatar_1785746191997.jpg")
                                });
                                if focus {
                                    input.update(cx, |state, cx| {
                                        state.focus(window, cx);
                                        state.set_selected_range(
                                            0.."avatar_1785746191997".len(),
                                            cx,
                                        );
                                    });
                                }
                                let harness = cx.new(|_| RenameHarness {
                                    editor: input,
                                    error: std::env::var_os("OSM_PREVIEW_ERROR").is_some(),
                                });
                                cx.new(|cx| Root::new(harness, window, cx))
                            }
                            "dropframe" => {
                                let harness = cx.new(|_| DropFrameHarness);
                                cx.new(|cx| Root::new(harness, window, cx))
                            }
                            "settings" => {
                                let modal = cx.new(|cx| {
                                    let mut modal = object_storage_ui::SettingsModal::new(
                                        object_storage_ui::preview_settings_default(),
                                        std::env::temp_dir().join("osm-preview-settings.json"),
                                        window,
                                        cx,
                                    );
                                    modal.preview_section(section);
                                    modal
                                });
                                cx.new(|cx| Root::new(modal, window, cx))
                            }
                            _ => {
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx).placeholder("在当前目录搜索")
                                });
                                if focus {
                                    input.update(cx, |state, cx| state.focus(window, cx));
                                }
                                let harness = cx.new(|_| SearchHarness { input });
                                cx.new(|cx| Root::new(harness, window, cx))
                            }
                        }
                    },
                )
                .await
                .expect("打开预览窗口");

            #[cfg(feature = "visual-tests")]
            if let Some(output) = std::env::var_os("OSM_PREVIEW_PNG") {
                // 先完成布局和图标加载，再读取这个窗口的渲染纹理。
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(330))
                    .await;
                let image = AnyWindowHandle::from(handle)
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear(cx);
                        window.render_to_image()
                    })
                    .expect("读取预览窗口")
                    .expect("渲染预览失败");
                image.save(&output).expect("写入预览图片");
                println!("已保存 {} × {} 的预览", image.width(), image.height());
                cx.update(|cx| cx.quit());
                return;
            }
            let _ = handle;
            // 这里**不**调用 app.activate(true)：预览不能抢用户前台焦点。
            println!("预览窗口已创建（view={view}，屏幕外，未激活）");
        })
        .detach();
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(45))
                .await;
            cx.update(|app| app.quit());
        })
        .detach();
    });
}
