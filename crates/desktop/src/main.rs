use gpui::*;
use gpui_component::Root;
use object_storage_app::AppServices;
use object_storage_ui::{self as ui, WorkspaceView};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

/// macOS 应用菜单由 `object_storage_ui::app_menu::build_app_menus` 统一构建
/// （与 `WorkspaceView::sync_app_menus` 共用同一份纯函数，避免两处菜单定义漂移）。
fn app_menus() -> Vec<Menu> {
    ui::app_menu::build_app_menus(
        ui::app_menu::AppMenuState::default(),
        ui::app_menu::APP_NAME,
    )
}

fn main() {
    // AppServices（SQLite + Keychain + tokio 运行时）在进 UI 前组装。
    // 数据库不可用时直接报告启动错误并退出，避免进入半可用的界面。
    let services = match AppServices::open() {
        Ok(services) => Arc::new(services),
        Err(e) => {
            eprintln!("Stratum 启动失败：{e}");
            std::process::exit(1);
        }
    };

    let app = gpui_platform::application().with_assets(gpui_kit_assets::Assets);

    let notifications = object_storage_macos::notifications::Inbox::install();
    let termination = object_storage_macos::termination::install().expect("系统退出保护初始化失败");
    // Dock 重新打开始终唤回工作区，设置窗口可能仍在前台或刚刚关闭。
    let main_window = Rc::new(Cell::new(None::<AnyWindowHandle>));
    let reopen_target = main_window.clone();
    app.on_reopen(move |cx| {
        if let Some(window) = reopen_target.get()
            && let Err(error) = window.update(cx, |_, window, cx| {
                window.activate_window();
                cx.activate(true);
            })
        {
            eprintln!("[窗口] 无法重新打开 Stratum：{error}");
        }
    });
    app.run(move |cx| {
        // 必须最先初始化 gpui-component（官方要求）。
        gpui_component::init(cx);
        ui::init(cx);
        cx.set_menus(app_menus());

        cx.spawn(async move |cx| {
            let bounds = cx.update(|app| Bounds::centered(None, size(px(1280.), px(820.)), app));
            let handle = cx
                .open_window(ui::window_options(bounds), move |window, cx| {
                    let workspace = cx.new(|cx| WorkspaceView::new(Arc::clone(&services), cx));
                    // 外观默认跟随 System；设置为 Light/Dark 时外观事件不覆盖用户选择
                    // （判断在 theme::observe_appearance 里）。
                    // 订阅**必须**由视图持有：绑在这里的局部变量会在闭包返回时析构，
                    // 而 gpui 的 Subscription 析构即退订 → 系统切主题不再通知本 App。
                    workspace.update(cx, |view, cx| {
                        view.watch_window_appearance(window);
                        view.attach_window(notifications, termination, window, cx);
                        view.start_update_checker(cx);
                    });
                    // 菜单 Action 经焦点链派发：初始焦点置于 Workspace 根节点。
                    window.focus(&workspace.focus_handle(cx), cx);
                    // 窗口第一层视图必须是 Root。
                    cx.new(|cx| Root::new(workspace, window, cx))
                })
                .await?;
            main_window.set(Some(handle.into()));

            // 终端直启（cargo run）不触发 LaunchServices 激活，主动把应用带到前台，
            // 否则窗口不可交互。.app 包启动时此调用无副作用（本已在前台）。
            cx.update(|app| app.activate(true));

            Ok::<_, anyhow::Error>(())
        })
        .detach();
    });
}
