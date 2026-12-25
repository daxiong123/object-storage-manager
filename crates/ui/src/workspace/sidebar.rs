//! Full-Height 贯通侧栏：账号-空间手风琴展开/收起树 + 50px 折叠 Rail。
//!
//! 设计依据：`design.md` §3.9 与 `docs/design/components.html`（`.app-sidebar` / `.acct-group`）。
//! - 顶部 44px 承载红黄绿灯（系统绘制）与 24×24 折叠按钮（可拖窗口）；
//! - 微标头「账号与空间」+ 右侧 `+`（添加账号）；
//! - 每个账号是独立可展开/收起父节点（**多账号可同时展开**，按 `account_id` 缓存）；
//!   单击展开/收起（首次展开懒加载空间），双击编辑账号（经 `doubleClickInterval` 仲裁）；
//! - 嵌套 Bucket 行 29px：6px 圆点 + 名称；选中 = `sidebar_selection` 中性底 + 加粗 +
//!   accent 蓝点与微环；
//! - 底栏常驻滚动区外：左「传输 + 计数胶囊」、右「设置」。

use gpui::{BoxShadow, Div};

use super::*;

/// 服务商图标（与角标字母互补：Rail 与命令等需要图形的场景使用）。
/// 三家必须互不相同；改动时同步 `tests.rs:provider_icon_distinguishes_vendors`。
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn provider_icon(kind: ProviderKind) -> IconName {
    match kind {
        ProviderKind::Qiniu => IconName::Globe,
        ProviderKind::Aliyun => IconName::Building2,
        ProviderKind::Tencent => IconName::HardDrive,
    }
}

/// 18×18 圆角 4px 低饱和底 + 白色单字母服务商角标。
pub(super) fn provider_badge(theme: &Theme, kind: ProviderKind, size: f32) -> impl IntoElement {
    let bg = crate::theme::provider_badge_color(kind, theme.mode);
    let letter_size = if size >= 20. { 11. } else { 10. };
    div()
        .size(px(size))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(tokens::radius_chip())
        .bg(bg)
        .text_color(gpui::white())
        .text_size(tokens::text(letter_size))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .line_height(px(size))
        .child(crate::theme::provider_badge_letter(kind))
}

/// 选择态指示圆点：默认灰点；选中 = accent 蓝点 + `3px accent_soft` 微环。
fn bucket_dot(theme: &Theme, selected: bool) -> Div {
    let c = crate::theme::app_colors(theme.mode);
    let mut dot = div().size(px(6.)).rounded_full().flex_shrink_0();
    if selected {
        dot = dot.bg(c.accent).shadow(vec![
            BoxShadow::new(px(0.), px(0.), c.accent_soft).spread_radius(px(3.)),
        ]);
    } else {
        dot = dot.bg(c.input_border);
    }
    dot
}

impl WorkspaceView {
    pub(super) fn handle_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() {
            return;
        }
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    pub(super) fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    /// 侧栏顶部 44px chrome：系统 Traffic Lights 占左侧，右侧 24×24 折叠/展开按钮。
    /// 空白区可拖窗口 / 双击缩放（`window_drag_area`）。
    fn render_sidebar_top_chrome(
        &self,
        theme: &Theme,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let button = if collapsed {
            ui::icon_button_sm(
                "sidebar-chrome-expand",
                Icon::new(IconName::PanelLeftOpen),
                "展开边栏 ⌘⌥S",
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
        } else {
            ui::icon_button_sm(
                "sidebar-chrome-collapse",
                Icon::new(IconName::PanelLeftClose),
                "折叠边栏 ⌘⌥S",
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
        };
        let _ = theme;
        ui::window_drag_area(
            if collapsed {
                "sidebar-chrome-drag-collapsed"
            } else {
                "sidebar-chrome-drag"
            },
            h_flex()
                .w_full()
                .h(px(tokens::SIDEBAR_TOP_HEIGHT))
                .flex_shrink_0()
                .items_center()
                .when(collapsed, |row| row.justify_center())
                .when(!collapsed, |row| row.justify_end().pr(px(8.)))
                .child(button),
        )
    }

    /// 展开态 Full-Height 侧栏（宽度由 Resizable 面板控制，内容 w_full 填充）。
    pub(super) fn render_sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        v_flex()
            .h_full()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .bg(c.sidebar)
            .text_color(c.foreground)
            .border_r_1()
            .border_color(c.border)
            .child(self.render_sidebar_top_chrome(theme, false, cx))
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(10.))
                    .child(self.render_sidebar_tree(theme, cx)),
            )
            .child(self.render_sidebar_footer(theme, cx))
    }

    /// 微标头「账号与空间」+ 右侧 `+`；账号手风琴树；末尾「+ 添加账号」。
    fn render_sidebar_tree(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let mut tree = v_flex().w_full().min_w_0().child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .pl(px(8.))
                .pr(px(2.))
                .pt(px(4.))
                .pb(px(2.))
                .h(px(28.))
                .child(
                    div()
                        .text_size(tokens::caption())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(c.faint_foreground)
                        .child("账号与空间"),
                )
                .child(
                    Button::new("sidebar-add-account-top")
                        .icon(Icon::new(IconName::Plus))
                        .ghost()
                        .with_size(Size::Small)
                        .size(px(20.))
                        .rounded(px(5.))
                        .tooltip("添加账号")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.handle_open_add_modal(&AddAccount, window, cx);
                        })),
                ),
        );

        match &self.accounts_state {
            AsyncState::Loading => {
                tree = tree.child(self.sidebar_status_row(theme, "正在加载账号…"));
            }
            AsyncState::Failed(msg) => {
                tree = tree.child(self.sidebar_error_row(
                    theme,
                    "sidebar-accounts-error",
                    msg,
                    cx.listener(|this, _, _, cx| this.load_accounts(cx)),
                ));
            }
            AsyncState::Idle => {
                if self.accounts.is_empty() {
                    tree = tree.child(
                        div()
                            .px(px(8.))
                            .py(px(6.))
                            .text_size(tokens::label())
                            .text_color(c.muted_foreground)
                            .child("还没有账号，点击下方「添加账号」开始"),
                    );
                }
                for (ix, account) in self.accounts.iter().enumerate() {
                    tree = tree.child(self.render_account_group(theme, ix, account, cx));
                }
            }
        }
        tree.child(
            Button::new("sidebar-add-account")
                .ghost()
                .with_size(Size::Small)
                .w_full()
                .h(px(tokens::SIDEBAR_ADD_ACCOUNT_HEIGHT))
                .mt(px(4.))
                .px(px(8.))
                .gap(px(7.))
                .justify_start()
                .rounded(tokens::radius())
                .text_color(c.faint_foreground)
                .accessibility_label("添加账号")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.handle_open_add_modal(&AddAccount, window, cx);
                }))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(7.))
                        .child(Icon::new(IconName::Plus).text_size(tokens::text(14.)))
                        .child(div().text_size(tokens::label()).child("添加账号")),
                ),
        )
    }

    /// 单个账号组：账号头行（30px）+ 展开时的空间树 / 加载 / 失败 / 空态。
    fn render_account_group(
        &self,
        theme: &Theme,
        ix: usize,
        account: &Account,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let node = self.account_nodes.get(&account.id);
        let expanded = node.is_some_and(|n| n.expanded);
        let account_id = account.id.clone();
        let head_id = account.id.clone();

        let head = Button::new(("acct-head", ix))
            .ghost()
            .with_size(Size::Small)
            .w_full()
            .h(px(tokens::SIDEBAR_ACCOUNT_HEIGHT))
            .px(px(7.))
            .gap(px(8.))
            .justify_start()
            .rounded(tokens::radius())
            .text_color(if expanded {
                c.foreground
            } else {
                c.muted_foreground
            })
            .accessibility_label(account.name.clone())
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.handle_account_head_click(&head_id, event, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .child(provider_badge(theme, account.provider, 18.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens::body())
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(account.name.clone()),
                    )
                    .child(
                        Icon::new(ui::chevron_icon(expanded))
                            .text_size(tokens::text(14.))
                            .text_color(c.faint_foreground),
                    ),
            );
        let mut group = v_flex().w_full().min_w_0().pb(px(6.)).child(head);
        if expanded {
            group = group.child(self.render_account_children(theme, account, cx));
        }
        let _ = account_id;
        group
    }

    /// 展开账号下方的嵌套区：加载中 / 失败重试 / 空态 / 空间行。
    fn render_account_children(
        &self,
        theme: &Theme,
        account: &Account,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let Some(node) = self.account_nodes.get(&account.id) else {
            return v_flex().w_full();
        };
        let mut children = v_flex()
            .w_full()
            .min_w_0()
            .pl(px(8.))
            .pt(px(2.))
            .pb(px(3.))
            .gap(px(1.));

        match &node.state {
            AsyncState::Loading => {
                children = children.child(
                    h_flex()
                        .h(px(tokens::SIDEBAR_BUCKET_HEIGHT))
                        .px(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .text_size(tokens::text(11.))
                        .text_color(c.muted_foreground)
                        .child(Spinner::new().with_size(Size::XSmall))
                        .child("正在加载空间…"),
                );
            }
            AsyncState::Failed(msg) => {
                let account_id = account.id.clone();
                children = children.child(
                    h_flex()
                        .id(format!("acct-buckets-error-{}", account.id))
                        .min_h(px(tokens::SIDEBAR_BUCKET_HEIGHT))
                        .px(px(8.))
                        .py(px(4.))
                        .gap(px(6.))
                        .items_start()
                        .flex_wrap()
                        .text_size(tokens::caption())
                        .text_color(c.danger)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .flex_shrink_0()
                                .text_size(tokens::text(12.)),
                        )
                        .child(div().min_w_0().child(msg.clone()))
                        .child(
                            Button::new(format!("acct-buckets-retry-{}", account.id))
                                .ghost()
                                .with_size(Size::XSmall)
                                .rounded(px(4.))
                                .text_color(c.accent)
                                .child("重试")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.retry_account_buckets(&account_id, cx);
                                })),
                        ),
                );
            }
            AsyncState::Idle => {
                if node.buckets.is_empty() && node.loaded {
                    children = children.child(
                        div()
                            .h(px(tokens::SIDEBAR_BUCKET_HEIGHT))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .text_size(tokens::caption())
                            .text_color(c.faint_foreground)
                            .child("暂无空间"),
                    );
                }
                for (bix, bucket) in node.buckets.iter().enumerate() {
                    let selected = self.selected_account_id.as_deref() == Some(account.id.as_str())
                        && self.selected_bucket.as_deref() == Some(bucket.name.as_str());
                    let account_id = account.id.clone();
                    let name = bucket.name.clone();
                    children = children.child(
                        Button::new(format!("bucket-row-{}-{bix}", account.id))
                            .ghost()
                            .with_size(Size::Small)
                            .w_full()
                            .h(px(tokens::SIDEBAR_BUCKET_HEIGHT))
                            .px(px(8.))
                            .gap(px(8.))
                            .justify_start()
                            .rounded(tokens::radius())
                            .text_color(if selected {
                                c.foreground
                            } else {
                                c.muted_foreground
                            })
                            .when(selected, |button| button.bg(c.sidebar_selection))
                            .accessibility_label(bucket.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_bucket_in_account(&account_id, &name, cx);
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(bucket_dot(theme, selected))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(tokens::body())
                                            .when(selected, |el| {
                                                el.font_weight(gpui::FontWeight::MEDIUM)
                                            })
                                            .child(bucket.name.clone()),
                                    ),
                            ),
                    );
                }
            }
        }

        children
    }

    /// 侧栏底部常驻入口：左「传输 + 计数胶囊」、右「设置」（滚动区之外）。
    fn render_sidebar_footer(&self, theme: &Theme, cx: &Context<Self>) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let active = self
            .transfers
            .iter()
            .filter(|task| task.state.is_active())
            .count();
        let transfer_btn = Button::new("sidebar-footer-transfers")
            .ghost()
            .with_size(Size::Small)
            .flex_1()
            .h(px(28.))
            .px(px(8.))
            .rounded(tokens::radius())
            .text_color(c.muted_foreground)
            .accessibility_label("传输")
            .on_click(cx.listener(|this, _, _, cx| {
                this.transfers_expanded = !this.transfers_expanded;
                cx.notify();
            }))
            .child(
                h_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::ChevronsUpDown)
                            .text_size(tokens::text(14.))
                            .text_color(c.muted_foreground),
                    )
                    .child(div().text_size(tokens::label()).child("传输"))
                    .when(active > 0, |row| row.child(ui::count_pill(theme, active))),
            );
        let settings_btn = Button::new("sidebar-footer-settings")
            .ghost()
            .with_size(Size::Small)
            .h(px(28.))
            .px(px(8.))
            .rounded(tokens::radius())
            .text_color(c.muted_foreground)
            .accessibility_label("设置")
            .tooltip("设置 ⌘,")
            .on_click(cx.listener(|this, _, window, cx| {
                this.handle_open_settings(&OpenSettings, window, cx)
            }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        Icon::new(IconName::Settings)
                            .text_size(tokens::text(14.))
                            .text_color(c.muted_foreground),
                    )
                    .child(div().text_size(tokens::label()).child("设置")),
            );
        h_flex()
            .w_full()
            .flex_shrink_0()
            .items_center()
            .gap(px(4.))
            .p(px(8.))
            .border_t_1()
            .border_color(c.border)
            .child(transfer_btn)
            .child(settings_btn)
    }

    /// 非交互状态行（加载中）。
    pub(super) fn sidebar_status_row(
        &self,
        theme: &Theme,
        label: &'static str,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        h_flex()
            .px(px(8.))
            .py(px(6.))
            .gap(px(8.))
            .text_size(tokens::label())
            .text_color(c.muted_foreground)
            .child(Spinner::new().with_size(Size::XSmall))
            .child(label)
    }

    /// 可点击的错误行（点击重试）。
    pub(super) fn sidebar_error_row<F>(
        &self,
        theme: &Theme,
        id: &'static str,
        msg: &str,
        on_click: F,
    ) -> impl IntoElement
    where
        F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    {
        let c = crate::theme::app_colors(theme.mode);
        h_flex()
            .id(id)
            .px(px(8.))
            .py(px(6.))
            .gap(px(8.))
            .items_start()
            .rounded(tokens::radius())
            .text_size(tokens::caption())
            .text_color(c.danger)
            .on_click(on_click)
            .child(Icon::new(IconName::TriangleAlert).flex_shrink_0())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(msg.to_string())
                    .child(
                        div()
                            .text_size(tokens::caption())
                            .text_color(c.muted_foreground)
                            .child("点击重试"),
                    ),
            )
    }

    /// 折叠态 Rail（52px）：顶部展开按钮 → 服务商角标 → 已加载空间图标 → 底栏图标。
    pub(super) fn render_sidebar_rail(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let rail = v_flex()
            .id("sidebar-rail")
            .w(RAIL_WIDTH)
            .h_full()
            .min_h_0()
            .flex_shrink_0()
            .items_center()
            .overflow_hidden()
            .bg(c.sidebar)
            .text_color(c.foreground)
            .border_r_1()
            .border_color(c.border)
            .child(self.render_sidebar_top_chrome(theme, true, cx));

        // 服务商角标：每个账号一个；已展开账号的各空间在分隔线后列文件夹图标。
        let mut entries: Vec<AnyElement> = Vec::new();
        for account in &self.accounts {
            let selected = self.selected_account_id.as_deref() == Some(account.id.as_str());
            let account_id = account.id.clone();
            let name = account.name.clone();
            entries.push(
                Button::new(format!("rail-account-{}", account.id))
                    .ghost()
                    .with_size(Size::Small)
                    .size(px(32.))
                    .rounded(tokens::radius())
                    .tooltip(name)
                    .when(selected, |btn| btn.bg(c.sidebar_selection))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select_account(&account_id, cx);
                    }))
                    .child(provider_badge(theme, account.provider, 18.))
                    .into_any_element(),
            );
            let Some(node) = self.account_nodes.get(&account.id) else {
                continue;
            };
            if !node.expanded || node.buckets.is_empty() {
                continue;
            }
            entries.push(
                div()
                    .w(px(18.))
                    .h(px(1.))
                    .my(px(4.))
                    .bg(c.border)
                    .into_any_element(),
            );
            for (bix, bucket) in node.buckets.iter().enumerate() {
                let active =
                    selected && self.selected_bucket.as_deref() == Some(bucket.name.as_str());
                let name = bucket.name.clone();
                let tooltip = bucket.name.clone();
                let account_id = account.id.clone();
                entries.push(
                    Button::new(format!("rail-bucket-{}-{bix}", account.id))
                        .icon(Icon::new(IconName::Folder))
                        .ghost()
                        .with_size(Size::Small)
                        .size(px(30.))
                        .rounded(tokens::radius())
                        .tooltip(tooltip)
                        .when(active, |btn| {
                            btn.bg(c.sidebar_selection).text_color(c.accent)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_bucket_in_account(&account_id, &name, cx);
                        }))
                        .into_any_element(),
                );
            }
        }

        // 把中间滚动区填上 entries（重新构造，保持简单）。
        let scroll = v_flex()
            .id("rail-scroll")
            .w_full()
            .flex_1()
            .min_h_0()
            .items_center()
            .gap(px(4.))
            .py(px(6.))
            .overflow_y_scroll()
            .children(entries);

        let active_count = self
            .transfers
            .iter()
            .filter(|task| task.state.is_active())
            .count();
        let footer = h_flex()
            .w_full()
            .flex_shrink_0()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .py(px(8.))
            .border_t_1()
            .border_color(c.border)
            .child(
                Button::new("rail-transfers")
                    .icon(Icon::new(IconName::ChevronsUpDown))
                    .ghost()
                    .with_size(Size::Small)
                    .size(px(32.))
                    .rounded(tokens::radius())
                    .tooltip(if active_count > 0 {
                        format!("传输（{active_count} 项进行中）")
                    } else {
                        "传输".to_string()
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.transfers_expanded = !this.transfers_expanded;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("rail-settings")
                    .icon(Icon::new(IconName::Settings))
                    .ghost()
                    .with_size(Size::Small)
                    .size(px(32.))
                    .rounded(tokens::radius())
                    .tooltip("设置 ⌘,")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.handle_open_settings(&OpenSettings, window, cx)
                    })),
            );

        rail.children(vec![scroll.into_any_element(), footer.into_any_element()])
    }
}
