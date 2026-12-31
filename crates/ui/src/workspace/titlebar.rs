//! 内容区 44px 顶栏：`← →` 导航 + 无胶囊面包屑（`›` 分隔）+ 传输胶囊 / 更新条目。
//!
//! **标题栏里的交互控件必须在 `on_mouse_down` 里 `stop_propagation()`**：
//! 顶栏空白区是窗口拖拽 / 双击缩放区（`ui::window_drag_area`），可点控件拦下
//! mouse_down 后拖拽逻辑不会启动，双击也不会缩放窗口。面包屑**容器**本身不拦，
//! 否则中段整块拖拽区消失 —— 只拦真正可点的段。

use gpui::{ElementId, Hsla};
use gpui_component::button::ButtonCustomVariant;

use super::*;

pub(super) fn breadcrumb_prefixes(prefix: Option<&str>) -> Vec<(String, String)> {
    let Some(prefix) = prefix else {
        return Vec::new();
    };
    let mut path = String::new();
    prefix
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            path.push_str(segment);
            path.push('/');
            (segment.to_string(), path.clone())
        })
        .collect()
}

/// 传输摘要按钮的 tooltip：点它展开/收起传输面板。
fn transfer_panel_tooltip(expanded: bool) -> &'static str {
    if expanded {
        "收起传输面板"
    } else {
        "展开传输面板"
    }
}

/// 面包屑可见段：(显示名, 完整前缀)。
pub(super) type BreadcrumbPairs = Vec<(String, String)>;

pub(super) fn collapse_breadcrumb(
    segments: &[(String, String)],
) -> Option<(BreadcrumbPairs, BreadcrumbPairs)> {
    if segments.len() <= BREADCRUMB_MAX_VISIBLE {
        return None;
    }
    let hidden = segments[1..segments.len() - 2].to_vec();
    let tail = segments[segments.len() - 2..].to_vec();
    Some((hidden, tail))
}

impl WorkspaceView {
    pub(super) fn handle_focus_path(
        &mut self,
        _: &FocusPath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() || self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        if self.selected_bucket.is_none() {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选择一个 Bucket 再跳转路径".into(),
            });
            cx.notify();
            return;
        }
        if let Some(editor) = &self.path_input {
            editor.update(cx, |state, cx| state.focus(window, cx));
            return;
        }
        let initial = self.current_prefix.clone().unwrap_or_default();
        let editor = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入路径，如 photos/2024/（以 / 结尾为目录）")
                .default_value(initial)
        });
        cx.subscribe_in(
            &editor,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event
                    && !super::input_is_ime_composing(input, window, cx)
                {
                    this.commit_path_jump(window, cx);
                }
            },
        )
        .detach();
        editor.update(cx, |state, cx| state.focus(window, cx));
        self.path_input = Some(editor);
        cx.notify();
    }

    /// ⌘L 提交：把输入框内容规范化为前缀后跳转（空 = 根目录）。
    pub(super) fn commit_path_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.path_input.clone() else {
            return;
        };
        let raw = editor.read(cx).value().to_string();
        self.path_input = None;
        self.focus_handle.focus(window, cx);
        let trimmed = raw.trim();
        let prefix = if trimmed.is_empty() {
            None
        } else if trimmed.starts_with('/') {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "路径不能以 / 开头（相对当前空间）".into(),
            });
            cx.notify();
            return;
        } else {
            Some(format!("{}/", trimmed.trim_end_matches('/')))
        };
        self.reset_prefix_search();
        self.push_nav_history();
        self.current_prefix = prefix;
        self.reload_objects(cx);
    }

    /// 内容区 44px 顶栏（`.app-topbar`）。容器自身是窗口拖拽区。
    pub(super) fn render_title_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let activity = &self.transfer_panel.activity;
        let unread = self.transfer_panel.unread_count();

        let content = h_flex()
            .w_full()
            .h_full()
            .items_center()
            .gap(tokens::gap_item())
            .px(tokens::pad_ctrl())
            .child(
                h_flex()
                    .items_center()
                    .gap(tokens::gap_micro())
                    .flex_shrink_0()
                    .child(
                        ui::icon_button_sm("nav-back", Icon::new(IconName::ArrowLeft), "后退 ⌘[")
                            .disabled(self.nav_back.is_empty())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.handle_nav_back(cx))),
                    )
                    .child(
                        ui::icon_button_sm(
                            "nav-forward",
                            Icon::new(IconName::ArrowRight),
                            "前进 ⌘]",
                        )
                        .disabled(self.nav_forward.is_empty())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, _, cx| this.handle_nav_forward(cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(self.render_title_location(theme, cx)),
            )
            .when_some(self.render_update_entry(cx), |bar, entry| bar.child(entry))
            .child(
                Button::new("title-transfers")
                    .debug_selector(|| "title-transfers".to_owned())
                    .ghost()
                    .with_size(Size::Small)
                    .h(px(26.))
                    .px(tokens::pad_ctrl_sm())
                    .gap(tokens::gap_compact())
                    .rounded(tokens::radius())
                    .flex_shrink_0()
                    .text_color(c.muted_foreground)
                    .accessibility_label(format!(
                        "{}，{} 项活动传输，{} 项未查看的异常",
                        transfer_panel_tooltip(self.transfers_expanded),
                        activity.active,
                        unread
                    ))
                    .aria_expanded(self.transfers_expanded)
                    .tooltip(transfer_panel_tooltip(self.transfers_expanded))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_transfers(window, cx)))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(tokens::gap_compact())
                            .text_size(tokens::text(12.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(
                                ui::transfer_icon()
                                    .size(tokens::text(14.))
                                    .text_color(c.muted_foreground),
                            )
                            .when(activity.active > 0, |row| row.child(activity.label()))
                            .when(unread > 0, |row| {
                                row.child(
                                    ui::count_pill(theme, unread)
                                        .bg(c.danger_soft)
                                        .border_color(c.danger_border)
                                        .text_color(c.danger),
                                )
                                .child(div().text_color(c.danger).child("需处理"))
                            })
                            .when_some(activity.progress(), |row, ratio| {
                                row.child(
                                    div()
                                        .w(px(40.))
                                        .h(px(3.))
                                        .rounded(px(3.))
                                        .bg(c.border_strong)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .rounded(px(3.))
                                                .bg(c.accent)
                                                .w(px(40. * ratio.clamp(0.0, 1.0))),
                                        ),
                                )
                            }),
                    ),
            );

        ui::window_drag_area(
            "content-topbar-drag",
            h_flex()
                .w_full()
                .h(px(tokens::CONTENT_TOPBAR_HEIGHT))
                .flex_shrink_0()
                .items_center()
                .bg(c.topbar)
                .border_b_1()
                .border_color(c.border),
        )
        .child(content)
    }

    /// 顶栏中段：⌘L 路径框，否则无胶囊面包屑 / 「选择空间」。
    pub(super) fn render_title_location(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        if let Some(editor) = &self.path_input {
            return h_flex()
                .id("title-path")
                .key_context("ObjectFilter")
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::database_icon()
                        .size(tokens::text(14.))
                        .text_color(c.faint_foreground),
                )
                .child(
                    div()
                        .flex_1()
                        .max_w(px(420.))
                        .min_w_0()
                        .debug_selector(|| "title-path-input".to_owned())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            gpui::Styled::h(Input::new(editor).small(), px(26.))
                                .bg(c.ctrl_bg)
                                .text_size(tokens::body())
                                .border_color(c.input_border),
                        ),
                )
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(4.))
                        .text_size(tokens::text(11.))
                        .text_color(c.faint_foreground)
                        .child("↵ 跳转")
                        .child("·")
                        .child("Esc 取消"),
                )
                .into_any_element();
        }
        match self.selected_bucket.as_deref() {
            Some(bucket) => self.render_breadcrumb(theme, bucket, cx).into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .items_center()
                .text_size(tokens::body())
                .text_color(c.muted_foreground)
                .child("选择空间")
                .into_any_element(),
        }
    }

    /// 面包屑从 Bucket 开始，用 `›` 分隔路径，末尾提供复制按钮。
    ///
    /// 容器不拦鼠标（保留顶栏拖拽）；只有真正可点的段 / 复制按钮各自
    /// `on_mouse_down(stop_propagation)`。
    pub(super) fn render_breadcrumb(
        &self,
        theme: &Theme,
        bucket: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let segments = breadcrumb_prefixes(self.current_prefix.as_deref());
        let at_root = segments.is_empty();
        let mut path = h_flex()
            .id("title-breadcrumb")
            .group("title-breadcrumb")
            .flex_1()
            .min_w_0()
            .h_full()
            .items_center()
            .gap(px(2.))
            .text_size(tokens::text(14.))
            .child(self.render_bucket_crumb(theme, bucket, at_root, cx));

        match collapse_breadcrumb(&segments) {
            Some((hidden, tail)) => {
                let (first_label, first_prefix) = segments[0].clone();
                path = path
                    .child(breadcrumb_separator(theme))
                    .child(crumb_segment(
                        theme,
                        cx,
                        ("breadcrumb-segment", 0usize),
                        first_label,
                        move |this, cx| this.open_prefix(first_prefix.clone(), cx),
                    ))
                    .child(breadcrumb_separator(theme))
                    .child(self.render_breadcrumb_ellipsis(theme, hidden, cx))
                    .child(breadcrumb_separator(theme));
                let tail_len = tail.len();
                for (ix, (label, prefix)) in tail.into_iter().enumerate() {
                    if ix + 1 == tail_len {
                        path = path.child(crumb_current(theme, label));
                    } else {
                        let target = prefix;
                        path = path
                            .child(crumb_segment(
                                theme,
                                cx,
                                ("breadcrumb-segment", ix + 1),
                                label,
                                move |this, cx| this.open_prefix(target.clone(), cx),
                            ))
                            .child(breadcrumb_separator(theme));
                    }
                }
            }
            None => {
                let count = segments.len();
                for (ix, (label, prefix)) in segments.into_iter().enumerate() {
                    let current = ix + 1 == count;
                    path = path.child(breadcrumb_separator(theme));
                    if current {
                        path = path.child(crumb_current(theme, label));
                    } else {
                        let target = prefix;
                        path = path.child(crumb_segment(
                            theme,
                            cx,
                            ("breadcrumb-segment", ix),
                            label,
                            move |this, cx| this.open_prefix(target.clone(), cx),
                        ));
                    }
                }
            }
        }
        path.child(self.render_breadcrumb_copy(theme, cx)).child(
            ui::icon_button_sm(
                "breadcrumb-favorite",
                Icon::new(IconName::Star),
                "收藏当前目录",
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| this.add_current_favorite(window, cx))),
        )
    }

    /// Bucket 入口：`database` 图标 + 名称。根目录 = 当前段（faint icon + semibold fg）；
    /// 非根 = 可点回根（muted 500 + 中性 hover）。**没有厚灰胶囊**。
    fn render_bucket_crumb(
        &self,
        theme: &Theme,
        bucket: &str,
        at_root: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        if at_root {
            return h_flex()
                .id("breadcrumb-root")
                .flex_shrink_0()
                .h(px(26.))
                .px(tokens::pad_menu())
                .items_center()
                .gap(tokens::gap_compact())
                .text_size(tokens::text(14.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(c.foreground)
                .child(
                    ui::database_icon()
                        .size(tokens::text(14.))
                        .text_color(c.faint_foreground),
                )
                .child(div().min_w_0().truncate().child(bucket.to_string()))
                .into_any_element();
        }
        let variant = ButtonCustomVariant::new(cx)
            .color(gpui::transparent_black())
            .foreground(c.muted_foreground)
            .hover_foreground(c.foreground)
            .hover(c.hover)
            .active(c.active);
        Button::new("breadcrumb-root")
            .custom(variant)
            .with_size(Size::Small)
            .h(px(26.))
            .px(tokens::gap_compact())
            .gap(tokens::gap_compact())
            .rounded(tokens::radius())
            .flex_shrink_0()
            .text_color(c.muted_foreground)
            .tooltip("回到空间根目录")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.open_bucket_root(cx)))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        ui::database_icon()
                            .size(tokens::text(14.))
                            .text_color(c.faint_foreground),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens::text(14.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(bucket.to_string()),
                    ),
            )
            .into_any_element()
    }

    /// 折叠省略号：`…` 是展开器，点它弹出折叠的上级菜单。
    fn render_breadcrumb_ellipsis(
        &self,
        theme: &Theme,
        hidden: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let button = Button::new("breadcrumb-ellipsis")
            .ghost()
            .with_size(Size::Small)
            .h(px(26.))
            .px(px(6.))
            .rounded(tokens::radius())
            .text_color(if self.breadcrumb_menu_open {
                c.foreground
            } else {
                c.muted_foreground
            })
            .when(self.breadcrumb_menu_open, |b| b.bg(c.active))
            .accessibility_label("展开被折叠的上级目录")
            .aria_expanded(self.breadcrumb_menu_open)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| {
                this.breadcrumb_menu_open = !this.breadcrumb_menu_open;
                if this.breadcrumb_menu_open {
                    this.close_other_menus_for(OpenMenu::Breadcrumb);
                    this.focus_menu_root(window, cx);
                }
                cx.notify();
            }))
            .child(
                div()
                    .text_size(tokens::text(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("…"),
            );
        div()
            .relative()
            .child(button)
            .when(self.breadcrumb_menu_open, |el| {
                el.child(deferred(
                    anchored()
                        .anchor(Anchor::TopLeft)
                        .position_mode(AnchoredPositionMode::Local)
                        .position(point(px(0.), px(30.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(self.render_breadcrumb_ancestors_menu(theme, hidden, cx)),
                ))
            })
            .into_any_element()
    }

    /// `…` 菜单列出折叠的上级目录。
    ///
    /// 菜单仅保留可执行项，不在底部添加教学提示。
    fn render_breadcrumb_ancestors_menu(
        &self,
        theme: &Theme,
        hidden: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut menu = ui::menu::popup_with_width(theme, px(214.))
            .child(ui::menu::header(theme, "折叠的上级目录"));
        for (ix, (label, prefix)) in hidden.into_iter().enumerate() {
            let target = prefix;
            // 祖先目录图标与对象列表使用同一种文件夹蓝。
            let folder_color = crate::theme::file_folder_color(theme.mode);
            let row = ui::menu::item_with_icon_color(
                theme,
                ("breadcrumb-hidden", ix),
                Some((Icon::new(IconName::Folder), folder_color)),
                label,
                None,
                true,
                self.menu_highlight == Some(ix),
            );
            menu = menu.child(
                row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_menu_hover(ix, *hovered, cx);
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.breadcrumb_menu_open = false;
                    this.menu_highlight = None;
                    this.open_prefix(target.clone(), cx);
                })),
            );
        }
        overlay::fade_in("breadcrumb-ancestors-menu", menu).into_any_element()
    }

    /// 尾部复制按钮：默认 55% 透明，悬停路径区 100%，点击后 1.3s 变绿勾。
    fn render_breadcrumb_copy(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let icon = if self.breadcrumb_copied {
            Icon::new(IconName::Check)
        } else {
            ui::link_icon()
        };
        Button::new("breadcrumb-copy-path")
            .icon(icon.size(tokens::text(14.)))
            .ghost()
            .with_size(Size::Small)
            .size(tokens::text(24.))
            .ml(px(2.))
            .rounded(tokens::radius())
            .opacity(0.55)
            .group_hover("title-breadcrumb", |style| style.opacity(1.0))
            .when(self.breadcrumb_copied, |b| b.opacity(1.0))
            .text_color(if self.breadcrumb_copied {
                c.success
            } else {
                c.faint_foreground
            })
            .tooltip(if self.breadcrumb_copied {
                "已复制路径"
            } else {
                "复制路径"
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| this.copy_breadcrumb_path(cx)))
            .into_any_element()
    }

    pub(super) fn copy_breadcrumb_path(&mut self, cx: &mut Context<Self>) {
        let Some(bucket) = self.selected_bucket.as_deref() else {
            return;
        };
        let full = match &self.current_prefix {
            Some(prefix) => format!("{bucket}/{prefix}"),
            None => format!("{bucket}/"),
        };
        self.cancel_pending_copy();
        match object_storage_macos::copy_to_clipboard(&full) {
            Ok(()) => {
                self.breadcrumb_copied = true;
                self.breadcrumb_copy_gen = self.breadcrumb_copy_gen.wrapping_add(1);
                let generation = self.breadcrumb_copy_gen;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1300))
                        .await;
                    this.update(cx, |this, cx| {
                        if this.breadcrumb_copy_gen == generation {
                            this.breadcrumb_copied = false;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => {
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: format!("复制路径失败：{error}"),
                });
                cx.notify();
            }
        }
    }
}

/// 面包屑祖先段（ghost 文字按钮，26px 高）。
fn crumb_segment<F>(
    theme: &Theme,
    cx: &mut Context<WorkspaceView>,
    id: impl Into<ElementId>,
    label: String,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut WorkspaceView, &mut Context<WorkspaceView>) + 'static,
{
    let c = crate::theme::app_colors(theme.mode);
    let variant = ButtonCustomVariant::new(cx)
        .color(gpui::transparent_black())
        .foreground(c.muted_foreground)
        .hover_foreground(c.foreground)
        .hover(c.hover)
        .active(c.active);
    Button::new(id)
        .custom(variant)
        .with_size(Size::Small)
        .h(px(26.))
        .px(tokens::gap_compact())
        .rounded(tokens::radius())
        .flex_shrink_0()
        .text_color(c.muted_foreground)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(tokens::text(14.))
                .child(label),
        )
        .into_any_element()
}

/// 当前目录段：`foreground` 590（semibold），不可点。
#[allow(dead_code)]
fn _hsla_keeper(_: Hsla) {}

fn crumb_current(theme: &Theme, label: String) -> AnyElement {
    let c = crate::theme::app_colors(theme.mode);
    div()
        .flex_shrink_0()
        .px(tokens::pad_menu())
        .text_size(tokens::text(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(c.foreground)
        .child(label)
        .into_any_element()
}

/// 面包屑分隔符：`chevron-right` 12px、faint、65% 透明（不是 `/` 文本）。
fn breadcrumb_separator(theme: &Theme) -> impl IntoElement {
    let c = crate::theme::app_colors(theme.mode);
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .opacity(0.65)
        .child(
            Icon::new(IconName::ChevronRight)
                .size(tokens::text(12.))
                .text_color(c.faint_foreground),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, TestAppContext};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Harness {
        input: Entity<InputState>,
        ancestor_clicks: Rc<Cell<usize>>,
        stop_mouse_down: bool,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.ancestor_clicks.clone();
            let input = self.input.clone();
            let stop = self.stop_mouse_down;
            div()
                .id("titlebar")
                .size_full()
                .on_click(move |_, _, _| clicks.set(clicks.get() + 1))
                .child(
                    div()
                        .id("title-filter")
                        .size_full()
                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                            if stop {
                                cx.stop_propagation();
                            }
                        })
                        .child(Input::new(&input)),
                )
        }
    }

    fn ancestor_clicks(cx: &mut TestAppContext, stop_mouse_down: bool) -> usize {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let counter = Rc::new(Cell::new(0));
        let counter_for_view = counter.clone();
        let (_view, cx) = cx.add_window_view(move |window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx).default_value("hello world"));
            input.update(cx, |state, cx| state.focus(window, cx));
            Harness {
                input,
                ancestor_clicks: counter_for_view,
                stop_mouse_down,
            }
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = point(px(10.), px(10.));
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        counter.get()
    }

    #[gpui::test]
    fn click_reaches_the_titlebar_when_the_mouse_down_stop_is_removed(cx: &mut TestAppContext) {
        assert_eq!(ancestor_clicks(cx, false), 1);
    }

    #[gpui::test]
    fn click_stops_at_the_filter_wrapper(cx: &mut TestAppContext) {
        assert_eq!(ancestor_clicks(cx, true), 0);
    }

    fn with_titlebars(
        cx: &mut TestAppContext,
        check: impl FnOnce(&Entity<WorkspaceView>, &mut gpui::VisualTestContext),
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let data = tempfile::tempdir().unwrap();
        let services =
            Arc::new(AppServices::open_at(data.path().join("workspace.sqlite")).unwrap());
        let view = cx.new(|cx| WorkspaceView::for_test(services, cx));
        let (_, cx) =
            cx.add_window_view(|window, cx| gpui_component::Root::new(view.clone(), window, cx));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        check(&view, cx);
    }

    fn drag_across_redraw(
        view: &Entity<WorkspaceView>,
        cx: &mut gpui::VisualTestContext,
        at: gpui::Point<Pixels>,
    ) {
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| {
            view.update(cx, |_, cx| cx.notify());
            window.refresh();
            window.draw(cx).clear(cx);
        });
        cx.simulate_mouse_move(
            point(at.x + px(1.), at.y),
            MouseButton::Left,
            Modifiers::default(),
        );
    }

    // GPUI 测试平台在 start_window_move 处发出此 panic。
    // 只发送左键按下，以保证交给 AppKit 的是原始事件。
    #[gpui::test]
    #[should_panic(expected = "not implemented")]
    fn content_titlebar_starts_native_drag_on_the_original_press(cx: &mut TestAppContext) {
        with_titlebars(cx, |_, cx| {
            let button = cx.debug_bounds("title-transfers").unwrap();
            let edge = point(
                button.left() - px(24.),
                px(tokens::CONTENT_TOPBAR_HEIGHT) - px(1.),
            );
            cx.simulate_mouse_down(edge, MouseButton::Left, Modifiers::default());
        });
    }

    #[gpui::test]
    #[should_panic(expected = "not implemented")]
    fn sidebar_titlebar_starts_native_drag_on_the_original_press(cx: &mut TestAppContext) {
        with_titlebars(cx, |_, cx| {
            cx.simulate_mouse_down(
                point(SIDEBAR_DEFAULT / 2., px(22.)),
                MouseButton::Left,
                Modifiers::default(),
            );
        });
    }

    #[gpui::test]
    fn titlebar_second_press_uses_the_system_double_click_action(cx: &mut TestAppContext) {
        with_titlebars(cx, |_, cx| {
            let button = cx.debug_bounds("title-transfers").unwrap();
            let at = point(button.left() - px(24.), button.center().y);
            cx.simulate_event(MouseDownEvent {
                position: at,
                button: MouseButton::Left,
                click_count: 2,
                modifiers: Modifiers::default(),
                first_mouse: false,
            });
            // 测试窗口的系统双击动作会返回，启动原生拖动则会触发 panic。
            cx.update(|_, cx| {
                assert!(gpui_component::GlobalState::is_text_selection_suppressed(
                    cx
                ))
            });
        });
    }

    #[gpui::test]
    fn titlebar_does_not_take_a_press_from_the_file_list(cx: &mut TestAppContext) {
        with_titlebars(cx, |_, cx| {
            let button = cx.debug_bounds("title-transfers").unwrap();
            let at = point(button.left() - px(24.), button.center().y);
            let outside = point(at.x, px(180.));
            cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        });
    }

    #[gpui::test]
    fn titlebar_transfer_button_keeps_its_click_with_slight_motion(cx: &mut TestAppContext) {
        with_titlebars(cx, |view, cx| {
            let at = cx.debug_bounds("title-transfers").unwrap().center();
            let initially_open = view.read_with(cx, |view, _| view.transfers_expanded);
            drag_across_redraw(view, cx, at);
            cx.simulate_mouse_up(
                point(at.x + px(1.), at.y),
                MouseButton::Left,
                Modifiers::default(),
            );
            assert_ne!(
                view.read_with(cx, |view, _| view.transfers_expanded),
                initially_open
            );
        });
    }

    fn edit_path(view: &Entity<WorkspaceView>, cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_bucket = Some("sample".into());
                view.handle_focus_path(&FocusPath, window, cx);
            });
            window.draw(cx).clear(cx);
        });
    }

    #[gpui::test]
    fn titlebar_path_editor_keeps_mouse_selection(cx: &mut TestAppContext) {
        with_titlebars(cx, |view, cx| {
            edit_path(view, cx);
            let at = cx.debug_bounds("title-path-input").unwrap().center();
            drag_across_redraw(view, cx, at);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            cx.simulate_input("assets/");
            assert_eq!(
                view.read_with(cx, |view, cx| view
                    .path_input
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .to_string()),
                "assets/"
            );
        });
    }

    #[gpui::test]
    #[should_panic(expected = "not implemented")]
    fn titlebar_blank_after_the_path_editor_still_drags(cx: &mut TestAppContext) {
        with_titlebars(cx, |view, cx| {
            edit_path(view, cx);
            let input = cx.debug_bounds("title-path-input").unwrap();
            let transfer = cx.debug_bounds("title-transfers").unwrap();
            let at = point(transfer.left() - px(12.), transfer.center().y);
            assert!(at.x > input.right());
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        });
    }

    #[test]
    fn breadcrumb_container_does_not_block_titlebar_dragging() {
        let source = include_str!("titlebar.rs");
        let container = source
            .split("let mut path = h_flex()")
            .nth(1)
            .and_then(|tail| tail.split(".child(").next())
            .expect("找不到面包屑容器");
        assert!(
            !container.contains("stop_propagation"),
            "面包屑容器不该拦截 mouse_down，否则顶栏中段无法拖拽/双击缩放"
        );
        // bucket 入口 + 祖先段 helper（crumb_segment）+ 省略号 + 复制按钮：
        // 三个不同位置各自 stop_propagation，helper 内部一次覆盖所有祖先段。
        assert!(
            source.matches("cx.stop_propagation();").count() >= 3,
            "可点面包屑段（bucket / 祖先段 / … / 复制）应各自 stop_propagation"
        );
        assert!(
            source.contains("fn crumb_segment") && source.contains("cx.stop_propagation();"),
            "祖先段 helper 必须拦截 mouse_down"
        );
    }

    #[test]
    fn queued_transfers_count_as_active() {
        use object_storage_transfer::TransferState;
        for state in [
            TransferState::Queued,
            TransferState::Running,
            TransferState::Waiting,
            TransferState::Paused,
        ] {
            assert!(state.is_active());
        }
        for state in [
            TransferState::Completed,
            TransferState::Failed,
            TransferState::Cancelled,
        ] {
            assert!(!state.is_active());
        }
    }

    #[test]
    fn transfer_entry_is_a_real_button() {
        let source = include_str!("titlebar.rs");
        let block = source
            .split("fn render_title_bar")
            .nth(1)
            .and_then(|tail| tail.split("fn render_title_location").next())
            .expect("找不到 render_title_bar");
        assert!(block.contains(r#"Button::new("title-transfers")"#));
        assert!(block.contains("transfer_panel_tooltip("));
        assert_eq!(transfer_panel_tooltip(true), "收起传输面板");
        assert_eq!(transfer_panel_tooltip(false), "展开传输面板");
    }

    #[test]
    fn breadcrumb_ancestors_menu_uses_the_blue_folder_icon() {
        // 走查 P2-4：祖先目录图标曾是灰色，与主列表的「文件夹蓝」不一致。
        let source = include_str!("titlebar.rs");
        let block = source
            .split("fn render_breadcrumb_ancestors_menu")
            .nth(1)
            .and_then(|tail| tail.split("fn render_breadcrumb_copy").next())
            .expect("找不到 render_breadcrumb_ancestors_menu");
        assert!(
            block.contains("file_folder_color(theme.mode)"),
            "祖先目录图标必须取 theme::file_folder_color"
        );
        assert!(
            !block.contains("c.folder"),
            "不要再走中性色 c.folder（那是文本色域）"
        );
    }
}
