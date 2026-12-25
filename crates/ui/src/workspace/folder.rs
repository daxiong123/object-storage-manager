//! 新建目录：占位对象上传与实时校验。

use super::*;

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
    let key = match create_folder_target_key(current_prefix, folder_name) {
        Ok(key) => key,
        Err(message) => return Some(message),
    };
    if common_prefix_exists(entries, &key) || object_key_exists(entries, &key) {
        return Some(format!(
            "目录已存在：{}",
            display_name(key.trim_end_matches('/'))
        ));
    }
    None
}

impl WorkspaceView {
    pub(super) fn open_create_folder_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_bucket.is_none()
            || self.create_folder_input.is_some()
            || self.creating_folder
            || self.palette.is_some()
            || self.account_modal.is_some()
        {
            return;
        }
        let editor = cx.new(|cx| InputState::new(window, cx).placeholder("新建目录"));
        cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, _, cx| {
            match event {
                // 回车 = 创建（与「创建」按钮同一条路径）
                InputEvent::PressEnter { .. } => this.commit_create_folder(cx),
                // 输入变化必须重渲染：「创建」按钮的可用态与校验提示都是即时算的。
                // 占位符取代默认值之后，弹层打开时输入为空、按钮初始禁用——少了
                // 这一条，打字时视图不重绘，按钮会一直是灰的。
                InputEvent::Change => cx.notify(),
                _ => {}
            }
        })
        .detach();
        editor.update(cx, |state, cx| state.focus(window, cx));
        self.object_menu_open = None;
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
            // 输入框卸载后焦点没有任何元素接手（走查 P1-2）：显式还给工作区根。
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn commit_create_folder(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.create_folder_input.clone() else {
            return;
        };
        if self.creating_folder {
            return;
        }
        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let folder_name = editor.read(cx).value().to_string();
        // 空输入是「还没填」，不是一次失败的提交。占位符不算内容。
        if folder_name.trim().is_empty() {
            return;
        }
        if let Some(message) = create_folder_validation_message(
            directory_of_prefix(self.current_prefix.as_deref()),
            &folder_name,
            &self.entries,
        ) {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: message,
            });
            cx.notify();
            return;
        }
        let key = match create_folder_target_key(
            directory_of_prefix(self.current_prefix.as_deref()),
            &folder_name,
        ) {
            Ok(key) => key,
            Err(message) => {
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: message,
                });
                cx.notify();
                return;
            }
        };
        let services = Arc::clone(&self.services);
        let display_key = key.clone();
        self.creating_folder = true;
        self.download_message = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let tmp = std::env::temp_dir().join(format!(
                        "cloudstorage-empty-folder-{}-{}",
                        std::process::id(),
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_nanos())
                            .unwrap_or_default()
                    ));
                    std::fs::File::create(&tmp).map_err(|e| format!("创建临时空文件失败：{e}"))?;
                    let upload = services.upload_object(&account_id, &bucket, &key, &tmp);
                    let cleanup = std::fs::remove_file(&tmp);
                    if let Err(e) = cleanup {
                        eprintln!(
                            "[create_folder] 临时文件清理失败（不影响结果）：{}：{e}",
                            tmp.display()
                        );
                    }
                    upload.map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| {
                this.creating_folder = false;
                match result {
                    Ok(_) => {
                        this.create_folder_input = None;
                        // 先重载再写提示（reload_objects 会清空 download_message）
                        this.reload_objects(cx);
                        this.download_message = Some(DownloadMessage {
                            is_error: false,
                            text: format!("已新建目录：{}", display_key),
                        });
                    }
                    Err(error) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: format!("新建目录失败：{error}"),
                        });
                    }
                }
                cx.notify();
            })
            .ok();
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
        let folder_name = editor.read(cx).value().to_string();
        let validation_message = create_folder_validation_message(
            directory_of_prefix(self.current_prefix.as_deref()),
            &folder_name,
            &self.entries,
        );
        // 刚打开时输入是空的，占位符在提示该填什么。这时只禁用「创建」，
        // 不把「目录名不能为空」画成红字——用户还没提交。
        let visible_error = validation_message.filter(|_| !folder_name.trim().is_empty());
        let can_confirm =
            !self.creating_folder && visible_error.is_none() && !folder_name.trim().is_empty();
        let parent = self.current_prefix.as_deref().unwrap_or("/").to_string();

        let mask = overlay::mask(theme)
            .occlude()
            .key_context("Renaming")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_create_folder_overlay(window, cx);
                }),
            )
            .child(
                overlay::surface(theme)
                    .w_full()
                    .max_w(px(460.))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .px(px(20.))
                            .pt(px(16.))
                            .pb(px(10.))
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
                            .w_full()
                            .px(px(20.))
                            .pb(px(18.))
                            .gap_3()
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(field_label(theme, "所在目录："))
                                    .child(
                                        h_flex()
                                            .w_full()
                                            .h(px(28.))
                                            .px_2()
                                            .gap_1()
                                            .items_center()
                                            .rounded(tokens::radius())
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_size(tokens::body())
                                            .text_color(theme.muted_foreground)
                                            .child(
                                                Icon::new(IconName::Folder)
                                                    .text_size(tokens::text(14.))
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
                                    .gap_1()
                                    .child(field_label(theme, "目录名："))
                                    .child(gpui::Styled::h(
                                        Input::new(editor).small().disabled(self.creating_folder),
                                        px(28.),
                                    ))
                                    .children(visible_error.map(|message| {
                                        h_flex()
                                            .items_start()
                                            .gap_1()
                                            .text_size(tokens::label())
                                            .text_color(theme.danger)
                                            .child(
                                                Icon::new(IconName::TriangleAlert)
                                                    .text_size(tokens::text(14.))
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
                                    .label(if self.creating_folder {
                                        "创建中…"
                                    } else {
                                        "创建"
                                    })
                                    .primary()
                                    .loading(self.creating_folder)
                                    .with_size(Size::Small)
                                    .disabled(!can_confirm)
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.commit_create_folder(cx)),
                                    ),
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
