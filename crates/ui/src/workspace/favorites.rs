use object_storage_persistence::Favorite;

use super::*;

#[derive(Default)]
pub(super) struct Favorites {
    items: Vec<Favorite>,
    error: Option<String>,
    generation: u64,
    collapsed: bool,
    busy: bool,
    editor: Option<(i64, Entity<InputState>)>,
}

impl WorkspaceView {
    pub(super) fn load_favorites(&mut self, cx: &mut Context<Self>) {
        self.favorites.generation += 1;
        let generation = self.favorites.generation;
        let services = self.services.clone();
        cx.spawn(async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.list_favorites() })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.favorites.generation != generation {
                    return;
                }
                match result {
                    Ok(items) => {
                        this.favorites.items = items;
                        this.favorites.error = None;
                    }
                    Err(error) => this.favorites.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn invalidate_favorites(&mut self, id: &str, deleted: bool, cx: &mut Context<Self>) {
        if deleted {
            self.favorites.items.retain(|item| item.account_id != id);
        } else {
            for item in &mut self.favorites.items {
                if item.account_id == id {
                    item.active = false;
                }
            }
        }
        self.browse_generation += 1;
        self.load_favorites(cx);
    }

    pub(super) fn add_current_favorite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_folder_favorite(self.current_prefix.clone().unwrap_or_default(), window, cx);
    }

    pub(super) fn add_folder_favorite(
        &mut self,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.favorites.busy || self.pending_prompt.is_some() || self.account_modal.is_some() {
            return;
        }
        let Some((account, mut bucket)) = self.current_browse_target() else {
            return;
        };
        let existing = self.favorites.items.iter().find(|item| {
            item.account_id == account.id
                && item.bucket.kind == bucket.kind
                && item.bucket.name == bucket.name
                && item.prefix == prefix
                && item.active
        });
        if let Some(existing) = existing {
            self.open_favorite(existing.id, window, cx);
            return;
        }
        let path = format!("{}/{}", bucket.name, prefix);
        let name = if prefix.is_empty() {
            &bucket.name
        } else {
            display_name(&prefix)
        };
        let title: String = name
            .chars()
            .filter(|ch| !ch.is_control())
            .take(50)
            .collect();
        let title = if title.trim().is_empty() {
            "目录".into()
        } else {
            title
        };
        let confirm = self.prompt_sheet(
            window,
            cx,
            "favorite-add",
            PromptTone::Info,
            Icon::new(IconName::Star),
            "添加到收藏",
            format!(
                "{} · {}\n{path}",
                account.provider.display_name(),
                account.name
            ),
            None,
            vec![
                PromptButtonSpec::new("取消", PromptButtonStyle::Outline),
                PromptButtonSpec::new("添加", PromptButtonStyle::Primary),
            ],
            0,
        );
        let services = self.services.clone();
        let generation = self.browse_generation;
        let account_id = account.id.clone();
        cx.spawn(async move |view, cx| {
            if !matches!(confirm.await, Ok(1)) {
                return;
            }
            let Ok(true) = view.update(cx, |this, cx| {
                if this.favorites.busy
                    || this.browse_generation != generation
                    || !this
                        .accounts
                        .iter()
                        .any(|live| remote_navigation::same_account_identity(live, &account))
                {
                    return false;
                }
                this.favorites.busy = true;
                cx.notify();
                true
            }) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move {
                    if bucket.kind != ProviderKind::Qiniu && bucket.region.is_none() {
                        bucket.region = services.bucket_region(&account_id, &bucket.name);
                        if bucket.region.is_none() {
                            return Err("请先确认空间的地域，再添加到收藏".to_owned());
                        }
                    }
                    services
                        .add_favorite(&account, &bucket, &prefix, &title)
                        .map_err(|error| error.to_string())
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                this.favorites.busy = false;
                match result {
                    Ok(true) => {
                        this.favorites.collapsed = false;
                        this.load_favorites(cx);
                    }
                    Ok(false) => {
                        this.favorites.error =
                            Some("收藏未更改。请核对账号身份或已有收藏。".into());
                    }
                    Err(error) => this.favorites.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_favorite(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(favorite) = self
            .favorites
            .items
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            return;
        };
        let account = self.accounts.iter().find(|account| {
            account.id == favorite.account_id && account.provider == favorite.bucket.kind
        });
        if let Some(account) = account
            && favorite.active
        {
            let prefix = (!favorite.prefix.is_empty()).then_some(favorite.prefix);
            self.open_remote_location(account.clone(), favorite.bucket, prefix, None, window, cx);
        } else {
            self.favorites.error =
                Some("此收藏属于旧凭证。请在确认目录后重新添加，或移除收藏。".into());
            cx.notify();
        }
    }

    fn edit_favorite(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if self.favorites.busy || self.any_overlay_open() {
            return;
        }
        let Some(favorite) = self.favorites.items.iter().find(|item| item.id == id) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(favorite.title.clone()));
        cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !super::input_is_ime_composing(input, window, cx)
                && this
                    .favorites
                    .editor
                    .as_ref()
                    .is_some_and(|(_, open)| open == input)
            {
                this.save_favorite_title(window, cx);
            }
        })
        .detach();
        self.favorites.editor = Some((id, input.clone()));
        input.update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn save_favorite_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.favorites.busy {
            return;
        }
        let Some((id, input)) = self.favorites.editor.as_ref() else {
            return;
        };
        let id = *id;
        let title = input.read(cx).value();
        let services = self.services.clone();
        self.favorites.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.rename_favorite(id, &title) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.favorites.busy = false;
                match result {
                    Ok(()) => {
                        view.cancel_favorite_title(window, cx);
                        view.load_favorites(cx);
                    }
                    Err(error) => view.favorites.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cancel_favorite_title(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.favorites.editor.is_none() {
            return false;
        }
        if !self.favorites.busy {
            self.favorites.editor = None;
            self.favorites.error = None;
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
        true
    }

    fn remove_favorite(&mut self, id: i64, cx: &mut Context<Self>) {
        if self.favorites.busy {
            return;
        }
        let services = self.services.clone();
        self.favorites.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.remove_favorite(id) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.favorites.busy = false;
                match result {
                    Ok(()) => view.load_favorites(cx),
                    Err(error) => view.favorites.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn favorite_jump_commands(&self, cx: &Context<Self>) -> Vec<PaletteCommand> {
        self.favorites
            .items
            .iter()
            .filter(|favorite| favorite.active)
            .map(|favorite| {
                let id = favorite.id;
                let weak = cx.weak_entity();
                let account = self
                    .accounts
                    .iter()
                    .find(|item| item.id == favorite.account_id);
                let name = account.map_or("未知账号", |account| account.name.as_str());
                PaletteCommand::handler(
                    format!(
                        "收藏：{} · {name} · {}/{}",
                        favorite.title, favorite.bucket.name, favorite.prefix
                    ),
                    move |window: &mut Window, cx: &mut App| {
                        let _ = weak.update(cx, |view, cx| view.open_favorite(id, window, cx));
                    },
                )
                .keywords(&["目录", "收藏", "跳转"])
            })
            .collect()
    }

    pub(super) fn render_rail_favorites(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let c = crate::theme::app_colors(theme.mode);
        let active: Vec<&Favorite> = self
            .favorites
            .items
            .iter()
            .filter(|favorite| favorite.active)
            .collect();
        if active.is_empty() {
            return Vec::new();
        }
        let mut entries: Vec<AnyElement> = Vec::new();
        for favorite in active {
            let id = favorite.id;
            let selected = self.selected_account_id.as_deref()
                == Some(favorite.account_id.as_str())
                && self.selected_bucket.as_deref() == Some(favorite.bucket.name.as_str())
                && self.current_prefix.as_deref().unwrap_or_default() == favorite.prefix;
            let owner = self
                .accounts
                .iter()
                .find(|account| account.id == favorite.account_id)
                .map_or("未知账号", |account| account.name.as_str());
            let tip = format!(
                "收藏：{}（{owner} · {}/{}）",
                favorite.title, favorite.bucket.name, favorite.prefix
            );
            entries.push(
                Button::new(("rail-favorite", id as usize))
                    .icon(Icon::new(IconName::Star))
                    .ghost()
                    .with_size(Size::Small)
                    .size(px(30.))
                    .rounded(tokens::radius())
                    .tooltip(tip)
                    .when(selected, |btn| {
                        btn.bg(c.sidebar_selection).text_color(c.accent)
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_favorite(id, window, cx)),
                    )
                    .into_any_element(),
            );
        }
        entries.push(
            div()
                .w(px(18.))
                .h(px(1.))
                .my(px(4.))
                .bg(c.border)
                .into_any_element(),
        );
        entries
    }

    pub(super) fn render_favorites(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.favorites.items.is_empty() && self.favorites.error.is_none() {
            return div().into_any_element();
        }
        let c = crate::theme::app_colors(theme.mode);
        let mut section = v_flex().w_full().min_w_0().pb(tokens::pad_ctrl_sm()).child(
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
                    Button::new("favorites-toggle")
                        .ghost()
                        .with_size(Size::Small)
                        .h(px(22.))
                        .px(px(0.))
                        .justify_start()
                        .accessibility_label("收藏")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.favorites.collapsed = !this.favorites.collapsed;
                            cx.notify();
                        }))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(tokens::gap_tight())
                                .text_size(tokens::caption())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(c.faint_foreground)
                                .child(
                                    Icon::new(ui::chevron_icon(!self.favorites.collapsed))
                                        .size(tokens::layout(12.))
                                        .text_color(c.faint_foreground),
                                )
                                .child("收藏"),
                        ),
                ),
        );
        if let Some(error) = &self.favorites.error {
            section = section.child(self.sidebar_error_row(
                theme,
                "favorites-load-error",
                error,
                cx.listener(|this, _, _, cx| this.load_favorites(cx)),
            ));
        }
        if self.favorites.collapsed {
            return section.into_any_element();
        }
        let mut list = v_flex().w_full().min_w_0().gap(tokens::gap_micro());
        for favorite in &self.favorites.items {
            let id = favorite.id;
            let selected = favorite.active
                && self.selected_account_id.as_deref() == Some(favorite.account_id.as_str())
                && self.selected_bucket.as_deref() == Some(favorite.bucket.name.as_str())
                && self.current_prefix.as_deref().unwrap_or_default() == favorite.prefix;
            let account = self
                .accounts
                .iter()
                .find(|account| account.id == favorite.account_id);
            let owner = account.map_or("账号不可用", |account| account.name.as_str());
            let path = format!("{owner} · {}/{}", favorite.bucket.name, favorite.prefix);
            if let Some((_, editor)) = self
                .favorites
                .editor
                .as_ref()
                .filter(|(edited, _)| *edited == id)
            {
                list = list.child(
                    h_flex()
                        .w_full()
                        .px(tokens::pad_ctrl_sm())
                        .py(px(2.))
                        .gap(tokens::gap_tight())
                        .items_center()
                        .child(div().min_w_0().flex_1().child(gpui::Styled::h(
                            Input::new(editor).small().aria_label("收藏名称"),
                            px(24.),
                        )))
                        .child(
                            ui::icon_button_sm(
                                ("save-favorite", id as usize),
                                Icon::new(IconName::Check),
                                "保存收藏名称",
                            )
                            .disabled(self.favorites.busy)
                            .on_click(cx.listener(
                                |this, _, window, cx| this.save_favorite_title(window, cx),
                            )),
                        )
                        .child(
                            ui::icon_button_sm(
                                ("cancel-favorite", id as usize),
                                Icon::new(IconName::Close),
                                "取消修改",
                            )
                            .disabled(self.favorites.busy)
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.cancel_favorite_title(window, cx);
                                },
                            )),
                        ),
                );
                continue;
            }
            let group_name: gpui::SharedString = format!("fav-row-{id}").into();
            let subtitle = if favorite.active {
                path.clone()
            } else {
                format!("{path} · 待重新确认")
            };
            list = list.child(
                div()
                    .relative()
                    .w_full()
                    .min_w_0()
                    .group(group_name.clone())
                    .child(
                        Button::new(("open-favorite", id as usize))
                            .ghost()
                            .with_size(Size::Small)
                            .w_full()
                            .h_auto()
                            .px(tokens::pad_ctrl_sm())
                            .py(tokens::row_pad_y_sidebar())
                            .rounded(tokens::radius())
                            .justify_start()
                            .tooltip(path.clone())
                            .text_color(if selected {
                                c.foreground
                            } else {
                                c.muted_foreground
                            })
                            .when(selected, |btn| btn.bg(c.sidebar_selection))
                            .accessibility_label(format!("{}，{path}", favorite.title))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_favorite(id, window, cx)
                            }))
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_start()
                                    .gap(tokens::gap_item())
                                    .child(
                                        Icon::new(IconName::Star)
                                            .size(tokens::layout(14.))
                                            .mt(px(2.))
                                            .flex_shrink_0()
                                            .text_color(if selected {
                                                c.accent
                                            } else {
                                                c.faint_foreground
                                            }),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(tokens::gap_micro())
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(tokens::body())
                                                    .when(selected, |el| {
                                                        el.font_weight(gpui::FontWeight::MEDIUM)
                                                    })
                                                    .child(favorite.title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(tokens::caption())
                                                    .text_color(c.faint_foreground)
                                                    .child(subtitle),
                                            ),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .gap(tokens::gap_micro())
                            .px(px(2.))
                            .rounded(tokens::radius())
                            .bg(c.sidebar)
                            .invisible()
                            .group_hover(group_name, |style| style.visible())
                            .child(
                                ui::icon_button_sm(
                                    ("rename-favorite", id as usize),
                                    ui::pencil_icon(),
                                    "改收藏名称",
                                )
                                .disabled(self.favorites.busy)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.edit_favorite(id, window, cx)
                                    },
                                )),
                            )
                            .child(
                                ui::icon_button_sm(
                                    ("remove-favorite", id as usize),
                                    Icon::new(IconName::Close),
                                    "移除收藏",
                                )
                                .disabled(self.favorites.busy)
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.remove_favorite(id, cx)
                                    },
                                )),
                            ),
                    ),
            );
        }
        section
            .child(list)
            .child(
                div()
                    .h(px(1.))
                    .mx(px(8.))
                    .mt(tokens::gap_item())
                    .bg(c.border),
            )
            .into_any_element()
    }
}

#[cfg(test)]
#[gpui::test]
fn favorite_actions_follow_hover_and_active_entries_survive_sidebar_collapse(
    cx: &mut gpui::TestAppContext,
) {
    use super::test_ui as harness;
    let (workspace, cx) = harness::setup(cx, 1.);
    let icons = harness::icons(cx);
    cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            v.accounts = ["甲", "乙"]
                .map(|id| Account {
                    id: id.into(),
                    name: id.into(),
                    provider: ProviderKind::Aliyun,
                    access_key: id.into(),
                    created_at_millis: 1,
                })
                .to_vec();
            v.favorites.items = (1..=3)
                .map(|id| Favorite {
                    id,
                    account_id: if id == 1 { "甲" } else { "乙" }.into(),
                    bucket: Bucket {
                        name: "assets".into(),
                        kind: ProviderKind::Aliyun,
                        region: None,
                    },
                    prefix: "docs/".into(),
                    title: format!("文档 {id}"),
                    active: id != 3,
                })
                .collect();
            v.sidebar_collapsed = false;
            cx.notify();
        })
    });
    harness::draw(cx);
    assert!(
        icons
            .borrow()
            .iter()
            .any(|p| p.ends_with("/chevron-down.svg")),
        "{:?}",
        icons.borrow()
    );
    icons.borrow_mut().clear();
    harness::press(cx, "favorites-toggle");
    assert!(
        icons
            .borrow()
            .iter()
            .any(|p| p.ends_with("/chevron-right.svg"))
    );
    assert!(!harness::visible(cx, ("open-favorite", 1usize)));
    harness::press(cx, "favorites-toggle");
    let position = harness::control(cx, ("open-favorite", 1usize))
        .bounds()
        .center();
    for over in [false, true, false, true] {
        cx.simulate_mouse_move(
            if over {
                position
            } else {
                point(px(650.), px(300.))
            },
            None,
            Default::default(),
        );
        harness::draw(cx);
        for name in ["rename-favorite", "remove-favorite"] {
            assert_eq!(harness::visible(cx, (name, 1usize)), over, "{name}");
            assert!(!harness::visible(cx, (name, 2usize)));
        }
    }
    let before = workspace.read_with(cx, |v, _| v.browse_generation);
    harness::press(cx, ("rename-favorite", 1usize));
    workspace.read_with(cx, |v, _| {
        assert_eq!(v.browse_generation, before, "编辑收藏不应打开目录")
    });
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            assert_eq!(v.favorites.editor.as_ref().unwrap().0, 1);
            v.cancel_favorite_title(w, cx);
            v.handle_toggle_sidebar(&ToggleSidebar, w, cx);
        })
    });
    harness::draw(cx);
    for id in 1usize..=3 {
        assert_eq!(harness::visible(cx, ("rail-favorite", id)), id != 3);
        assert!(!harness::visible(cx, ("open-favorite", id)));
    }
    cx.update(|w, cx| workspace.update(cx, |v, cx| v.handle_toggle_sidebar(&ToggleSidebar, w, cx)));
    harness::draw(cx);
    for id in 1usize..=3 {
        assert!(harness::visible(cx, ("open-favorite", id)));
    }
}
