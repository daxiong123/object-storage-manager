//! 单行对象重命名。输入与焦点归工作区，网络操作只在提交后发起。

use gpui::Focusable as _;

use object_storage_app::AppServicesError;

use super::*;

/// 原名直接退出，不执行云端操作。
pub(crate) const RENAME_UNCHANGED: &str = "请输入一个不同的新名称";

/// 由当前 key 和新名字推导 rename 目标 key：只替换最后一段（`/` 后的
/// 文件名部分），保持目录前缀不变。名字含 `/` 视为非法（不允许借
/// rename 移动目录，防误操作把对象搬进意外前缀）。
pub(crate) fn rename_target_key(current_key: &str, new_name: &str) -> Result<String, String> {
    let name = new_name.trim();
    if name.is_empty() {
        return Err("名称不能为空".into());
    }
    if name.contains('/') {
        return Err("名称不能包含 /".into());
    }
    if name == "." || name == ".." {
        return Err("名称不能是 . 或 ..".into());
    }
    match current_key.rsplit_once('/') {
        Some((prefix, _)) => Ok(format!("{prefix}/{name}")),
        None => Ok(name.to_string()),
    }
}

pub(super) fn object_key_exists(entries: &[ListingEntry], key: &str) -> bool {
    entries
        .iter()
        .filter_map(object_key)
        .any(|object_key| object_key == key)
}

/// 返回 None 表示保留原名。对象键允许首尾空格，未经修改时不能触发 trim 后的意外改名。
fn validated_rename_key(
    current_key: &str,
    new_name: &str,
    entries: &[ListingEntry],
) -> Result<Option<String>, String> {
    if display_name(current_key) == new_name {
        return Ok(None);
    }
    let new_key = rename_target_key(current_key, new_name)?;
    if new_key == current_key {
        return Ok(None);
    }
    if entries.iter().any(|entry| match entry {
        ListingEntry::Object(object) => object.key == new_key,
        ListingEntry::CommonPrefix(prefix) => prefix.strip_suffix('/') == Some(new_key.as_str()),
    }) {
        return Err(format!(
            "目标名称已存在：{}，请换一个名字",
            display_name(&new_key)
        ));
    }
    Ok(Some(new_key))
}

pub(super) fn rename_validation_message(
    current_key: &str,
    new_name: &str,
    entries: &[ListingEntry],
) -> Option<String> {
    match validated_rename_key(current_key, new_name, entries) {
        Ok(Some(_)) => None,
        Ok(None) => Some(RENAME_UNCHANGED.into()),
        Err(message) => Some(message),
    }
}

/// 选区使用 UTF-8 字节偏移。隐藏文件的前导点和末尾孤立的点都属于名称。
fn stem_range(name: &str) -> Range<usize> {
    let end = name
        .rfind('.')
        .filter(|&i| i > 0 && i + 1 < name.len())
        .unwrap_or(name.len());
    0..end
}

/// 名称列与离屏预览共用的行内编辑器。错误只占用同一行，详细原因保留在状态栏。
pub fn inline_rename_field(
    theme: &Theme,
    key: &str,
    editor: &Entity<InputState>,
    error: Option<&str>,
    busy: bool,
) -> impl IntoElement {
    let colors = crate::theme::app_colors(theme.mode);
    let border = if error.is_some() {
        colors.danger
    } else {
        colors.input_border
    };
    let field = Input::new(editor)
        .accessibility_id("object-rename-field")
        .aria_label(match error {
            Some(message) => format!("文件名称，{message}"),
            None if busy => "正在重命名文件".to_owned(),
            None => "文件名称".to_owned(),
        })
        .small()
        .disabled(busy)
        .bg(colors.ctrl_bg)
        .rounded(tokens::radius())
        .text_size(tokens::body())
        .border_color(border);
    h_flex()
        .id("inline-rename")
        .role(gpui::Role::Group)
        .key_context("Renaming")
        .aria_description(error.unwrap_or("按回车确认，按 Esc 取消").to_owned())
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(8.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(crate::file_type::file_type_icon(key, theme.mode).size(tokens::text(16.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(tokens::text(360.))
                .child(gpui::Styled::h(field, tokens::text(24.))),
        )
        .when(busy, |el| {
            el.child(Spinner::new().small()).child(
                div()
                    .text_size(tokens::label())
                    .text_color(theme.muted_foreground)
                    .child("正在重命名…"),
            )
        })
        .when_some(error, |el, message| {
            el.child(
                div()
                    .max_w(tokens::text(176.))
                    .min_w_0()
                    .truncate()
                    .text_size(tokens::label())
                    .text_color(colors.danger)
                    .child(message.to_owned()),
            )
        })
}

impl WorkspaceView {
    pub(super) fn handle_rename_object(
        &mut self,
        _: &RenameObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let filter_focused = self
            .search_input
            .as_ref()
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window))
            || self
                .path_input
                .as_ref()
                .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
        if self.any_overlay_open()
            || filter_focused
            || self.renaming_busy
            || self.selected_object_keys.len() > 1
        {
            return;
        }
        let Some(object) = self.selected_cloud_object() else {
            return;
        };
        let expected = object.clone();
        let target = self.current_browse_target();
        let key = object.key.clone();
        if self.has_preview_draft(&key) || self.has_pending_text_save(&key) {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "文件有草稿或正在上传，请先完成保存再重命名。".into(),
            });
            cx.notify();
            return;
        }
        let initial = display_name(&key).to_string();
        let stem = stem_range(&initial);
        self.close_all_menus(window, cx);
        self.reveal_rename_row(&key);
        let editor = cx.new(|cx| InputState::new(window, cx).default_value(initial));
        cx.subscribe_in(
            &editor,
            window,
            move |this, input, event: &InputEvent, window, cx| {
                // 焦点切换可能在下一次编辑开始后才送达旧输入框的 Blur。
                let Some((key, active)) = &this.renaming else {
                    return;
                };
                if input != active || this.renaming_busy {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. }
                        if !super::input_is_ime_composing(input, window, cx) =>
                    {
                        this.commit_rename(&expected, target.as_ref(), window, cx)
                    }
                    InputEvent::PressEnter { .. } => {}
                    InputEvent::Change => {
                        this.rename_error =
                            rename_validation_message(key, &input.read(cx).value(), &this.entries)
                                .filter(|message| message != RENAME_UNCHANGED);
                        this.download_message = None;
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        // 切到外部应用或其他窗口（窗口失焦）时，GPUI 仍把 window.focus 留在当前输入框上；
                        // 仅当焦点确实离开本输入框（切到本窗口其他控件或显式 blur）时才取消编辑，不夺走新控件焦点。
                        // 不以 window.is_window_active() 作为取消判据，避免 macOS 切回窗口时 Blur 与激活状态竞态误清输入。
                        if !input.read(cx).focus_handle(cx).is_focused(window) {
                            eprintln!(
                                "[rename] cancelled reason=blur active={}",
                                window.is_window_active()
                            );
                            this.discard_rename();
                            cx.notify();
                        }
                    }
                    InputEvent::Focus => {}
                }
            },
        )
        .detach();
        let watched_editor = editor.clone();
        self.rename_focus_sub =
            Some(
                cx.on_focus_in(&self.focus_handle, window, move |this, window, cx| {
                    // 窗口从后台被切回、且同一帧直接点到本窗口其他控件时，GPUI 不会向旧输入框补发 Blur；
                    // 此时窗口已激活但重命名框不再持焦，补做一次取消并保留新控件焦点。
                    if this.renaming_busy {
                        return;
                    }
                    let same_editor = this
                        .renaming
                        .as_ref()
                        .is_some_and(|(_, active)| *active == watched_editor);
                    if same_editor
                        && window.is_window_active()
                        && !watched_editor.read(cx).focus_handle(cx).is_focused(window)
                    {
                        eprintln!("[rename] cancelled reason=focus_in_other");
                        this.discard_rename();
                        cx.notify();
                    }
                }),
            );
        self.renaming = Some((key, editor.clone()));
        self.rename_error = None;
        self.download_message = None;
        editor.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range(stem, cx);
        });
        cx.notify();
    }

    fn reveal_rename_row(&self, key: &str) {
        let order = display_entry_order(&self.entries, self.object_sort);
        if let Some(slot) = display_slot_of_key(&self.entries, &order, key) {
            self.object_list_scroll
                .scroll_to_item(slot, ScrollStrategy::Nearest);
        }
    }

    fn commit_rename(
        &mut self,
        expected: &CloudObject,
        target: Option<&(Account, Bucket)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.renaming_busy {
            return;
        }
        let Some((old_key, editor)) = self.renaming.clone() else {
            return;
        };
        let new_name = editor.read(cx).value().to_string();
        let new_key = match validated_rename_key(&old_key, &new_name, &self.entries) {
            Ok(Some(key)) => key,
            Ok(None) => {
                self.cancel_rename(window, cx);
                return;
            }
            Err(error) => {
                self.rename_error = Some(error);
                cx.notify();
                return;
            }
        };
        if [&old_key, &new_key]
            .into_iter()
            .any(|key| self.has_preview_draft(key) || self.has_pending_text_save(key))
        {
            self.rename_error = Some("原文件或目标有草稿，请先完成保存".into());
            cx.notify();
            return;
        }
        let Some((owner, scope)) = target else {
            self.rename_error = Some("空间身份不可用，请重新选择".into());
            cx.notify();
            return;
        };
        let target_current = self
            .current_browse_target()
            .is_some_and(|(account, bucket)| {
                remote_navigation::same_account_identity(&account, owner) && &bucket == scope
            });
        if !target_current || self.selected_cloud_object() != Some(expected) {
            self.rename_error = Some("来源对象或空间已经变化，请重新选择".into());
            cx.notify();
            return;
        }
        let owner = owner.clone();
        let bucket = scope.name.clone();
        let expected = expected.clone();
        let prefix = self.listing_prefix().map(str::to_string);
        let generation = self.object_gen;
        let services = Arc::clone(&self.services);
        self.renaming_busy = true;
        self.rename_error = None;
        cx.notify();
        eprintln!("[rename] submitted listing={generation}");
        cx.spawn_in(window, async move |this, cx| {
            let (account_id, bucket, old_key, new_key, result) = cx
                .background_executor()
                .spawn(async move {
                    let result =
                        services.rename_object_checked(&owner, &bucket, &expected, &new_key);
                    (owner.id, bucket, old_key, new_key, result)
                })
                .await;
            eprintln!(
                "[rename] settled listing={generation} success={}",
                result.is_ok()
            );
            if let Err(error) = this.update_in(cx, |view, window, cx| {
                view.renaming_busy = false;
                let same_listing = view.selected_account_id.as_ref() == Some(&account_id)
                    && view.selected_bucket.as_ref() == Some(&bucket)
                    && view.listing_prefix() == prefix.as_deref();
                let still_editing = view
                    .renaming
                    .as_ref()
                    .is_some_and(|(_, active)| *active == editor);
                match result {
                    Ok(()) => {
                        view.record_uploaded_paths_removed(
                            &account_id,
                            &bucket,
                            std::slice::from_ref(&old_key),
                        );
                        view.record_uploaded_paths_replaced(
                            &account_id,
                            &bucket,
                            std::slice::from_ref(&new_key),
                        );
                        if same_listing {
                            if !view.advanced_targets_changed(
                                vec![old_key.clone()],
                                vec![new_key.clone()],
                                cx,
                            ) {
                                view.apply_renamed_key(&old_key, &new_key);
                            }
                            view.download_message = Some(DownloadMessage {
                                is_error: false,
                                text: format!(
                                    "已重命名：{} → {}",
                                    display_name(&old_key),
                                    display_name(&new_key)
                                ),
                            });
                        }
                        if still_editing {
                            view.discard_rename();
                            view.restore_workspace_focus(window, cx);
                        }
                    }
                    Err(error) => {
                        let unknown_source = matches!(
                            &error,
                            AppServicesError::SourceUnknown(_) | AppServicesError::MoveUnknown(_)
                        );
                        let target_present = matches!(
                            &error,
                            AppServicesError::SourceRetained(_)
                                | AppServicesError::SourceUnknown(_)
                        );
                        let unknown_target = matches!(
                            &error,
                            AppServicesError::DestinationUnknown(_)
                                | AppServicesError::MoveUnknown(_)
                        );
                        if unknown_source {
                            view.record_uploaded_paths_unconfirmed(
                                &account_id,
                                &bucket,
                                std::slice::from_ref(&old_key),
                            );
                        }
                        if target_present {
                            view.record_uploaded_paths_replaced(
                                &account_id,
                                &bucket,
                                std::slice::from_ref(&new_key),
                            );
                        } else if unknown_target {
                            view.record_uploaded_paths_unconfirmed(
                                &account_id,
                                &bucket,
                                std::slice::from_ref(&new_key),
                            );
                        }
                        // 一旦提交状态未知或部分成功，需要重新核对路径再执行。
                        if target_present || unknown_target || unknown_source {
                            if same_listing {
                                view.invalidate_advanced_search(cx);
                            }
                            if still_editing {
                                view.discard_rename();
                                view.restore_workspace_focus(window, cx);
                            }
                        }
                        // 目标可能已经生成，保留原始分步诊断。不要自动发起第二次复制。
                        let detail = format!("“{}”重命名失败：{error}", display_name(&old_key));
                        view.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: detail,
                        });
                        if still_editing && !(target_present || unknown_target || unknown_source) {
                            view.rename_error = Some("重命名失败，请核对文件列表".into());
                            if !view.preview_overlay_open && view.pending_prompt.is_none() {
                                editor.update(cx, |state, cx| state.focus(window, cx));
                            }
                        }
                    }
                }
                cx.notify();
            }) {
                eprintln!("[rename] result could not reach window: {error}");
            }
        })
        .detach();
    }

    /// 保留已加载的页和滚动位置，排序引起的位移只滚动到最近的可见位置。
    fn apply_renamed_key(&mut self, old_key: &str, new_key: &str) {
        self.upload_sync.forget_renamed_key(old_key);
        let Some(old) = self
            .entries
            .iter()
            .position(|entry| object_key(entry) == Some(old_key))
        else {
            return;
        };
        if self
            .listing_prefix()
            .is_some_and(|prefix| !new_key.starts_with(prefix))
        {
            self.entries.remove(old);
            self.selected_object_keys.shift_remove(old_key);
            if self.selected_object_key.as_deref() == Some(old_key) {
                self.selected_object_key = self.selected_object_keys.last().cloned();
            }
            self.selection_anchor = self
                .selected_object_key
                .as_deref()
                .and_then(|key| object_selection_ix(&self.entries, key));
            return;
        }
        if object_key_exists(&self.entries, new_key) {
            // 后台提交过程中加载的下一页可能已经列出了目标。
            self.entries.remove(old);
        } else if let ListingEntry::Object(object) = &mut self.entries[old] {
            object.key = new_key.to_owned();
            // 服务商重新生成的 ETag 不能由旧对象确定。
            object.etag = None;
        }
        if self.selected_object_keys.shift_remove(old_key) {
            self.selected_object_keys.insert(new_key.to_owned());
        }
        if self.selected_object_key.as_deref() == Some(old_key) {
            self.selected_object_key = Some(new_key.to_owned());
            self.selection_anchor = object_selection_ix(&self.entries, new_key);
            self.reveal_rename_row(new_key);
        }
    }

    pub(super) fn discard_rename(&mut self) {
        self.renaming = None;
        self.rename_error = None;
        self.rename_focus_sub = None;
    }

    /// Esc（context "Renaming" 的 dismiss）。文件夹 / 复制移动浮层也用这个 context，
    /// 所以按「谁开着关谁」的顺序判。
    pub(super) fn handle_dismiss_rename(
        &mut self,
        _: &DismissRename,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.create_folder_input.is_some() {
            self.close_create_folder_overlay(window, cx);
            return;
        }
        if self.copy_move.is_some() {
            self.close_copy_move_overlay(window, cx);
            return;
        }
        self.cancel_rename(window, cx);
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.renaming_busy || self.renaming.is_none() {
            return;
        }
        self.discard_rename();
        self.restore_workspace_focus(window, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_unchanged_whitespace_and_existing_folder_do_not_start_writes() {
        let entries = [ListingEntry::CommonPrefix("images/archive/".into())];
        assert_eq!(
            validated_rename_key("images/ a.jpg ", " a.jpg ", &entries),
            Ok(None)
        );
        assert!(validated_rename_key("images/a.jpg", "archive", &entries).is_err());
        assert_eq!(
            validated_rename_key("images/a.jpg", "b.jpg", &entries),
            Ok(Some("images/b.jpg".into()))
        );
    }

    #[test]
    fn rename_selects_only_the_last_filename_stem_at_utf8_boundaries() {
        for (name, stem) in [
            ("归档.照片.jpg", "归档.照片"),
            ("README", "README"),
            ("双语 🐦.tar.gz", "双语 🐦.tar"),
            (".hidden", ".hidden"),
            (".config.json", ".config"),
            ("report.", "report."),
        ] {
            assert_eq!(&name[stem_range(name)], stem);
        }
    }

    fn object(key: &str) -> ListingEntry {
        ListingEntry::Object(CloudObject {
            key: key.into(),
            size: 42,
            mime_type: None,
            etag: Some("old".into()),
            put_time_millis: 1000,
        })
    }

    #[test]
    fn rename_merges_a_later_page_without_a_second_row_for_the_same_key() {
        let mut loaded = vec![object("first"), object("renamed")];
        let mut refreshed = object("renamed");
        if let ListingEntry::Object(item) = &mut refreshed {
            item.etag = Some("fresh".into());
        }
        let folder = ListingEntry::CommonPrefix("images/".into());
        append_object_page(
            &mut loaded,
            vec![folder.clone(), refreshed.clone(), object("last")],
        );
        assert_eq!(loaded, [object("first"), refreshed, folder, object("last")]);
    }

    #[gpui::test]
    fn rename_leaving_search_clears_hidden_target_and_keeps_page_marker(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
            let services = Arc::new(AppServices::open_at(":memory:").unwrap());
            let view = app.new(|cx| WorkspaceView::for_test(services, cx));
            view.update(app, |v, _| {
                v.search_prefix = Some("image-".into());
                v.entries = vec![object("image-01.jpg"), object("image-02.jpg")];
                v.next_marker = Some("page2".into());
                v.select_object_for_row_action("image-01.jpg");
                v.apply_renamed_key("image-01.jpg", "cover.jpg");
                assert_eq!(v.entries.len(), 1);
                assert_eq!(object_key(&v.entries[0]), Some("image-02.jpg"));
                assert!(v.selected_object_key.is_none() && v.selected_object_keys.is_empty());
                assert_eq!(v.selection_anchor, None);
                assert_eq!(v.next_marker.as_deref(), Some("page2"));
            });
        });
    }

    #[gpui::test]
    fn inline_rename_keys_keep_the_selection_and_exclude_directories(
        cx: &mut gpui::TestAppContext,
    ) {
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
        cx.simulate_resize(gpui::size(px(1024.), px(680.)));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_account_id = Some("test".into());
                view.selected_bucket = Some("bucket".into());
                view.current_prefix = Some("images/".into());
                view.entries = vec![
                    ListingEntry::CommonPrefix("images/archive/".into()),
                    object("images/图片.jpg"),
                    object("images/b.jpg"),
                ];
                view.objects_state = AsyncState::Idle;
                view.next_marker = Some("page-2".into());
                view.select_object_for_row_action("images/图片.jpg");
                view.restore_workspace_focus(window, cx);
                cx.notify();
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let editor = view
                .read(cx)
                .renaming
                .as_ref()
                .expect("Return starts rename")
                .1
                .clone();
            assert_eq!(editor.read(cx).selected_value().as_ref(), "图片");
        });
        cx.simulate_keystrokes("cmd-a");
        cx.update(|window, cx| {
            let v = view.read(cx);
            assert_eq!(v.selected_object_keys.len(), 1);
            let editor = v.renaming.as_ref().unwrap().1.clone();
            assert_eq!(editor.read(cx).selected_value().as_ref(), "图片.jpg");
            editor.update(cx, |editor, cx| editor.set_value("b.jpg", window, cx));
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.rename_error.as_deref().unwrap().contains("已存在"));
            assert!(!v.renaming_busy);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let v = view.read(cx);
            assert!(v.focus_handle.is_focused(window));
            assert!(v.renaming.is_none());
            assert_eq!(v.selected_object_key.as_deref(), Some("images/图片.jpg"));
            assert_eq!(v.selected_object_keys.len(), 1);
        });
        cx.simulate_keystrokes("enter");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.renaming.is_none(), "unchanged filename exits editing");
            assert!(!v.renaming_busy);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(window.is_window_active());
            let search = view.read(cx).search_input.clone().unwrap();
            search.update(cx, |editor, cx| editor.focus(window, cx));
            _ = window.draw(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let v = view.read(cx);
            assert!(v.renaming.is_none(), "blurring cancels the edit");
            assert!(
                !v.focus_handle.is_focused(window),
                "blur keeps the new focus"
            );
        });
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.apply_renamed_key("images/图片.jpg", "images/新图片.jpg");
                assert_eq!(v.selected_object_key.as_deref(), Some("images/新图片.jpg"));
                assert!(v.selected_object_keys.contains("images/新图片.jpg"));
                assert_eq!(v.selection_anchor, Some(0));
                assert_eq!(v.next_marker.as_deref(), Some("page-2"));
                v.toggle_object_key_selection("images/b.jpg", cx);
                v.handle_rename_object(&RenameObject, window, cx);
                assert!(v.renaming.is_none());
                assert!(!v.app_menu_state(cx).single_file);
                v.toggle_object_context_menu(
                    "images/archive/",
                    point(px(346.), px(186.)),
                    window,
                    cx,
                );
                assert_eq!(v.open_menu(), Some(OpenMenu::Object));
                assert!(
                    object_menu_items()
                        .into_iter()
                        .zip(v.object_menu_enabled_now())
                        .all(|(item, enabled)| enabled
                            == matches!(item, ObjectMenuItem::Favorite | ObjectMenuItem::Download))
                );
                let state = v.app_menu_state(cx);
                assert!(!state.single_file && !state.has_selection && state.has_file_selection);
                v.toggle_object_context_menu(
                    "images/archive/",
                    point(px(346.), px(186.)),
                    window,
                    cx,
                );
                assert!(v.open_menu().is_none());
                v.handle_rename_object(&RenameObject, window, cx);
                assert!(v.renaming.is_none());
                v.toggle_object_context_menu(
                    "images/新图片.jpg",
                    point(px(346.), px(186.)),
                    window,
                    cx,
                );
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("down");
        cx.simulate_keystrokes("space");
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                assert!(v.details_overlay_open && !v.preview_overlay_open);
                v.close_details_overlay(window, cx);
                // 只验证按键分发，不发起实际预览下载。
                v.selected_account_id = None;
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("space");
        view.read_with(cx, |v, _| assert!(v.preview_overlay_open));
    }

    #[gpui::test]
    fn ime_composition_blocks_enter_submission_across_workspace_inputs(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::EntityInputHandler as _;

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
        cx.simulate_resize(gpui::size(px(1024.), px(680.)));
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.accounts = vec![Account {
                    id: "test".into(),
                    name: "测试".into(),
                    provider: ProviderKind::Qiniu,
                    access_key: "offline".into(),
                    created_at_millis: 1,
                }];
                v.buckets = vec![Bucket {
                    name: "bucket".into(),
                    kind: ProviderKind::Qiniu,
                    region: None,
                }];
                v.selected_account_id = Some("test".into());
                v.selected_bucket = Some("bucket".into());
                v.current_prefix = Some("images/".into());
                v.entries = vec![object("images/图片.jpg"), object("images/b.jpg")];
                v.objects_state = AsyncState::Idle;
                v.select_object_for_row_action("images/图片.jpg");
                v.restore_workspace_focus(window, cx);
                cx.notify();
            });
            _ = window.draw(cx);
        });

        // 1. 行内重命名：IME 组合态按回车不得提交或退出编辑。
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let editor = view.read(cx).renaming.as_ref().unwrap().1.clone();
            editor.update(cx, |state, cx| {
                state.set_value("new.jpg", window, cx);
                state.replace_and_mark_text_in_range(None, "zh", None, window, cx);
            });
            assert!(super::input_is_ime_composing(&editor, window, cx));
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            let v = view.read(cx);
            assert!(v.renaming.is_some(), "组合态回车不得退出重命名");
            assert!(v.rename_error.is_none(), "组合态回车不得触发错误");
            assert!(!v.renaming_busy, "组合态回车不得发起远端重命名");
            // 结束组合态并恢复为同名，再按回车应正常进入提交流程（同名直接退出编辑）。
            let editor = v.renaming.as_ref().unwrap().1.clone();
            editor.update(cx, |state, cx| {
                state.unmark_text(window, cx);
                state.set_value("图片.jpg", window, cx);
            });
            assert!(!super::input_is_ime_composing(&editor, window, cx));
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.renaming.is_none(), "退出组合态后再按回车应正常提交并退出");
            assert!(!v.renaming_busy);
        });

        // 2. 前缀搜索框（⌘F）：组合态回车不得提交搜索，且不会冒泡触发 RenameObject。
        cx.update(|window, cx| {
            let search = view.read(cx).search_input.clone().unwrap();
            search.update(cx, |state, cx| {
                state.focus(window, cx);
                state.replace_and_mark_text_in_range(None, "tu", None, window, cx);
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.search_prefix.is_none(), "组合态回车不得提交前缀搜索");
            assert!(v.renaming.is_none(), "搜索框聚焦时回车不得误触行内重命名");
        });
        // 即使非组合态，在搜索框按回车提交空搜索也不得冒泡启动行内重命名。
        cx.update(|window, cx| {
            let search = view.read(cx).search_input.clone().unwrap();
            search.update(cx, |state, cx| {
                state.unmark_text(window, cx);
                state.set_value("", window, cx);
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            assert!(
                view.read(cx).renaming.is_none(),
                "搜索框非组合态回车同样不得冒泡触发行内重命名"
            );
            view.update(cx, |v, cx| v.restore_workspace_focus(window, cx));
            _ = window.draw(cx);
        });

        // 3. 路径直达框（⌘L）：组合态回车不得跳转或关闭路径输入。
        cx.update(|window, cx| {
            view.update(cx, |v, cx| v.handle_focus_path(&FocusPath, window, cx));
            _ = window.draw(cx);
            let path_input = view.read(cx).path_input.clone().unwrap();
            path_input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "docs", None, window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            let v = view.read(cx);
            assert!(v.path_input.is_some(), "组合态回车不得关闭路径输入框");
            assert_eq!(v.current_prefix.as_deref(), Some("images/"));
            let path_input = v.path_input.clone().unwrap();
            path_input.update(cx, |state, cx| {
                state.unmark_text(window, cx);
                state.set_value("/bad", window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.path_input.is_none(), "退出组合态后回车应提交路径跳转");
            assert!(
                v.download_message
                    .as_ref()
                    .is_some_and(|m| m.is_error && m.text.contains("不能以 / 开头"))
            );
        });

        // 4. 新建目录弹层：组合态回车不得触发创建或校验报错。
        cx.update(|window, cx| {
            view.update(cx, |v, cx| v.open_create_folder_overlay(window, cx));
            _ = window.draw(cx);
            let folder_input = view.read(cx).create_folder_input.clone().unwrap();
            folder_input.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "xin", None, window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            let v = view.read(cx);
            assert!(v.create_folder_input.is_some());
            assert!(!v.creating_folder, "组合态回车不得发起新建目录");
            assert!(v.create_folder_error.is_none());
            view.update(cx, |v, cx| v.close_create_folder_overlay(window, cx));
            _ = window.draw(cx);
        });

        // 5. 复制/移动弹层过滤框：组合态回车不得触发提交。
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.open_copy_move_overlay(crate::workspace::CopyMoveMode::Copy, window, cx);
            });
            _ = window.draw(cx);
            let filter = view.read(cx).copy_move.as_ref().unwrap().filter.clone();
            filter.update(cx, |state, cx| {
                state.replace_and_mark_text_in_range(None, "mu", None, window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |v, _| {
            assert!(v.copy_move.is_some(), "组合态回车不得关闭复制/移动弹层");
            assert!(!v.copy_move_busy, "组合态回车不得发起复制/移动");
        });
    }

    #[gpui::test]
    fn inline_rename_survives_window_deactivation_and_cancels_on_in_window_blur(
        cx: &mut gpui::TestAppContext,
    ) {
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
        cx.simulate_resize(gpui::size(px(1024.), px(680.)));
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.selected_account_id = Some("test".into());
                v.selected_bucket = Some("bucket".into());
                v.current_prefix = Some("images/".into());
                v.entries = vec![object("images/图片.jpg"), object("images/b.jpg")];
                v.objects_state = AsyncState::Idle;
                v.select_object_for_row_action("images/图片.jpg");
                v.restore_workspace_focus(window, cx);
                cx.notify();
            });
            _ = window.draw(cx);
        });

        // 进入行内重命名并修改为尚未提交的新名字。
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let editor = view.read(cx).renaming.as_ref().unwrap().1.clone();
            editor.update(cx, |state, cx| state.set_value("草稿名.jpg", window, cx));
            _ = window.draw(cx);
        });

        // 1. 切到外部应用（窗口失焦）：不得取消行内重命名，已输入文本保留。
        cx.deactivate_window();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(!window.is_window_active());
            let v = view.read(cx);
            let (_, editor) = v.renaming.as_ref().expect("窗口失焦时应保留行内重命名");
            assert_eq!(editor.read(cx).value().as_ref(), "草稿名.jpg");
        });

        // 2. 切回当前窗口：行内重命名继续保持，且焦点回到原输入框。
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(window.is_window_active());
            let v = view.read(cx);
            let (_, editor) = v.renaming.as_ref().expect("切回窗口后应继续保持行内重命名");
            assert_eq!(editor.read(cx).value().as_ref(), "草稿名.jpg");
            assert!(
                editor.read(cx).focus_handle(cx).is_focused(window),
                "切回窗口后焦点应自动回到重命名输入框"
            );
        });

        // 2b. 从后台直接点击窗口非输入区（first_mouse = true）激活窗口：不得取消重命名或夺走焦点。
        cx.deactivate_window();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(!window.is_window_active());
            window.activate_window();
        });
        cx.run_until_parked();
        cx.simulate_event(gpui::MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(640.), px(420.)),
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: true,
        });
        cx.update(|window, cx| {
            _ = window.draw(cx);
            let v = view.read(cx);
            let (_, editor) = v
                .renaming
                .as_ref()
                .expect("first_mouse 点击窗口非输入区只激活窗口，不应取消行内重命名");
            assert_eq!(editor.read(cx).value().as_ref(), "草稿名.jpg");
            assert!(
                editor.read(cx).focus_handle(cx).is_focused(window),
                "first_mouse 点击非输入区后焦点应留在重命名输入框"
            );
        });

        // 3. 窗口后台切回且同一帧直接点到本窗口其他控件（搜索框）：取消重命名并保留搜索框焦点。
        cx.deactivate_window();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(!window.is_window_active());
            assert!(view.read(cx).renaming.is_some());
            let search = view.read(cx).search_input.clone().unwrap();
            window.activate_window();
            search.update(cx, |state, cx| state.focus(window, cx));
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            _ = window.draw(cx);
            assert!(window.is_window_active());
            let v = view.read(cx);
            assert!(
                v.renaming.is_none(),
                "切回窗口同帧点到本窗口其他控件应取消重命名"
            );
            let search = v.search_input.as_ref().unwrap();
            assert!(
                search.read(cx).focus_handle(cx).is_focused(window),
                "取消重命名后应保留新控件焦点"
            );
        });
    }
}
