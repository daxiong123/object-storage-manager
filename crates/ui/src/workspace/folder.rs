//! 新建目录：占位对象上传与实时校验。

use super::*;

const TARGET_CHANGED: &str = "所在账号、空间或目录已变化，请关闭后重新新建目录";

#[derive(Clone)]
pub(super) struct FolderTarget {
    owner: Account,
    bucket: Bucket,
    parent: Option<String>,
}

impl FolderTarget {
    fn is_current(&self, view: &WorkspaceView) -> bool {
        view.selected_account_id.as_deref() == Some(self.owner.id.as_str())
            && view.selected_bucket.as_deref() == Some(self.bucket.name.as_str())
            && directory_of_prefix(view.current_prefix.as_deref()) == self.parent.as_deref()
            && view.accounts.iter().any(|account| {
                remote_navigation::same_account_identity(account, &self.owner)
                    && account.created_at_millis == self.owner.created_at_millis
            })
            && view.buckets.iter().any(|bucket| bucket == &self.bucket)
    }
}

pub(super) fn common_prefix_exists(entries: &[ListingEntry], prefix: &str) -> bool {
    entries.iter().any(|entry| match entry {
        ListingEntry::CommonPrefix(existing) => existing == prefix,
        ListingEntry::Object(_) => false,
    })
}

pub(super) fn create_folder_target_key(
    current_prefix: Option<&str>,
    folder_name: &str,
) -> Result<String, String> {
    let name = folder_name.trim();
    if name.is_empty() {
        return Err("目录名不能为空".into());
    }
    if name.contains('/') {
        return Err("目录名不能包含 /".into());
    }
    if name == "." || name == ".." {
        return Err("目录名不能是 . 或 ..".into());
    }
    Ok(format!("{}{}{}", current_prefix.unwrap_or(""), name, "/"))
}

pub(super) fn create_folder_validation_message(
    current_prefix: Option<&str>,
    folder_name: &str,
    entries: &[ListingEntry],
) -> Option<String> {
    validated_folder_key(current_prefix, folder_name, entries).err()
}

fn validated_folder_key(
    current_prefix: Option<&str>,
    folder_name: &str,
    entries: &[ListingEntry],
) -> Result<String, String> {
    let key = create_folder_target_key(current_prefix, folder_name)?;
    if common_prefix_exists(entries, &key) || object_key_exists(entries, &key) {
        return Err(format!(
            "目录已存在：{}",
            display_name(key.trim_end_matches('/'))
        ));
    }
    Ok(key)
}

impl WorkspaceView {
    pub(super) fn open_create_folder_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.create_folder_input.is_some()
            || self.creating_folder
            || self.palette.is_some()
            || self.account_modal.is_some()
        {
            return;
        }
        let Some((owner, bucket)) = self.current_browse_target() else {
            return;
        };
        self.create_folder_target = Some(FolderTarget {
            owner,
            bucket,
            parent: directory_of_prefix(self.current_prefix.as_deref()).map(str::to_owned),
        });
        let editor = cx.new(|cx| InputState::new(window, cx).placeholder("新建目录"));
        cx.subscribe_in(
            &editor,
            window,
            |this, input, event: &InputEvent, window, cx| {
                match event {
                    // 回车 = 创建（与「创建」按钮同一条路径）；IME 组合态回车留给选词。
                    InputEvent::PressEnter { .. }
                        if !super::input_is_ime_composing(input, window, cx) =>
                    {
                        this.commit_create_folder(window, cx)
                    }
                    // 输入变化必须重渲染：「创建」按钮的可用态与校验提示都是即时算的。
                    // 占位符取代默认值之后，弹层打开时输入为空、按钮初始禁用——少了
                    // 这一条，打字时视图不重绘，按钮会一直是灰的。
                    InputEvent::Change => {
                        this.create_folder_error = None;
                        cx.notify();
                    }
                    _ => {}
                }
            },
        )
        .detach();
        editor.update(cx, |state, cx| state.focus(window, cx));
        self.object_menu_open = None;
        self.create_folder_error = None;
        self.create_folder_input = Some(editor);
        cx.notify();
    }

    pub(super) fn close_create_folder_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.creating_folder {
            return;
        }
        if self.create_folder_input.take().is_some() {
            self.create_folder_target = None;
            self.create_folder_error = None;
            // 输入框卸载后焦点没有任何元素接手（走查 P1-2）：显式还给工作区根。
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
    }

    fn commit_create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.create_folder_input.clone() else {
            return;
        };
        if self.creating_folder {
            return;
        }
        let Some(target) = self
            .create_folder_target
            .as_ref()
            .filter(|target| target.is_current(self))
            .cloned()
        else {
            self.create_folder_error = Some(TARGET_CHANGED.into());
            cx.notify();
            return;
        };
        let folder_name = editor.read(cx).value().to_string();
        // 空输入是「还没填」，不是一次失败的提交。占位符不算内容。
        if folder_name.trim().is_empty() {
            return;
        }
        let key = match validated_folder_key(target.parent.as_deref(), &folder_name, &self.entries)
        {
            Ok(key) => key,
            Err(message) => {
                self.create_folder_error = Some(message);
                cx.notify();
                return;
            }
        };
        self.create_folder_error = None;
        let services = Arc::clone(&self.services);
        let display_key = key.clone();
        self.creating_folder = true;
        self.download_message = None;
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let request_target = target.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let session = services.begin_object_write(&request_target.owner)?;
                    services.create_folder_in_session(&session, &request_target.bucket.name, &key)
                })
                .await;
            if let Err(error) = this.update_in(cx, |this, window, cx| {
                this.creating_folder = false;
                match result {
                    Ok(_) => {
                        this.close_create_folder_overlay(window, cx);
                        // 新目录属于面包屑显示的目录，当前搜索可能完全匹配不到它。
                        if target.is_current(this) {
                            this.reset_prefix_search();
                            // reload_objects 会清空 download_message，须在提示之前调用。
                            this.reload_objects(cx);
                        }
                        this.download_message = Some(DownloadMessage {
                            is_error: false,
                            text: format!("已新建目录：{}", display_key),
                        });
                    }
                    Err(error) => {
                        this.create_folder_error = Some(format!("新建目录失败：{error}"));
                    }
                }
                cx.notify();
            }) {
                eprintln!("[create_folder] 无法向工作区回写创建结果：{error}");
            }
        })
        .detach();
    }

    pub(super) fn render_create_folder_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = self.create_folder_input.as_ref() else {
            return div().into_any_element();
        };
        let target = self.create_folder_target.as_ref();
        let parent = target.and_then(|target| target.parent.as_deref());
        let folder_name = editor.read(cx).value().to_string();
        let visible_error = if target.is_none_or(|target| !target.is_current(self)) {
            Some(TARGET_CHANGED.into())
        } else if folder_name.trim().is_empty() {
            None
        } else {
            create_folder_validation_message(parent, &folder_name, &self.entries)
        };
        // 刚打开时输入是空的，占位符在提示该填什么。这时只禁用「创建」，
        // 不把「目录名不能为空」画成红字——用户还没提交。
        let can_confirm =
            !self.creating_folder && visible_error.is_none() && !folder_name.trim().is_empty();
        // 服务端报错保留表单且允许重试。仅本地输入错误禁用提交。
        let visible_error = visible_error.or_else(|| self.create_folder_error.clone());
        let parent = parent.unwrap_or("/").to_string();

        let mask = overlay::sheet_mask(theme)
            .key_context("Renaming")
            .tab_group()
            .focus_trap("new-folder-sheet", &self.overlay_focus)
            .child(
                overlay::surface(theme)
                    .debug_selector(|| "create-folder-card".into())
                    .w_full()
                    .max_w(px(460.))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap(tokens::gap_group())
                            .px(tokens::pad_sheet())
                            .pt(tokens::pad_card())
                            .pb(tokens::pad_ctrl())
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(tokens::title())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child("新建目录"),
                            )
                            .child(
                                ui::icon_button(
                                    "close-create-folder-overlay",
                                    Icon::new(IconName::Close),
                                    "关闭",
                                )
                                .disabled(self.creating_folder)
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.close_create_folder_overlay(window, cx)
                                    },
                                )),
                            ),
                    )
                    .child(
                        v_flex()
                            .id("create-folder-body")
                            .w_full()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(tokens::pad_sheet())
                            .pb(tokens::pad_sheet())
                            .gap(tokens::gap_group())
                            .child(
                                v_flex()
                                    .gap(tokens::gap_compact())
                                    .child(field_label(theme, "所在目录："))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .h(px(28.))
                                            .px(tokens::pad_ctrl_sm())
                                            .gap(tokens::gap_compact())
                                            .items_center()
                                            .rounded(tokens::radius())
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_size(tokens::body())
                                            .text_color(theme.muted_foreground)
                                            .child(
                                                Icon::new(IconName::Folder)
                                                    .size(tokens::text(14.))
                                                    .flex_shrink_0()
                                                    .text_color(theme.muted_foreground),
                                            )
                                            .child(
                                                div().flex_1().min_w_0().truncate().child(parent),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap(tokens::gap_compact())
                                    .child(field_label(theme, "目录名："))
                                    .child(gpui::Styled::h(
                                        Input::new(editor).small().disabled(self.creating_folder),
                                        px(28.),
                                    ))
                                    .children(visible_error.map(|message| {
                                        h_flex()
                                            .id("create-folder-error")
                                            .role(gpui::Role::Alert)
                                            .aria_label(message.clone())
                                            .items_start()
                                            .gap(tokens::gap_tight())
                                            .text_size(tokens::label())
                                            .text_color(theme.danger)
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .size(tokens::text(14.))
                                                    .flex_shrink_0(),
                                            )
                                            .child(div().min_w_0().child(message))
                                    })),
                            )
                            .child(
                                div()
                                    .text_size(tokens::label())
                                    .text_color(theme.muted_foreground)
                                    .child("对象存储目录会创建为以 / 结尾的占位对象。"),
                            ),
                    )
                    .child(
                        ui::modal_footer(theme)
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("cancel-create-folder")
                                    .label("取消")
                                    .outline()
                                    .with_size(Size::Small)
                                    .shadow(crate::theme::secondary_shadow(theme.mode))
                                    .disabled(self.creating_folder)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.close_create_folder_overlay(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("confirm-create-folder")
                                    .debug_selector(|| "create-folder-submit".into())
                                    .label(if self.creating_folder {
                                        "创建中…"
                                    } else {
                                        "创建"
                                    })
                                    .primary()
                                    .loading(self.creating_folder)
                                    .with_size(Size::Small)
                                    .disabled(!can_confirm)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.commit_create_folder(window, cx)
                                    })),
                            ),
                    ),
            );
        overlay::fade_in("create-folder-overlay", mask).into_any_element()
    }
}

/// 弹层字段标签：12px muted，位于字段上方。
fn field_label(theme: &Theme, label: &'static str) -> impl IntoElement {
    div()
        .text_size(tokens::label())
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.muted_foreground)
        .child(label)
}

#[gpui::test]
fn create_folder_rejects_changes_to_its_target_before_writing(cx: &mut gpui::TestAppContext) {
    use crate::workspace::{advanced_search::write_fixture::SearchCloud, test_ui as harness};

    let (workspace, cx) = harness::setup(cx, 1.);
    let cloud = SearchCloud::new(&[]);
    for changed in ["parent", "region", "credentials"] {
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                cloud.setup(view, &[], cx);
                view.advanced_search = None;
                view.current_prefix = Some("team-a/".into());
                view.open_create_folder_overlay(window, cx);
                view.create_folder_input
                    .as_ref()
                    .unwrap()
                    .update(cx, |editor, cx| editor.set_value("reports", window, cx));
            })
        });
        harness::draw(cx);
        assert_ne!(
            harness::control(cx, "confirm-create-folder").disabled(),
            Some(true)
        );

        cx.update(|_, cx| {
            workspace.update(cx, |view, cx| {
                match changed {
                    "parent" => view.current_prefix = Some("team-b/".into()),
                    "region" => view.buckets[0].region = Some("z1".into()),
                    "credentials" => view.accounts[0].access_key = "different".into(),
                    _ => unreachable!(),
                }
                cx.notify();
            })
        });
        harness::draw(cx);
        assert_eq!(
            harness::control(cx, "confirm-create-folder").disabled(),
            Some(true)
        );
        cx.simulate_keystrokes("enter");
        harness::draw(cx);
        workspace.read_with(cx, |view, cx| {
            assert_eq!(view.create_folder_error.as_deref(), Some(TARGET_CHANGED));
            assert_eq!(
                view.create_folder_input
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .as_ref(),
                "reports"
            );
            assert!(!view.creating_folder);
        });
        assert!(cloud.server.take_requests().is_empty(), "{changed}");
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| view.close_create_folder_overlay(window, cx))
        });
    }
}

#[cfg(test)]
#[gpui::test]
fn create_folder_enter_after_history_shortcuts_writes_only_the_original_key(
    cx: &mut gpui::TestAppContext,
) {
    use crate::workspace::test_ui as harness;

    const EMPTY: &str = "<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>";
    let (workspace, cx) = harness::setup(cx, 1.);
    let server = harness::Loopback::with_handler(|request| {
        if request.starts_with("GET /assets?") {
            (200, EMPTY.into())
        } else if request.starts_with("PUT /assets/") {
            (200, String::new())
        } else {
            (500, "unexpected request".into())
        }
    });
    let (services, account) = AppServices::loopback_fixture(server.address, ProviderKind::Aliyun);
    cx.update(|_, cx| {
        workspace.update(cx, |view, _| {
            view.services = Arc::new(services);
            view.accounts = vec![account.clone()];
            view.buckets = vec![Bucket {
                name: "assets".into(),
                region: None,
                kind: account.provider,
            }];
            view.selected_account_id = Some(account.id);
            view.selected_bucket = Some("assets".into());
        })
    });
    for shortcut in ["cmd-[", "cmd-]"] {
        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                view.current_prefix = Some("team-a/".into());
                view.nav_back = vec![Some("team-b/".into())];
                view.nav_forward = vec![Some("team-c/".into())];
                view.open_create_folder_overlay(window, cx);
            })
        });
        harness::draw(cx);
        cx.simulate_input("reports");
        harness::draw(cx);
        cx.simulate_keystrokes(shortcut);
        harness::draw(cx);
        let navigation_requests = server.take_requests();

        cx.simulate_keystrokes("enter");
        harness::draw(cx);

        let requests = server.take_requests();
        assert_eq!(requests.len(), 3, "{shortcut}: {requests:?}");
        assert_eq!(
            requests[1].trim_end(),
            "PUT /assets/team-a/reports/ HTTP/1.1",
            "{shortcut}"
        );
        assert!(
            navigation_requests.is_empty(),
            "{shortcut}: {navigation_requests:?}"
        );
        assert_eq!(
            requests[0].trim_end(),
            "GET /assets?encoding-type=url&max-keys=1&prefix=team-a%2Freports%2F HTTP/1.1",
            "{shortcut}"
        );
        assert!(
            requests[2].starts_with("GET /assets?")
                && requests[2]
                    .trim_end()
                    .ends_with("prefix=team-a%2F HTTP/1.1"),
            "{shortcut}: {requests:?}"
        );
        workspace.read_with(cx, |view, _| {
            assert!(view.create_folder_input.is_none(), "{shortcut}");
            assert_eq!(view.create_folder_error, None, "{shortcut}");
            assert_eq!(
                view.download_message.as_ref().map(|m| m.is_error),
                Some(false),
                "{shortcut}"
            );
            assert_eq!(
                view.current_prefix.as_deref(),
                Some("team-a/"),
                "{shortcut}"
            );
            assert_eq!(view.nav_back, vec![Some("team-b/".into())], "{shortcut}");
            assert_eq!(view.nav_forward, vec![Some("team-c/".into())], "{shortcut}");
        });
    }
}
