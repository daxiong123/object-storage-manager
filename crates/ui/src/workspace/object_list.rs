//! 对象列表渲染：内容区骨架、表头、行、状态条。

use super::*;

// 窄窗口下给对象名称留出空间；表头、目录和对象行共用列宽。
fn object_size_column() -> gpui::Div {
    div()
        .w(tokens::col_size_width())
        .max_w(gpui::relative(0.20))
        .flex_shrink_0()
        .flex()
        .justify_end()
}

fn object_time_column() -> gpui::Div {
    div()
        .w(tokens::col_time_width())
        .max_w(gpui::relative(0.35))
        .flex_shrink_0()
        .flex()
        .justify_end()
}

/// 底栏是单行固定高度状态条：将多行错误或排查清单折叠为首行单行摘要，
/// 完整多行正文保留在 Tooltip 与无障碍标签中，避免文本上下溢出底栏边界。
pub(super) fn status_bar_summary(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

impl WorkspaceView {
    /// 表格上方的操作工具栏（对象区自己的 chrome）。
    ///
    /// 原先这些控件挤在统一标题栏右端；标题栏的职责是「窗口级导航」——
    /// 侧栏开关、前进/后退、当前位置——上传/过滤/更多属于**对象区**，
    /// 放在表格正上方更贴近它们作用的范围，也不再和窗口拖拽区抢位置。
    /// 布局对齐参考实现：**操作在左、搜索在右**。
    pub(super) fn render_object_toolbar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        h_flex()
            .id("object-toolbar")
            .debug_selector(|| "objects-toolbar".into())
            .w_full()
            .flex_shrink_0()
            .min_h(px(tokens::TOOLBAR_HEIGHT))
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(tokens::gap_compact())
            .px(tokens::pad_ctrl())
            .py(tokens::pad_menu())
            .bg(c.toolbar)
            .border_b_1()
            .border_color(c.border)
            .child(
                h_flex()
                    .debug_selector(|| "objects-toolbar-actions".into())
                    .min_w_0()
                    .max_w_full()
                    .flex_wrap()
                    .flex_shrink_0()
                    .items_center()
                    .gap(tokens::gap_compact())
                    // 上传是高频操作，主按钮与右侧下拉箭头可独立点击。
                    .child(
                        div()
                            .relative()
                            .child(
                                h_flex()
                                    .items_center()
                                    .child(
                                        Button::new("toolbar-upload")
                                            // 两次 .icon() 后者会覆盖前者（上传箭头曾因此消失）
                                            .icon(ui::upload_icon())
                                            .label(if self.uploading {
                                                "选择文件…"
                                            } else {
                                                "上传"
                                            })
                                            .primary()
                                            .with_size(Size::Small)
                                            .h(px(28.))
                                            .pl(tokens::pad_ctrl())
                                            .pr(tokens::pad_ctrl_sm())
                                            .rounded_tl(tokens::radius())
                                            .rounded_bl(tokens::radius())
                                            .rounded_tr(px(0.))
                                            .rounded_br(px(0.))
                                            .disabled(self.uploading)
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(
                                                |this, event: &ClickEvent, window, cx| {
                                                    this.toggle_toolbar_menu(
                                                        ToolbarMenu::Upload,
                                                        event.position(),
                                                        cx,
                                                    );
                                                    if this.open_menu().is_some() {
                                                        this.focus_menu_root(window, cx);
                                                    }
                                                },
                                            )),
                                    )
                                    .child(
                                        Button::new("toolbar-upload-caret")
                                            .icon(Icon::new(IconName::ChevronDown))
                                            .primary()
                                            .with_size(Size::Small)
                                            .w(px(24.))
                                            .h(px(28.))
                                            .px(tokens::gap_compact())
                                            .rounded_tr(tokens::radius())
                                            .rounded_br(tokens::radius())
                                            .rounded_tl(px(0.))
                                            .rounded_bl(px(0.))
                                            .border_l_1()
                                            .border_color(c.primary_foreground.opacity(0.18))
                                            .disabled(self.uploading)
                                            .accessibility_label("上传选项")
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(
                                                |this, event: &ClickEvent, window, cx| {
                                                    this.toggle_toolbar_menu(
                                                        ToolbarMenu::Upload,
                                                        event.position(),
                                                        cx,
                                                    );
                                                    if this.open_menu().is_some() {
                                                        this.focus_menu_root(window, cx);
                                                    }
                                                },
                                            )),
                                    ),
                            )
                            .when(self.toolbar_menu == Some(ToolbarMenu::Upload), |button| {
                                let at = self.toolbar_menu_at.unwrap_or(point(px(8.), px(8.)));
                                button.child(deferred(
                                    anchored()
                                        .anchor(Anchor::TopLeft)
                                        .position_mode(AnchoredPositionMode::Window)
                                        .position(at)
                                        .snap_to_window_with_margin(px(8.))
                                        .child(self.render_upload_menu(theme, cx)),
                                ))
                            }),
                    )
                    .child(
                        ui::btn_secondary(cx, "toolbar-create-folder", "新建目录")
                            .icon(ui::folder_plus_icon())
                            .disabled(self.creating_folder)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_create_folder_overlay(window, cx)
                            })),
                    )
                    .child(ui::divider_v(theme, 16.))
                    // 下载放在工具栏（参照实现如此），不再占底栏位置
                    .child(
                        ui::btn_ghost(cx, "toolbar-download", "下载")
                            .icon(ui::download_icon())
                            .disabled(self.downloading || !self.can_download_selection())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.start_object_download(window, cx)
                            })),
                    )
                    .child(
                        div()
                            .relative()
                            .debug_selector(|| "objects-toolbar-more".into())
                            .child(
                                ui::btn_ghost(cx, "toolbar-more", "更多")
                                    .accessibility_label("更多操作")
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(
                                        |this, event: &ClickEvent, window, cx| {
                                            this.toggle_toolbar_menu(
                                                ToolbarMenu::More,
                                                event.position(),
                                                cx,
                                            );
                                            if this.open_menu().is_some() {
                                                this.focus_menu_root(window, cx);
                                            }
                                        },
                                    ))
                                    .child(
                                        Icon::new(IconName::ChevronDown).size(tokens::text(14.)),
                                    ),
                            )
                            .when(self.toolbar_menu == Some(ToolbarMenu::More), |button| {
                                // 锚定用**触发点的窗口坐标**（与对象右键菜单同一写法）。
                                // 不要用 `anchor(...) + offset(...)` 的相对定位：它锚的是
                                // 「锚定元素所在容器的原点」，而这个按钮所在的容器会变
                                // （从标题栏挪到内容区工具栏后菜单就整体偏移了）。
                                let at = self.toolbar_menu_at.unwrap_or(point(px(8.), px(8.)));
                                button.child(deferred(
                                    anchored()
                                        .anchor(Anchor::TopLeft)
                                        .position_mode(AnchoredPositionMode::Window)
                                        .position(at)
                                        .snap_to_window_with_margin(px(8.))
                                        .child(self.render_top_more_menu(theme, cx)),
                                ))
                            }),
                    ),
            )
            // 搜索与刷新保持一组。宽度不足时一起换行，刷新始终在搜索旁边。
            .child(
                h_flex()
                    .debug_selector(|| "objects-toolbar-search-group".into())
                    .min_w_0()
                    .max_w_full()
                    .flex_shrink_0()
                    .flex_grow_1()
                    .justify_end()
                    .items_center()
                    .gap(tokens::gap_micro())
                    .child(self.render_object_search(cx))
                    .child(
                        ui::icon_button("advanced-search", ui::funnel_icon(), "高级搜索…")
                            .disabled(self.selected_bucket.is_none())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_advanced_search(window, cx)
                            })),
                    )
                    .child(
                        ui::icon_button("toolbar-refresh", Icon::new(IconName::RefreshCw), "刷新")
                            .disabled(self.objects_state == AsyncState::Loading)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.handle_refresh(&Refresh, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 「每页条数」菜单（参照实现右下角）。选项来自 `PAGE_LIMIT_CHOICES`。
    pub(super) fn render_page_limit_menu(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let mut menu = ui::menu::popup(theme);
        for (ix, limit) in PAGE_LIMIT_CHOICES.into_iter().enumerate() {
            let current = limit == self.page_limit;
            // 未选中项保留 14px 等宽图标槽 → 四项文字严格同一基线；
            // 当前项 = accent 对勾 + 文案 500，其余 400（Apple HIG 单选菜单）。
            let row = ui::menu::item_with_weight(
                theme,
                ("page-limit-choice", ix),
                current.then(|| (Icon::new(IconName::Check), c.accent)),
                format!("{limit} 条/页"),
                None,
                true,
                self.menu_highlight == Some(ix),
                if current {
                    gpui::FontWeight::MEDIUM
                } else {
                    gpui::FontWeight::NORMAL
                },
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_menu_hover(ix, *hovered, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.page_limit_menu_open = false;
                this.menu_highlight = None;
                this.set_page_limit(limit, cx);
            }));
            menu = menu.child(row);
        }
        menu.into_any_element()
    }

    /// 切换每页条数：**丢弃选择并重载**。
    ///
    /// 为什么必须丢选择：换页大小会整体换掉可见集，而 ⌘⌫ / 批量下载取的是选择**全集**
    /// （不含可见性判断）——留着旧选择就是「删掉看不见的对象」那个风险。
    /// 提交新的前缀搜索时也要清空旧选区。
    pub(super) fn set_page_limit(&mut self, limit: u32, cx: &mut Context<Self>) {
        self.page_limit_menu_open = false;
        if limit == self.page_limit {
            cx.notify();
            return;
        }
        self.page_limit = limit;
        // reload_objects 会清空 entries/选择并重新请求第一页
        self.reload_objects(cx);
    }

    /// 工具栏右端：**前缀搜索**（参照实现的「文件前缀搜索」）。
    ///
    /// - 常驻控件：输入只是编辑，回车才把输入值当作服务端列举前缀重新请求
    ///   （见 `commit_prefix_search`），所以能查到还没加载出来的对象。
    /// - Esc（`ObjectFilter` → `DismissFilter`）与「清除搜索」共用清除路径。
    ///
    /// 这里只管业务外壳：宽度、点击不穿到列表（列表容器上的空白点击会清空选择）。
    pub(super) fn render_object_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Some(editor) = self.search_input.as_ref() else {
            return div().into_any_element();
        };
        let empty = editor.read(cx).value().trim().is_empty();
        h_flex()
            .id("object-search")
            .debug_selector(|| "objects-search".into())
            .key_context("ObjectFilter")
            .w(ui::search_field_width())
            .min_w_0()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(ui::compact_search_field(
                editor,
                &theme,
                empty,
                cx.listener(|this, _, window, cx| this.commit_prefix_search(window, cx)),
            ))
            .into_any_element()
    }

    /// 中间内容区：对象列表（选中桶后异步加载，含前缀导航与翻页）。
    pub(super) fn render_content(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // 显示顺序在**表头之前**算好并存起来：表头要拿它判断「是否已全选」，
        // 而表头先于列表渲染——放在 render_object_list 里会让表头读到上一帧的缓存。
        self.display_order = display_entry_order(&self.entries, self.object_sort);
        let Some(_bucket) = self.selected_bucket.clone() else {
            // 两种空态必须分开（走查 P2-5）：已有账号但还没选空间时提示「添加账号」
            // 会与顶栏「选择空间」和左侧已有账号自相矛盾。
            let (title, hint) = if self.accounts.is_empty() {
                (
                    "添加账号开始浏览",
                    "点击左侧「+ 添加账号」配置七牛 Kodo、阿里云 OSS 或腾讯云 COS。",
                )
            } else {
                (
                    "选择一个存储空间",
                    "在左侧展开任意账号并点击空间，即可浏览和管理对象。",
                )
            };
            return self
                .with_file_drop(
                    v_flex().flex_1().min_w_0().h_full().min_h_0().child(
                        v_flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .gap(tokens::gap_item())
                            .bg(theme.background)
                            .text_color(theme.muted_foreground)
                            .child(Icon::new(IconName::Inbox).size(tokens::icon_sm()))
                            .child(
                                div()
                                    .text_size(tokens::heading())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(title),
                            )
                            .child(div().text_size(tokens::label()).child(hint)),
                    ),
                    cx,
                )
                .into_any_element();
        };

        let mut content = self.with_file_drop(
            v_flex()
                .relative()
                .flex_1()
                .min_w_0()
                // min_h_0：允许被父容器压缩。缺省的 min-height:auto 会让 20+ 行
                // 内容把 content 撑出窗口，状态条被挤到可视区外（与数据重叠）。
                .min_h_0()
                .h_full()
                .overflow_hidden()
                .bg(theme.background)
                // 工具栏是对象区的常驻 chrome，不该随加载态出现/消失。
                // 导航已经在标题栏里，这里不再叠一条地址栏。
                .child(self.render_object_toolbar(theme, cx))
                .when(self.advanced_search.is_some(), |content| {
                    content.child(self.render_advanced_search_status(theme, cx))
                })
                .when_some(self.search_prefix.clone(), |content, prefix| {
                    let c = crate::theme::app_colors(theme.mode);
                    let label = format!("前缀搜索：{prefix}");
                    content.child(
                        h_flex()
                            .id("prefix-search-status")
                            .w_full()
                            .min_w_0()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(tokens::gap_item())
                            .px(tokens::pad_list_x())
                            .py(tokens::pad_menu())
                            .bg(c.accent_soft)
                            .border_b_1()
                            .border_color(c.border)
                            .text_size(tokens::label())
                            .text_color(c.muted_foreground)
                            .child(
                                div()
                                    .id("prefix-search-status-text")
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .role(gpui::Role::Status)
                                    .aria_label(label.clone())
                                    .child(label),
                            )
                            .child(
                                ui::btn_text_link(cx, "clear-prefix-search", "清除搜索")
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.clear_prefix_search(window, cx);
                                        if let Some(editor) = this.search_input.as_ref() {
                                            editor.update(cx, |state, cx| state.focus(window, cx));
                                        } else {
                                            this.focus_handle.focus(window, cx);
                                        }
                                    })),
                            ),
                    )
                }),
            cx,
        );
        // 选中信息与下载动作在底部状态条里就地展示（见
        // render_object_status_bar）——不做独立于列表的选中条：那种
        // 「选中才出现」的条会把表头与全部行整体下推，选中/取消时
        // 内容跳动，Finder / Linear 都不这样做。
        if self.objects_state == AsyncState::Loading && self.entries.is_empty() {
            content = content.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(tokens::gap_item())
                    .text_color(theme.muted_foreground)
                    .child(Spinner::new())
                    .child("加载对象列表中…"),
            );
            return content.into_any_element();
        }

        if let AsyncState::Failed(msg) = &self.objects_state {
            if self.next_marker.is_none() {
                content = content.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(tokens::gap_item())
                        .text_color(theme.muted_foreground)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(tokens::icon_sm())
                                .text_color(theme.danger),
                        )
                        .child(
                            div()
                                .text_size(tokens::heading())
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child("加载对象列表失败"),
                        )
                        .child(
                            div()
                                .max_w(tokens::text(480.))
                                .text_size(tokens::label())
                                .child(msg.clone()),
                        )
                        .child(
                            Button::new("objects-retry")
                                .label("重试")
                                .with_size(Size::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.retry_first_page(cx))),
                        ),
                );
                return content.into_any_element();
            }
            // 翻页失败但已有数据：保留列表，顶部横幅提示
            content = content.child(
                h_flex()
                    .mx(tokens::pad_ctrl())
                    .mt(tokens::gap_item())
                    .gap(tokens::gap_item())
                    .px(tokens::pad_ctrl_sm())
                    .py(tokens::pad_menu())
                    .rounded(tokens::radius())
                    .text_color(theme.danger)
                    .text_size(tokens::label())
                    .child(Icon::new(IconName::TriangleAlert))
                    .child(format!("加载更多失败：{msg}")),
            );
        }

        content = content
            .child(self.render_object_list_header(theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                        this.object_list_active = true;
                        cx.notify();
                    }))
                    .child(self.render_object_list(theme, cx)),
            )
            .child(self.render_object_status_bar(theme, cx));
        content.into_any_element()
    }

    /// ⌘F：聚焦前缀搜索框（参照实现里搜索是工具栏上的常驻控件）。
    pub(super) fn handle_focus_object_search(
        &mut self,
        _: &FocusObjectSearch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        self.ensure_search_input(window, cx);
        if let Some(editor) = self.search_input.as_ref() {
            editor.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    /// Esc：优先关 ⌘L 路径框，否则清除已提交的前缀搜索并返回原目录。
    ///
    /// 搜索框是常驻控件，Esc 不隐藏它；与「清除搜索」按钮共用 `clear_prefix_search`。
    pub(super) fn handle_dismiss_filter(
        &mut self,
        _: &DismissFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.path_input.take().is_some() {
            self.focus_handle.focus(window, cx);
            cx.notify();
            return;
        }
        if self.cancel_favorite_title(window, cx) {
            return;
        }
        if self.advanced_search_overlay_open() {
            self.close_advanced_search(window, cx);
        } else {
            self.clear_prefix_search(window, cx);
        }
    }

    /// 对象列表本体：虚拟列表（`uniform_list`）+ 行级操作列。
    ///
    /// **空白点击清空选择（B6）挂在滚动容器上**：`UniformList` 自己实现了
    /// `InteractiveElement`，它的 base 就是那个带 `BlockMouseExceptScroll`
    /// hitbox 的滚动容器，所以清空处理器仍落在「收得到空白点击」的那一层。
    /// 历史上试过**祖先**容器（内容区）的 capture 与 bubble 两版，都因那层
    /// hitbox 覆盖范围不可靠而失败——这里不是祖先，是滚动容器本身。
    /// 行处理器一律 `stop_propagation`，所以能冒泡到这里的一定没命中任何行：
    /// 判据不需要几何，也不依赖注册顺序。
    ///
    /// 行高必须是**确定**的（`tokens::row_height()`）：虚拟列表按**第 0 行**的
    /// 高度给所有行排版（`item_height * item_count`），行不能再由内容撑开。
    pub(super) fn render_object_list(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.entries.is_empty() && self.objects_state == AsyncState::Idle {
            if let Some(search) = &self.advanced_search {
                let (title, hint) = search.empty_message();
                return Self::object_list_placeholder(theme, IconName::Search, title, hint);
            }
            if self.search_prefix.is_some() {
                return if self.next_marker.is_some() {
                    Self::object_list_placeholder(
                        theme,
                        IconName::Search,
                        "当前页没有可见对象",
                        "可加载更多继续查找，或清除搜索返回目录",
                    )
                } else {
                    Self::object_list_placeholder(
                        theme,
                        IconName::Search,
                        "没有匹配的对象",
                        "试试其他前缀，或清除搜索返回目录",
                    )
                };
            }
            return Self::object_list_placeholder(
                theme,
                IconName::Inbox,
                "此目录为空",
                "拖入文件或文件夹即可上传",
            );
        }

        let background = theme.background;
        let rows_theme = theme.clone();
        uniform_list(
            "object-list",
            self.display_order.len(),
            cx.processor(
                move |this: &mut Self,
                      range: Range<usize>,
                      _: &mut Window,
                      cx: &mut Context<Self>| {
                    this.object_rows_in_range(range, &rows_theme, cx)
                },
            ),
        )
        .track_scroll(&self.object_list_scroll)
        .flex_1() // row 主轴：宽度占满
        // h_full 必须显式：包裹层（row 容器）不拉伸子元素高度，缺省时
        // 滚动容器高度=内容自然高度 → 越过包裹层叠在状态条上、且无溢出
        // 不产生滚动（滚动条失效）。约束后溢出才成立，滚动条恢复。
        .h_full()
        .min_h_0()
        .bg(background)
        // 列表容器两侧 8px + 行内距 8px = 16px，与表头及状态条左沿齐平。
        .px(tokens::pad_ctrl_sm())
        .pt(tokens::pad_menu())
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // 从外部应用点回非激活窗口空白区（first_mouse）只激活窗口，不误清行内重命名。
                if event.first_mouse && this.renaming.is_some() {
                    window.prevent_default();
                    cx.stop_propagation();
                    return;
                }
                if this.selected_object_keys.is_empty() && this.selected_object_key.is_none() {
                    return;
                }
                // clear_object_selection 一并关掉行内菜单/详情弹层
                this.clear_object_selection();
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// 空态占位（整块居中）：目录为空 / 搜索无匹配或当前页无可见对象。
    ///
    /// 原先它是滚动容器的子元素；`uniform_list` 不接受子元素，所以改成与列表
    /// **互换**的整块占位。视觉上仍是「内容区中央的一段提示」，只是不再可滚动
    /// ——空态本来也没有可滚的内容。
    fn object_list_placeholder(
        theme: &Theme,
        icon: IconName,
        title: &'static str,
        hint: &'static str,
    ) -> AnyElement {
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(tokens::gap_item())
            .text_color(theme.muted_foreground)
            .child(Icon::new(icon).size(tokens::icon_sm()))
            .child(
                div()
                    .debug_selector(move || title.into())
                    .text_size(tokens::heading())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(title),
            )
            .child(div().text_size(tokens::label()).child(hint))
            .into_any_element()
    }

    /// 表头（钉在滚动容器外，与状态条同级——滚动后仍在，Finder/Linear 语义）。
    pub(super) fn render_object_list_header(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut files = 0;
        let mut selected_files = 0;
        for entry in &self.entries {
            if let ListingEntry::Object(file) = entry {
                files += 1;
                selected_files += usize::from(self.selected_object_keys.contains(&file.key));
            }
        }
        // 表头是列名，不是第二条工具栏：次要色、无底、与行同高同内边距。
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(tokens::object_header_height())
            .px(tokens::pad_list_x())
            .border_b_1()
            .border_color(theme.border)
            .text_size(tokens::label())
            .text_color(theme.muted_foreground)
            .child(
                // 全选只覆盖已加载的文件，目录是独立的下载目标。
                div()
                    .debug_selector(|| "file-select-all".into())
                    .w(tokens::col_check_width())
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        Checkbox::new("header-select-all")
                            .accessibility_label("全选已加载的文件")
                            .tooltip("全选已加载的文件（不含文件夹）")
                            .disabled(files == 0)
                            .checked(files > 0 && selected_files == files)
                            .indeterminate(selected_files > 0 && selected_files < files)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                if *checked {
                                    this.handle_select_all(&SelectObjectAll, window, cx);
                                } else {
                                    this.clear_object_selection();
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .child(
                div()
                    .id("header-name")
                    .debug_selector(|| "objects-header-name".into())
                    .flex_1()
                    .min_w_0()
                    .hover(|el| el.text_color(theme.foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.object_sort = this.object_sort.cycle_name();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("名称{}", self.object_sort.name_mark())),
                    ),
            )
            .child(
                object_size_column()
                    .id("header-size")
                    .hover(|el| el.text_color(theme.foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.object_sort = this.object_sort.cycle_size();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("大小{}", self.object_sort.size_mark())),
                    ),
            )
            .child(
                object_time_column()
                    .id("header-time")
                    .hover(|el| el.text_color(theme.foreground))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.object_sort = this.object_sort.cycle_time();
                            cx.notify();
                        }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(format!("最新修改时间{}", self.object_sort.time_mark())),
                    ),
            )
    }

    /// 图标始终可见。编辑态只替换名称，同一行内就地展示校验结果。
    pub(super) fn render_object_name_cell(
        &self,
        object: &CloudObject,
        theme: &Theme,
    ) -> AnyElement {
        if let Some((_, editor)) = self.renaming.as_ref().filter(|(key, _)| key == &object.key) {
            return inline_rename_field(
                theme,
                &object.key,
                editor,
                self.rename_error.as_deref(),
                self.renaming_busy,
            )
            .into_any_element();
        }
        let icon =
            crate::file_type::file_type_icon(&object.key, theme.mode).size(tokens::text(16.));
        let display = match self.search_result_path(&object.key) {
            Some(path) => ui::middle_truncate_path(path, 52),
            None => display_name(&object.key).to_owned(),
        };
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(tokens::gap_item())
            .child(icon)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .map(|el| {
                        #[cfg(test)]
                        let el = super::test_ui::observe(el, &display);
                        el
                    })
                    .child(display),
            )
            .when(self.has_preview_draft(&object.key), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .px(tokens::pad_menu())
                        .rounded(tokens::radius())
                        .bg(theme.muted)
                        .text_size(tokens::caption())
                        .text_color(theme.muted_foreground)
                        .child("草稿"),
                )
            })
            .into_any_element()
    }

    /// 虚拟列表的行渲染回调：只渲染可见区间 `range`（显示顺序里的**槽位**下标）。
    ///
    /// 越界一律跳过而不是 panic：`display_order` 与 `entries` 在同一次 render 内
    /// 一起更新，而本回调到 layout 阶段才被调用，理论上有窗口期。用 `get()` 兜住
    /// 后最坏表现是少画一行，既不会 panic 也不会画错行。
    pub(super) fn object_rows_in_range(
        &mut self,
        range: Range<usize>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = Vec::with_capacity(range.len());
        for slot in range {
            let Some(&ix) = self.display_order.get(slot) else {
                continue;
            };
            let Some(entry) = self.entries.get(ix) else {
                continue;
            };
            rows.push(self.object_row(ix, entry, theme, cx));
        }
        rows
    }

    /// 单行渲染（目录前缀 / 云对象）。
    ///
    /// 每行显式固定为 `tokens::row_height()` 并设 `row_line_height()`：虚拟列表
    /// 按第 0 行给所有行定高，所以每一行都必须正好这么高——包括行内重命名那行
    /// （它的输入框是库固定的 24px，行盒已按此留量，见 tokens::row_height）。
    fn object_row(
        &self,
        ix: usize,
        entry: &ListingEntry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match entry {
            ListingEntry::CommonPrefix(prefix) => {
                let label = display_name(prefix).to_string();
                let prefix_sel = prefix.clone();
                let prefix_check = prefix.clone();
                let prefix_menu = prefix.clone();
                let selected = self.selected_object_key.as_deref() == Some(prefix.as_str())
                    && self.selected_object_keys.is_empty();
                let prefix_nav = prefix.clone();
                h_flex()
                    .id(("object-row", ix))
                    .debug_selector(move || format!("object-entry-{ix}"))
                    .relative()
                    .w_full()
                    .h(tokens::row_height())
                    .items_center()
                    .px(tokens::pad_ctrl_sm())
                    .rounded(tokens::radius())
                    .text_size(tokens::body())
                    .line_height(tokens::row_line_height())
                    .when(selected, |row| row.bg(theme.selection))
                    .when(!selected, |row| row.hover(|row| row.bg(theme.list_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if event.first_mouse && this.renaming.is_some() {
                                window.prevent_default();
                                return;
                            }
                            this.handle_object_row_click(
                                ClickedEntry::CommonPrefix(prefix_sel.clone()),
                                event.modifiers,
                                cx,
                            );
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.toggle_object_context_menu(
                                &prefix_menu,
                                event.position,
                                window,
                                cx,
                            );
                        }),
                    )
                    // 双击进入目录 —— 与对象行「双击整行预览」同一套 Finder 语义
                    // （判据见纯函数 `row_activation`）：单击只做选择（含 ⌘/⇧
                    // 语义），进入目录要双击。
                    .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                        if !row_activation(event.click_count(), this.renaming.is_some()) {
                            return;
                        }
                        this.open_prefix(prefix_nav.clone(), cx);
                    }))
                    .child(
                        div()
                            .debug_selector(|| format!("directory-check-{ix}"))
                            .w(tokens::col_check_width())
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Checkbox::new(("directory-selection", ix))
                                    .accessibility_label(format!("选择文件夹 {label}"))
                                    .tooltip("单独选择此文件夹以下载")
                                    .checked(selected)
                                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                        if *checked {
                                            this.select_download_directory(&prefix_check, cx);
                                        } else {
                                            this.clear_object_selection();
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(tokens::gap_item())
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(tokens::text(16.))
                                    .text_color(crate::theme::file_folder_color(theme.mode)),
                            )
                            .child(div().min_w_0().truncate().child(label)),
                    )
                    .child(
                        object_size_column()
                            .text_color(theme.muted_foreground)
                            .child("-"),
                    )
                    .child(
                        object_time_column()
                            .text_color(theme.muted_foreground)
                            .child("-"),
                    )
                    .child(self.row_menu(prefix, theme, cx))
                    .into_any_element()
            }
            ListingEntry::Object(object) => {
                // 高亮、复选框和批量操作共用同一选中集合。
                // 普通单击 / ↑↓ 会把集合替换成 `{key}`；⌘Click / 复选框 / ⇧Click / ⌘A
                // 才产生多选。因此行高亮与复选框读同一个 `checked`——不再出现
                // 「行变蓝、复选框空、状态条不显示已选 1 项」的分裂态。
                let checked = self.selected_object_keys.contains(&object.key);
                let flash = self
                    .upload_sync
                    .highlight(&object.key)
                    .filter(|_| !checked && !cx.reduce_motion());
                let tint = crate::theme::app_colors(theme.mode).accent_soft;
                let display_key = object.key.clone();
                let key = object.key.clone();
                let check_key = object.key.clone();
                let right_key = object.key.clone();
                let dbl_key = object.key.clone();
                let size = format_size(object.size);
                let time = if object.put_time_millis == 0 {
                    "未提供".into()
                } else {
                    format_time(object.put_time_millis)
                };
                let row = h_flex()
                    .id(("object-row", ix))
                    .debug_selector(move || format!("object-entry-{ix}"))
                    .relative()
                    .w_full()
                    .h(tokens::row_height())
                    .items_center()
                    .px(tokens::pad_ctrl_sm())
                    .rounded(tokens::radius())
                    .text_size(tokens::body())
                    .line_height(tokens::row_line_height())
                    .when(self.advanced_search.is_some(), |row| {
                        row.aria_label(display_key.clone())
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(display_key.clone())
                                    .build(window, cx)
                            })
                    })
                    .when(checked, |row| row.bg(theme.selection))
                    .when(!checked, |row| row.hover(|row| row.bg(theme.list_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            // 命中行 = 不再是空白点击（见列表容器的清空处理器）
                            cx.stop_propagation();
                            if event.first_mouse && this.renaming.is_some() {
                                window.prevent_default();
                                return;
                            }
                            this.handle_object_row_click(
                                ClickedEntry::Object(key.clone()),
                                event.modifiers,
                                cx,
                            );
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            // event.position 是窗口坐标，菜单以它为锚点。
                            // 右键同时把当前行收敛到本行（行内操作列已删除，
                            // 右键是行级动作唯一贴着行的入口）。
                            this.toggle_object_context_menu(&right_key, event.position, window, cx);
                        }),
                    )
                    // 双击整行打开预览（Finder 语义；判据见纯函数
                    // `row_activation`）。单击仍只做选择：双击的第一次单击已经
                    // 把选中收敛到本行，这里再显式 scope 一次只为兜住「⌘/⇧ 双击」
                    // 这类组合键下的选中集合。
                    //
                    // 注意行上的 `on_mouse_down` 里有 `stop_propagation()`，
                    // 它不会吞掉本回调：gpui 在 capture 阶段就清掉了 pending
                    // mouse_down，click 监听在 bubble 阶段照常触发
                    // （elements/div.rs 的 mouse_up 处理器）。
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if !row_activation(event.click_count(), this.renaming.is_some()) {
                            return;
                        }
                        this.select_object_for_row_action(&dbl_key);
                        this.open_preview_overlay(window, cx);
                    }))
                    .child(
                        div()
                            .w(tokens::col_check_width())
                            .flex_shrink_0()
                            // 复选框自己吃掉 mouse_down，否则行处理器会把它当成
                            // 「点行」而先做一次选择，再叠加一次切换
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Checkbox::new(("row-check", ix))
                                    .accessibility_label(format!(
                                        "选择文件 {}",
                                        display_name(&object.key)
                                    ))
                                    .checked(checked)
                                    .on_click(cx.listener(move |this, _: &bool, _, cx| {
                                        this.toggle_object_key_selection(&check_key, cx)
                                    })),
                            ),
                    )
                    .child(self.render_object_name_cell(object, theme))
                    .child(
                        object_size_column()
                            .text_color(theme.muted_foreground)
                            .text_size(tokens::label())
                            .child(div().min_w_0().truncate().child(size)),
                    )
                    .child(
                        object_time_column()
                            .text_color(theme.muted_foreground)
                            .text_size(tokens::label())
                            .child(div().min_w_0().truncate().child(time)),
                    )
                    .child(self.row_menu(&object.key, theme, cx));
                match flash {
                    None => row.into_any_element(),
                    Some(false) => row.bg(tint).into_any_element(),
                    Some(true) => {
                        use gpui::AnimationExt as _;
                        row.with_animation(
                            ("uploaded-row", ix),
                            gpui::Animation::new(ui::motion::UPLOAD_FADE),
                            move |row, t| row.bg(tint.opacity(1. - t)),
                        )
                        .into_any_element()
                    }
                }
            }
        }
    }

    /// 两种行共用触发点的窗口坐标。相对滚动行定位会随视口移动而偏移。
    fn row_menu(&self, key: &str, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let at = self
            .object_menu_at
            .filter(|_| self.object_menu_open.as_deref() == Some(key));
        div().relative().when_some(at, |el, at| {
            el.child(deferred(
                anchored()
                    .anchor(Anchor::TopLeft)
                    .position_mode(AnchoredPositionMode::Window)
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(self.render_object_menu(theme, cx)),
            ))
        })
    }

    /// 对象区状态条：「共 N 项」+ 翻页。固定钉在内容区底部（Finder 语义），
    /// 恒定全宽，不随条数滚动或浮动——滚动容器里只放行，任何常驻元素
    /// 必须在滚动容器外（否则条数少时上浮、条数多时被卷走）。
    pub(super) fn render_object_status_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        let visible_count = self.entries.len();
        let mut bar = h_flex()
            .debug_selector(|| "objects-status".into())
            .w_full()
            .flex_shrink_0() // 不被滚动区挤压，恒定钉底
            .h(px(tokens::STATUS_BAR_HEIGHT))
            .px(tokens::pad_list_x())
            .gap(tokens::gap_item())
            .items_center()
            .bg(c.background)
            .border_t_1()
            .border_color(c.border)
            .text_size(tokens::label())
            .text_color(c.muted_foreground)
            // 左段：条目计数（+ 当前排序）。参照实现左段是页码，我们的分页是
            // marker 式（没有真实页码），所以这里放真实计数，不编造页码。
            .child(if visible_count == self.entries.len() {
                format!("共 {} 项", self.entries.len())
            } else {
                format!("显示 {visible_count} / 共 {} 项", self.entries.len())
            });
        if let Some(label) = self.object_sort.label() {
            bar = bar.child(format!("· {label}"));
        }
        // 中段（弹性槽）：反馈消息优先，否则显示选中数量 + 清除入口。
        // 占满剩余宽度，右段才始终贴右、不随消息出现而平移。
        let mut middle = div().flex_1().min_w_0().overflow_hidden();
        match (
            &self.upload_sync.error,
            &self.download_message,
            self.selection_summary(),
        ) {
            (Some(reason), _, _) => {
                let reason = reason.clone();
                let message = "文件已上传，列表刷新失败";
                middle = middle.child(
                    h_flex()
                        .min_w_0()
                        .gap(tokens::gap_compact())
                        .items_center()
                        .child(
                            div()
                                .id("upload-sync-failure")
                                .min_w_0()
                                .truncate()
                                .role(gpui::Role::Status)
                                .aria_label(format!("{message}。{reason}"))
                                .tooltip(move |window, cx| {
                                    gpui_component::tooltip::Tooltip::new(format!(
                                        "{message}。{reason}"
                                    ))
                                    .build(window, cx)
                                })
                                .text_color(c.danger)
                                .child(message),
                        )
                        .child(
                            ui::btn_text_link(cx, "retry-upload-listing", "重试")
                                .debug_selector(|| "retry-upload-listing".into())
                                .accessibility_label("重新查询已上传的文件")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.retry_upload_listing(cx)),
                                ),
                        ),
                );
            }
            (_, Some(message), _) => {
                let tone = if message.is_error {
                    c.danger
                } else {
                    c.success
                };
                let summary = status_bar_summary(&message.text);
                let detail = message.text.clone();
                let mut row = h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(tokens::gap_item())
                    .child(
                        h_flex()
                            .id("object-operation-result")
                            .debug_selector(|| "object-operation-result".into())
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap(tokens::gap_compact())
                            .role(gpui::Role::Status)
                            .aria_label(detail.clone())
                            .tooltip(move |window, cx| {
                                gpui_component::tooltip::Tooltip::new(detail.clone())
                                    .build(window, cx)
                            })
                            .child(ui::status_dot(tone))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .truncate()
                                    .text_color(tone)
                                    .child(summary),
                            ),
                    );
                if self.failed_location.is_some() {
                    row = row.child(ui::btn_ghost(cx, "retry-location", "重试定位").on_click(
                        cx.listener(|this, _, window, cx| {
                            this.retry_remote_location(false, window, cx)
                        }),
                    ));
                    if self.failed_object_location() {
                        row = row.child(
                            ui::btn_ghost(cx, "open-location-parent", "打开所在目录").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.retry_remote_location(true, window, cx)
                                }),
                            ),
                        );
                    }
                }
                if message.is_error {
                    row = row.child(
                        ui::btn_text_link(cx, "dismiss-object-message", "关闭")
                            .debug_selector(|| "dismiss-object-message".into())
                            .accessibility_label("关闭状态栏错误提示")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.download_message = None;
                                this.failed_location = None;
                                cx.notify();
                            })),
                    );
                }
                middle = middle.child(row);
            }
            (_, None, Some(summary)) => {
                middle = middle.child(
                    h_flex()
                        .items_center()
                        .gap(tokens::gap_item())
                        .child(
                            div()
                                .text_color(c.foreground)
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(summary),
                        )
                        .child(
                            ui::btn_text_link(cx, "clear-object-selection", "清除")
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.clear_object_selection();
                                    cx.notify();
                                })),
                        ),
                );
            }
            (_, None, None) => {}
        }
        bar = bar.child(middle);
        // 每页条数选择框在末尾显示选择箭头。
        bar = bar.child(
            div()
                .relative()
                .child(
                    Button::new("page-limit")
                        .debug_selector(|| "objects-page-limit".into())
                        .ghost()
                        .with_size(Size::Small)
                        .h(px(22.))
                        .px(tokens::pad_ctrl_sm())
                        .rounded(px(5.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.ctrl_bg)
                        .text_color(c.muted_foreground)
                        .accessibility_label(format!("每页 {} 条", self.page_limit))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                            this.page_limit_menu_open = !this.page_limit_menu_open;
                            if this.page_limit_menu_open {
                                this.close_other_menus_for(OpenMenu::PageLimit);
                                this.focus_menu_root(window, cx);
                            }
                            this.page_limit_menu_at = Some(event.position());
                            cx.notify();
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(tokens::gap_tight())
                                .child(format!("{} 条/页", self.page_limit))
                                .child(
                                    // Apple HIG：Pop-up button 用双向上下箭头表意「可选列表」。
                                    ui::transfer_icon()
                                        .size(tokens::text(14.))
                                        .text_color(theme.muted_foreground),
                                ),
                        ),
                )
                .when(self.page_limit_menu_open, |el| {
                    let at = self.page_limit_menu_at.unwrap_or(point(px(8.), px(8.)));
                    el.child(deferred(
                        anchored()
                            .anchor(Anchor::TopRight)
                            .position_mode(AnchoredPositionMode::Window)
                            .position(at)
                            .snap_to_window_with_margin(px(8.))
                            .child(self.render_page_limit_menu(theme, cx)),
                    ))
                }),
        );
        if self.next_marker.is_some() {
            bar = bar.child(
                ui::btn_ghost_sm(
                    cx,
                    "objects-load-more",
                    if self.loading_more {
                        "加载中…"
                    } else {
                        "加载更多"
                    },
                )
                .debug_selector(|| "objects-load-more".into())
                .loading(self.loading_more)
                .disabled(self.loading_more)
                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx))),
            );
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Focusable;

    fn seed_workspace(
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<WorkspaceView>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|w, cx| {
            let view = cx.new(|cx| WorkspaceView::for_test(services, cx));
            workspace = Some(view.clone());
            gpui_component::Root::new(view, w, cx)
        });
        let view = workspace.unwrap();
        cx.update(|w, _| w.activate_window());
        cx.run_until_parked();
        cx.simulate_resize(gpui::size(px(720.), px(520.)));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_bucket = Some("isolated".into());
                view.entries = vec![ListingEntry::Object(CloudObject {
                    key: "notes.txt".into(),
                    size: 10,
                    mime_type: None,
                    etag: None,
                    put_time_millis: 0,
                })];
                view.objects_state = AsyncState::Idle;
                view.restore_workspace_focus(window, cx);
                cx.notify();
            });
            _ = window.draw(cx);
        });
        (view, cx)
    }

    #[gpui::test]
    fn object_toolbar_and_name_column_fit_minimum_window(cx: &mut gpui::TestAppContext) {
        let (view, cx) = seed_workspace(cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.next_marker = Some("page-2".into());
                view.object_sort = ObjectSort::NameAsc;
                view.select_object_for_row_action("notes.txt");
                cx.notify();
            });
            _ = window.draw(cx);
        });
        let initial_toolbar = cx.debug_bounds("objects-toolbar").unwrap();
        let divider = point(initial_toolbar.left(), px(180.));
        let wider = point(px(431.), divider.y);
        cx.simulate_mouse_down(divider, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(wider, MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_up(wider, MouseButton::Left, gpui::Modifiers::default());
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        let toolbar = cx.debug_bounds("objects-toolbar").unwrap();
        let search_group = cx.debug_bounds("objects-toolbar-search-group").unwrap();
        let name = cx.debug_bounds("objects-header-name").unwrap();
        let actions = cx.debug_bounds("objects-toolbar-actions").unwrap();
        assert!(
            toolbar.left() > initial_toolbar.left(),
            "synthetic sidebar resize must reach a narrower content pane: {initial_toolbar:?} -> {toolbar:?}",
        );
        assert!(
            search_group.right() <= toolbar.right() && search_group.bottom() <= toolbar.bottom(),
            "search and refresh must fit in the toolbar: {search_group:?} vs {toolbar:?}",
        );
        assert!(actions.right() <= toolbar.right() && actions.bottom() <= toolbar.bottom());
        assert!(
            name.size.width >= px(96.),
            "reserve enough space for an object name: {name:?}",
        );
        let status = cx.debug_bounds("objects-status").unwrap();
        let page_limit = cx.debug_bounds("objects-page-limit").unwrap();
        let load_more = cx.debug_bounds("objects-load-more").unwrap();
        assert!(
            load_more.right() <= status.right() && page_limit.right() <= status.right(),
            "paging controls must fit in the status bar: {page_limit:?}, {load_more:?} vs {status:?}",
        );

        cx.simulate_resize(gpui::size(px(1280.), px(680.)));
        cx.update(|window, cx| {
            _ = window.draw(cx);
        });
        let search_group = cx.debug_bounds("objects-toolbar-search-group").unwrap();
        let actions = cx.debug_bounds("objects-toolbar-actions").unwrap();
        assert_eq!(
            search_group.center().y,
            actions.center().y,
            "the toolbar should return to one row after widening"
        );
    }

    #[gpui::test]
    fn search_double_click_keeps_input_focus_and_search_icon_submits(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = seed_workspace(cx);
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input("notes");
        view.read_with(cx, |view, cx| {
            assert!(view.search_prefix.is_none());
            assert_eq!(
                view.search_input
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .as_ref(),
                "notes"
            );
        });
        let search = cx.debug_bounds("objects-search").unwrap();
        let text = point(search.left() + px(51.), search.center().y);
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: text,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: MouseButton::Left,
            position: text,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
        });
        cx.update(|window, cx| {
            let field = view.read(cx).search_input.as_ref().unwrap().read(cx);
            assert!(field.focus_handle(cx).is_focused(window));
            assert_eq!(field.selected_range(), 0.."notes".len());
        });

        let submit = cx.debug_bounds("objects-search-submit").unwrap().center();
        cx.simulate_click(submit, gpui::Modifiers::default());
        assert_eq!(
            view.read_with(cx, |view, _| view.search_prefix.clone())
                .as_deref(),
            Some("notes")
        );

        let more = cx.debug_bounds("objects-toolbar-more").unwrap().center();
        cx.simulate_click(more, gpui::Modifiers::default());
        assert_eq!(
            view.read_with(cx, |view, _| view.toolbar_menu),
            Some(ToolbarMenu::More)
        );
        cx.simulate_keystrokes("escape");
        assert!(view.read_with(cx, |view, _| view.toolbar_menu.is_none()));
    }

    #[test]
    fn status_bar_summary_collapses_multiline_error_to_single_first_line() {
        let message = preview_download_error_message(
            "demo-bucket",
            "docs/rc3-note.txt",
            "API 错误 (HTTP 404): download_object[iovip.qbox.me]: no such domain",
        );
        let summary = status_bar_summary(&message);
        assert!(!summary.contains('\n') && !summary.contains('\r'));
        assert!(summary.starts_with("无法预览：API 错误 (HTTP 404)"));
        assert!(!summary.contains("请检查"));
        assert_eq!(
            status_bar_summary("\n  第一行   多空格 \n第二行"),
            "第一行 多空格"
        );
    }

    #[gpui::test]
    fn multiline_status_bar_error_stays_inside_status_bar_and_can_be_dismissed(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = seed_workspace(cx);
        let error = preview_download_error_message(
            "demo-bucket",
            "rc3-note.txt",
            "API 错误 (HTTP 404): download_object[iovip.qbox.me]: no such domain；已尝试下载域名：iovip.qbox.me",
        );
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: error,
                });
                cx.notify();
            });
            _ = window.draw(cx);
        });
        let bar = cx.debug_bounds("objects-status").expect("状态栏应已渲染");
        let msg = cx
            .debug_bounds("object-operation-result")
            .expect("状态栏错误消息应已渲染");
        let dismiss = cx
            .debug_bounds("dismiss-object-message")
            .expect("错误提示应提供关闭入口");
        assert!(
            msg.top() >= bar.top() && msg.bottom() <= bar.bottom(),
            "多行错误摘要不得上下溢出底栏：bar={bar:?}, msg={msg:?}"
        );
        assert!(
            dismiss.top() >= bar.top() && dismiss.bottom() <= bar.bottom(),
            "关闭按钮应留在底栏内：bar={bar:?}, dismiss={dismiss:?}"
        );
        cx.simulate_click(dismiss.center(), gpui::Modifiers::default());
        assert!(
            view.read_with(cx, |view, _| view.download_message.is_none()),
            "点击关闭后应清空状态栏错误提示"
        );
    }
}

#[cfg(test)]
#[gpui::test]
fn advanced_result_truncation_retains_full_action_key(cx: &mut gpui::TestAppContext) {
    use super::{advanced_search::write_fixture::SearchCloud, test_ui as h};
    let (workspace, cx) = h::setup(cx, 1.);
    let keys =
        ["alpha", "beta"].map(|group| format!("{group}/{}/封面.png", "中文目录/".repeat(14)));
    let cloud = SearchCloud::new(&[]);
    cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            cloud.setup(v, &[&keys[0], &keys[1]], cx);
            v.clear_object_selection();
            cx.notify();
        })
    });
    h::draw(cx);
    for (index, id) in ["object-entry-0", "object-entry-1"].into_iter().enumerate() {
        let group = keys[index].split('/').next().unwrap();
        let labels = h::labels();
        let label = &labels
            .iter()
            .find(|l| l.text.starts_with(group))
            .unwrap()
            .text;
        assert!(label.chars().count() <= 52 && label.contains('…') && label.ends_with("封面.png"));
        h::click(cx, id);
        workspace.read_with(cx, |v, _| {
            assert_eq!(v.action_target_keys(), [keys[index].clone()])
        });
    }
    cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            v.advanced_search = None;
            cx.notify();
        })
    });
    h::draw(cx);
    let names = h::labels();
    assert!(names.iter().all(|l| l.text == "封面.png") && names.len() >= 2);
    for id in ["object-entry-0", "object-entry-1"] {
        h::assert_visible(cx, id);
    }
}
