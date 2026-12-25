//! 视图预览工具：把**生产代码里的**某个视图渲染到一个屏幕外、**不抢焦点**的窗口里，
//! 再用窗口号抓图，用于视觉验收。
//!
//! 为什么需要它：gpui 不建 AX 树，UI 交互没法脚本化；但单个视图的**视觉**可以——
//! 不抢用户前台焦点，也不用合成鼠标/键盘去「打开」界面（前台是谁不由你决定，
//! 实测合成点击会落到用户正在用的别的应用上）。详见
//! `docs/notes/gpui-api-notes.md`「离屏预览 + 截图验收」。
//!
//! 用法：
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
//! - `rename`：重命名弹层，一次画两个状态——「名称没变」（确认置灰、无提示）与
//!   「校验不通过」（输入框下方红字提示）；`OSM_PREVIEW_FOCUS=1` 让输入框带焦点。
//! - `settings`：设置弹层（`OSM_PREVIEW_SECTION=appearance` 可看外观缩略图选择器）。
//!
//! 两个开关对所有视图都生效：`OSM_PREVIEW_DARK=1` 切暗色（暗色的选中底/边框是另一套值）。

use std::sync::Arc;

use gpui::*;
use gpui_component::{ActiveTheme as _, Root, Theme, ThemeMode, h_flex, input::InputState, v_flex};
use object_storage_app::AppServices;
use object_storage_domain::{Account, ProviderKind};

/// 搜索控件：只画这一条控件，四周留白以便量边框。
struct SearchHarness {
    input: Entity<InputState>,
}

/// 重命名弹层：同一张图里画两个状态（没变 / 校验失败），一次看清两种排版。
struct RenameDialogHarness {
    editor: Entity<InputState>,
}

impl Render for RenameDialogHarness {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let noop: object_storage_ui::RenameDialogCallback = std::rc::Rc::new(|_, _, _| {});
        v_flex()
            .size_full()
            .gap_4()
            .p_4()
            .items_center()
            .justify_center()
            .bg(theme.muted)
            .child(object_storage_ui::rename_dialog(
                &theme,
                "avatar_1785746191997.jpg",
                &self.editor,
                None,
                false,
                false, // 名称没变 → 确认置灰（参照截图里的状态）
                noop.clone(),
                noop.clone(),
            ))
            .child(object_storage_ui::rename_dialog(
                &theme,
                "avatar_1785746191997.jpg",
                &self.editor,
                Some("目标名称已存在：avatar_1785746191997.jpg，请换一个名字".to_string()),
                false,
                false, // 校验不通过 → 确认仍置灰
                noop.clone(),
                noop.clone(),
            ))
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
    let dark = std::env::var("OSM_PREVIEW_DARK").is_ok();
    let focus = std::env::var("OSM_PREVIEW_FOCUS").is_ok();

    let app = gpui_platform::application().with_assets(gpui_kit_assets::Assets);

    app.run(move |cx| {
        gpui_component::init(cx);
        object_storage_ui::init(cx);
        if dark {
            Theme::change(ThemeMode::Dark, None, cx);
        }

        let size = match view.as_str() {
            "provider" => size(px(520.), px(660.)),
            "edit" => size(px(520.), px(760.)),
            "dropframe" => size(px(420.), px(240.)),
            "rename" => size(px(520.), px(460.)),
            "settings" => size(px(920.), px(620.)),
            _ => size(px(260.), px(80.)),
        };
        let bounds = Bounds {
            origin: point(px(-10000.), px(-10000.)),
            size,
        };
        cx.spawn(async move |cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // 不抢用户前台焦点。窗口坐标会被系统夹回屏幕内，所以抓图要按窗口号找。
                    focus: false,
                    show: true,
                    ..Default::default()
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
                                input.update(cx, |state, cx| state.focus(window, cx));
                            }
                            let harness = cx.new(|_| RenameDialogHarness { editor: input });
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
                                if std::env::var("OSM_PREVIEW_SECTION").as_deref()
                                    == Ok("appearance")
                                {
                                    modal.preview_section(
                                        object_storage_ui::settings_modal::SettingsSection::Appearance,
                                    );
                                }
                                modal
                            });
                            cx.new(|cx| Root::new(modal, window, cx))
                        }
                        _ => {
                            let input = cx
                                .new(|cx| InputState::new(window, cx).placeholder("文件前缀搜索"));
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
