//! 删除（⌘⌫）：确认后逐项删除，失败逐项可见不中断。

use super::*;
use object_storage_app::AppServicesError;
use object_storage_core::StorageError;

/// 删除确认里的明细摘要：单对象为空串（标题已含名字）；多对象列出
/// 前几个名字，超出截断（确认框不放长列表）。
#[cfg(test)]
pub(super) fn delete_summary(keys: &[String]) -> String {
    const MAX_NAMES: usize = 3;
    if keys.len() <= 1 {
        return String::new();
    }
    let names: Vec<String> = keys
        .iter()
        .take(MAX_NAMES)
        .map(|k| display_name(k).to_string())
        .collect();
    if keys.len() > MAX_NAMES {
        format!("（{} 等 {} 个）", names.join("、"), keys.len())
    } else {
        format!("（{}）", names.join("、"))
    }
}

pub(super) fn confirmation_path(key: &str) -> String {
    if key.chars().any(char::is_control) {
        format!(
            "「{}」",
            key.chars()
                .flat_map(|ch| {
                    if ch.is_control() || matches!(ch, '\\' | '「' | '」') {
                        ch.escape_default().to_string().chars().collect::<Vec<_>>()
                    } else {
                        vec![ch]
                    }
                })
                .collect::<String>()
        )
    } else {
        key.to_owned()
    }
}

#[derive(Default)]
struct DeleteResults {
    succeeded: Vec<String>,
    skipped: Vec<String>,
    unknown: Vec<String>,
    failed: Vec<(String, String)>,
}

impl DeleteResults {
    fn summary(&self, known_cdn: bool) -> DownloadMessage {
        let mut text = if self.succeeded.len() == 1 {
            format!("已删除 {}", confirmation_path(&self.succeeded[0]))
        } else {
            format!("已删除 {} 个对象", self.succeeded.len())
        };
        if !self.skipped.is_empty() {
            text.push_str(&format!(
                "；未提交 {} 个（目标或账号已变）：{}",
                self.skipped.len(),
                self.skipped.join("、")
            ));
        }
        if !self.failed.is_empty() {
            let details = self
                .failed
                .iter()
                .map(|(key, error)| format!("{}：{error}", confirmation_path(key)))
                .collect::<Vec<_>>()
                .join("；");
            text.push_str(&format!("；失败 {} 个：{details}", self.failed.len()));
        }
        if !self.unknown.is_empty() {
            text.push_str(&format!(
                "；{} 个结果未知，请刷新核对：{}",
                self.unknown.len(),
                self.unknown.join("、")
            ));
        }
        if known_cdn && !self.succeeded.is_empty() {
            text.push_str(&format!(
                "。已删除的对象（{}）仍可能通过边缘缓存访问，请到厂商控制台核对。",
                self.succeeded.join("、")
            ));
        }
        DownloadMessage {
            text,
            is_error: !self.skipped.is_empty()
                || !self.failed.is_empty()
                || !self.unknown.is_empty(),
        }
    }
}

impl WorkspaceView {
    pub(super) fn handle_delete_object(
        &mut self,
        _: &DeleteObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_and_delete_object(window, cx);
    }

    /// ⌘⌫ 与菜单共用删除确认。远端删除没有废纸篓。
    /// 支持多选：选中多项时逐项删除，失败逐项可见（不静默）。
    pub(super) fn confirm_and_delete_object(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        if self.deleting || self.delete_prompt_open || self.quit_prompt_open {
            return;
        }
        // 多选集合（主选兼容：单选时两者一致）
        // 动作目标：菜单开着时是「菜单那一行（或它在多选里的整批）」，
        // 否则是普通选择集。见 `action_target_keys` / `menu_targets_for`。
        let keys = self.action_keys_in_display_order();
        if keys.is_empty() {
            return;
        }
        let Some((account, bucket)) = self.current_browse_target() else {
            return;
        };
        let count = keys.len();
        let snapshots = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ListingEntry::Object(object) if keys.contains(&object.key) => Some(object.clone()),
                _ => None,
            })
            .map(|object| (object.key.clone(), object))
            .collect::<HashMap<_, _>>();
        self.delete_prompt_open = true;
        let message = if count == 1 {
            "删除对象？".into()
        } else {
            format!("删除 {count} 个对象？")
        };
        let detail = format!(
            "{} · {} · {}
以下云端对象即将被永久删除。",
            account.provider.display_name(),
            account.name,
            bucket.name
        );
        let note = Some(PromptNote::new(
            PromptNoteTone::Neutral,
            keys.join(
                "
",
            ),
        ));
        let rx = self.prompt_sheet(
            window,
            cx,
            "delete-objects-prompt",
            PromptTone::Danger,
            Icon::new(IconName::Delete),
            message,
            detail,
            note,
            vec![
                PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                PromptButtonSpec::new("删除", PromptButtonStyle::Danger),
            ],
            0,
        );
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let answer = match rx.await {
                Ok(i) => i,
                Err(_) => {
                    this.update(cx, |this, _| this.delete_prompt_open = false)
                        .ok();
                    return;
                }
            };
            if answer != 1 {
                this.update(cx, |this, _| this.delete_prompt_open = false)
                    .ok();
                return;
            }
            let original_id = account.id.clone();
            let original_bucket = bucket.name.clone();
            let Ok(Some(changed)) = this.update(cx, |view, cx| {
                view.delete_prompt_open = false;
                let same = view.current_browse_target().is_some_and(|(live, scope)| {
                    remote_navigation::same_account_identity(&live, &account)
                        && scope.name == bucket.name
                });
                if !same {
                    view.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: "账号或空间已变化，请重新选择删除目标".into(),
                    });
                    cx.notify();
                    return None;
                }
                let changed = keys
                    .iter()
                    .filter(|key| {
                        !view.entries.iter().any(|entry| {
                            matches!(entry, ListingEntry::Object(object) if &object.key == *key
                        && snapshots.get(*key) == Some(object))
                        })
                    })
                    .cloned()
                    .collect::<std::collections::HashSet<_>>();
                view.deleting = true;
                view.download_message = None;
                cx.notify();
                Some(changed)
            }) else {
                return;
            };
            let results = cx
                .background_executor()
                .spawn(async move {
                    let mut result = DeleteResults::default();
                    let session = match services.begin_object_write(&account) {
                        Ok(session) => session,
                        Err(error) => {
                            result.failed.extend(
                                keys.into_iter()
                                    .map(|key| (key, format!("未提交：{error}"))),
                            );
                            return result;
                        }
                    };
                    for key in keys {
                        if changed.contains(&key) {
                            result.skipped.push(key);
                            continue;
                        }
                        match services.delete_object_in_session(&session, &bucket.name, &key) {
                            Ok(()) => result.succeeded.push(key),
                            Err(AppServicesError::Provider(StorageError::Network(_))) => {
                                result.unknown.push(key)
                            }
                            Err(AppServicesError::Rename(_)) => result.skipped.push(key),
                            Err(error) => result.failed.push((key, error.to_string())),
                        }
                    }
                    result
                })
                .await;
            let _ = this
                .update(cx, |this, cx| {
                    this.deleting = false;
                    this.record_uploaded_paths_removed(
                        &original_id,
                        &original_bucket,
                        &results.succeeded,
                    );
                    this.record_uploaded_paths_unconfirmed(
                        &original_id,
                        &original_bucket,
                        &results.unknown,
                    );
                    if this.selected_account_id.as_ref() != Some(&original_id)
                        || this.selected_bucket.as_ref() != Some(&original_bucket)
                    {
                        cx.notify();
                        return;
                    }
                    if !results.succeeded.is_empty()
                        && !this.advanced_targets_changed(results.succeeded.clone(), Vec::new(), cx)
                    {
                        this.clear_object_selection();
                        this.reload_objects(cx);
                    }
                    if !results.unknown.is_empty() {
                        this.invalidate_advanced_search(cx);
                    }
                    this.download_message =
                        Some(results.summary(this.has_known_cdn(&original_id, &original_bucket)));
                    cx.notify();
                })
                .ok();
        })
        .detach();
    }
}

#[cfg(test)]
#[gpui::test]
fn advanced_search_delete_keeps_confirmed_full_keys_after_late_match(
    cx: &mut gpui::TestAppContext,
) {
    use super::{advanced_search::write_fixture::*, test_ui as harness};
    let (workspace, cx) = harness::setup(cx, 1.);
    let all = ["alpha/logo.png", "beta/logo.png", "gamma/logo.png"];
    let cloud = SearchCloud::new(&all);
    for accept in [false, true] {
        let generation = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &all[..2], cx);
                v.handle_delete_object(&DeleteObject, w, cx);
                generation
            })
        });
        harness::draw(cx);
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                assert!(v.delete_prompt_open);
                confirm_after_page(
                    v,
                    generation,
                    "alpha/logo.png\nbeta/logo.png",
                    accept,
                    w,
                    cx,
                );
            })
        });
        harness::draw(cx);
        let requests = cloud.server.take_requests();
        if accept {
            assert_eq!(requests.len(), 2, "{requests:?}");
            for (call, key) in requests.iter().zip(all) {
                assert!(
                    call.starts_with(&format!("POST /delete/{} ", entry_id(key))),
                    "{call}"
                );
            }
            assert_eq!(cloud.keys(), ["gamma/logo.png"]);
        } else {
            assert!(requests.is_empty());
            assert_eq!(cloud.keys(), all);
        }
        cx.update(|_, cx| {
            workspace.update(cx, |v, _| {
                assert!(!v.delete_prompt_open && !v.deleting && v.pending_prompt.is_none());
                assert!(object_key_exists(&v.entries, all[2]));
                assert_eq!(v.entries.len(), if accept { 1 } else { 3 });
            })
        });
    }
}
