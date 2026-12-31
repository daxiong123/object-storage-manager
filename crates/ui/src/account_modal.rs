//! 账号模态：添加账号 / 修改账号信息（自建 overlay 模式，与命令面板同一机制）。
//!
//! 字段：服务商 / 名称 / AccessKey / SecretKey。SecretKey 用 `InputState::masked(true)`
//! 密码框展示；添加时必填，修改时留空表示保持原 Secret 不变。
//! 提交走后台执行器。Secret 只写入 Keychain，不写入数据库。
//!
//! 生命周期：WorkspaceView 创建实体并 observe；本视图置 `done`（保存/删除成功）或
//! `closed`（取消）后由 WorkspaceView 丢弃实体。保存/删除进行中（`busy()`）禁止关闭
//! ——后台任务完成前实体不能被丢弃，否则任务回写 `done` 时 WeakEntity 已失效，
//! 新账号会静默丢失刷新。
//!
//! 编辑模式左下角的「删除账号」将当前卡片切到
//! 确认态（`confirming_delete`）。确认后由本实体调用
//! `delete_account`（SQLite + Keychain），成功后以 `delete_result` 交回 WorkspaceView
//! 做选择/桶/对象/传输清理；失败退回表单并就地展示错误，关闭时由 WorkspaceView
//! 刷新账号列表。

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme, Disableable as _, Icon, IconName, Sizable as _, Size, Theme, button::Button,
    button::ButtonCustomVariant, button::ButtonVariants as _, h_flex, input::Input,
    input::InputState, v_flex,
};

use object_storage_app::{AccountUpdate, AppServices};
use object_storage_domain::{Account, ProviderKind};

use crate::actions::DismissModal;
use crate::theme;
use crate::tokens;
use crate::ui;
use crate::ui::overlay;

pub struct AccountModal {
    services: Arc<AppServices>,
    /// Some(account_id) = 修改模式；None = 添加模式。
    editing: Option<String>,
    /// 修改模式下的原显示名（删除确认用；不受输入框未保存改动影响）。
    original_name: Option<String>,
    /// 修改模式下该账号当前的活动传输数（删除确认提示）。
    active_transfers: usize,
    /// 未上传草稿只可在原账号身份下恢复。更新同一身份的 SecretKey 不改变归属。
    protected_identity: Option<(ProviderKind, String)>,
    original_access_key: String,
    original_provider: ProviderKind,
    confirming_discard: bool,
    name: Entity<InputState>,
    access_key: Entity<InputState>,
    secret_key: Entity<InputState>,
    provider: ProviderKind,
    /// 保存请求已发出、后台任务未返回
    saving: bool,
    /// 删除请求已确认、后台任务未返回
    deleting: bool,
    /// 卡片正显示删除确认（替代以前的系统 NSAlert）
    confirming_delete: bool,
    /// 后台任务返回的错误（中文，直接展示）
    error: Option<String>,
    /// 修改成功后的结果（WorkspaceView 据此刷新本地账号/凭证状态）
    edit_result: Option<AccountUpdate>,
    /// 删除成功后的账号 id（WorkspaceView 据此清理选择/桶/对象/传输）
    delete_result: Option<String>,
    /// 删除失败后关闭时让 WorkspaceView 重读账号列表（SQLite 可能已删但 Keychain 失败）
    reload_accounts_on_close: bool,
    /// 保存成功（WorkspaceView 据此刷新账号列表并丢弃本实体）
    done: bool,
    /// 已取消（WorkspaceView 据此丢弃本实体并归还焦点）
    closed: bool,
}

impl AccountModal {
    pub fn new(services: Arc<AppServices>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(services, None, 0, window, cx)
    }

    pub fn edit(
        services: Arc<AppServices>,
        account: &Account,
        active_transfers: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(services, Some(account), active_transfers, window, cx)
    }

    fn build(
        services: Arc<AppServices>,
        account: Option<&Account>,
        active_transfers: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let provider = account
            .map(|account| account.provider)
            .unwrap_or(ProviderKind::Qiniu);
        let name = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder(name_placeholder(provider));
            match account {
                Some(account) => input.default_value(account.name.clone()),
                None => input,
            }
        });
        let access_key = cx.new(|cx| {
            let input = InputState::new(window, cx).placeholder(access_key_placeholder(provider));
            match account {
                Some(account) => input.default_value(account.access_key.clone()),
                None => input,
            }
        });
        let secret_key = cx.new(|cx| {
            let placeholder = if account.is_some() {
                "留空表示不修改"
            } else {
                "输入 SecretKey（不回显）"
            };
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(true)
        });
        Self {
            services,
            editing: account.map(|account| account.id.clone()),
            original_name: account.map(|account| account.name.clone()),
            protected_identity: None,
            original_access_key: account.map(|a| a.access_key.clone()).unwrap_or_default(),
            original_provider: provider,
            confirming_discard: false,
            active_transfers,
            name,
            access_key,
            secret_key,
            provider,
            saving: false,
            deleting: false,
            confirming_delete: false,
            error: None,
            edit_result: None,
            delete_result: None,
            reload_accounts_on_close: false,
            done: false,
            closed: false,
        }
    }

    /// 把焦点放入第一个输入框（创建后由 WorkspaceView 调用）。
    pub fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.name.update(cx, |state, cx| state.focus(window, cx));
    }

    pub fn done(&self) -> bool {
        self.done
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn saving(&self) -> bool {
        self.busy()
    }

    pub(crate) fn protect_drafts(&mut self, original: &Account) {
        self.protected_identity = Some((original.provider, original.access_key.clone()));
    }

    pub fn edit_result(&self) -> Option<&AccountUpdate> {
        self.edit_result.as_ref()
    }

    pub fn delete_result(&self) -> Option<&str> {
        self.delete_result.as_deref()
    }

    pub fn reload_accounts_on_close(&self) -> bool {
        self.reload_accounts_on_close
    }

    fn busy(&self) -> bool {
        self.saving || self.deleting
    }

    pub(super) fn has_changes(&self, cx: &gpui::App) -> bool {
        let fields_changed = self.name.read(cx).value().as_ref()
            != self.original_name.as_deref().unwrap_or("")
            || self.access_key.read(cx).value().as_ref() != self.original_access_key
            || !self.secret_key.read(cx).value().is_empty();
        fields_changed || (self.editing.is_some() && self.provider != self.original_provider)
    }

    /// 切换服务商：同步名称与 AccessKey 占位文案，不改动已输入内容。
    fn set_provider(
        &mut self,
        provider: ProviderKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.provider == provider {
            return;
        }
        self.provider = provider;
        self.name.update(cx, |state, cx| {
            state.set_placeholder(name_placeholder(provider), window, cx);
        });
        self.access_key.update(cx, |state, cx| {
            state.set_placeholder(access_key_placeholder(provider), window, cx);
        });
        cx.notify();
    }

    /// 取消确认时保留编辑内容。确认丢弃是关闭未保存表单的唯一入口。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if self.confirming_delete || self.confirming_discard {
            self.confirming_delete = false;
            self.confirming_discard = false;
        } else if self.has_changes(cx) {
            self.confirming_discard = true;
        } else {
            self.closed = true;
        }
        cx.notify();
    }

    fn handle_dismiss(&mut self, _: &DismissModal, _window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    fn handle_cancel(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close(cx);
    }

    fn handle_save(&mut self, _: &gpui::ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let name = self.name.read(cx).value().to_string();
        let access_key = self.access_key.read(cx).value().to_string();
        let secret_key = self.secret_key.read(cx).value().to_string();

        if self
            .protected_identity
            .as_ref()
            .is_some_and(|(provider, key)| *provider != self.provider || key != access_key.trim())
        {
            self.error = Some(
                "该账号有待上传的文本，请先保存或放弃草稿，再更换服务商或访问密钥 ID。".into(),
            );
            cx.notify();
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();

        let provider = self.provider;
        let editing = self.editing.clone();
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some(id) = editing {
                        let secret = if secret_key.is_empty() {
                            None
                        } else {
                            Some(secret_key.as_str())
                        };
                        services
                            .update_account(&id, &name, provider, &access_key, secret)
                            .map(Some)
                    } else {
                        let result = match provider {
                            ProviderKind::Qiniu => {
                                services.add_qiniu_account(&name, &access_key, &secret_key)
                            }
                            ProviderKind::Aliyun => {
                                services.add_aliyun_account(&name, &access_key, &secret_key)
                            }
                            ProviderKind::Tencent => {
                                services.add_tencent_account(&name, &access_key, &secret_key)
                            }
                        };
                        result.map(|_| None)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(update) => {
                        this.edit_result = update;
                        this.done = true;
                    }
                    Err(e) => {
                        this.saving = false;
                        this.error = Some(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 「删除账号」：把卡片切到确认态（不做任何删除）。
    fn handle_request_delete(
        &mut self,
        _: &gpui::ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || self.editing.is_none() {
            return;
        }
        self.confirming_delete = true;
        self.error = None;
        cx.notify();
    }

    /// 确认态里的「取消 / 关闭」：退回表单。
    fn handle_cancel_delete(
        &mut self,
        _: &gpui::ClickEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.deleting {
            return;
        }
        self.confirming_delete = false;
        cx.notify();
    }

    /// 确认删除后的异步流程（SQLite + Keychain）。
    fn handle_confirm_delete(
        &mut self,
        _: &gpui::ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let Some(deleted_id) = self.editing.clone() else {
            return;
        };
        self.deleting = true;
        self.error = None;
        cx.notify();

        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let delete_id = deleted_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { services.delete_account(&delete_id) })
                .await;
            this.update(cx, |this, cx| {
                this.deleting = false;
                match result {
                    Ok(()) => {
                        this.delete_result = Some(deleted_id);
                        this.done = true;
                    }
                    Err(e) => {
                        this.confirming_delete = false;
                        this.error = Some(format!("删除账号失败：{e}"));
                        this.reload_accounts_on_close = true;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_field(
        &self,
        theme: &Theme,
        label: &'static str,
        optional: bool,
        input: &Entity<InputState>,
        hint: &'static str,
    ) -> impl IntoElement {
        v_flex()
            .gap(tokens::gap_compact())
            .child(
                h_flex()
                    .gap(tokens::gap_tight())
                    .items_center()
                    .child(ui::field_label(theme, label))
                    .when(optional, |this| this.child(ui::field_hint(theme, "可选"))),
            )
            .child(gpui::Styled::h(Input::new(input).small(), px(28.)))
            .child(ui::field_hint(theme, hint))
    }

    /// 服务商选择：macOS 内凹浅槽（`surface_inset`）+ 抬起纯色滑块（`thumb_bg` +
    /// 微投影和顶边微光），三段等宽，选中项不加对勾。
    fn render_provider_picker(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let c = theme::app_colors(theme.mode);
        v_flex()
            .gap(tokens::gap_compact())
            .child(ui::field_label(theme, "服务商"))
            .child(
                h_flex()
                    .w_full()
                    .p(tokens::pad_slot())
                    .gap(tokens::gap_micro())
                    .rounded(px(8.))
                    .bg(c.surface_inset)
                    .border_1()
                    .border_color(c.border)
                    .child(self.provider_option(
                        theme,
                        cx,
                        "provider-qiniu",
                        "七牛 Kodo",
                        ProviderKind::Qiniu,
                    ))
                    .child(self.provider_option(
                        theme,
                        cx,
                        "provider-aliyun",
                        "阿里云 OSS",
                        ProviderKind::Aliyun,
                    ))
                    .child(self.provider_option(
                        theme,
                        cx,
                        "provider-tencent",
                        "腾讯云 COS",
                        ProviderKind::Tencent,
                    )),
            )
    }

    fn provider_option(
        &self,
        theme: &Theme,
        cx: &Context<Self>,
        id: &'static str,
        label: &'static str,
        provider: ProviderKind,
    ) -> Button {
        let c = theme::app_colors(theme.mode);
        let selected = self.provider == provider;
        // 选中段的 hover/active 保持抬起滑块面（不因指针悬停掉回中性底）。
        let (hover_bg, active_bg) = if selected {
            (c.thumb_bg, c.thumb_bg)
        } else {
            (c.hover, c.active)
        };
        let variant = ButtonCustomVariant::new(cx)
            .color(gpui::transparent_black())
            .foreground(c.muted_foreground)
            .hover_foreground(c.foreground)
            .hover(hover_bg)
            .active(active_bg);
        let mut button = Button::new(id)
            .custom(variant)
            .accessibility_label(label)
            .aria_selected(selected)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(tokens::text(12.))
                    .when(selected, |el| {
                        el.text_color(c.foreground)
                            .font_weight(gpui::FontWeight::MEDIUM)
                    })
                    .child(label),
            )
            .with_size(Size::Small)
            .h(px(26.))
            .flex_1()
            .min_w_0()
            .px(px(8.))
            .rounded(px(6.))
            .border_0();
        if selected {
            button = button
                .bg(c.thumb_bg)
                .shadow(theme::thumb_shadow(theme.mode))
                .text_color(c.foreground);
        }
        button.on_click(cx.listener(move |this, _, window, cx| {
            this.set_provider(provider, window, cx);
        }))
    }

    fn render_error(&self, theme: &Theme) -> impl IntoElement {
        let c = theme::app_colors(theme.mode);
        let Some(error) = &self.error else {
            return div().into_any_element();
        };
        h_flex()
            .items_start()
            .gap(tokens::gap_item())
            .px(tokens::pad_ctrl())
            .py(tokens::pad_ctrl_sm())
            .rounded(tokens::radius())
            .border_1()
            .border_color(c.danger_border)
            .bg(c.danger_soft)
            .text_color(c.danger)
            .text_size(tokens::label())
            .child(Icon::new(IconName::TriangleAlert).flex_shrink_0())
            .child(div().min_w_0().child(error.clone()))
            .into_any_element()
    }

    fn render_footer(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let editing = self.editing.is_some();
        let busy = self.busy();
        ui::modal_footer(theme)
            .when(editing, |this| {
                this.child(
                    ui::btn_danger_ghost(cx, "modal-delete-account", "删除账号")
                        .icon(Icon::new(IconName::Delete))
                        .disabled(busy)
                        .on_click(cx.listener(Self::handle_request_delete)),
                )
            })
            .child(div().flex_1())
            .child(
                ui::btn_secondary(cx, "modal-cancel", "取消")
                    .disabled(busy)
                    .on_click(cx.listener(Self::handle_cancel)),
            )
            .child(
                ui::btn_primary(
                    cx,
                    "modal-save",
                    if self.saving {
                        "保存中…"
                    } else if editing {
                        "保存"
                    } else {
                        "添加"
                    },
                )
                .loading(self.saving)
                .disabled(busy)
                .on_click(cx.listener(Self::handle_save)),
            )
    }

    /// 删除确认态：纯排版 ConfirmSheet —— 标题 → 说明（无 36px 彩色图标方块）。
    fn render_confirm_sheet(&self, theme: &Theme, title: &str, message: &str) -> impl IntoElement {
        let c = theme::app_colors(theme.mode);
        v_flex()
            .w_full()
            .px(tokens::pad_sheet())
            .pt(tokens::pad_sheet())
            .pb(tokens::pad_card())
            .gap(tokens::gap_group())
            .child(
                div()
                    .text_size(tokens::title())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c.foreground)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .text_size(tokens::body())
                    .line_height(gpui::DefiniteLength::Fraction(1.6))
                    .text_color(c.muted_foreground)
                    .child(message.to_string()),
            )
    }

    fn render_confirm_note(&self, theme: &Theme, note: &str) -> AnyElement {
        let c = theme::app_colors(theme.mode);
        if note.is_empty() {
            return div().into_any_element();
        }
        h_flex()
            .items_start()
            .gap(tokens::gap_compact())
            .px(tokens::pad_ctrl())
            .py(tokens::pad_ctrl_sm())
            .rounded(px(7.))
            .border_1()
            .border_color(c.warning_border)
            .bg(c.warning_soft)
            .text_color(c.warning)
            .text_size(tokens::text(12.))
            .child(Icon::new(IconName::TriangleAlert).flex_shrink_0())
            .child(div().min_w_0().child(note.to_string()))
            .into_any_element()
    }
}

/// 名称输入框占位文案：随当前服务商切换。
fn name_placeholder(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Qiniu => "如：生产 Kodo",
        ProviderKind::Aliyun => "如：生产 OSS",
        ProviderKind::Tencent => "如：生产 COS",
    }
}

/// AccessKey 输入框占位文案：腾讯云把 AK/SK 叫作 SecretId/SecretKey。
fn access_key_placeholder(provider: ProviderKind) -> &'static str {
    match provider {
        ProviderKind::Tencent => "SecretId",
        _ => "AccessKey ID",
    }
}

/// 删除账号确认文案（纯函数，单测锁住：含账号名 / 云端资源不删 / 活动传输说明）。
///
/// 返回 `(title, message, note)`：`note` 是活动传输提示（无活动传输时为空串，
/// 调用方据此决定是否画黄色提示条）。
fn delete_confirmation(name: &str, active_transfers: usize) -> (String, String, String) {
    let title = format!("删除账号“{name}”？");
    let message =
        "将从本机永久删除该账号、AccessKey 与钥匙串中的 SecretKey，无法撤销；云端资源不会被删除。"
            .to_string();
    let note = if active_transfers > 0 {
        format!("该账号还有 {active_transfers} 个传输任务，确认后会取消并移除。")
    } else {
        String::new()
    };
    (title, message, note)
}

impl Render for AccountModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let editing = self.editing.is_some();
        let confirming = self.confirming_delete;
        let title = if confirming {
            "删除账号"
        } else if editing {
            "修改账号信息"
        } else {
            "添加账号"
        };
        let secret_hint = if editing {
            "不修改请留空；新值只写入 macOS 钥匙串，数据库永不明文保存"
        } else {
            "仅存入 macOS 钥匙串，数据库永不明文保存"
        };

        let footer = if confirming {
            ui::modal_footer(&theme)
                .justify_end()
                .child(
                    ui::btn_secondary(cx, "modal-confirm-cancel", "取消")
                        .disabled(self.deleting)
                        .on_click(cx.listener(Self::handle_cancel_delete)),
                )
                .child(
                    ui::btn_danger(
                        cx,
                        "modal-confirm-delete",
                        if self.deleting {
                            "删除中…"
                        } else {
                            "删除账号"
                        },
                    )
                    .icon(Icon::new(IconName::Delete))
                    .loading(self.deleting)
                    .disabled(self.deleting)
                    .on_click(cx.listener(Self::handle_confirm_delete)),
                )
                .into_any_element()
        } else {
            self.render_footer(&theme, cx).into_any_element()
        };

        let card = overlay::surface(&theme)
            .debug_selector(|| "account-modal-card".into())
            // 编辑弹层使用 popover 面，与主背景分层。
            .bg(theme.popover)
            .key_context("AccountModal")
            .on_action(cx.listener(Self::handle_dismiss))
            .w_full()
            .max_w(px(460.))
            .gap(px(0.))
            .overflow_hidden();

        if self.confirming_discard {
            card.child(self.render_confirm_sheet(
                &theme,
                "放弃未保存的账号修改？",
                "关闭后，本次输入的账号信息将丢失。",
            ))
            .child(
                ui::modal_footer(&theme)
                    .justify_between()
                    .child(
                        ui::btn_danger_ghost(cx, "account-discard", "放弃更改").on_click(
                            cx.listener(|this, _, _, cx| {
                                if this.confirming_discard && !this.busy() {
                                    this.closed = true;
                                    cx.notify();
                                }
                            }),
                        ),
                    )
                    .child(
                        ui::btn_primary(cx, "account-continue", "继续编辑").on_click(cx.listener(
                            |this, _, window, cx| {
                                this.close(cx);
                                this.focus_first(window, cx);
                            },
                        )),
                    ),
            )
        } else if confirming {
            let name = self
                .original_name
                .clone()
                .unwrap_or_else(|| "该账号".to_string());
            let (confirm_title, message, mut note) =
                delete_confirmation(&name, self.active_transfers);
            if self.protected_identity.is_some() {
                note.push_str("删除后，该账号未上传的文本草稿也会丢失。");
            }
            card.child(self.render_confirm_sheet(&theme, &confirm_title, &message))
                .when(!note.is_empty(), |card| {
                    card.child(
                        div()
                            .w_full()
                            .px(px(20.))
                            .pb(px(16.))
                            .child(self.render_confirm_note(&theme, &note)),
                    )
                })
                .child(footer)
        } else {
            let close = ui::icon_button("close-account-modal", Icon::new(IconName::Close), "关闭")
                .disabled(self.busy())
                .on_click(cx.listener(Self::handle_cancel));
            card.child(ui::modal_header(&theme, title, close))
                .child(
                    ui::modal_body()
                        .id("account-modal-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap(tokens::gap_group())
                        .child(self.render_provider_picker(&theme, cx))
                        .child(self.render_field(
                            &theme,
                            "名称",
                            false,
                            &self.name,
                            "显示名，可随时修改",
                        ))
                        .child(self.render_field(
                            &theme,
                            "AccessKey",
                            false,
                            &self.access_key,
                            "明文标识（腾讯云为 SecretId），保存在本机数据库",
                        ))
                        .child(self.render_field(
                            &theme,
                            "SecretKey",
                            editing,
                            &self.secret_key,
                            secret_hint,
                        ))
                        .child(self.render_error(&theme)),
                )
                .child(footer)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn cancel_account_changes_requires_a_separate_discard(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (modal, cx) = cx.add_window_view(|w, cx| AccountModal::new(services, w, cx));
        modal.update_in(cx, |view, w, cx| {
            assert!(!view.has_changes(cx));
            view.name
                .update(cx, |input, cx| input.set_value("测试", w, cx));
            view.close(cx);
            assert!(view.confirming_discard && !view.closed());
            view.close(cx);
            assert!(!view.confirming_discard && !view.closed());
            assert_eq!(view.name.read(cx).value().as_ref(), "测试");
            view.name.update(cx, |input, cx| input.set_value("", w, cx));
            view.close(cx);
            assert!(view.closed());
        });
    }

    #[gpui::test]
    fn drafts_prevent_rebinding_provider_or_access_key(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let account = Account {
            id: "draft-owner".into(),
            name: "测试账号".into(),
            provider: ProviderKind::Qiniu,
            access_key: "example-id".into(),
            created_at_millis: 0,
        };
        let (modal, cx) =
            cx.add_window_view(|w, cx| AccountModal::edit(services, &account, 0, w, cx));
        cx.update(|w, cx| {
            modal.update(cx, |view, cx| {
                view.protect_drafts(&account);
                for (provider, key) in [
                    (ProviderKind::Tencent, "example-id"),
                    (ProviderKind::Qiniu, "other-id"),
                ] {
                    view.provider = provider;
                    view.access_key
                        .update(cx, |state, cx| state.set_value(key, w, cx));
                    view.error = None;
                    view.handle_save(&gpui::ClickEvent::default(), w, cx);
                    assert!(view.error.as_deref().is_some_and(|e| e.contains("草稿")));
                    assert!(!view.busy());
                    assert!(view.edit_result().is_none());
                }
            })
        });
    }

    #[test]
    fn provider_placeholders_use_provider_examples() {
        assert_eq!(name_placeholder(ProviderKind::Qiniu), "如：生产 Kodo");
        assert_eq!(name_placeholder(ProviderKind::Aliyun), "如：生产 OSS");
        assert_eq!(name_placeholder(ProviderKind::Tencent), "如：生产 COS");
        assert_eq!(access_key_placeholder(ProviderKind::Qiniu), "AccessKey ID");
        assert_eq!(access_key_placeholder(ProviderKind::Aliyun), "AccessKey ID");
        assert_eq!(access_key_placeholder(ProviderKind::Tencent), "SecretId");
    }

    #[gpui::test]
    fn blank_add_form_closes_after_only_switching_provider(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (modal, cx) = cx.add_window_view(|w, cx| AccountModal::new(services, w, cx));
        modal.update_in(cx, |view, w, cx| {
            view.set_provider(ProviderKind::Aliyun, w, cx);
            assert_eq!(view.provider, ProviderKind::Aliyun);
            assert!(!view.has_changes(cx));
            view.close(cx);
            assert!(view.closed());
        });
    }

    #[gpui::test]
    fn add_form_with_text_keeps_discard_guard_after_switching_provider(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (modal, cx) = cx.add_window_view(|w, cx| AccountModal::new(services, w, cx));
        modal.update_in(cx, |view, w, cx| {
            view.name
                .update(cx, |input, cx| input.set_value("生产 Kodo", w, cx));
            view.set_provider(ProviderKind::Tencent, w, cx);
            assert_eq!(view.provider, ProviderKind::Tencent);
            assert_eq!(view.name.read(cx).value().as_ref(), "生产 Kodo");
            assert!(view.has_changes(cx));
            view.close(cx);
            assert!(view.confirming_discard && !view.closed());

            view.close(cx);
            view.name.update(cx, |input, cx| input.set_value("", w, cx));
            view.access_key
                .update(cx, |input, cx| input.set_value("example-id", w, cx));
            assert!(view.has_changes(cx));
            view.close(cx);
            assert!(view.confirming_discard && !view.closed());

            view.close(cx);
            view.access_key
                .update(cx, |input, cx| input.set_value("", w, cx));
            view.secret_key
                .update(cx, |input, cx| input.set_value("test-secret", w, cx));
            assert!(view.has_changes(cx));
            view.close(cx);
            assert!(view.confirming_discard && !view.closed());
        });
    }

    #[gpui::test]
    fn edit_mode_provider_switch_still_requires_confirmation(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let account = Account {
            id: "edit-provider".into(),
            name: "测试账号".into(),
            provider: ProviderKind::Qiniu,
            access_key: "example-id".into(),
            created_at_millis: 0,
        };
        let (modal, cx) =
            cx.add_window_view(|w, cx| AccountModal::edit(services, &account, 0, w, cx));
        modal.update_in(cx, |view, w, cx| {
            assert!(!view.has_changes(cx));
            view.set_provider(ProviderKind::Tencent, w, cx);
            assert_eq!(view.provider, ProviderKind::Tencent);
            assert!(view.has_changes(cx));
            view.close(cx);
            assert!(view.confirming_discard && !view.closed());
        });
    }

    #[test]
    fn delete_confirmation_mentions_local_delete_and_active_transfers() {
        let (title, message, note) = delete_confirmation("生产工作账号", 0);
        assert_eq!(title, "删除账号“生产工作账号”？");
        assert!(!message.contains("SQLite"));
        assert!(message.contains("永久删除该账号"));
        assert!(message.contains("钥匙串中的 SecretKey"));
        assert!(message.contains("云端资源不会被删除"));
        assert!(note.is_empty());

        let (_, _, note) = delete_confirmation("测试账号", 3);
        assert_eq!(note, "该账号还有 3 个传输任务，确认后会取消并移除。");
    }
}
