//! 独立设置窗口。主工作区只接收已保存的配置和明确的用户命令。

use super::*;
use crate::settings_modal::{SettingsCommand, SettingsSection};
use gpui::{DisplayId, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions};
use gpui_component::Root;
use object_storage_persistence::TransferNotifications;

#[derive(Default)]
pub(super) struct SettingsWindow {
    pub(super) opening: bool,
    handle: Option<WindowHandle<Root>>,
    last_section: Option<SettingsSection>,
    edited: bool,
}

impl SettingsSection {
    pub fn window_options(
        self,
        bounds: gpui::Bounds<gpui::Pixels>,
        display_id: Option<DisplayId>,
    ) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                // 保留系统窗口名称和原生红绿灯，居中标题由视图绘制。
                title: Some(self.title().into()),
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(px(14.), px(10.))),
            }),
            display_id,
            app_owns_titlebar_drag: true,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        }
    }
}

impl WorkspaceView {
    pub(super) fn open_bandwidth_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_window.last_section = Some(SettingsSection::Transfer);
        if let (Some(handle), Some(form)) =
            (self.settings_window.handle, self.settings_modal.clone())
            && let Err(error) = handle.update(cx, |_, w, cx| {
                form.update(cx, |form, cx| {
                    form.switch_section(SettingsSection::Transfer, w, cx)
                });
            })
        {
            self.settings_window_error(format!("无法切换到限速设置：{error}"), cx);
            return;
        }
        self.handle_open_settings(&OpenSettings, window, cx);
    }

    pub(super) fn handle_open_settings(
        &mut self,
        _: &OpenSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() {
            return;
        }
        self.open_settings_window(window, cx, false);
    }

    pub(super) fn open_settings_from_status_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_window(window, cx, true);
    }

    fn open_settings_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        from_status_menu: bool,
    ) {
        if self.exit_busy || self.settings_window.opening {
            return;
        }
        if let Some(handle) = self.settings_window.handle {
            if let Err(error) = handle.update(cx, |_, w, cx| {
                if from_status_menu {
                    activate_status_menu_settings(w, cx);
                } else {
                    w.activate_window();
                }
            }) {
                self.settings_window_error(format!("无法激活设置窗口：{error}"), cx);
            }
            return;
        }
        if self.transfer_panel.notice.saving {
            self.settings_window_error("正在保存通知偏好，请稍后打开设置。".into(), cx);
            return;
        }
        // 系统菜单栏只打开独立设置窗口，主窗的确认层与焦点保持原样。
        if self.transfers_expanded && !from_status_menu {
            self.dismiss_transfers(window, cx);
        }
        let section = self
            .settings_window
            .last_section
            .unwrap_or(SettingsSection::General);
        let display_id = window.display(cx).map(|d| d.id());
        let bounds = gpui::Bounds::centered(display_id, section.window_size(), cx);
        let options = section.window_options(bounds, display_id);
        let path = self.settings_path.clone();
        let settings = self.settings.clone();
        self.settings_window.opening = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let opened = cx
                .open_window(options, move |w, cx| {
                    let form = cx.new(|cx| SettingsModal::new(settings, path, w, cx));
                    form.update(cx, |view, cx| view.attach(section, w, cx));
                    cx.new(|cx| Root::new(form, w, cx))
                })
                .await;
            if let Err(error) = this.update_in(cx, |this, main, cx| {
                this.settings_window.opening = false;
                let handle = match opened {
                    Ok(handle) => handle,
                    Err(error) => {
                        this.settings_window_error(format!("无法打开设置窗口：{error}"), cx);
                        return;
                    }
                };
                let form = handle
                    .read(cx)
                    .expect("刚创建的设置窗口已丢失")
                    .view()
                    .clone()
                    .downcast::<SettingsModal>()
                    .expect("设置窗口的根视图类型不符");
                // 观察者必须绑定主窗口，避免主工作区的命令拿到设置窗口的焦点与视图树。
                cx.observe_in(&form, main, Self::handle_settings_modal_changed)
                    .detach();
                this.settings_window.handle = Some(handle);
                this.settings_modal = Some(form);
                if from_status_menu
                    && let Err(error) =
                        handle.update(cx, |_, w, cx| activate_status_menu_settings(w, cx))
                {
                    this.settings_window_error(format!("无法激活设置窗口：{error}"), cx);
                }
                this.sync_notice_settings(cx);
                this.sync_notification_foreground(main, cx);
                this.refresh_notification_permission(false, cx);
                cx.notify();
            }) {
                eprintln!("[设置] 无法关联主窗口：{error}");
            }
        })
        .detach();
    }

    fn settings_window_error(&mut self, text: String, cx: &mut Context<Self>) {
        eprintln!("[设置] {text}");
        self.download_message = Some(DownloadMessage {
            is_error: true,
            text,
        });
        cx.notify();
    }

    pub(super) fn settings_in_front(&self, cx: &App) -> bool {
        self.settings_modal
            .as_ref()
            .is_some_and(|form| form.read(cx).foreground())
    }

    /// 关闭前在同一轮事件中复核修改状态，保证队列写盘期间无法再更改偏好。
    pub(super) fn close_settings_for_exit(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(reason) = self.settings_exit_blocker(cx) {
            return Err(reason.into());
        }
        self.remove_settings(cx)
    }

    fn remove_settings(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if let Some(handle) = self.settings_window.handle {
            handle
                .update(cx, |_, w, _| remove_settings_window(w))
                .map_err(|error| format!("无法关闭设置窗口：{error}"))?;
            self.settings_window.handle = None;
            self.settings_window.edited = false;
            self.settings_modal = None;
            cx.notify();
        }
        Ok(())
    }

    pub(super) fn settings_exit_blocker(&self, cx: &App) -> Option<&'static str> {
        if self.settings_window.opening {
            return Some("正在打开设置，请稍后重试。");
        }
        let form = self.settings_modal.as_ref()?.read(cx);
        if form.saving() {
            return Some("正在保存设置，请稍后重试。");
        }
        if form.has_changes(cx) && !form.closed() {
            return Some("设置尚未保存。请按 ⌘, 打开设置，保存或放弃更改后重试。");
        }
        None
    }

    fn handle_settings_modal_changed(
        &mut self,
        modal: Entity<SettingsModal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_modal.as_ref() != Some(&modal) {
            return;
        }
        let (command, saved, closed, section) = modal.update(cx, |m, _| {
            (m.take_command(), m.take_saved(), m.closed(), m.section())
        });
        self.settings_window.last_section = Some(section);
        let edited = modal.read(cx).has_changes(cx);
        if !closed
            && self.settings_window.edited != edited
            && let Some(handle) = self.settings_window.handle
        {
            match handle.update(cx, |_, w, _| w.set_window_edited(edited)) {
                Ok(()) => self.settings_window.edited = edited,
                Err(error) => {
                    self.settings_window_error(format!("无法更新设置窗口状态：{error}"), cx)
                }
            }
        }
        self.sync_app_menus(cx);
        if let Some(command) = command {
            if command != SettingsCommand::NotificationSettings {
                if self.transfers_expanded {
                    self.dismiss_transfers(window, cx);
                }
                if self.any_overlay_open() {
                    modal.update(cx, SettingsModal::command_blocked);
                    return;
                }
                window.activate_window();
            }
            match command {
                SettingsCommand::NotificationSettings => {
                    cx.open_url(object_storage_macos::notifications::SETTINGS_URL)
                }
                SettingsCommand::CheckUpdate => self.open_update_check(window, cx),
                SettingsCommand::ReleaseNotes => self.show_current_release(window, cx),
                SettingsCommand::Migration => self.show_migration(window, cx),
            }
        }
        if let Some((settings, changed)) = saved {
            let enable = self.settings.transfer_notifications != settings.transfer_notifications
                && settings.transfer_notifications != TransferNotifications::Off;
            self.settings = settings;
            if self.settings.notification_offer_dismissed {
                self.transfer_panel.notice.offer = false;
            }
            if enable {
                self.refresh_notification_permission(true, cx);
            }
            crate::theme::apply_settings(&self.settings, Some(window), cx);
            self.engine.set_bandwidth(
                self.settings.upload_limit_kib,
                self.settings.download_limit_kib,
            );
            self.configure_status_item(window, cx);
            self.engine
                .set_max_parallel(self.settings.transfer_concurrency as usize);
            if changed
                && !closed
                && let Some(handle) = self.settings_window.handle
                && let Err(error) = handle.update(cx, |_, w, _| w.resize(section.window_size()))
            {
                self.settings_window_error(format!("无法调整设置窗口尺寸：{error}"), cx);
            }
            cx.notify();
        }
        if closed && let Err(error) = self.remove_settings(cx) {
            self.settings_window_error(error, cx);
        }
        self.sync_notification_foreground(window, cx);
    }
}

fn activate_status_menu_settings(window: &Window, cx: &App) {
    // 原生窗口激活在前台队列执行。先把设置窗口置前，再激活应用，
    // 避免在设置尚未置前时把主窗带到前台。
    window.activate_window();
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = cx.update(|_, cx| cx.activate(true)) {
                eprintln!("[设置] 无法切换到设置窗口：{error}");
            }
        })
        .detach();
}

#[allow(unexpected_cfgs)] // objc 0.2 的 msg_send! 内部检查已废弃的 cargo-clippy feature。
fn remove_settings_window(window: &mut Window) {
    // 移除 GPUI 窗口会立即释放 NSWindow；关闭动画未结束时释放会留下静止的窗口残影。
    #[cfg(not(test))]
    {
        use objc::{msg_send, sel, sel_impl};
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let raw = HasWindowHandle::window_handle(window)
            .expect("设置窗口缺少原生句柄")
            .as_raw();
        let RawWindowHandle::AppKit(handle) = raw else {
            unreachable!("仅支持 AppKit")
        };
        // SAFETY: 从主线程上的有效 NSView 临时取得所属 NSWindow，不持有或跨线程传递指针。
        unsafe {
            let view = handle.ns_view.as_ptr() as *mut objc::runtime::Object;
            let win: *mut objc::runtime::Object = msg_send![view, window];
            assert!(!win.is_null(), "设置视图未绑定窗口");
            let _: () = msg_send![win, setAnimationBehavior: 1i64];
        }
    }
    window.remove_window();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Focusable;

    fn main_workspace(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let view = cx.new(|cx| WorkspaceView::for_test(services, cx));
        let (_, main) = cx.add_window_view(|w, cx| {
            let (_, termination) = tokio::sync::mpsc::unbounded_channel();
            view.update(cx, |v, cx| v.attach_window(None, termination, w, cx));
            w.focus(&view.focus_handle(cx), cx);
            Root::new(view.clone(), w, cx)
        });
        main.update(|w, _| w.activate_window());
        main.run_until_parked();
        (view, main)
    }

    #[gpui::test]
    fn settings_menu_and_shortcut_survive_sidebar_focus_changes(cx: &mut gpui::TestAppContext) {
        let (view, main) = main_workspace(cx);
        assert!(main.cx.update(|app| app.is_action_available(&OpenSettings)));

        main.simulate_keystrokes("tab cmd-alt-s");
        main.run_until_parked();
        assert!(view.read_with(main, |v, _| v.sidebar_collapsed));
        assert!(
            main.cx.update(|app| app.is_action_available(&OpenSettings)),
            "折叠侧栏后原生菜单必须允许打开设置"
        );
        assert!(
            main.cx
                .update(|app| app.is_action_available(&FocusObjectSearch)),
            "工作区快捷键要跟随保留下来的焦点"
        );
        main.simulate_keystrokes("cmd-,");
        main.run_until_parked();
        assert!(view.read_with(main, |v, _| v.settings_modal.is_some()));
    }

    #[gpui::test]
    fn settings_command_respects_a_pending_confirmation(cx: &mut gpui::TestAppContext) {
        let (view, main) = main_workspace(cx);
        let mut choice = main.update(|w, app| {
            view.update(app, |v, cx| {
                v.prompt_sheet(
                    w,
                    cx,
                    "test-confirmation",
                    PromptTone::Warning,
                    Icon::new(IconName::TriangleAlert),
                    "确认？",
                    "请先处理当前操作。",
                    None,
                    vec![PromptButtonSpec::new("取消", PromptButtonStyle::Ghost)],
                    0,
                )
            })
        });
        main.run_until_parked();
        main.simulate_keystrokes("cmd-,");
        main.deactivate_window();
        main.cx.update(|app| app.dispatch_action(&OpenSettings));
        main.run_until_parked();
        view.read_with(main, |v, app| {
            assert!(v.pending_prompt.is_some());
            assert!(v.settings_modal.is_none());
            assert_eq!(app.windows().len(), 1);
        });
        assert_eq!(choice.try_recv().unwrap(), None);
        main.update(|w, _| w.activate_window());
        main.simulate_keystrokes("escape");
        main.run_until_parked();
        assert_eq!(choice.try_recv().unwrap(), Some(0));
    }

    #[gpui::test]
    fn status_menu_settings_opens_and_reuses_window_without_resolving_prompt(
        cx: &mut gpui::TestAppContext,
    ) {
        use object_storage_macos::status::Command;

        let (view, main) = main_workspace(cx);
        let mut choice = main.update(|w, app| {
            view.update(app, |v, cx| {
                v.settings.show_transfer_status = true;
                v.prompt_sheet(
                    w,
                    cx,
                    "test-confirmation",
                    PromptTone::Warning,
                    Icon::new(IconName::TriangleAlert),
                    "确认操作？",
                    "可稍后回到工作区处理。",
                    None,
                    vec![PromptButtonSpec::new("取消", PromptButtonStyle::Ghost)],
                    0,
                )
            })
        });
        main.run_until_parked();
        assert_eq!(main.cx.update(|app| app.windows().len()), 1);
        let initial_focus = main.update(|window, app| window.focused(app));
        assert!(initial_focus.is_some());
        main.deactivate_window();
        main.update(|window, app| {
            view.update(app, |v, cx| {
                v.handle_status_item_command(Command::Settings, window, cx);
                v.handle_status_item_command(Command::Settings, window, cx);
            });
        });
        main.run_until_parked();
        let (handle, form) = view.read_with(main, |v, app| {
            let handle = v.settings_window.handle.expect("应打开独立设置窗口");
            assert_eq!(app.active_window(), Some(handle.into()));
            assert_eq!(app.windows().len(), 2);
            assert!(v.pending_prompt.is_some());
            (handle, v.settings_modal.clone().unwrap())
        });
        assert_eq!(choice.try_recv().unwrap(), None);

        let mut prefs = gpui::VisualTestContext::from_window(handle.into(), &main.cx);
        prefs.update(|window, app| {
            form.update(app, |f, cx| {
                f.switch_section(SettingsSection::Appearance, window, cx)
            });
        });
        #[cfg(debug_assertions)]
        {
            prefs.run_until_parked();
            let dark = prefs.debug_bounds("appearance-dark").unwrap();
            prefs.simulate_click(dark.center(), gpui::Modifiers::default());
            prefs.run_until_parked();
            assert!(form.read_with(&prefs, |f, app| f.has_changes(app)));
        }
        prefs.deactivate_window();
        main.update(|window, app| {
            view.update(app, |v, cx| {
                v.handle_status_item_command(Command::Settings, window, cx);
            });
        });
        main.run_until_parked();
        view.read_with(main, |v, app| {
            assert_eq!(app.active_window(), Some(handle.into()));
            assert_eq!(app.windows().len(), 2);
            assert_eq!(v.settings_modal.as_ref(), Some(&form));
            assert_eq!(form.read(app).section(), SettingsSection::Appearance);
            #[cfg(debug_assertions)]
            assert!(form.read(app).has_changes(app));
            assert!(v.pending_prompt.is_some());
        });
        assert_eq!(choice.try_recv().unwrap(), None);
        assert_eq!(
            main.update(|window, app| window.focused(app)),
            initial_focus
        );
        main.update(|window, _| window.activate_window());
        main.simulate_keystrokes("escape");
        main.run_until_parked();
        assert_eq!(choice.try_recv().unwrap(), Some(0));
    }

    #[gpui::test]
    fn settings_menu_opens_without_focused_controls_and_reuses_the_form(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, main) = main_workspace(cx);
        main.update(|window, cx| window.blur(cx));
        main.run_until_parked();
        main.update(|window, app| assert!(window.focused(app).is_none()));
        main.cx.update(|app| {
            assert!(app.active_window().is_some());
            assert!(app.is_action_available(&OpenSettings));
            app.dispatch_action(&OpenSettings);
        });
        main.run_until_parked();
        let (handle, form) = view.read_with(main, |v, app| {
            assert_eq!(app.windows().len(), 2);
            (
                v.settings_window.handle.unwrap(),
                v.settings_modal.clone().unwrap(),
            )
        });
        let mut prefs = gpui::VisualTestContext::from_window(handle.into(), &main.cx);
        prefs.update(|w, app| {
            // 测试平台创建窗口时不会自动激活，先模拟用户切入设置再离开。
            w.activate_window();
            form.update(app, |f, cx| {
                f.switch_section(SettingsSection::Appearance, w, cx)
            });
        });
        assert_eq!(
            main.cx.update(|app| app.active_window()),
            Some(handle.into())
        );
        prefs.deactivate_window();
        main.cx.update(|app| {
            assert!(app.active_window().is_none());
            assert!(app.is_action_available(&OpenSettings));
            app.dispatch_action(&OpenSettings);
        });
        main.run_until_parked();
        view.read_with(main, |v, app| {
            assert_eq!(app.active_window(), Some(handle.into()));
            assert_eq!(v.settings_modal.as_ref(), Some(&form));
            assert_eq!(form.read(app).section(), SettingsSection::Appearance);
            assert_eq!(app.windows().len(), 2);
        });
    }

    #[gpui::test]
    fn settings_has_one_window_and_reopens_the_last_section(cx: &mut gpui::TestAppContext) {
        let (workspace, main) = main_workspace(cx);
        main.update(|w, app| {
            workspace.update(app, |view, cx| {
                view.handle_open_settings(&OpenSettings, w, cx);
                view.handle_open_settings(&OpenSettings, w, cx);
                assert!(view.settings_window.opening);
                assert!(view.settings_exit_blocker(cx).is_some());
            });
        });
        main.run_until_parked();
        let (handle, form) = workspace.read_with(main, |view, cx| {
            assert_eq!(cx.windows().len(), 2);
            assert!(!view.any_overlay_open());
            assert!(view.settings_exit_blocker(cx).is_none());
            let form = view.settings_modal.clone().unwrap();
            assert_eq!(form.read(cx).section(), SettingsSection::General);
            (view.settings_window.handle.unwrap(), form)
        });
        let mut prefs = gpui::VisualTestContext::from_window(handle.into(), &main.cx);
        prefs.update(|w, app| {
            form.update(app, |form, cx| {
                form.switch_section(SettingsSection::Appearance, w, cx)
            });
        });
        assert_eq!(prefs.window_title().as_deref(), Some("外观"));
        #[cfg(debug_assertions)]
        {
            prefs.run_until_parked();
            let titlebar = prefs
                .debug_bounds("settings-window-title")
                .expect("设置窗口标题栏可拖动");
            let frame = prefs.update(|w, _| w.viewport_size());
            assert_eq!(titlebar.size.width, frame.width);
            assert_eq!(titlebar.size.height, px(32.));
        }
        main.dispatch_action(OpenTransferDrawer);
        main.run_until_parked();
        assert!(workspace.read_with(main, |view, _| view.transfers_expanded));
        main.dispatch_action(OpenTransferDrawer);
        main.run_until_parked();
        assert!(!workspace.read_with(main, |view, _| view.transfers_expanded));
        #[cfg(debug_assertions)]
        {
            prefs.run_until_parked();
            let thumb = prefs
                .debug_bounds("appearance-dark")
                .expect("深色缩略图可点击");
            assert_eq!(thumb.size, gpui::size(px(84.), px(56.)));
            prefs.simulate_click(thumb.center(), gpui::Modifiers::default());
            prefs.run_until_parked();
            workspace.read_with(main, |view, app| {
                assert!(view.settings_exit_blocker(app).is_some());
                assert!(view.settings_window.edited);
                assert_eq!(
                    view.settings.appearance_mode,
                    object_storage_persistence::AppearanceMode::System
                );
            });
            assert!(!prefs.simulate_close());
            prefs.run_until_parked();
            assert!(prefs.has_pending_prompt());
            prefs.simulate_prompt_answer("取消");
            prefs.run_until_parked();
            assert!(form.read_with(&prefs, |f, app| f.has_changes(app)));
            prefs.dispatch_action(SaveTextObject);
            prefs.run_until_parked();
            assert!(
                form.read_with(&prefs, |f, app| f.has_changes(app)),
                "对象菜单不能提交设置"
            );
            workspace.update(main, |view, cx| {
                assert!(view.close_settings_for_exit(cx).is_err());
                view.details_overlay_open = true;
            });
            form.update(&mut prefs, |f, cx| {
                f.request_command(SettingsCommand::Migration, cx)
            });
            prefs.run_until_parked();
            workspace.update(main, |view, _| {
                assert!(view.details_overlay_open && !view.release.open());
                view.details_overlay_open = false;
            });
            prefs.simulate_keystrokes("cmd-s");
            prefs.run_until_parked();
            workspace.read_with(main, |view, app| {
                assert!(view.settings_exit_blocker(app).is_none());
                assert!(!view.settings_window.edited);
                assert_eq!(
                    view.settings.appearance_mode,
                    object_storage_persistence::AppearanceMode::Dark
                );
            });
        }
        main.dispatch_action(OpenSettings);
        main.run_until_parked();
        assert_eq!(
            workspace.read_with(main, |view, _| view.settings_modal.clone()),
            Some(form)
        );
        prefs.simulate_keystrokes("cmd-w");
        main.run_until_parked();
        workspace.read_with(main, |view, app| {
            assert!(view.settings_modal.is_none());
            assert_eq!(app.windows().len(), 1);
        });
        main.simulate_keystrokes("cmd-,");
        main.run_until_parked();
        workspace.read_with(main, |view, app| {
            assert_eq!(
                view.settings_modal.as_ref().unwrap().read(app).section(),
                SettingsSection::Appearance
            );
            assert_eq!(app.windows().len(), 2);
        });
        let handle = workspace.read_with(main, |view, _| view.settings_window.handle.unwrap());
        let mut reopened = gpui::VisualTestContext::from_window(handle.into(), &main.cx);
        reopened.simulate_close();
        main.run_until_parked();
        workspace.read_with(main, |view, app| {
            assert!(view.settings_modal.is_none());
            assert_eq!(app.windows().len(), 1);
        });
    }
}
