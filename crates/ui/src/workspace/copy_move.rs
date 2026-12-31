//! 复制到 / 移动到：目录浏览器、目标校验与逐项执行。

use super::delete::confirmation_path;
use super::*;
use object_storage_app::AppServicesError;

pub(super) fn normalize_copy_move_target_prefix(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with('/') {
        return Err("目标目录不能以 / 开头".into());
    }
    if trimmed.split('/').any(|segment| segment == "..") {
        return Err("目标目录不能包含 ..".into());
    }
    Ok(if trimmed.ends_with('/') {
        trimmed.to_string()
    } else {
        format!("{trimmed}/")
    })
}

pub(super) fn copy_move_target_key(source_key: &str, target_prefix: &str) -> String {
    format!("{}{}", target_prefix, display_name(source_key))
}

pub(super) fn copy_move_target_keys(
    source_keys: &[String],
    target_prefix: &str,
) -> Result<Vec<(String, String)>, String> {
    let prefix = normalize_copy_move_target_prefix(target_prefix)?;
    // 目标 == 源（复制到当前目录）不再报错：提交时按同名冲突自动改名（复制一份语义）。
    let targets: Vec<(String, String)> = source_keys
        .iter()
        .map(|source| (source.clone(), copy_move_target_key(source, &prefix)))
        .collect();
    let mut seen = std::collections::HashSet::new();
    if let Some((_, target)) = targets
        .iter()
        .find(|(_, target)| !seen.insert(target.as_str()))
    {
        return Err(format!(
            "多个源对象会写入同一目标名称：{}",
            display_name(target)
        ));
    }
    Ok(targets)
}

/// 拆出「主干 + 扩展名」：扩展名是最后一个 '.' 之后的部分且 '.' 不在首位
/// （`.gitignore`、`README` 视为无扩展名，避免改名成 `. (1)gitignore`）。
pub(super) fn split_conflict_rename(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], Some(&name[i..])),
        _ => (name, None),
    }
}

/// 同名冲突时的候选名：在扩展名前插入 ` (N)`，无扩展名则追加在末尾。
pub(super) fn conflict_rename_candidate(name: &str, n: u32) -> String {
    match split_conflict_rename(name) {
        (stem, Some(ext)) => format!("{stem} ({n}){ext}"),
        (stem, None) => format!("{stem} ({n})"),
    }
}

/// 在一个目标目录内为单个文件名找不冲突的最终 key；`assigned` 是本批已分配
/// 的名字（跨目录也安全，因为 key 含目录）。复制/移动与上传共用同一套
/// `name (N).ext` 规则。
pub(super) fn resolve_conflict_in_dir(
    dir: &str,
    name: &str,
    existing: &std::collections::BTreeSet<String>,
    assigned: &mut std::collections::HashSet<String>,
) -> (String, bool) {
    let target = format!("{dir}{name}");
    if !existing.contains(&target) && !assigned.contains(&target) {
        assigned.insert(target.clone());
        return (target, false);
    }
    let mut n = 1u32;
    loop {
        let candidate = format!("{dir}{}", conflict_rename_candidate(name, n));
        if !existing.contains(&candidate) && !assigned.contains(&candidate) {
            assigned.insert(candidate.clone());
            return (candidate, true);
        }
        n += 1;
    }
}

/// 目标目录里已有同名对象时自动改名：`name (1).ext`、`name (2).ext` …，
/// 同时避开本次批量内已分配出去的名字。返回（最终目标，改名个数）。
/// 源对象若在目标目录内，必然被 `collect_existing_target_keys` 收进 existing，
/// 因此改名候选永远不会撞上本批另一个源对象的 key。
pub(super) fn resolve_copy_move_name_conflicts(
    targets: Vec<(String, String)>,
    existing: &std::collections::BTreeSet<String>,
) -> (Vec<(String, String)>, usize) {
    let mut assigned = std::collections::HashSet::new();
    let mut renamed = 0usize;
    let mut resolved = Vec::with_capacity(targets.len());
    for (source, target) in targets {
        let name = display_name(&target);
        let dir = &target[..target.len() - name.len()];
        let (final_target, did_rename) =
            resolve_conflict_in_dir(dir, name, existing, &mut assigned);
        if did_rename {
            renamed += 1;
        }
        resolved.push((source, final_target));
    }
    (resolved, renamed)
}

/// 移动到当前目录时目标 key == 源 key：这是原位 no-op，绝不能交给改名器
/// （否则会被源对象自身挤成 `name (1)`），更不能执行同 key 的移动。
pub(super) fn skip_self_move_targets(
    mode: CopyMoveMode,
    targets: Vec<(String, String)>,
) -> (Vec<(String, String)>, usize) {
    if mode != CopyMoveMode::Move {
        return (targets, 0);
    }
    let mut kept = Vec::with_capacity(targets.len());
    let mut skipped = 0usize;
    for (source, target) in targets {
        if source == target {
            skipped += 1;
        } else {
            kept.push((source, target));
        }
    }
    (kept, skipped)
}

/// 收集目标目录下与「目标名主干」相关的已存在 key：对每个主干按
/// `target_prefix + 主干` 平铺列举（含翻页），只保留直接位于目标目录内的
/// 对象（其余段不含 `/`）。主干前缀同时覆盖精确名与全部 ` (N)` 候选。
fn collect_existing_target_keys(
    services: &AppServices,
    account_id: &str,
    bucket: &str,
    region: Option<String>,
    target_prefix: &str,
    stems: &std::collections::BTreeSet<String>,
) -> Result<std::collections::BTreeSet<String>, String> {
    let mut existing = std::collections::BTreeSet::new();
    for stem in stems {
        let mut marker: Option<String> = None;
        loop {
            let request = ListObjectsRequest {
                bucket: bucket.to_string(),
                prefix: Some(format!("{target_prefix}{stem}")),
                delimiter: None,
                marker: marker.clone(),
                limit: OBJECTS_PAGE_LIMIT,
                region: region.clone(),
            };
            let page = services
                .list_objects(account_id, request)
                .map_err(|error| error.to_string())?;
            for entry in &page.entries {
                if let ListingEntry::Object(object) = entry
                    && let Some(rest) = object.key.strip_prefix(target_prefix)
                    && !rest.contains('/')
                {
                    existing.insert(object.key.clone());
                }
            }
            if !page.has_more() {
                break;
            }
            marker = page.next_marker;
        }
    }
    Ok(existing)
}

pub(super) fn prepare_copy_move_directory_load(
    target_prefix: &mut String,
    entries: &mut Vec<ListingEntry>,
    state: &mut AsyncState,
    next_prefix: String,
) {
    *target_prefix = next_prefix;
    entries.clear();
    *state = AsyncState::Loading;
}

pub(super) fn can_commit_copy_move(
    busy: bool,
    directory_state: &AsyncState,
    validation: Option<&str>,
) -> bool {
    !busy && *directory_state != AsyncState::Loading && validation.is_none()
}

pub(super) fn copy_move_summary(
    mode: CopyMoveMode,
    success: usize,
    renamed: usize,
    failures: &[(String, String)],
) -> String {
    let action = match mode {
        CopyMoveMode::Copy => "复制",
        CopyMoveMode::Move => "移动",
    };
    let rename_note = if renamed > 0 {
        format!("（{renamed} 个因同名自动改名）")
    } else {
        String::new()
    };
    if failures.is_empty() {
        return format!("已{action} {success} 个对象{rename_note}");
    }
    let detail = failures
        .iter()
        .map(|(key, error)| format!("{key}：{error}"))
        .collect::<Vec<_>>()
        .join("；");
    format!(
        "{action}完成 {success} 个{rename_note}，失败 {} 个：{detail}",
        failures.len()
    )
}

#[derive(Default)]
struct WriteReport {
    completed: Vec<String>,
    retained: Vec<String>,
    skipped: Vec<String>,
    rejected: Vec<String>,
    unknown: Vec<String>,
    removed: Vec<String>,
    created: Vec<String>,
    unconfirmed: Vec<String>,
}

impl WriteReport {
    fn record(
        &mut self,
        mode: CopyMoveMode,
        source: String,
        target: String,
        result: Result<(), AppServicesError>,
    ) {
        let path = format!(
            "{} → {}",
            confirmation_path(&source),
            confirmation_path(&target)
        );
        match result {
            Ok(()) => {
                if mode == CopyMoveMode::Move {
                    self.removed.push(source);
                }
                self.created.push(target);
                self.completed.push(path);
            }
            Err(e) => {
                let item = format!("{path}\n{}", confirmation_path(&e.to_string()));
                match e {
                    AppServicesError::SourceRetained(_) => {
                        self.created.push(target);
                        self.retained.push(item);
                    }
                    AppServicesError::SourceUnknown(_) => {
                        self.created.push(target);
                        self.unconfirmed.push(source);
                        self.unknown.push(item);
                    }
                    AppServicesError::MoveUnknown(_) => {
                        self.unconfirmed.extend([source, target]);
                        self.unknown.push(item);
                    }
                    AppServicesError::DestinationUnknown(_) => {
                        self.unconfirmed.push(target);
                        self.unknown.push(item);
                    }
                    AppServicesError::WriteRejected(_) => self.rejected.push(item),
                    _ => self.skipped.push(item),
                }
            }
        }
    }

    fn message(&self, mode: CopyMoveMode, renamed: usize) -> DownloadMessage {
        if self.skipped.is_empty()
            && self.retained.is_empty()
            && self.rejected.is_empty()
            && self.unknown.is_empty()
        {
            return DownloadMessage {
                is_error: false,
                text: copy_move_summary(mode, self.completed.len(), renamed, &[]),
            };
        }
        let text = [
            ("已完成", &self.completed),
            ("已复制，源保留", &self.retained),
            ("未执行", &self.skipped),
            ("失败", &self.rejected),
            ("结果未知", &self.unknown),
        ]
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .map(|(label, rows)| format!("{label} {} 项\n{}", rows.len(), rows.join("\n")))
        .collect::<Vec<_>>()
        .join("\n\n");
        DownloadMessage {
            is_error: true,
            text,
        }
    }
}

impl WorkspaceView {
    pub(super) fn open_copy_move_overlay(
        &mut self,
        mode: CopyMoveMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.palette.is_some()
            || self.account_modal.is_some()
            || self.copy_move_busy
            || self.selected_bucket.is_none()
        {
            return;
        }
        let source_keys = self.action_keys_in_display_order();
        if source_keys.is_empty() {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选中对象".into(),
            });
            cx.notify();
            return;
        }
        let Some((owner, space)) = self.current_browse_target() else {
            return;
        };
        let sources = self
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ListingEntry::Object(object) if source_keys.contains(&object.key) => {
                    Some((object.key.clone(), object.clone()))
                }
                _ => None,
            })
            .collect();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("输入或搜索目标目录…"));
        cx.subscribe_in(
            &filter,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
                if let InputEvent::PressEnter { .. } = event
                    && !super::input_is_ime_composing(input, window, cx)
                {
                    this.commit_copy_move(window, cx);
                }
            },
        )
        .detach();
        filter.update(cx, |state, cx| state.focus(window, cx));
        self.object_menu_open = None;
        self.toolbar_menu = None;
        self.copy_move = Some(CopyMoveState {
            mode,
            source_keys,
            owner,
            space,
            sources,
            target_prefix: directory_of_prefix(self.current_prefix.as_deref())
                .unwrap_or_default()
                .to_string(),
            filter,
            entries: Vec::new(),
            state: AsyncState::Loading,
        });
        cx.notify();
        self.load_copy_move_entries(cx);
    }

    pub(super) fn load_copy_move_entries(&mut self, cx: &mut Context<Self>) {
        self.copy_move_gen += 1;
        let generation = self.copy_move_gen;

        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let Some(prefix) = self
            .copy_move
            .as_ref()
            .map(|state| state.target_prefix.clone())
        else {
            return;
        };
        let region = self
            .buckets
            .iter()
            .find(|b| b.name == bucket)
            .and_then(|b| b.region.clone());
        let services = Arc::clone(&self.services);

        if let Some(state) = &mut self.copy_move {
            prepare_copy_move_directory_load(
                &mut state.target_prefix,
                &mut state.entries,
                &mut state.state,
                prefix.clone(),
            );
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let request = ListObjectsRequest {
                bucket,
                prefix: if prefix.is_empty() {
                    None
                } else {
                    Some(prefix)
                },
                delimiter: Some("/".into()),
                marker: None,
                limit: OBJECTS_PAGE_LIMIT,
                region,
            };
            let result = cx
                .background_executor()
                .spawn(async move { services.list_objects(&account_id, request) })
                .await;
            this.update(cx, |this, cx| {
                if this.copy_move_gen != generation {
                    return;
                }
                let Some(state) = &mut this.copy_move else {
                    return;
                };
                match result {
                    Ok(page) => {
                        state.entries = page.entries;
                        state.state = AsyncState::Idle;
                    }
                    Err(e) => {
                        state.entries.clear();
                        state.state = AsyncState::Failed(e.to_string());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn close_copy_move_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_move_busy {
            return;
        }
        if self.copy_move.take().is_some() {
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn copy_move_target_prefix(&self, cx: &mut Context<Self>) -> Result<String, String> {
        let Some(state) = &self.copy_move else {
            return Err("复制/移动弹窗未打开".into());
        };
        let input = state.filter.read(cx).value().to_string();
        if input.trim().is_empty() {
            return Ok(state.target_prefix.clone());
        }
        normalize_copy_move_target_prefix(&input)
    }

    pub(super) fn copy_move_validation_message(&self, cx: &mut Context<Self>) -> Option<String> {
        let Some(state) = &self.copy_move else {
            return None;
        };
        let target_prefix = match self.copy_move_target_prefix(cx) {
            Ok(prefix) => prefix,
            Err(message) => return Some(message),
        };
        // 同名冲突不再阻止提交：commit 时检测并自动改名（resolve_copy_move_name_conflicts）。
        if let Err(message) = copy_move_target_keys(&state.source_keys, &target_prefix) {
            return Some(message);
        }
        None
    }

    pub(super) fn enter_copy_move_prefix(
        &mut self,
        prefix: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.copy_move {
            prepare_copy_move_directory_load(
                &mut state.target_prefix,
                &mut state.entries,
                &mut state.state,
                prefix.clone(),
            );
            state
                .filter
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.load_copy_move_entries(cx);
    }

    pub(super) fn go_up_copy_move_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.copy_move {
            let prefix = parent_prefix(&state.target_prefix)
                .map(str::to_string)
                .unwrap_or_default();
            prepare_copy_move_directory_load(
                &mut state.target_prefix,
                &mut state.entries,
                &mut state.state,
                prefix,
            );
            state
                .filter
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.load_copy_move_entries(cx);
    }

    pub(super) fn commit_copy_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_move_busy || self.pending_prompt.is_some() {
            return;
        }
        let Some(state) = &self.copy_move else { return };
        if !can_commit_copy_move(self.copy_move_busy, &state.state, None) {
            return;
        }
        let result = self.copy_move_target_prefix(cx).and_then(|prefix| {
            copy_move_target_keys(&state.source_keys, &prefix).map(|targets| (prefix, targets))
        });
        let (target_prefix, targets) = match result {
            Ok(plan) => plan,
            Err(text) => {
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text,
                });
                cx.notify();
                return;
            }
        };
        let mode = state.mode;
        let owner = state.owner.clone();
        let space = state.space.clone();
        let snapshots = state.sources.clone();
        let services = self.services.clone();
        let list_services = services.clone();
        let list_account = owner.clone();
        let list_space = space.clone();
        self.copy_move_busy = true;
        self.download_message = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let plans = cx
                .background_executor()
                .spawn(async move {
                    let session = list_services
                        .begin_object_write(&list_account)
                        .map_err(|error| error.to_string())?;
                    let self_moves = targets
                        .iter()
                        .filter(|(from, to)| mode == CopyMoveMode::Move && from == to)
                        .map(|(from, _)| format!("{}（已在目标目录）", confirmation_path(from)))
                        .collect::<Vec<_>>();
                    let (targets, _) = skip_self_move_targets(mode, targets);
                    let stems = targets
                        .iter()
                        .map(|(_, target)| split_conflict_rename(display_name(target)).0.to_string())
                        .collect();
                    let existing = collect_existing_target_keys(
                        &list_services,
                        &list_account.id,
                        &list_space.name,
                        list_space.region,
                        &target_prefix,
                        &stems,
                    )
                    .map_err(|error| format!("检查目标目录同名对象失败：{error}"))?;
                    let (targets, renamed) = resolve_copy_move_name_conflicts(targets, &existing);
                    Ok::<_, String>((targets, self_moves, renamed, session))
                })
                .await;
            let (targets, self_moves, renamed, session) = match plans {
                Ok(plan) => plan,
                Err(text) => {
                    let _ = this.update_in(cx, |view, _, cx| {
                        view.copy_move_busy = false;
                        view.download_message = Some(DownloadMessage {
                            is_error: true,
                            text,
                        });
                        cx.notify();
                    });
                    return;
                }
            };
            let valid_owner = |view: &WorkspaceView| {
                view.current_browse_target().is_some_and(|(live, scope)| {
                    remote_navigation::same_account_identity(&live, &owner) && scope.name == space.name
                })
            };
            if mode == CopyMoveMode::Move && !targets.is_empty() {
                let detail = targets
                    .iter()
                    .map(|(source, target)| {
                        format!(
                            "{}\n→ {}",
                            confirmation_path(source),
                            confirmation_path(target)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let (title, action, explanation) = if owner.provider == ProviderKind::Qiniu {
                    (
                        "移动",
                        "移动",
                        "七牛将在云端移动文件，不覆盖同名对象。请核对完整路径。",
                    )
                } else {
                    (
                        "复制并保留来源",
                        "复制并保留来源",
                        "服务商不支持按原对象条件删除。仅复制，不自动删除来源。请核对两处文件后，在原列表手动删除源对象。",
                    )
                };
                let Ok(confirm) = this.update_in(cx, |view, window, cx| {
                    if !valid_owner(view) {
                        return None;
                    }
                    Some(view.prompt_sheet(
                        window,
                        cx,
                        "copy-move-paths",
                        PromptTone::Warning,
                        Icon::new(IconName::Folder),
                        format!("{title}（{} 项）？", targets.len()),
                        format!(
                            "{} · {} · {}\n{explanation}",
                            owner.provider.display_name(),
                            owner.name,
                            space.name
                        ),
                        Some(PromptNote::new(PromptNoteTone::Neutral, detail)),
                        vec![
                            PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                            PromptButtonSpec::new(action, PromptButtonStyle::Primary),
                        ],
                        0,
                    ))
                }) else {
                    return;
                };
                let accepted = if let Some(confirm) = confirm {
                    matches!(confirm.await, Ok(1))
                } else {
                    false
                };
                if !accepted {
                    let _ = this.update_in(cx, |view, _, cx| {
                        view.copy_move_busy = false;
                        cx.notify();
                    });
                    return;
                }
            }
            let Ok(Some(changed)) = this.update_in(cx, |view, _, cx| {
                if !valid_owner(view) {
                    view.copy_move_busy = false;
                    view.copy_move = None;
                    view.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: "账号或空间已变化，请重新选择目标".into(),
                    });
                    cx.notify();
                    return None;
                }
                let changed = targets
                    .iter()
                    .filter(|(source, _)| {
                        !view.entries.iter().any(|entry| {
                            matches!(entry, ListingEntry::Object(object) if &object.key == source
                                && snapshots.get(source) == Some(object))
                        })
                    })
                    .map(|(source, _)| source.clone())
                    .collect::<std::collections::HashSet<_>>();
                Some(changed)
            }) else {
                return;
            };
            let id = owner.id.clone();
            let space_name = space.name.clone();
            let bucket = space.name.clone();
            let report = cx
                .background_executor()
                .spawn(async move {
                    let mut report = WriteReport {
                        skipped: self_moves,
                        ..Default::default()
                    };
                    for (source, target) in targets {
                        let result = match snapshots.get(&source) {
                            Some(snapshot) if !changed.contains(&source) && snapshot.key == source => {
                                services.copy_move_in_session(
                                    &session,
                                    &bucket,
                                    snapshot,
                                    &target,
                                    mode == CopyMoveMode::Move,
                                )
                            }
                            _ => Err(AppServicesError::Rename("对象变化，未提交".into())),
                        };
                        report.record(mode, source, target, result);
                    }
                    report
                })
                .await;
            if let Err(error) = this.update_in(cx, |view, window, cx| {
                view.copy_move_busy = false;
                view.copy_move = None;
                view.record_uploaded_paths_removed(&id, &space_name, &report.removed);
                view.record_uploaded_paths_replaced(&id, &space_name, &report.created);
                view.record_uploaded_paths_unconfirmed(&id, &space_name, &report.unconfirmed);
                view.restore_workspace_focus(window, cx);
                if valid_owner(view) {
                    let mut message = report.message(mode, renamed);
                    if !report.removed.is_empty() && view.has_known_cdn(&id, &space_name) {
                        message
                            .text
                            .push_str("。原地址可能仍有 CDN 缓存，请到控制台核对。");
                    }
                    // 结果未确认的路径不能继续充当有效命中，也不能据此认定云端已删除。
                    let mut stale = report.removed;
                    stale.extend(report.unconfirmed);
                    if !view.advanced_targets_changed(stale, report.created, cx) {
                        view.reload_objects(cx);
                    }
                    if message.is_error && view.pending_prompt.is_none() {
                        drop(view.prompt_sheet(
                            window,
                            cx,
                            "copy-move-result",
                            PromptTone::Warning,
                            Icon::new(IconName::Folder),
                            if mode == CopyMoveMode::Move {
                                "移动结果"
                            } else {
                                "复制结果"
                            },
                            format!(
                                "{} · {} · {}",
                                owner.provider.display_name(),
                                owner.name,
                                space_name
                            ),
                            Some(PromptNote::new(
                                PromptNoteTone::Neutral,
                                message.text.clone(),
                            )),
                            vec![PromptButtonSpec::new("完成", PromptButtonStyle::Primary)],
                            0,
                        ));
                    }
                    view.download_message = Some(message);
                }
                cx.notify();
            }) {
                eprintln!("[object_write] event=report_not_delivered {error}");
            }
        })
        .detach();
    }

    pub(super) fn render_copy_move_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(state) = self.copy_move.as_ref() else {
            return div().into_any_element();
        };
        let Some(bucket) = self.selected_bucket.as_ref() else {
            return div().into_any_element();
        };
        let title = match state.mode {
            CopyMoveMode::Copy => "复制到",
            CopyMoveMode::Move => "移动到",
        };
        let action = match state.mode {
            CopyMoveMode::Copy => "复制",
            CopyMoveMode::Move => "移动",
        };
        let query = state.filter.read(cx).value().to_string();
        let validation_message = self.copy_move_validation_message(cx);
        let has_validation_error = validation_message.is_some();
        let is_loading_dirs = state.state == AsyncState::Loading;
        let can_confirm = can_commit_copy_move(
            self.copy_move_busy,
            &state.state,
            validation_message.as_deref(),
        );
        let target_prefix = self
            .copy_move_target_prefix(cx)
            .unwrap_or_else(|_| state.target_prefix.clone());
        let prefix_display = target_prefix.trim_end_matches('/').to_string();
        let bucket_name = bucket.clone();
        let query_lower = query.trim().to_lowercase();
        let directories: Vec<String> = state
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ListingEntry::CommonPrefix(prefix) => Some(prefix.clone()),
                ListingEntry::Object(_) => None,
            })
            .filter(|prefix| {
                query_lower.is_empty()
                    || display_name(prefix)
                        .to_lowercase()
                        .contains(query_lower.as_str())
                    || prefix.to_lowercase().contains(query_lower.as_str())
            })
            .collect();

        let has_up = !state.target_prefix.is_empty();
        let mut list = v_flex()
            .id("copy-move-dir-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        if has_up {
            list = list.child(
                h_flex()
                    .id("copy-move-dir-up")
                    .h(px(32.))
                    .px(tokens::pad_ctrl())
                    .gap(tokens::gap_item())
                    .items_center()
                    .text_size(tokens::body())
                    .text_color(theme.foreground)
                    .hover(|row| row.bg(theme.list_hover))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.go_up_copy_move_prefix(window, cx)),
                    )
                    .child(
                        Icon::new(IconName::FolderOpen)
                            .size(tokens::text(14.))
                            .flex_shrink_0()
                            .text_color(theme.muted_foreground),
                    )
                    .child("上一级"),
            );
        }
        if is_loading_dirs {
            list = list.child(
                h_flex()
                    .h(px(32.))
                    .items_center()
                    .justify_center()
                    .gap(tokens::gap_item())
                    .text_color(theme.muted_foreground)
                    .text_size(tokens::label())
                    .child(Spinner::new())
                    .child("加载目录中…"),
            );
        } else if let AsyncState::Failed(message) = &state.state {
            let error = message.clone();
            list = list.child(
                h_flex()
                    .h(px(32.))
                    .px(tokens::pad_ctrl())
                    .gap(tokens::gap_item())
                    .items_center()
                    .text_size(tokens::label())
                    .text_color(theme.danger)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .size(tokens::text(14.))
                            .flex_shrink_0(),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(error))
                    .child(
                        Button::new("copy-move-retry")
                            .label("重试")
                            .outline()
                            .with_size(Size::Small)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.load_copy_move_entries(cx)),
                            ),
                    ),
            );
        } else if directories.is_empty() {
            list = list.child(
                h_flex()
                    .h(px(32.))
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .text_size(tokens::label())
                    .child("没有可显示的目录，可直接输入目标目录"),
            );
        }
        let offset = usize::from(has_up);
        for (ix, prefix) in directories.into_iter().enumerate() {
            let target = prefix.clone();
            let name = display_name(&prefix).to_string();
            let is_current = prefix == state.target_prefix;
            let bordered = ix + offset > 0;
            list = list.child(
                h_flex()
                    .id(("copy-move-dir", ix))
                    .h(px(32.))
                    .px(tokens::pad_ctrl())
                    .gap(tokens::gap_item())
                    .items_center()
                    .text_size(tokens::body())
                    .text_color(theme.foreground)
                    .when(bordered, |row| row.border_t_1().border_color(theme.border))
                    .when(is_current, |row| row.bg(theme.selection))
                    .when(!is_current, |row| row.hover(|row| row.bg(theme.list_hover)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.enter_copy_move_prefix(target.clone(), window, cx)
                        }),
                    )
                    .child(
                        Icon::new(IconName::Folder)
                            .size(tokens::text(14.))
                            .flex_shrink_0()
                            .text_color(crate::theme::file_folder_color(theme.mode)),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(is_current, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(tokens::caption())
                                .text_color(theme.muted_foreground)
                                .child("当前目录"),
                        )
                    }),
            );
        }

        let mask = overlay::sheet_mask(theme)
            .key_context("Renaming")
            .tab_group()
            .focus_trap("copy-move-sheet", &self.overlay_focus)
            .child(
                overlay::surface(theme)
                    .debug_selector(|| "copy-move-card".into())
                    .w_full()
                    .max_w(px(600.))
                    .h(px(520.))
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
                                    .child(title),
                            )
                            .child(
                                ui::icon_button(
                                    "close-copy-move-overlay",
                                    Icon::new(IconName::Close),
                                    "关闭",
                                )
                                .disabled(self.copy_move_busy)
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.close_copy_move_overlay(window, cx),
                                )),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .px(tokens::pad_sheet())
                            .pb(tokens::pad_ctrl())
                            .gap(tokens::gap_item())
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .items_center()
                                    .gap(tokens::gap_compact())
                                    .px(tokens::pad_ctrl())
                                    .py(tokens::pad_ctrl_sm())
                                    .rounded(tokens::radius())
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.sidebar)
                                    .text_size(tokens::label())
                                    .text_color(theme.muted_foreground)
                                    .child(
                                        ui::database_icon()
                                            .size(tokens::text(14.))
                                            .flex_shrink_0()
                                            .text_color(theme.muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(bucket_name),
                                    )
                                    .when(!prefix_display.is_empty(), |row| {
                                        row.child(div().flex_shrink_0().child("/")).child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(prefix_display.clone()),
                                        )
                                    }),
                            )
                            .child(gpui::Styled::h(
                                Input::new(&state.filter).small().prefix(
                                    Icon::new(IconName::Search)
                                        .size(tokens::text(14.))
                                        .text_color(theme.muted_foreground),
                                ),
                                px(28.),
                            ))
                            .children(validation_message.map(|message| {
                                h_flex()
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
                            .mx(px(20.))
                            .mb(px(12.))
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .rounded(tokens::radius())
                            .border_1()
                            .border_color(theme.border)
                            .overflow_hidden()
                            .child(list),
                    )
                    .child(
                        ui::modal_footer(theme)
                            .justify_between()
                            .gap(tokens::gap_group())
                            .child(
                                h_flex()
                                    .gap(tokens::gap_item())
                                    .items_center()
                                    .min_w_0()
                                    .text_size(tokens::label())
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{} 个对象", state.source_keys.len()))
                                    .child("·")
                                    .when(has_validation_error, |row| {
                                        row.child(
                                            div()
                                                .text_color(theme.danger)
                                                .child("请先修正目标目录，再执行"),
                                        )
                                    })
                                    .when(!has_validation_error, |row| {
                                        row.child("遇到同名文件：自动改名")
                                    }),
                            )
                            .child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap(tokens::gap_item())
                                    .children((!state.target_prefix.is_empty()).then(|| {
                                        Button::new("copy-move-go-up")
                                            .label("上一级")
                                            .outline()
                                            .with_size(Size::Small)
                                            .disabled(self.copy_move_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.go_up_copy_move_prefix(window, cx)
                                            }))
                                    }))
                                    .child(
                                        Button::new("cancel-copy-move")
                                            .label("取消")
                                            .outline()
                                            .with_size(Size::Small)
                                            .shadow(crate::theme::secondary_shadow(theme.mode))
                                            .disabled(self.copy_move_busy)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.close_copy_move_overlay(window, cx)
                                            })),
                                    )
                                    .child(
                                        Button::new("confirm-copy-move")
                                            .label(if self.copy_move_busy {
                                                "执行中…"
                                            } else {
                                                action
                                            })
                                            .primary()
                                            .loading(self.copy_move_busy)
                                            .with_size(Size::Small)
                                            .disabled(!can_confirm)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.commit_copy_move(window, cx)
                                            })),
                                    ),
                            ),
                    ),
            );
        overlay::fade_in("copy-move-overlay", mask).into_any_element()
    }
}

#[cfg(test)]
mod write_report_tests {
    use super::*;
    #[test]
    fn mixed_results_update_only_confirmed_paths_and_preserve_full_keys() {
        use AppServicesError::*;
        let mut report = WriteReport::default();
        for (dir, result) in [
            ("a", Ok(())),
            ("b", Err(SourceRetained("源保留".into()))),
            ("c", Err(DestinationUnknown("写入结果未知".into()))),
            ("d", Err(MoveUnknown("移动结果未知".into()))),
            ("e", Err(WriteRejected("禁止覆盖".into()))),
            ("f", Err(Rename("对象变化".into()))),
            ("g", Err(SourceUnknown("删除结果未知".into()))),
        ] {
            report.record(
                CopyMoveMode::Move,
                format!("{dir}/logo.png"),
                format!("dest/{dir}.png"),
                result,
            );
        }
        assert_eq!(report.removed, ["a/logo.png"]);
        assert_eq!(report.created, ["dest/a.png", "dest/b.png", "dest/g.png"]);
        assert_eq!(
            report.unconfirmed,
            ["dest/c.png", "d/logo.png", "dest/d.png", "g/logo.png"]
        );
        let message = report.message(CopyMoveMode::Move, 0);
        assert!(message.is_error);
        for part in [
            "已完成 1 项",
            "已复制，源保留 1 项",
            "未执行 1 项",
            "失败 1 项",
            "结果未知 3 项",
            "a/logo.png → dest/a.png",
            "c/logo.png → dest/c.png",
            "g/logo.png → dest/g.png",
        ] {
            assert!(message.text.contains(part), "{part}");
        }
    }
}

#[cfg(test)]
#[gpui::test]
fn advanced_search_move_keeps_planned_pairs_after_late_match(cx: &mut gpui::TestAppContext) {
    exercise_search_moves(cx, &[(true, false, 0), (false, false, 0), (false, true, 0)]);
}

#[cfg(test)]
#[gpui::test]
fn uncertain_moves_retire_stale_hits_and_preserve_confirmed_targets(cx: &mut gpui::TestAppContext) {
    exercise_search_moves(cx, &[(false, true, 2), (false, true, 1)]);
}

#[cfg(test)]
fn exercise_search_moves(cx: &mut gpui::TestAppContext, cases: &[(bool, bool, usize)]) {
    use super::{advanced_search::write_fixture::*, test_ui as harness};
    let (workspace, cx) = harness::setup(cx, 1.);
    for &(duplicate, accept, uncertain) in cases {
        let second = if duplicate {
            "beta/logo.png"
        } else {
            "beta/other.png"
        };
        let initial = ["alpha/logo.png", second, "dest/logo.png", "gamma/logo.png"];
        let cloud = SearchCloud::with_uncertain_moves(&initial, uncertain);
        let generation = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &initial[..2], cx);
                v.open_copy_move_overlay(CopyMoveMode::Move, w, cx);
                generation
            })
        });
        harness::draw(cx);
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.enter_copy_move_prefix("dest/".into(), w, cx);
            })
        });
        harness::draw(cx);
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                assert_eq!(v.copy_move_target_prefix(cx).unwrap(), "dest/");
                v.commit_copy_move(w, cx);
            })
        });
        harness::draw(cx);
        let lists = cloud.server.take_requests();
        assert!(lists.iter().all(|r| r.starts_with("GET /list?")));
        if duplicate {
            assert_eq!(lists.len(), 2);
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let msg = v.download_message.as_ref().unwrap();
                    assert!(msg.is_error && msg.text.contains("同一目标名称"));
                    assert!(v.pending_prompt.is_none());
                    v.close_copy_move_overlay(w, cx);
                })
            });
            assert_eq!(cloud.keys(), initial);
            continue;
        }
        assert_eq!(lists.len(), 4, "{lists:?}");
        assert!(
            lists[2].contains("prefix=dest%2Flogo") && lists[3].contains("prefix=dest%2Fother")
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                confirm_after_page(
                    v,
                    generation,
                    "alpha/logo.png\n→ dest/logo (1).png\n\nbeta/other.png\n→ dest/other.png",
                    accept,
                    w,
                    cx,
                );
            })
        });
        harness::draw(cx);
        let requests = cloud.server.take_requests();
        if !accept {
            assert!(requests.is_empty());
            assert_eq!(cloud.keys(), initial);
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    if v.copy_move.is_some() {
                        v.close_copy_move_overlay(w, cx);
                    }
                })
            });
            continue;
        }
        if uncertain == 2 {
            assert_eq!(requests.len(), 4, "{requests:?}");
        } else {
            assert_eq!(requests.len(), 5, "{requests:?}");
        }
        for (i, (source, target)) in [
            ("alpha/logo.png", "dest/logo (1).png"),
            ("beta/other.png", "dest/other.png"),
        ]
        .iter()
        .enumerate()
        {
            assert!(requests[2 * i].starts_with(&format!("GET /stat/{} ", entry_id(source))));
            assert!(requests[2 * i + 1].starts_with(&format!(
                "POST /move/{}/{}/force/false ",
                entry_id(source),
                entry_id(target)
            )));
        }
        if uncertain < 2 {
            assert!(
                requests[4].starts_with("GET /list?") && requests[4].contains("prefix=dest%2F")
            );
        }
        assert_eq!(
            cloud.keys(),
            [
                "dest/logo (1).png",
                "dest/logo.png",
                "dest/other.png",
                "gamma/logo.png"
            ]
        );
        if uncertain > 0 {
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let note = &v
                        .pending_prompt
                        .as_ref()
                        .unwrap()
                        .note
                        .as_ref()
                        .unwrap()
                        .text;
                    assert!(note.contains("结果未知"), "{note}");
                    assert!(!v.copy_move_busy);
                    assert_invalidated(v, generation);
                    replay_page(v, generation, &initial[..2], cx);
                    for key in ["alpha/logo.png", second, "dest/logo (1).png"] {
                        assert!(!object_key_exists(&v.entries, key));
                        assert!(!v.selected_object_keys.contains(key));
                    }
                    assert!(v.selected_object_key.is_none() && v.selection_anchor.is_none());
                    assert!(object_key_exists(&v.entries, "gamma/logo.png"));
                    assert_eq!(
                        object_key_exists(&v.entries, "dest/other.png"),
                        uncertain == 1
                    );
                    assert_eq!(v.entries.len(), 3 - uncertain);
                    v.cancel_prompt(w, cx);
                })
            });
            continue;
        }
        cx.update(|_, cx| {
            workspace.update(cx, |v, _| {
                assert!(!v.copy_move_busy && v.pending_prompt.is_none());
                assert_eq!(v.entries.len(), 3);
                for key in ["dest/logo (1).png", "dest/other.png", "gamma/logo.png"] {
                    assert!(object_key_exists(&v.entries, key));
                }
            })
        });
    }
}
