use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::Arc,
};

use object_storage_transfer::{TransferId, TransferItem};

use super::super::upload::{upload_cap_rejection_message, upload_exceeds_cap};
use super::snapshot::{
    SAVE_SOURCE, cleanup_save_snapshot, current_remote_text, load_recovered_text,
    prepare_save_snapshot,
};
use super::*;

struct TextDraft {
    body: String,
    baseline: Option<String>,
    task: Option<TransferId>,
}

struct TextTarget {
    account: object_storage_domain::Account,
    bucket: String,
    key: String,
    generation: u64,
}

impl TextTarget {
    fn owner(&self) -> String {
        preview_owner(&self.account.id, &self.bucket, &self.key)
    }

    fn is_current(&self, view: &WorkspaceView) -> bool {
        view.preview_overlay_open
            && self.generation == view.preview_gen
            && view.selected_account_id.as_deref() == Some(&self.account.id)
            && view.selected_bucket.as_deref() == Some(&self.bucket)
            && view.selected_object_key.as_deref() == Some(&self.key)
    }
}

struct TextSubmission {
    task_id: TransferId,
    target: TextTarget,
    body: String,
}

/// 仅用于本次退出确认。保留的草稿不可变，新增版本会使旧确认失效。
#[derive(PartialEq, Eq)]
pub(in crate::workspace) struct ExitDrafts {
    retained_revision: u64,
    retained_count: usize,
    editor: Option<(u64, SharedString)>,
}

impl ExitDrafts {
    pub(in crate::workspace) fn count(&self) -> usize {
        self.retained_count + usize::from(self.editor.is_some())
    }
}

#[derive(Default)]
pub(in crate::workspace) struct TextPreview {
    drafts: HashMap<String, VecDeque<TextDraft>>,
    retained_revision: u64,
    recovering: HashMap<TransferId, String>,
    prioritize_draft: Option<(String, TransferId)>,
    pending: Option<TextSubmission>,
    preparing: bool,
    saved: bool,
    pub(super) changed_remotely: bool,
    pub(super) error: Option<String>,
}

impl TextPreview {
    fn retain_draft(&mut self, owner: String, draft: TextDraft) {
        self.retained_revision += 1;
        let drafts = self.drafts.entry(owner).or_default();
        if draft.task.is_some() {
            drafts.push_back(draft);
        } else {
            drafts.push_front(draft);
        }
    }

    pub(super) fn reset_editor(&mut self) {
        self.preparing = false;
        self.saved = false;
        self.changed_remotely = false;
        self.error = None;
    }

    pub(super) fn knows_draft(&self, owner: &str) -> bool {
        self.drafts.contains_key(owner)
    }

    pub(super) fn restore_buffer(
        &mut self,
        owner: &str,
        remote: Option<&str>,
    ) -> Option<(Option<String>, String)> {
        let preferred_task = self
            .prioritize_draft
            .take()
            .and_then(|(key, id)| (key == owner).then_some(id));
        let drafts = self.drafts.get_mut(owner)?;
        let preferred =
            preferred_task.and_then(|id| drafts.iter().position(|draft| draft.task == Some(id)));
        let draft = drafts.remove(preferred.unwrap_or(0))?;
        if drafts.is_empty() {
            self.drafts.remove(owner);
        }
        if remote == Some(draft.body.as_str()) {
            return None;
        }
        self.changed_remotely = remote.is_some_and(|body| Some(body) != draft.baseline.as_deref());
        if draft.baseline.is_none() && self.error.is_none() {
            self.error = Some("原版本不可用，草稿已恢复。保存前需重新核对云端内容。".into());
        }
        Some((draft.baseline, draft.body))
    }
}

pub(in crate::workspace) struct TextComparison {
    pub(crate) remote: Arc<[SharedString]>,
    pub(crate) draft: Arc<[SharedString]>,
    pub(crate) widest_remote: Option<usize>,
    pub(crate) widest_draft: Option<usize>,
}

impl TextComparison {
    fn new(remote: &str, draft: &str) -> Self {
        let read_lines = |text: &str| {
            text.split('\n')
                .map(|line| SharedString::from(line.to_owned()))
                .collect::<Arc<[_]>>()
        };
        let remote = read_lines(remote);
        let draft = read_lines(draft);
        let widest = |lines: &[SharedString]| {
            lines
                .iter()
                .enumerate()
                .max_by_key(|(_, line)| line.len())
                .map(|(index, _)| index)
        };
        Self {
            widest_remote: widest(&remote),
            widest_draft: widest(&draft),
            remote,
            draft,
        }
    }
}

fn task_writes_target(task: &TransferTask, target: &TextTarget) -> bool {
    task.state.is_active()
        && matches!(&task.kind,
            TransferKind::Upload { account_id, bucket, key, .. }
                if *account_id == target.account.id && *bucket == target.bucket && *key == target.key
        )
}

impl WorkspaceView {
    fn text_target(&self) -> Option<TextTarget> {
        let account = self
            .accounts
            .iter()
            .find(|account| Some(account.id.as_str()) == self.selected_account_id.as_deref())?
            .clone();
        let bucket = self.selected_bucket.clone()?;
        let key = self.selected_cloud_object()?.key.clone();
        Some(TextTarget {
            account,
            bucket,
            key,
            generation: self.preview_gen,
        })
    }

    pub(in crate::workspace) fn preview_text_dirty(&self, cx: &App) -> bool {
        if !self.preview_overlay_open {
            return false;
        }
        let Some(editor) = &self.text_editor else {
            return false;
        };
        self.preview_text
            .as_deref()
            .is_none_or(|baseline| editor.read(cx).value().as_ref() != baseline)
    }

    pub(in crate::workspace) fn preview_save_in_progress(&self) -> bool {
        self.preview_edit.preparing || self.preview_edit.pending.is_some()
    }

    pub(in crate::workspace) fn preview_recovery_in_progress(&self) -> bool {
        !self.preview_edit.recovering.is_empty()
    }

    pub(in crate::workspace) fn has_unsaved_preview_drafts(&self, cx: &App) -> bool {
        self.preview_recovery_in_progress()
            || !self.preview_edit.drafts.is_empty()
            || self.preview_buffer_needs_preservation(cx)
    }

    pub(in crate::workspace) fn exit_drafts(&self, cx: &App) -> Option<ExitDrafts> {
        let editor = self.preview_buffer_needs_preservation(cx).then(|| {
            let editor = self.text_editor.as_ref().expect("未保存的缓冲区应有编辑器");
            (self.preview_gen, editor.read(cx).value())
        });
        let drafts = ExitDrafts {
            retained_revision: self.preview_edit.retained_revision,
            retained_count: self.preview_edit.drafts.values().map(VecDeque::len).sum(),
            editor,
        };
        (drafts.count() > 0).then_some(drafts)
    }

    pub(in crate::workspace) fn return_to_preview_draft(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preview_buffer_needs_preservation(cx) {
            self.focus_preview_editor(window, cx);
            return;
        }
        // 只有当前账号、空间和目录都匹配时才能直接重新打开，不能按同名对象猜测。
        let visible = self
            .entries
            .iter()
            .filter_map(object_key)
            .find(|key| self.has_preview_draft(key));
        if let Some(key) = visible.map(str::to_owned) {
            if self.preview_overlay_open {
                self.request_preview_leave(Some(key), window, cx);
                return;
            }
            if !self.any_overlay_open() {
                self.select_object_for_row_action(&key);
                self.open_preview_overlay(window, cx);
                return;
            }
        }
        let mut locations = self
            .preview_edit
            .drafts
            .keys()
            .map(|owner| {
                let mut parts = owner.splitn(3, '\0');
                let id = parts.next().expect("草稿应绑定账号");
                let bucket = parts.next().expect("草稿应绑定空间");
                let key = parts.next().expect("草稿应绑定对象");
                let account = self
                    .accounts
                    .iter()
                    .find(|a| a.id == id)
                    .map_or(id, |a| &a.name);
                format!("{account} · {bucket}/{key}")
            })
            .collect::<Vec<_>>();
        locations.sort();
        if locations.is_empty() {
            return;
        }
        locations.truncate(3);
        drop(self.prompt_sheet(
            window,
            cx,
            "draft-locations",
            PromptTone::Info,
            Icon::new(IconName::Info),
            "请在原位置打开草稿",
            "返回对应账号的空间和目录，双击带有“草稿”标记的文件继续编辑。",
            Some(PromptNote::new(
                PromptNoteTone::Neutral,
                locations.join("\n"),
            )),
            vec![PromptButtonSpec::new("知道了", PromptButtonStyle::Primary)],
            0,
        ));
    }

    pub(in crate::workspace) fn has_account_preview_drafts(
        &self,
        account_id: &str,
        cx: &App,
    ) -> bool {
        let belongs_to_account = |owner: &String| {
            owner
                .split_once('\0')
                .is_some_and(|(id, _)| id == account_id)
        };
        self.preview_edit.drafts.keys().any(belongs_to_account)
            || self
                .preview_edit
                .recovering
                .values()
                .any(belongs_to_account)
            || (self.selected_account_id.as_deref() == Some(account_id)
                && (self.preview_buffer_needs_preservation(cx) || self.preview_save_in_progress()))
    }

    fn preview_buffer_needs_preservation(&self, cx: &App) -> bool {
        if let Some(pending) = &self.preview_edit.pending
            && pending.target.is_current(self)
            && let Some(editor) = &self.text_editor
        {
            // A → 确认 B → 撤销到 A：B 是重启后会继续上传的版本，A 仍须保留。
            return editor.read(cx).value().as_ref() != pending.body;
        }
        self.preview_text_dirty(cx)
    }

    pub(in crate::workspace) fn has_preview_draft(&self, key: &str) -> bool {
        if self.preview_edit.drafts.is_empty() {
            return false;
        }
        let (Some(account_id), Some(bucket)) = (&self.selected_account_id, &self.selected_bucket)
        else {
            return false;
        };
        self.preview_edit
            .knows_draft(&preview_owner(account_id, bucket, key))
    }

    pub(in crate::workspace) fn has_pending_text_save(&self, key: &str) -> bool {
        let (Some(account), Some(bucket)) = (&self.selected_account_id, &self.selected_bucket)
        else {
            return false;
        };
        (self.preview_edit.preparing && self.selected_object_key.as_deref() == Some(key))
            || self.preview_edit.pending.as_ref().is_some_and(|save| {
                save.target.account.id == *account
                    && save.target.bucket == *bucket
                    && save.target.key == key
            })
            || self
                .preview_edit
                .recovering
                .values()
                .any(|owner| owner == &preview_owner(account, bucket, key))
            || self.transfers.iter().any(|task| {
                task.is_text_save
                    && task.state.is_active()
                    && matches!(&task.kind,
                    TransferKind::Upload {account_id, bucket: space, key: object, ..}
                    if account_id == account && space == bucket && object == key)
            })
    }

    pub(in crate::workspace) fn forget_account_preview_drafts(&mut self, account_id: &str) {
        self.preview_edit.drafts.retain(|owner, _| {
            owner
                .split_once('\0')
                .is_none_or(|(draft_account_id, _)| draft_account_id != account_id)
        });
    }

    pub(in crate::workspace) fn can_open_failed_text_draft(&self, task: &TransferTask) -> bool {
        if !task.is_text_save
            || !matches!(task.state, TransferState::Failed | TransferState::Cancelled)
        {
            return false;
        }
        let TransferKind::Upload {
            account_id,
            bucket,
            key,
            ..
        } = &task.kind
        else {
            return false;
        };
        self.preview_edit
            .drafts
            .get(&preview_owner(account_id, bucket, key))
            .is_some_and(|drafts| {
                drafts
                    .iter()
                    .any(|draft| draft.task.is_none() || draft.task == Some(task.id))
            })
    }

    pub(in crate::workspace) fn open_failed_text_draft(
        &mut self,
        task: &TransferTask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let TransferKind::Upload {
            account_id,
            bucket,
            key,
            ..
        } = &task.kind
        else {
            return;
        };
        if !self.can_open_failed_text_draft(task) {
            return;
        }
        if self.selected_account_id.as_deref() != Some(account_id)
            || self.selected_bucket.as_deref() != Some(bucket)
            || !self
                .entries
                .iter()
                .any(|entry| object_key(entry) == Some(key.as_str()))
        {
            self.download_message = Some(DownloadMessage {
                is_error: false,
                text: "请先回到草稿所属空间与目录，再打开该文件。".into(),
            });
            cx.notify();
            return;
        }
        let owner = preview_owner(account_id, bucket, key);
        self.preview_edit.prioritize_draft = Some((owner, task.id));
        if self.preview_overlay_open {
            self.request_preview_leave(Some(key.clone()), window, cx);
            return;
        }
        self.select_object_for_row_action(key);
        self.open_preview_overlay(window, cx);
    }

    fn focus_preview_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending_prompt.is_some() {
            return;
        }
        if let Some(editor) = &self.text_editor {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        } else if self.preview_overlay_open {
            window.focus(&self.overlay_focus, cx);
        }
    }

    fn finish_preview_leave(
        &mut self,
        next: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = next {
            if !self
                .entries
                .iter()
                .any(|entry| object_key(entry) == Some(key.as_str()))
            {
                self.focus_preview_editor(window, cx);
                return;
            }
            self.select_object_for_row_action(&key);
            if let Some(slot) = display_slot_of_key(&self.entries, &self.display_order, &key) {
                self.object_list_scroll
                    .scroll_to_item(slot, gpui::ScrollStrategy::Nearest);
            }
            self.preview_needs_focus = true;
            self.start_object_preview(cx);
        } else {
            self.preview_overlay_open = false;
            self.preview_gen += 1;
            self.text_editor = None;
            self.previewing = false;
            self.preview_edit.reset_editor();
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
        self.finish_search_preview(cx);
    }

    pub(super) fn request_preview_leave(
        &mut self,
        next: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preview_overlay_open || self.pending_prompt.is_some() || self.save_prompt_open {
            return;
        }
        if self.preview_save_in_progress() {
            self.preview_edit.error =
                Some("正在核对或上传，完成后即可关闭。你可以继续编辑。".into());
            cx.notify();
            return;
        }
        if !self.preview_text_dirty(cx) {
            self.finish_preview_leave(next, window, cx);
            return;
        }
        let Some(target) = self.text_target() else {
            return;
        };
        let name = display_name(&target.key);
        let close = next.is_none();
        let rx = self.prompt_sheet(
            window,
            cx,
            "preview-unsaved",
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            format!("要保留“{name}”的草稿吗？"),
            "草稿仅在本次运行有效，不会上传到云端。放弃的更改无法恢复。",
            None,
            vec![
                PromptButtonSpec::new(
                    if close {
                        "放弃更改并关闭"
                    } else {
                        "放弃更改并切换"
                    },
                    PromptButtonStyle::DangerGhost,
                ),
                PromptButtonSpec::new("继续编辑", PromptButtonStyle::Ghost),
                PromptButtonSpec::new(
                    if close {
                        "保留草稿并关闭"
                    } else {
                        "保留草稿并切换"
                    },
                    PromptButtonStyle::Primary,
                ),
            ],
            1,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await.unwrap_or(1);
            let _ = cx.update(move |window, cx| {
                this.update(cx, |this, cx| {
                    if !target.is_current(this) {
                        return;
                    }
                    match answer {
                        0 => {}
                        2 => {
                            if let Some(editor) = &this.text_editor {
                                this.preview_edit.retain_draft(
                                    target.owner(),
                                    TextDraft {
                                        body: editor.read(cx).value().to_string(),
                                        baseline: this.preview_text.clone(),
                                        task: None,
                                    },
                                );
                            }
                        }
                        _ => {
                            this.preview_edit.prioritize_draft = None;
                            this.focus_preview_editor(window, cx);
                            return;
                        }
                    }
                    this.finish_preview_leave(next, window, cx);
                })
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn confirm_and_save_text_edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preview_text_dirty(cx)
            || self.preview_save_in_progress()
            || self.pending_prompt.is_some()
            || self.save_prompt_open
            || self.palette.is_some()
            || self.account_modal.is_some()
        {
            return;
        }
        let (Some(target), Some(editor)) = (self.text_target(), self.text_editor.clone()) else {
            return;
        };
        if self.block_for_existing_upload(&target, cx) {
            return;
        }
        let baseline = self.preview_text.clone();
        let body = editor.read(cx).value().to_string();
        let cap = self.settings.max_upload_size_mb;
        let len = body.len() as u64;
        if upload_exceeds_cap(len, cap) {
            self.preview_edit.error = Some(upload_cap_rejection_message(
                &[(display_name(&target.key).to_string(), len)],
                cap,
            ));
            cx.notify();
            return;
        }
        let services = Arc::clone(&self.services);
        let (account, bucket, key) = (
            target.account.id.clone(),
            target.bucket.clone(),
            target.key.clone(),
        );
        self.preview_edit.preparing = true;
        self.preview_edit.error = None;
        cx.notify();
        let task = services.runtime_handle().spawn(async move {
            let (_, provider) = services.build_provider(&account).map_err(|error| {
                format!(
                    "无法加载保存目标：{}",
                    sanitize_remote_error(&error.to_string())
                )
            })?;
            current_remote_text(&provider, &bucket, &key).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match task.await {
                Ok(result) => result,
                Err(error) => Err(format!("云端版本核对未完成：{error}")),
            };
            let _ = cx.update(move |window, cx| {
                this.update(cx, |this, cx| {
                    if !target.is_current(this) {
                        return;
                    }
                    this.preview_edit.preparing = false;
                    let remote = match result {
                        Ok(remote) => remote,
                        Err(error) => {
                            eprintln!("[preview-save] compare failed before confirmation");
                            this.preview_edit.error = Some(error);
                            cx.notify();
                            return;
                        }
                    };
                    this.preview_edit.changed_remotely = baseline
                        .as_deref()
                        .is_some_and(|previous| remote != previous);
                    if editor.read(cx).value().as_ref() != body {
                        this.preview_edit.error = Some("核对期间草稿已变化，请重新保存。".into());
                        cx.notify();
                        return;
                    }
                    if remote == body {
                        // 也覆盖上一次请求在云端已成功，但客户端没收到完成响应的情况。
                        this.finish_successful_save(remote);
                        cx.notify();
                    } else if this.pending_prompt.is_some() {
                        // 核对云端期间可能出现退出等确认，不能用差异对比覆盖已有确认。
                        this.preview_edit.error = Some("请先完成当前确认，再重新保存草稿。".into());
                        cx.notify();
                    } else if baseline.is_none() || this.preview_edit.changed_remotely {
                        this.review_text_conflict(target, body, remote, window, cx);
                    } else {
                        this.ask_text_overwrite(target, body, remote, window, cx);
                    }
                })
            });
        })
        .detach();
    }

    fn review_text_conflict(
        &mut self,
        target: TextTarget,
        body: String,
        remote: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_prompt_open = true;
        let rx = self.prompt_sheet(
            window,
            cx,
            "preview-text-conflict",
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            if self.preview_text.is_none() {
                "请重新核对云端版本"
            } else {
                "云端文件已变化"
            },
            "高亮处是两版的差异。请先核对云端内容，再决定是否覆盖。",
            None,
            vec![
                PromptButtonSpec::new("返回编辑", PromptButtonStyle::Ghost),
                PromptButtonSpec::new("继续确认覆盖…", PromptButtonStyle::Outline),
            ],
            0,
        );
        if let Some(prompt) = &mut self.pending_prompt
            && prompt.id.as_ref() == "preview-text-conflict"
        {
            prompt.comparison = Some(TextComparison::new(&remote, &body));
        }
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await;
            let _ = cx.update(move |window, cx| {
                this.update(cx, |this, cx| {
                    this.save_prompt_open = false;
                    if !target.is_current(this) {
                        return;
                    }
                    if answer == Ok(1) {
                        this.ask_text_overwrite(target, body, remote, window, cx);
                    } else {
                        this.focus_preview_editor(window, cx);
                    }
                })
            });
        })
        .detach();
    }

    fn ask_text_overwrite(
        &mut self,
        target: TextTarget,
        body: String,
        remote: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_prompt_open = true;
        let warning = self.preview_diagnostic.is_some();
        let rx = self.prompt_sheet(
            window,
            cx,
            "save-text-overwrite-prompt",
            PromptTone::Warning,
            Icon::new(IconName::TriangleAlert),
            format!("覆盖云端的 {}？", display_name(&target.key)),
            if warning {
                "当前文本有格式错误。确认后会按原文上传并替换云端内容。其他人仍可能在核对后修改此文件。"
            } else {
                "保存后将替换云端的同名文件。其他人仍可能在核对后修改此文件。上传期间，你仍可继续编辑。"
            },
            Some(PromptNote::new(
                PromptNoteTone::Neutral,
                format!("空间 {}\n路径 {}", target.bucket, target.key),
            )),
            vec![
                PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                PromptButtonSpec::new("确认覆盖", PromptButtonStyle::Primary),
            ],
            0,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = rx.await;
            let _ = cx.update(move |window, cx| {
                this.update(cx, |this, cx| {
                    this.save_prompt_open = false;
                    if !target.is_current(this) {
                        return;
                    }
                    this.focus_preview_editor(window, cx);
                    if answer == Ok(1) {
                        this.enqueue_confirmed_text_save(target, body, remote, cx);
                    }
                })
            });
        })
        .detach();
    }

    fn block_for_existing_upload(&mut self, target: &TextTarget, cx: &mut Context<Self>) -> bool {
        if self
            .engine
            .snapshot()
            .iter()
            .any(|task| task_writes_target(task, target))
        {
            self.preview_edit.error =
                Some("此文件已有等待或进行中的上传。请完成或取消该任务，再重新核对保存。".into());
            cx.notify();
            return true;
        }
        false
    }

    fn enqueue_confirmed_text_save(
        &mut self,
        target: TextTarget,
        body: String,
        baseline: String,
        cx: &mut Context<Self>,
    ) {
        if self.block_for_existing_upload(&target, cx) {
            return;
        }
        self.preview_edit.preparing = true;
        self.preview_edit.error = None;
        self.preview_edit.saved = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (body, snapshot) = cx
                .background_executor()
                .spawn(async move {
                    let snapshot = prepare_save_snapshot(&body, &baseline);
                    (body, snapshot)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !target.is_current(this) {
                    return;
                }
                this.preview_edit.preparing = false;
                match snapshot {
                    Ok(snapshot) => {
                        if this.block_for_existing_upload(&target, cx) {
                            return;
                        }
                        let item = TransferItem::new(
                            TransferKind::Upload {
                                account_id: target.account.id.clone(),
                                bucket: target.bucket.clone(),
                                key: target.key.clone(),
                                source: snapshot.path().join(SAVE_SOURCE),
                            },
                            display_name(&target.key).to_string(),
                        )
                        .for_account(&target.account)
                        .text_save();
                        let ids = match this.engine.enqueue_batch(vec![item]) {
                            Ok(ids) => ids,
                            Err(error) => {
                                this.preview_edit.error =
                                    Some(format!("未提交上传，修改已保留：{error}"));
                                cx.notify();
                                return;
                            }
                        };
                        let task_id = *ids.first().expect("one submission must return one task");
                        let _ = snapshot.keep();
                        this.preview_edit.pending = Some(TextSubmission {
                            task_id,
                            target,
                            body,
                        });
                        eprintln!("[preview-save] enqueued task {}", task_id.0);
                    }
                    Err(error) => {
                        eprintln!(
                            "[preview-save] snapshot creation failed: {:?}",
                            error.kind()
                        );
                        this.preview_edit.error = Some(format!("创建保存快照失败：{error}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn observe_preview_saves(
        &mut self,
        completed: &[TransferTask],
        cx: &mut Context<Self>,
    ) {
        for task in completed.iter().filter(|task| task.is_text_save) {
            let TransferKind::Upload {
                source,
                account_id,
                bucket,
                key,
            } = &task.kind
            else {
                continue;
            };
            let id = task.id;
            if self
                .preview_edit
                .pending
                .as_ref()
                .is_some_and(|pending| pending.task_id == id)
            {
                let pending = self
                    .preview_edit
                    .pending
                    .take()
                    .expect("matched pending submission");
                eprintln!("[preview-save] task {} settled {:?}", id.0, task.state);
                if pending.target.is_current(self) {
                    if task.state == TransferState::Completed {
                        self.finish_successful_save(pending.body);
                    } else {
                        // 失败或取消可能发生在云端已收下正文、客户端尚未收到确认时。
                        self.preview_text = None;
                        self.preview_edit.error = Some(match &task.error {
                            Some(error) => format!("上传失败，草稿已保留。{error}"),
                            None => "上传已取消，草稿已保留。".into(),
                        });
                    }
                } else if matches!(task.state, TransferState::Failed | TransferState::Cancelled) {
                    self.recover_failed_text_save(id, account_id, bucket, key, source.clone(), cx);
                    continue;
                }
                cx.notify();
            } else if matches!(task.state, TransferState::Failed | TransferState::Cancelled) {
                // 应用重启后没有原编辑器。回收快照之前把仍有效的失败内容放回会话草稿。
                self.recover_failed_text_save(id, account_id, bucket, key, source.clone(), cx);
                continue;
            }
            let source = source.clone();
            cx.background_executor()
                .spawn(async move {
                    if let Err(error) = cleanup_save_snapshot(source) {
                        eprintln!(
                            "[preview-save] task {} snapshot cleanup failed: {:?}",
                            id.0,
                            error.kind()
                        );
                    }
                })
                .detach();
        }
    }

    fn recover_failed_text_save(
        &mut self,
        id: TransferId,
        account_id: &str,
        bucket: &str,
        key: &str,
        source: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let services = Arc::clone(&self.services);
        let account_id = account_id.to_owned();
        let owner = preview_owner(&account_id, bucket, key);
        self.preview_edit.recovering.insert(id, owner.clone());
        let read_source = source.clone();
        cx.spawn(async move |this, cx| {
            let draft = cx
                .background_executor()
                .spawn(async move {
                    let account_exists = services
                        .list_accounts()
                        .map_err(|_| "failed to read account registry".to_owned())?
                        .iter()
                        .any(|account| account.id == account_id);
                    if !account_exists {
                        return Ok(None);
                    }
                    let (body, baseline) = load_recovered_text(&read_source)
                        .map_err(|error| format!("{:?}", error.kind()))?;
                    Ok::<_, String>(Some(TextDraft {
                        body,
                        baseline,
                        task: Some(id),
                    }))
                })
                .await;
            let handed_off = this
                .update(cx, |this, cx| {
                    this.preview_edit.recovering.remove(&id);
                    match draft {
                        Ok(Some(draft)) => this.preview_edit.retain_draft(owner, draft),
                        Ok(None) => {}
                        Err(error) => {
                            eprintln!("[preview-save] task {} draft restore failed: {error}", id.0);
                            this.download_message = Some(DownloadMessage {
                                is_error: true,
                                text: format!(
                                    "无法重新打开文本快照，文件已保留在 {}。",
                                    source.display()
                                ),
                            });
                            cx.notify();
                            return false;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if handed_off {
                cx.background_executor()
                    .spawn(async move {
                        if let Err(error) = cleanup_save_snapshot(source) {
                            eprintln!(
                                "[preview-save] task {} snapshot cleanup failed: {:?}",
                                id.0,
                                error.kind()
                            );
                        }
                    })
                    .await;
            }
        })
        .detach();
    }

    fn finish_successful_save(&mut self, saved: String) {
        self.preview_text = Some(saved);
        self.preview_path = None;
        self.preview_path_owner = None;
        self.preview_edit.changed_remotely = false;
        self.preview_edit.error = None;
        self.preview_edit.saved = true;
    }

    pub(super) fn preview_text_status(&self, text_dirty: bool) -> Option<&'static str> {
        if self.preview_edit.preparing {
            Some("正在核对…")
        } else if let Some(pending) = &self.preview_edit.pending {
            match self
                .transfers
                .iter()
                .find(|task| task.id == pending.task_id)
                .map(|task| task.state)
            {
                Some(TransferState::Running) => Some("正在上传…"),
                Some(TransferState::Paused) => Some("上传已暂停"),
                _ => Some("等待上传…"),
            }
        } else if self.preview_edit.error.is_some() {
            Some("草稿保留 · 未上传")
        } else if self.preview_edit.changed_remotely && text_dirty {
            Some("有本地修改 · 云端已更新")
        } else if self.preview_edit.changed_remotely {
            Some("云端已更新")
        } else if self.preview_edit.saved && !text_dirty {
            Some("云端已保存")
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn completed_text_saves_recheck_search_without_losing_active_editor(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::workspace::{advanced_search::write_fixture::*, test_ui as h};
        let (workspace, cx) = h::setup(cx, 1.);
        for (size, close_early) in [(20_u64, false), (20, true), (8, false)] {
            let cloud = SearchCloud::new(&["x.txt"]);
            let body = "A".repeat(size as usize);
            let (account, runtime, generation) = cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let generation = cloud.setup(v, &[], cx);
                    set_text_filter(v);
                    v.toggle_object_key_selection("x.txt", cx);
                    assert_eq!(v.selected_cloud_object().unwrap().size, 6);
                    v.preview_overlay_open = true;
                    v.preview_text = Some("before".into());
                    v.text_editor = Some(v.build_text_editor(body.clone(), "text", w, cx));
                    (
                        v.accounts[0].clone(),
                        v.services.runtime_handle(),
                        generation,
                    )
                })
            });
            let engine = Arc::new(TransferEngine::new(
                runtime.clone(),
                Arc::new(move |_| Box::pin(async move { Ok(size) })),
                1,
            ));
            let mut changed = engine.subscribe();
            let source = prepare_save_snapshot(&body, "before")
                .unwrap()
                .keep()
                .join(SAVE_SOURCE);
            let task_id = engine
                .enqueue_batch(vec![
                    TransferItem::new(
                        TransferKind::Upload {
                            account_id: account.id.clone(),
                            bucket: "assets".into(),
                            key: "x.txt".into(),
                            source: source.clone(),
                        },
                        "x.txt",
                    )
                    .for_account(&account)
                    .text_save(),
                ])
                .unwrap()[0];
            runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    while engine.snapshot()[0].state.is_active() {
                        changed.changed().await.unwrap();
                    }
                })
                .await
                .unwrap();
            });
            assert_eq!(engine.clear_completed(), 1);
            assert!(engine.drain_uploaded_objects().is_empty());
            cloud.server.reply(200, serde_json::json!({"items":[{"key":"x.txt","fsize":size,"hash":"new","lastModify":17175185400000000_i64}]}));
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let target = TextTarget {
                        account,
                        bucket: "assets".into(),
                        key: "x.txt".into(),
                        generation: v.preview_gen,
                    };
                    assert!(target.is_current(v));
                    v.preview_edit.pending = Some(TextSubmission {
                        target,
                        task_id,
                        body: body.clone(),
                    });
                    v.engine = engine;
                    v.consume_transfers(cx);
                    assert!(v.preview_edit.saved && v.preview_text.as_ref() == Some(&body));
                    if close_early {
                        v.close_preview_overlay(w, cx);
                    } else {
                        v.text_editor =
                            Some(v.build_text_editor("next draft".into(), "text", w, cx));
                    }
                })
            });
            h::draw(cx);
            let requests = cloud.server.take_requests();
            assert_eq!(requests.len(), 1, "{requests:?}");
            assert!(requests[0].starts_with("GET /list?"));
            assert!(!source.exists());
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    assert_invalidated(v, generation);
                    if !close_early {
                        assert!(v.preview_overlay_open && v.preview_text_dirty(cx));
                        assert_eq!(
                            v.text_editor.as_ref().unwrap().read(cx).value().as_ref(),
                            "next draft"
                        );
                        assert_eq!(v.selected_object_key.as_deref(), Some("x.txt"));
                        v.text_editor = Some(v.build_text_editor(body.clone(), "text", w, cx));
                        v.close_preview_overlay(w, cx);
                    }
                    assert!(!v.preview_overlay_open);
                    replay_page(v, generation, &["x.txt"], cx);
                    if size > 10 {
                        assert!(v.entries.is_empty() && v.selected_object_keys.is_empty());
                        assert!(v.selected_object_key.is_none() && v.selection_anchor.is_none());
                    } else {
                        assert_eq!(v.entries.len(), 1);
                        let object = v.selected_cloud_object().unwrap();
                        assert_eq!(object.size, size);
                        assert_eq!(object.etag.as_deref(), Some("new"));
                    }
                })
            });
        }
    }

    #[gpui::test]
    fn search_ignores_unrelated_or_unsuccessful_text_saves(cx: &mut gpui::TestAppContext) {
        use crate::workspace::{advanced_search::write_fixture::*, test_ui as h};
        use object_storage_transfer::{TextSaveResult, UploadAccount};
        let (workspace, cx) = h::setup(cx, 1.);
        let cloud = SearchCloud::new(&["x.txt"]);
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &[], cx);
                set_text_filter(v);
                let account = v.accounts[0].clone();
                let mut previous = account.clone();
                previous.access_key = "previous".into();
                let event = |owner: &Account, bucket: &str, region: &str, state| {
                    let target = TextTarget {
                        account: owner.clone(),
                        bucket: bucket.into(),
                        key: "x.txt".into(),
                        generation: v.preview_gen,
                    };
                    TextSaveResult {
                        task: text_task(&target, "snapshot".into(), state),
                        account: UploadAccount::from(owner),
                        region: Some(region.into()),
                    }
                };
                let saves = [
                    event(&previous, "assets", "z0", TransferState::Completed),
                    event(&account, "elsewhere", "z0", TransferState::Completed),
                    event(&account, "assets", "z1", TransferState::Completed),
                    event(&account, "assets", "z0", TransferState::Failed),
                    event(&account, "assets", "z0", TransferState::Cancelled),
                ];
                v.observe_transfer_writes(Vec::new(), &saves, cx);
                assert_eq!(v.browse_generation, generation);
                assert_eq!(v.entries.len(), 1);
            })
        });
        h::draw(cx);
        assert!(cloud.server.take_requests().is_empty());
    }

    fn dirty_quit_with_transfer(
        cx: &mut gpui::TestAppContext,
    ) -> (
        Entity<WorkspaceView>,
        &mut gpui::VisualTestContext,
        FocusHandle,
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
        cx.run_until_parked();
        let focus = cx.update(|w, cx| {
            view.update(cx, |view, cx| {
                // 暂停引擎后才创建任务，不会访问网络或钥匙串。
                view.engine.suspend_all();
                let id = view
                    .engine
                    .enqueue_download("missing-account", "test", "item", "item".into(), "item")
                    .unwrap();
                assert!(view.engine.pause(id));
                view.selected_account_id = Some("preview-owner".into());
                view.selected_bucket = Some("preview-bucket".into());
                view.entries = vec![ListingEntry::Object(CloudObject {
                    key: "x.txt".into(),
                    size: 10,
                    mime_type: None,
                    etag: None,
                    put_time_millis: 0,
                })];
                view.select_object_for_row_action("x.txt");
                view.preview_overlay_open = true;
                view.preview_text = Some("original".into());
                let editor = view.build_text_editor("dirty".into(), "text", w, cx);
                editor.update(cx, |editor, cx| editor.focus(w, cx));
                view.text_editor = Some(editor);
                view.consume_transfers(cx);
            });
            _ = w.draw(cx);
            w.focused(cx).unwrap()
        });
        (view, cx, focus)
    }

    fn approve_draft_only(view: &Entity<WorkspaceView>, cx: &mut gpui::VisualTestContext) {
        cx.simulate_keystrokes("cmd-q");
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                let prompt = v.pending_prompt.as_ref().unwrap();
                assert_eq!(prompt.id.as_ref(), "quit-draft-prompt");
                assert_eq!(prompt.buttons[0].label, "放弃草稿…");
                assert_eq!(prompt.cancel_index, 1);
                v.resolve_prompt(0, w, cx);
            });
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            _ = w.draw(cx);
            let v = view.read(cx);
            let prompt = v.pending_prompt.as_ref().unwrap();
            assert_eq!(prompt.id.as_ref(), "quit-with-drafts");
            assert_eq!(prompt.buttons[0].label, "放弃任务并退出");
            assert_eq!(prompt.buttons[2].label, "暂停并退出");
            assert!(v.prompt_focus.is_focused(w));
            assert!(v.preview_text_dirty(cx));
        });
    }

    #[gpui::test]
    fn quit_after_draft_choice_still_allows_safe_cancellation(cx: &mut gpui::TestAppContext) {
        let (view, cx, editor_focus) = dirty_quit_with_transfer(cx);
        for key in ["escape", "cmd-."] {
            approve_draft_only(&view, cx);
            cx.simulate_keystrokes("enter");
            assert!(view.read_with(cx, |v, _| v.quit_prompt_open && !v.exit_busy));
            cx.simulate_keystrokes(key);
            cx.run_until_parked();
            cx.update(|w, cx| {
                _ = w.draw(cx);
                let v = view.read(cx);
                assert!(!v.quit_prompt_open && v.pending_prompt.is_none());
                assert!(v.preview_text_dirty(cx));
                assert!(editor_focus.is_focused(w));
                assert_eq!(v.engine.snapshot()[0].state, TransferState::Paused);
            });
        }
    }

    #[gpui::test]
    #[cfg(debug_assertions)]
    fn quit_alert_keeps_icon_and_actions_inside_a_narrow_window(cx: &mut gpui::TestAppContext) {
        let (view, cx, _) = dirty_quit_with_transfer(cx);
        cx.simulate_accessibility_activation();
        cx.simulate_resize(gpui::size(px(362.), px(580.)));
        approve_draft_only(&view, cx);
        let card = cx.debug_bounds("decision-card").unwrap();
        assert!(card.left() >= px(0.) && card.right() <= px(362.));
        for selector in ["decision-icon", "decision-actions"] {
            let child = cx.debug_bounds(selector).unwrap();
            assert!(child.size.width > px(0.) && child.size.height > px(0.));
            assert!(
                card.contains(&child.origin) && card.contains(&child.bottom_right()),
                "{selector}: {child:?} exceeds {card:?}"
            );
        }
    }

    #[gpui::test]
    fn quit_after_last_task_settles_does_not_default_to_dropping_drafts(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx, _) = dirty_quit_with_transfer(cx);
        approve_draft_only(&view, cx);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                assert!(v.engine.cancel(v.engine.snapshot()[0].id));
                v.consume_transfers(cx);
                let prompt = v.pending_prompt.as_ref().unwrap();
                assert_eq!(prompt.cancel_index, 1);
                assert_eq!(prompt.buttons[2].label, "放弃草稿并退出");
                assert!(prompt.buttons[2].style == PromptButtonStyle::DangerGhost);
            });
            _ = w.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        assert!(view.read_with(cx, |v, _| v.quit_prompt_open && !v.exit_busy));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, cx| v.preview_text_dirty(cx) && !v.quit_prompt_open));
    }

    #[gpui::test]
    fn quit_queue_save_failure_preserves_editor_and_paused_transfer(cx: &mut gpui::TestAppContext) {
        let (view, cx, editor_focus) = dirty_quit_with_transfer(cx);
        approve_draft_only(&view, cx);
        // 账号没有写入数据库，保存和重试都会在持久化前失败。
        for _ in 0..2 {
            cx.update(|w, cx| view.update(cx, |v, cx| v.resolve_prompt(2, w, cx)));
            cx.run_until_parked();
            cx.update(|w, cx| {
                _ = w.draw(cx);
                let v = view.read(cx);
                assert!(!v.exit_busy && v.quit_prompt_open);
                let prompt = v.pending_prompt.as_ref().unwrap();
                assert!(
                    prompt
                        .note
                        .as_ref()
                        .unwrap()
                        .text
                        .contains("保存传输队列失败")
                );
                assert_eq!(prompt.buttons[2].label, "重试并退出");
                assert!(v.preview_text_dirty(cx));
                assert_eq!(v.engine.snapshot()[0].state, TransferState::Paused);
            });
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|w, cx| {
            assert!(editor_focus.is_focused(w));
            let v = view.read(cx);
            // 新任务可入队，说明失败后已解除退出冻结。
            v.engine
                .enqueue_download("missing-account", "test", "next", "next".into(), "next")
                .unwrap();
        });
    }

    #[gpui::test]
    fn quit_rejects_an_earlier_approval_after_a_new_draft_arrives(cx: &mut gpui::TestAppContext) {
        let (view, cx, _) = dirty_quit_with_transfer(cx);
        approve_draft_only(&view, cx);
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.preview_edit.retain_draft(
                    target().owner(),
                    TextDraft {
                        body: "newly recovered".into(),
                        baseline: None,
                        task: Some(TransferId(80)),
                    },
                );
                v.resolve_prompt(0, w, cx);
            })
        });
        cx.run_until_parked();
        view.read_with(cx, |v, cx| {
            assert!(!v.exit_busy);
            assert_eq!(v.exit_drafts(cx).unwrap().count(), 2);
            assert_eq!(v.engine.snapshot()[0].state, TransferState::Paused);
            assert!(
                v.pending_prompt
                    .as_ref()
                    .unwrap()
                    .detail
                    .contains("尚未确认的草稿")
            );
        });
    }

    fn account() -> Account {
        Account {
            id: "preview-owner".into(),
            name: "Preview owner".into(),
            provider: ProviderKind::Aliyun,
            access_key: "test".into(),
            created_at_millis: 0,
        }
    }

    fn target() -> TextTarget {
        TextTarget {
            account: account(),
            bucket: "preview-bucket".into(),
            key: "x.txt".into(),
            generation: 0,
        }
    }

    fn text_task(target: &TextTarget, source: PathBuf, state: TransferState) -> TransferTask {
        TransferTask {
            id: TransferId(901),
            kind: TransferKind::Upload {
                account_id: target.account.id.clone(),
                bucket: target.bucket.clone(),
                key: target.key.clone(),
                source,
            },
            batch_id: "preview-test".into(),
            retry_of: None,
            retry_status: None,
            interrupted: None,
            source_issue: false,
            retryable: false,
            committing: false,
            is_text_save: true,
            legacy: false,
            prior: Default::default(),
            download_plan: Default::default(),
            needs_name_confirmation: false,
            uploaded: None,
            speed: None,
            quota_wait: None,
            downloaded: None,
            display_name: "x.txt".into(),
            state,
            error: None,
            enqueued_at_millis: 0,
            finished_at_millis: None,
            bytes_done: 0,
            bytes_total: None,
        }
    }

    #[gpui::test]
    fn preview_reverting_to_base_after_confirming_a_save_still_needs_preservation(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                let target = target();
                view.selected_account_id = Some(target.account.id.clone());
                view.selected_bucket = Some(target.bucket.clone());
                view.selected_object_key = Some(target.key.clone());
                view.preview_gen = target.generation;
                view.preview_text = Some("A".into());
                view.preview_overlay_open = true;
                view.text_editor = Some(view.build_text_editor("A".into(), "text", window, cx));
                view.preview_edit.pending = Some(TextSubmission {
                    target,
                    task_id: TransferId(1),
                    body: "B".into(),
                });
                assert!(!view.preview_text_dirty(cx));
                assert!(view.has_pending_text_save("x.txt"));
                assert!(!view.has_pending_text_save("another/x.txt"));
                assert!(view.has_unsaved_preview_drafts(cx));
                assert!(view.has_account_preview_drafts("preview-owner", cx));
                assert!(!view.has_account_preview_drafts("other-account", cx));
                view.text_editor = Some(view.build_text_editor("B".into(), "text", window, cx));
                assert!(!view.has_unsaved_preview_drafts(cx));
            });
        });
    }

    #[gpui::test]
    fn preview_recovers_canceled_restored_upload_with_no_baseline(cx: &mut gpui::TestAppContext) {
        use object_storage_persistence::AccountRepository;

        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let storage = tempfile::tempdir().unwrap();
        let db = storage.path().join("test.sqlite");
        AccountRepository::open(&db)
            .unwrap()
            .insert(&account())
            .unwrap();
        let services = Arc::new(AppServices::open_at(&db).unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        let snapshot = prepare_save_snapshot("edited", "base").unwrap();
        std::fs::remove_file(snapshot.path().join(super::super::snapshot::SAVE_BASE)).unwrap();
        let source = snapshot.keep().join(SAVE_SOURCE);
        let target = target();
        let task = text_task(&target, source.clone(), TransferState::Cancelled);
        cx.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.selected_account_id = Some(target.account.id.clone());
                view.selected_bucket = Some(target.bucket.clone());
                view.observe_preview_saves(std::slice::from_ref(&task), cx);
                assert!(view.preview_recovery_in_progress());
                assert!(view.has_pending_text_save(&target.key));
                assert!(view.has_unsaved_preview_drafts(cx));
                assert!(view.has_account_preview_drafts(&target.account.id, cx));
                assert!(
                    source.exists(),
                    "snapshot was removed before the draft handoff"
                );
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            view.update(cx, |view, _| {
                assert!(!view.preview_recovery_in_progress());
                assert!(!view.has_pending_text_save(&target.key));
                assert!(view.has_preview_draft(&target.key));
                assert!(view.can_open_failed_text_draft(&task));
                let prior = view.preview_edit.restore_buffer(&target.owner(), None);
                assert_eq!(prior, Some((None, "edited".into())));
                assert!(
                    view.preview_edit
                        .error
                        .as_deref()
                        .is_some_and(|error| error.contains("重新核对云端内容"))
                );
            });
        });
        assert!(
            !source.exists(),
            "transferred snapshot should be recycled after handoff"
        );
    }

    #[test]
    fn preview_detects_same_target_waiting_or_paused_upload_from_either_workflow() {
        let target = target();
        let mut task = text_task(&target, PathBuf::from("file"), TransferState::Paused);
        assert!(task_writes_target(&task, &target));
        task.is_text_save = false;
        assert!(task_writes_target(&task, &target));
        task.state = TransferState::Completed;
        assert!(!task_writes_target(&task, &target));
        task.state = TransferState::Queued;
        if let TransferKind::Upload { key, .. } = &mut task.kind {
            *key = "other/x.txt".into();
        }
        assert!(!task_writes_target(&task, &target));
    }

    #[test]
    fn preview_opening_a_recovered_task_preserves_an_existing_local_draft() {
        let mut preview = TextPreview::default();
        let owner = target().owner();
        let id = TransferId(11);
        preview.drafts.insert(
            owner.clone(),
            VecDeque::from([
                TextDraft {
                    body: "newer edits".into(),
                    baseline: Some("old".into()),
                    task: None,
                },
                TextDraft {
                    body: "recovered".into(),
                    baseline: None,
                    task: Some(id),
                },
            ]),
        );
        preview.prioritize_draft = Some((owner.clone(), id));
        assert_eq!(
            preview.restore_buffer(&owner, Some("cloud")),
            Some((None, "recovered".into()))
        );
        assert_eq!(
            preview.restore_buffer(&owner, Some("cloud")),
            Some((Some("old".into()), "newer edits".into()))
        );
    }

    #[test]
    fn retained_draft_tracks_remote_changes_and_restores_only_the_matching_owner() {
        let mut preview = TextPreview::default();
        let owner = preview_owner("account-a", "bucket", "notes.txt");
        preview.drafts.insert(
            owner.clone(),
            VecDeque::from([TextDraft {
                body: "mine".into(),
                baseline: Some("base".into()),
                task: None,
            }]),
        );
        assert!(
            preview
                .restore_buffer("different owner", Some("cloud"))
                .is_none()
        );
        assert_eq!(
            preview.restore_buffer(&owner, Some("cloud")),
            Some((Some("base".into()), "mine".into()))
        );
        assert!(preview.changed_remotely);
        assert!(!preview.knows_draft(&owner));
    }
}
