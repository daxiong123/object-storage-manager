//! 查看版本、手动检查以及准备安装。只有 Ready 的已校验包可进入安装。
use super::*;
use crate::actions::OpenReleaseNotes;
use gpui::{FontWeight, ListAlignment, ListState};
use object_storage_app::release_notes;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Current,
    Check,
    Migration,
}

pub(in crate::workspace) struct ReleasePanel {
    mode: Option<Mode>,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    needs_focus: bool,
    version: String,
    generation: u64,
    scroll: ListState,
    content: Vec<notes::Paragraph>,
    loading: bool,
    warning: Option<String>,
    pub installed: bool,
}

impl ReleasePanel {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            mode: None,
            focus,
            previous: None,
            needs_focus: false,
            version: String::new(),
            generation: 0,
            scroll: ListState::new(0, ListAlignment::Top, px(60.)),
            content: vec![],
            loading: false,
            warning: None,
            installed: false,
        }
    }
    pub fn open(&self) -> bool {
        self.mode.is_some()
    }
    pub(in crate::workspace) fn invalidate_package(&mut self) {
        self.generation += 1;
        self.version.clear();
        self.warning = None;
        self.replace(Vec::new());
    }
    pub(super) fn checking(&self) -> bool {
        self.mode == Some(Mode::Check)
    }
    fn replace(&mut self, lines: Vec<notes::Paragraph>) {
        self.scroll.reset(lines.len());
        self.content = lines;
        self.loading = false;
    }
}

fn target(mode: Mode, state: &UpdateState) -> Option<&str> {
    match (mode, state) {
        (Mode::Migration, _) => Some("1.0.0"),
        (Mode::Current, _) | (Mode::Check, UpdateState::UpToDate) => Some(APP_VERSION),
        (Mode::Check, UpdateState::Ready { version, .. }) => Some(version),
        _ => None,
    }
}

fn github_target(version: &str) -> bool {
    release_notes::local_candidate_notes(version).is_none()
}

impl WorkspaceView {
    pub(super) fn check_installed_version(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async { release_notes::take_installed(APP_VERSION) })
                .await;
            if let Err(error) = this.update(cx, |this, cx| match result {
                Ok(true) => {
                    this.release.installed = true;
                    cx.notify();
                }
                Ok(false) => {}
                Err(error) => {
                    eprintln!("[更新] 读取安装结果失败：{error}");
                    this.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: format!("无法确认上次更新结果：{error}"),
                    });
                    cx.notify();
                }
            }) {
                eprintln!("[更新] 无法回填安装结果：{error}");
            }
        })
        .detach();
    }

    pub(in crate::workspace) fn handle_open_release_notes(
        &mut self,
        _: &OpenReleaseNotes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.any_overlay_open() {
            self.show_current_release(window, cx);
        }
    }

    pub(in crate::workspace) fn show_current_release(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_release(Mode::Current, window, cx);
    }

    pub(in crate::workspace) fn show_migration(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_release(Mode::Migration, window, cx);
    }

    pub(super) fn show_update_failure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_release(Mode::Check, window, cx);
    }

    pub(in crate::workspace) fn open_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.release.open() {
            return;
        }
        self.start_update_check(true, cx);
        self.open_release(Mode::Check, window, cx);
    }

    fn open_release(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_prompt.is_some() || self.exit_busy {
            return;
        }
        self.release.previous = window.focused(cx);
        self.release.needs_focus = true;
        self.release.mode = Some(mode);
        self.release.warning = None;
        self.release.replace(Vec::new());
        self.release.generation += 1;
        if mode == Mode::Migration {
            self.release.version = "1.0.0".into();
            self.release.replace(notes::parse("### 从 CloudStorage 0.6.0 迁移\n旧版不能通过应用内更新跨越应用包名和标识变更。\n- 先在旧版完成传输或暂停并退出，保留已有账号和数据。\n- 从 GitHub 下载 Stratum，解压后将 Stratum.app 拖入「应用程序」。\n- 首次启动会尝试迁入旧版账号与设置。核对存储空间、队列和钥匙串授权后，再移除旧应用。\n之后的版本可用 Stratum 的「检查更新」。"));
        } else if let Some(version) = target(mode, &self.update_state).map(str::to_owned) {
            self.fetch_release_notes(version, cx);
        }
        cx.notify();
    }

    pub(in crate::workspace) fn close_release(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.release.mode = None;
        self.release.generation += 1;
        self.release.loading = false;
        self.release.content.clear();
        if let Some(previous) = self.release.previous.take() {
            window.focus(&previous, cx);
        } else {
            self.restore_workspace_focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn sync_check_result(&mut self, cx: &mut Context<Self>) {
        if self.release.checking()
            && let Some(version) = target(Mode::Check, &self.update_state).map(str::to_owned)
        {
            self.fetch_release_notes(version, cx);
        }
    }

    fn fetch_release_notes(&mut self, version: String, cx: &mut Context<Self>) {
        self.release.generation += 1;
        let generation = self.release.generation;
        self.release.version = version.clone();
        self.release.warning = None;
        self.release.replace(Vec::new());
        self.release.loading = true;
        let services = self.services.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    services
                        .release_notes(&version)
                        .map(|note| (notes::parse(&note.body), note.offline_reason))
                })
                .await;
            if let Err(error) = this.update(cx, |this, cx| {
                if !this.release.open() || this.release.generation != generation {
                    return;
                }
                match result {
                    Ok((lines, offline)) if !lines.is_empty() => {
                        this.release.replace(lines);
                        this.release.warning = offline.map(|reason| {
                            eprintln!("[更新] 使用 v{} 的同版副本：{reason}", this.release.version);
                            "暂时无法连接 GitHub，正在显示此版本的本地副本。".into()
                        });
                    }
                    result => {
                        let reason = result.err().unwrap_or_else(|| "正文为空".into());
                        eprintln!("[更新] 无法读取 v{} 正文：{reason}", this.release.version);
                        this.release.loading = false;
                        this.release.warning =
                            Some("此版本的更新说明暂不可用，可在 GitHub 查看完整更新日志。".into());
                    }
                }
                cx.notify();
            }) {
                eprintln!("[更新] 说明未送达：{error}");
            }
        })
        .detach();
    }

    fn open_release_url(&mut self, version: &str, cx: &mut Context<Self>) {
        match release_notes::url(version) {
            Ok(url) => cx.open_url(&url),
            Err(error) => {
                eprintln!("[更新] 拒绝无效版本链接：{error}");
                self.release.warning = Some(error);
                cx.notify();
            }
        }
    }

    fn install_ready_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_prompt.is_some() || self.exit_busy {
            return;
        }
        let UpdateState::Ready { version, prepared } = &self.update_state else {
            return;
        };
        if !self.release.checking()
            || self.release.version != *version
            || prepared.version != *version
        {
            return;
        }
        let prepared = prepared.clone();
        self.consume_transfers(cx);
        if let Some(drafts) = self.exit_drafts(cx) {
            let rx = self.prompt_sheet(
                window,
                cx,
                "install-draft",
                PromptTone::Warning,
                Icon::new(IconName::TriangleAlert),
                format!("安装前请先处理 {} 份未上传的草稿", drafts.count()),
                "重启会清除未上传的草稿。请返回编辑器保存或放弃更改，然后重新开始安装。",
                None,
                vec![
                    PromptButtonSpec::new("取消", PromptButtonStyle::Outline),
                    PromptButtonSpec::new("返回编辑器", PromptButtonStyle::Primary),
                ],
                0,
            );
            cx.spawn_in(window, async move |this, cx| {
                match rx.await {
                    Ok(0) => return,
                    Ok(1) => {}
                    other => {
                        eprintln!("[更新] 无效的草稿处理选择：{other:?}");
                        return;
                    }
                }
                if let Err(error) = this.update_in(cx, |this, w, cx| {
                    this.close_release(w, cx);
                    this.return_to_preview_draft(w, cx);
                }) {
                    eprintln!("[更新] 无法返回草稿编辑器：{error}");
                }
            })
            .detach();
            return;
        }
        self.begin_exit(quit::ExitAction::Install(prepared), None, window, cx);
    }

    pub(in crate::workspace) fn render_installed_notice(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = theme::app_colors(theme.mode);
        h_flex()
            .absolute()
            .top(px(56.))
            .right(px(16.))
            .p(px(12.))
            .gap(px(12.))
            .occlude()
            .rounded(tokens::radius_lg())
            .shadow(theme::pop_shadow(theme.mode))
            .bg(c.popover)
            .border_1()
            .border_color(c.border)
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(tokens::text(13.))
                            .child(format!("已更新至 {APP_VERSION}")),
                    )
                    .child(
                        div()
                            .text_size(tokens::text(12.))
                            .text_color(c.muted_foreground)
                            .child("本版的新功能和改进已就绪。"),
                    ),
            )
            .child(
                ui::btn_secondary_sm(cx, "installed-notes", "查看本版更新")
                    .tooltip(if github_target(APP_VERSION) {
                        "在 GitHub 打开已安装版本"
                    } else {
                        "查看本地候选版说明"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.release.installed = false;
                        if github_target(APP_VERSION) {
                            this.open_release_url(APP_VERSION, cx);
                        } else {
                            this.show_current_release(window, cx);
                        }
                        cx.notify();
                    })),
            )
            .child(
                ui::icon_button_sm(
                    "dismiss-installed",
                    Icon::new(IconName::Close),
                    "关闭更新提示",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.release.installed = false;
                    cx.notify();
                })),
            )
    }

    pub(in crate::workspace) fn render_release(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.release.needs_focus {
            window.focus(&self.release.focus, cx);
            self.release.needs_focus = false;
        }
        let c = theme::app_colors(theme.mode);
        let mode = self.release.mode.expect("仅在打开后渲染版本面板");
        let state = &self.update_state;
        let ready = mode == Mode::Check && matches!(state, UpdateState::Ready { .. });
        let current = target(mode, state);
        let failed = mode == Mode::Check && matches!(state, UpdateState::Failed { .. });
        let (title, subtitle) = match (mode, state) {
            (Mode::Current, _) => ("本版本更新内容", format!("Stratum v{APP_VERSION}")),
            (Mode::Migration, _) => ("旧版迁移", "CloudStorage 0.6.0  →  Stratum".into()),
            (Mode::Check, UpdateState::Ready { version, .. }) => {
                ("Stratum 有新版本", format!("{APP_VERSION}   →   {version}"))
            }
            (Mode::Check, UpdateState::UpToDate) => {
                ("已是最新版本", format!("Stratum v{APP_VERSION}"))
            }
            (Mode::Check, UpdateState::Failed { .. }) => {
                ("检查更新失败", format!("已安装 Stratum v{APP_VERSION}"))
            }
            (Mode::Check, UpdateState::Downloading { version }) => {
                ("正在下载更新", format!("Stratum v{version}"))
            }
            _ => ("正在检查更新", format!("Stratum v{APP_VERSION}")),
        };
        let mut card = overlay::surface(theme)
            .w_full()
            .max_w(px(496.))
            .min_h_0()
            .max_h(window.viewport_size().height - px(48.))
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .items_start()
                    .px(px(20.))
                    .py(px(16.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_size(tokens::text(16.))
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(tokens::text(13.))
                                    .text_color(c.muted_foreground)
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        ui::icon_button_sm("release-close", Icon::new(IconName::Close), "关闭")
                            .on_click(cx.listener(|this, _, w, cx| this.close_release(w, cx))),
                    ),
            );
        if self.release.loading || (current.is_none() && !failed) {
            card = card.child(
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(tokens::gap_item())
                    .p(tokens::pad_sheet())
                    .text_size(tokens::text(13.))
                    .text_color(c.muted_foreground)
                    .child(Spinner::new().with_size(Size::Small))
                    .child(if self.release.loading {
                        "正在读取更新说明…"
                    } else {
                        "完成后可以在标题栏查看结果。"
                    }),
            );
        }
        if failed && let UpdateState::Failed { message } = state {
            card = card.child(
                div()
                    .id("update-failure")
                    .w_full()
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .p(px(20.))
                    .text_size(tokens::text(13.))
                    .text_color(c.danger)
                    .child(message.clone()),
            );
        }
        if let Some(warning) = self.release.warning.clone() {
            card =
                card.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .items_center()
                        .gap(tokens::gap_item())
                        .px(tokens::pad_sheet())
                        .py(tokens::pad_ctrl())
                        .child(
                            div()
                                .flex_1()
                                .text_color(c.muted_foreground)
                                .text_size(tokens::text(12.))
                                .child(warning),
                        )
                        .child(ui::btn_text_link(cx, "retry-release", "重试").on_click(
                            cx.listener(|this, _, _, cx| {
                                this.fetch_release_notes(this.release.version.clone(), cx);
                                cx.notify();
                            }),
                        )),
                );
        }
        if !self.release.content.is_empty() {
            card = card.child(
                gpui::list(
                    self.release.scroll.clone(),
                    cx.processor(|this, ix: usize, _, cx| {
                        this.release.content[ix].render(cx.theme())
                    }),
                )
                .w_full()
                .min_h_0()
                .h(px(270.))
                .py(px(12.)),
            );
        }
        if ready {
            let n = self.transfer_panel.activity.active;
            let drafts = self.has_unsaved_preview_drafts(cx);
            if n > 0 || drafts {
                let warning = if drafts {
                    "有未上传的草稿，请先保存或放弃修改再安装。".into()
                } else {
                    format!(
                        "{n} 项传输尚未结束。安装前会保存队列，重启后继续，手动暂停的任务保持暂停。"
                    )
                };
                card = card.child(
                    div()
                        .mx(tokens::pad_sheet())
                        .my(tokens::gap_compact())
                        .p(tokens::pad_ctrl())
                        .rounded(tokens::radius())
                        .border_1()
                        .border_color(c.warning_border)
                        .bg(c.warning_soft)
                        .text_color(c.warning)
                        .text_size(tokens::text(12.))
                        .flex_shrink_0()
                        .child(warning),
                );
            }
            card = card.child(
                div()
                    .px(px(20.))
                    .py(px(12.))
                    .flex_shrink_0()
                    .text_color(c.muted_foreground)
                    .text_size(tokens::text(12.))
                    .child("安装包已通过校验，安装后会自动重启。"),
            );
        }
        let mut footer = h_flex()
            .w_full()
            .items_center()
            .gap(tokens::gap_item())
            .px(tokens::pad_sheet())
            .py(tokens::pad_ctrl())
            .border_t_1()
            .border_color(c.border)
            .flex_shrink_0();
        if let Some(version) = current.filter(|v| github_target(v)).map(str::to_owned) {
            let link = if mode == Mode::Migration {
                "下载 Stratum ↗"
            } else {
                "完整更新日志 ↗"
            };
            footer = footer.child(
                ui::btn_text_link(cx, "release-github", link)
                    .tooltip(format!("在 GitHub 打开 v{version}"))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.open_release_url(&version, cx)),
                    ),
            );
        }
        footer = footer.child(div().flex_1());
        if ready {
            footer = footer
                .child(
                    ui::btn_ghost(cx, "release-later", "稍后")
                        .on_click(cx.listener(|this, _, w, cx| this.close_release(w, cx))),
                )
                .child(
                    ui::btn_primary(cx, "release-install", "立即重启并安装")
                        .disabled(self.exit_busy || self.preview_recovery_in_progress())
                        .on_click(cx.listener(|this, _, w, cx| this.install_ready_update(w, cx))),
                );
        } else {
            footer = footer.child(
                ui::btn_ghost(cx, "release-done", "关闭")
                    .on_click(cx.listener(|this, _, w, cx| this.close_release(w, cx))),
            );
            if failed {
                footer = footer.child(
                    ui::btn_primary(cx, "release-check-retry", "重新检查")
                        .on_click(cx.listener(|this, _, _, cx| this.start_update_check(true, cx))),
                );
            }
        }
        overlay::sheet_mask(theme)
            .key_context("ActivityPanel")
            .tab_group()
            .focus_trap("release-panel", &self.release.focus)
            .on_action(cx.listener(|this, _: &UnifiedDismiss, w, cx| this.close_release(w, cx)))
            .child(card.child(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn quit_for_install_must_return_to_draft_before_installing(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.preview_overlay_open = true;
                v.preview_text = Some("base".into());
                v.text_editor = Some(cx.new(|cx| EditorState::new(w, cx).default_value("dirty")));
                v.update_state = UpdateState::Ready {
                    version: "2.3.4".into(),
                    prepared: PreparedUpdate {
                        version: "2.3.4".into(),
                        app_path: "next".into(),
                        target_bundle: "old".into(),
                        cleanup_dir: "tmp".into(),
                    },
                };
                v.release.mode = Some(Mode::Check);
                v.release.version = "2.3.4".into();
                w.focus(&v.release.focus, cx);
                v.install_ready_update(w, cx);
                assert_eq!(
                    v.pending_prompt.as_ref().unwrap().id.as_ref(),
                    "install-draft"
                );
                assert!(!v.exit_busy);
            });
            _ = w.draw(cx);
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                assert!(v.release.checking() && v.pending_prompt.is_none());
                assert!(v.release.focus.is_focused(w));
                assert!(v.preview_text_dirty(cx));
                v.install_ready_update(w, cx);
                v.resolve_prompt(1, w, cx);
            })
        });
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert!(!v.exit_busy && !v.release.open());
            assert!(v.pending_prompt.is_none());
            assert!(v.preview_text_dirty(cx));
            assert!(matches!(v.update_state, UpdateState::Ready { .. }));
        });
    }

    #[test]
    fn github_destinations_distinguish_installed_and_prepared_versions() {
        assert!(!github_target("1.1.0-rc.1"));
        assert!(!github_target("1.1.0-rc.2"));
        assert!(!github_target("1.1.0-rc.3"));
        assert!(github_target("1.1.0"));
        assert!(github_target("1.0.0"));
        let state = UpdateState::Ready {
            version: "2.3.4".into(),
            prepared: PreparedUpdate {
                version: "2.3.4".into(),
                app_path: "next".into(),
                target_bundle: "old".into(),
                cleanup_dir: "tmp".into(),
            },
        };
        assert_eq!(target(Mode::Current, &state), Some(APP_VERSION));
        assert_eq!(target(Mode::Check, &state), Some("2.3.4"));
        assert_eq!(target(Mode::Migration, &state), Some("1.0.0"));
        assert_eq!(
            target(
                Mode::Check,
                &UpdateState::Failed {
                    message: "未通过校验".into()
                }
            ),
            None
        );
    }
}
