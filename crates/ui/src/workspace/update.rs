//! 自动更新 UI 接线：后台检查、下载状态、安装确认与重启前传输落盘。

use std::time::Duration;

use object_storage_app::{APP_VERSION, PreparedUpdate, UpdateCheck, update_unavailable_reason};

use gpui::Hsla;
use gpui_component::button::ButtonCustomVariant;

use super::*;
use crate::theme;

/// 自动更新状态机。自动检查失败不打扰用户；手动检查才显示失败/已是最新。
#[derive(Debug, Clone)]
pub(super) enum UpdateState {
    Idle,
    Checking {
        manual: bool,
    },
    Downloading {
        version: String,
    },
    Ready {
        version: String,
        prepared: PreparedUpdate,
    },
    UpToDate,
    Failed {
        message: String,
    },
}

impl WorkspaceView {
    /// 启动自动检查：延迟 5 秒让首屏先出来，之后每 30 分钟检查一次（对齐 Paseo）。
    ///
    /// 只在真实 `.app` bundle 中启用；开发期 `cargo run` 直接跳过，避免每次启动打网络。
    pub fn start_update_checker(&mut self, cx: &mut Context<Self>) {
        if update_unavailable_reason().is_some() {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            loop {
                let alive = this
                    .update(cx, |this, cx| this.maybe_start_auto_update_check(cx))
                    .is_ok();
                if !alive {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(30 * 60))
                    .await;
            }
        })
        .detach();
    }

    fn maybe_start_auto_update_check(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.update_state,
            UpdateState::Checking { .. }
                | UpdateState::Downloading { .. }
                | UpdateState::Ready { .. }
        ) {
            return;
        }
        self.start_update_check(false, cx);
    }

    /// 应用菜单 / 命令面板「检查更新」（无省略号：立即执行，不弹输入层）：Ready 直接弹安装确认，否则发起显式检查。
    pub(super) fn handle_check_for_updates(
        &mut self,
        _: &CheckForUpdates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some()
            || self.palette.is_some()
            || self.account_modal.is_some()
            || self.settings_modal.is_some()
        {
            return;
        }
        if matches!(self.update_state, UpdateState::Ready { .. }) {
            self.prompt_install_update(window, cx);
            return;
        }
        if matches!(
            self.update_state,
            UpdateState::Checking { .. } | UpdateState::Downloading { .. }
        ) {
            return;
        }
        self.start_update_check(true, cx);
    }

    /// 检查 →（有更新时）后台下载 → 校验 → Ready。所有阻塞 IO 经后台执行器。
    pub(super) fn start_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(
            self.update_state,
            UpdateState::Checking { .. }
                | UpdateState::Downloading { .. }
                | UpdateState::Ready { .. }
        ) {
            return;
        }
        if let Some(reason) = update_unavailable_reason() {
            self.finish_update_check_error(reason, manual, cx);
            cx.notify();
            return;
        }
        self.update_state = UpdateState::Checking { manual };
        cx.notify();

        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let check = {
                let services = Arc::clone(&services);
                cx.background_executor()
                    .spawn(async move { services.check_for_update() })
                    .await
            };
            let manifest = match check {
                Ok(UpdateCheck::UpToDate { .. }) => {
                    this.update(cx, |this, cx| {
                        if manual {
                            this.update_state = UpdateState::UpToDate;
                            this.download_message = Some(DownloadMessage {
                                is_error: false,
                                text: format!("已是最新版本（v{APP_VERSION}）"),
                            });
                        } else {
                            this.update_state = UpdateState::Idle;
                        }
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Ok(UpdateCheck::Incompatible { required, current }) => {
                    let message = format!("更新需要 macOS {required}，当前系统为 {current}");
                    this.update(cx, |this, cx| {
                        this.finish_update_check_error(message, manual, cx);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Ok(UpdateCheck::Available(manifest)) => manifest,
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.finish_update_check_error(error.to_string(), manual, cx);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };

            let version = manifest.version.clone();
            let updated = this.update(cx, |this, cx| {
                this.update_state = UpdateState::Downloading {
                    version: version.clone(),
                };
                cx.notify();
            });
            if updated.is_err() {
                return;
            }

            let download = {
                let services = Arc::clone(&services);
                cx.background_executor()
                    .spawn(async move { services.download_and_prepare_update(&manifest) })
                    .await
            };
            match download {
                Ok(prepared) => {
                    let version = prepared.version.clone();
                    this.update(cx, |this, cx| {
                        this.update_state = UpdateState::Ready {
                            version: version.clone(),
                            prepared,
                        };
                        if manual {
                            this.download_message = Some(DownloadMessage {
                                is_error: false,
                                text: format!(
                                    "新版本 v{version} 已下载并校验，点击标题栏「更新到 {version}」安装"
                                ),
                            });
                        }
                        cx.notify();
                    })
                    .ok();
                }
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.finish_update_check_error(error.to_string(), manual, cx);
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    fn finish_update_check_error(
        &mut self,
        message: String,
        manual: bool,
        _cx: &mut Context<Self>,
    ) {
        if manual {
            self.update_state = UpdateState::Failed {
                message: message.clone(),
            };
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: message,
            });
        } else {
            eprintln!("[update] 自动检查失败：{message}");
            self.update_state = UpdateState::Idle;
        }
    }

    /// 顶栏右端更新条目（与传输胶囊并排，`gap 4`）：统一 26px 高 / `px 9` / 圆角 6 /
    /// 12px 500 字；按下阻断标题栏拖拽。design.md §3.15（`#updates` 定稿）：
    /// - 检查中（仅手动）/ 下载中：Ghost loading（12px spinner + muted 文案，不可点）；
    /// - Ready：唯一 Primary CTA（13px download 图标 +「更新到 vX」）；
    /// - UpToDate：`success_soft` + 6px success 圆点 + success 文案（非 Check 图标）；
    /// - Failed：`danger_soft` + 6px danger 圆点 + danger 文案（非 TriangleAlert 图标）。
    pub(super) fn render_update_entry(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let c = crate::theme::app_colors(theme.mode);
        let entry_height = px(26.);
        let loading_entry = |label: String| {
            Button::new("title-update")
                .ghost()
                .with_size(Size::Small)
                .h(entry_height)
                .px(px(9.))
                .rounded(px(6.))
                .loading(true)
                .disabled(true)
                .text_color(c.muted_foreground)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_size(tokens::text(12.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .child(label),
                )
        };
        match &self.update_state {
            UpdateState::Idle => None,
            UpdateState::Checking { manual } => {
                if !*manual {
                    return None;
                }
                Some(loading_entry("检查更新".into()).into_any_element())
            }
            UpdateState::Downloading { version } => {
                Some(loading_entry(format!("正在下载更新 {version}…")).into_any_element())
            }
            UpdateState::Ready { version, .. } => Some(
                Button::new("title-update")
                    .primary()
                    .with_size(Size::Small)
                    .h(entry_height)
                    .px(px(9.))
                    .gap(px(6.))
                    .rounded(px(6.))
                    .shadow(theme::primary_shadow(theme.mode))
                    .tooltip("下载并校验完成，点击安装并重启")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.prompt_install_update(window, cx)),
                    )
                    .child(
                        Icon::new(ui::download_icon())
                            .size(tokens::text(14.))
                            .flex_shrink_0(),
                    )
                    .child(
                        div()
                            .text_size(tokens::text(12.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(format!("更新到 {version}")),
                    )
                    .into_any_element(),
            ),
            UpdateState::UpToDate => Some(
                Self::soft_update_entry(
                    cx,
                    &theme,
                    c.success,
                    c.success_soft,
                    "已是最新版本",
                    Some("点击关闭提示".to_string()),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_state = UpdateState::Idle;
                    cx.notify();
                }))
                .into_any_element(),
            ),
            UpdateState::Failed { message } => Some(
                Self::soft_update_entry(
                    cx,
                    &theme,
                    c.danger,
                    c.danger_soft,
                    "检查更新失败",
                    Some(message.clone()),
                )
                .on_click(cx.listener(|this, _, _, cx| this.start_update_check(true, cx)))
                .into_any_element(),
            ),
        }
    }

    /// 柔底状态条目：`*_soft` 底 + 6px 语义圆点 + 同色文案；hover 微加深。
    fn soft_update_entry(
        cx: &mut Context<Self>,
        theme: &Theme,
        tone: Hsla,
        soft_bg: Hsla,
        label: &'static str,
        tooltip: Option<String>,
    ) -> Button {
        let variant = ButtonCustomVariant::new(cx)
            .color(gpui::transparent_black())
            .foreground(tone)
            .hover_foreground(tone)
            .hover(tone.opacity(if theme.mode.is_dark() { 0.24 } else { 0.16 }))
            .active(tone.opacity(if theme.mode.is_dark() { 0.30 } else { 0.22 }));
        let mut button = Button::new("title-update")
            .custom(variant)
            .with_size(Size::Small)
            .h(px(26.))
            .px(px(9.))
            .rounded(px(6.))
            .bg(soft_bg)
            .text_color(tone)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(ui::status_dot(tone))
                    .child(
                        div()
                            .text_size(tokens::text(12.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(label),
                    ),
            );
        if let Some(tooltip) = tooltip {
            button = button.tooltip(tooltip);
        }
        button
    }

    /// 安装确认：用户确认后，若传输活跃先走「暂停并持久化」，再启动 helper 退出。
    pub(super) fn prompt_install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let UpdateState::Ready { version, prepared } = self.update_state.clone() else {
            return;
        };
        if self.update_prompt_open
            || self.quit_prompt_open
            || self.delete_prompt_open
            || self.save_prompt_open
        {
            return;
        }
        let active_count = self
            .transfers
            .iter()
            .filter(|task| task.state.is_active())
            .count();
        let message = format!("安装新版本 v{version}？");
        let detail = "新版本已下载并通过 SHA-256 与签名校验；安装后应用会自动重启。";
        let note = (active_count > 0).then(|| {
            PromptNote::new(
                PromptNoteTone::Warning,
                format!(
                    "当前有 {active_count} 个传输任务，重启前会暂停并保存，下次启动后自动继续。"
                ),
            )
        });
        self.update_prompt_open = true;
        let rx = self.prompt_sheet(
            window,
            cx,
            "install-update-prompt",
            PromptTone::Success,
            ui::download_icon(),
            message,
            detail,
            note,
            vec![
                PromptButtonSpec::new("稍后", PromptButtonStyle::Ghost),
                PromptButtonSpec::new("立即重启并安装", PromptButtonStyle::Primary),
            ],
            0,
        );
        let engine = Arc::clone(&self.engine);
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let answer = match rx.await {
                Ok(answer) => answer,
                Err(_) => {
                    this.update(cx, |this, _| this.update_prompt_open = false)
                        .ok();
                    return;
                }
            };
            if answer != 1 {
                this.update(cx, |this, _| this.update_prompt_open = false)
                    .ok();
                return;
            }

            let active: Vec<TransferTask> = engine
                .snapshot()
                .into_iter()
                .filter(|task| task.state.is_active())
                .collect();
            if !active.is_empty() {
                engine.suspend_all();
                let services_for_regions = Arc::clone(&services);
                let items = persistable_from_snapshot(&engine.snapshot(), |account_id, bucket| {
                    services_for_regions.bucket_region(account_id, bucket)
                });
                let services_save = Arc::clone(&services);
                let saved = cx
                    .background_executor()
                    .spawn(async move { services_save.replace_transfers(&items) })
                    .await;
                if let Err(error) = saved {
                    engine.resume_all();
                    this.update(cx, |this, cx| {
                        this.update_prompt_open = false;
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: format!("保存传输队列失败，未安装更新：{error}"),
                        });
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            }

            let install = {
                let services = Arc::clone(&services);
                cx.background_executor()
                    .spawn(async move { services.install_prepared_update(&prepared) })
                    .await
            };
            match install {
                Ok(()) => {
                    cx.update(|cx| cx.quit());
                }
                Err(error) => {
                    engine.resume_all();
                    this.update(cx, |this, cx| {
                        this.update_prompt_open = false;
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: format!("未安装更新：{error}"),
                        });
                        cx.notify();
                    })
                    .ok();
                }
            }
        })
        .detach();
    }
}
