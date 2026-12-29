//! 复制到 / 移动到：目录浏览器、目标校验与逐项执行。

use super::*;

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
        .take(3)
        .map(|(key, error)| format!("{}：{}", display_name(key), error))
        .collect::<Vec<_>>()
        .join("；");
    format!(
        "{action}完成 {success} 个{rename_note}，失败 {} 个：{detail}",
        failures.len()
    )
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
        let source_keys = self.action_target_keys();
        if source_keys.is_empty() {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选中对象".into(),
            });
            cx.notify();
            return;
        }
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
                    this.commit_copy_move(cx);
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

    pub(super) fn commit_copy_move(&mut self, cx: &mut Context<Self>) {
        if self.copy_move_busy {
            return;
        }
        let Some(state) = &self.copy_move else {
            return;
        };
        if !can_commit_copy_move(self.copy_move_busy, &state.state, None) {
            return;
        }
        if let Some(message) = self.copy_move_validation_message(cx) {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: message,
            });
            cx.notify();
            return;
        }
        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let mode = state.mode;
        let region = self
            .buckets
            .iter()
            .find(|b| b.name == bucket)
            .and_then(|b| b.region.clone());
        let target_prefix = match self.copy_move_target_prefix(cx) {
            Ok(prefix) => prefix,
            Err(message) => {
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: message,
                });
                cx.notify();
                return;
            }
        };
        let targets = match copy_move_target_keys(&state.source_keys, &target_prefix) {
            Ok(targets) => targets,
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
        self.copy_move_busy = true;
        self.download_message = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // 移动到当前目录：目标 == 源，原位 no-op，不能按同名冲突改名
                    let (targets, self_moves) = skip_self_move_targets(mode, targets);
                    // 先查目标目录同名对象（查不到就 Fail Fast，绝不静默覆盖），
                    // 再解析自动改名，最后逐项执行。
                    let stems: std::collections::BTreeSet<String> = targets
                        .iter()
                        .map(|(_, target)| {
                            split_conflict_rename(display_name(target)).0.to_string()
                        })
                        .collect();
                    let existing = match collect_existing_target_keys(
                        &services,
                        &account_id,
                        &bucket,
                        region,
                        &target_prefix,
                        &stems,
                    ) {
                        Ok(existing) => existing,
                        Err(error) => {
                            return Err(format!("检查目标目录同名对象失败：{error}"));
                        }
                    };
                    let (targets, renamed) = resolve_copy_move_name_conflicts(targets, &existing);
                    let mut success = self_moves;
                    let mut failures = Vec::new();
                    for (source, target) in targets {
                        let result = match mode {
                            CopyMoveMode::Copy => {
                                services.copy_object(&account_id, &bucket, &source, &target)
                            }
                            CopyMoveMode::Move => {
                                services.move_object(&account_id, &bucket, &source, &target)
                            }
                        };
                        match result {
                            Ok(()) => success += 1,
                            Err(error) => failures.push((source, error.to_string())),
                        }
                    }
                    Ok((success, renamed, failures))
                })
                .await;
            this.update(cx, |this, cx| {
                this.copy_move_busy = false;
                this.copy_move = None;
                let (is_error, text) = match result {
                    Ok((success, renamed, failures)) => (
                        !failures.is_empty(),
                        copy_move_summary(mode, success, renamed, &failures),
                    ),
                    Err(message) => (true, message),
                };
                // reload_objects 会清空 download_message，必须先重载再写结果，
                // 否则逐项失败 / 自动改名的汇总会被立刻抹掉。
                this.reload_objects(cx);
                this.download_message = Some(DownloadMessage { is_error, text });
                cx.notify();
            })
            .ok();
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
                    .w_full()
                    .max_w(px(600.))
                    .h_full()
                    .max_h(px(520.))
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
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
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.commit_copy_move(cx)
                                            })),
                                    ),
                            ),
                    ),
            );
        overlay::fade_in("copy-move-overlay", mask).into_any_element()
    }
}
