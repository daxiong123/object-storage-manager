mod filters;

use std::collections::{HashSet, VecDeque};

use super::*;
use filters::{Conditions, Draft, Match, NameMatch, Scope};
use object_storage_transfer::{TextSaveResult, UploadAccount, UploadedObject};

/// 按错误文案定位触发校验失败的字段下标（多字段范围冲突时返回关联两项）。
fn invalid_search_fields(error: &str) -> Vec<usize> {
    if error.contains("最小大小不能大于最大大小") {
        return vec![3, 4];
    }
    if error.contains("开始日期不能晚于结束日期") {
        return vec![5, 6];
    }
    if error.contains("路径前缀") {
        return vec![0];
    }
    if error.contains("文件名") {
        return vec![1];
    }
    if error.contains("扩展名") {
        return vec![2];
    }
    if error.contains("最小大小") {
        return vec![3];
    }
    if error.contains("最大大小") {
        return vec![4];
    }
    if error.contains("开始日期") {
        return vec![5];
    }
    if error.contains("结束日期") {
        return vec![6];
    }
    Vec::new()
}

type SearchControl = (
    &'static str,
    fn(&mut WorkspaceView, &mut Context<WorkspaceView>),
);

const CHECK_LIMIT: usize = 5_000;
const PAGE_LIMIT: usize = 50;
const FIELDS: [(&str, &str); 7] = [
    ("路径前缀", "相对于搜索范围"),
    ("文件名", "文件名或片段"),
    ("扩展名", "例如 png, jpg 或 无扩展名"),
    ("最小大小", "不限"),
    ("最大大小", "不限"),
    ("修改日期从", "YYYY-MM-DD"),
    ("修改日期至", "YYYY-MM-DD"),
];

pub(super) struct SearchForm {
    inputs: [Entity<InputState>; FIELDS.len()],
    scope: Scope,
    name_mode: NameMatch,
    case_sensitive: bool,
    unit: usize,
    error: Option<String>,
    previous_focus: Option<FocusHandle>,
}

struct BeforeSearch {
    entries: Vec<ListingEntry>,
    marker: Option<String>,
    selected: indexmap::IndexSet<String>,
    primary: Option<String>,
    anchor: Option<usize>,
    scroll: UniformListScrollHandle,
    needs_reload: bool,
}

pub(super) struct AdvancedSearch {
    account: Account,
    bucket: Bucket,
    conditions: Conditions,
    before: BeforeSearch,
    pending: VecDeque<ListingEntry>,
    marker: Option<String>,
    known_markers: HashSet<String>,
    seen: HashSet<String>,
    // 不同对象的回查可以同时进行，同键只接受最后一次写入对应的结果。
    rechecking: HashMap<String, u64>,
    deferred_removal: Option<String>,
    reached_end: bool,
    checked: usize,
    unknown: usize,
    round_checked: usize,
    round_pages: usize,
    generation: u64,
    state: SearchState,
}

#[derive(PartialEq, Eq)]
enum SearchState {
    Scanning,
    Limited,
    Stopped,
    Failed(String),
    Invalidated,
    Complete,
}

impl AdvancedSearch {
    pub(super) fn empty_message(&self) -> (&'static str, &'static str) {
        match self.state {
            SearchState::Scanning => ("正在搜索", "结果会随搜索进度显示"),
            SearchState::Limited => ("本轮搜索已达上限", "继续搜索，或缩小搜索范围"),
            SearchState::Stopped => ("搜索已停止", "继续搜索以查看剩余结果"),
            SearchState::Failed(_) => ("搜索未完成", "重试失败的页面以继续搜索"),
            SearchState::Invalidated => ("结果可能已变化", "请重新搜索以核对最新结果"),
            SearchState::Complete if self.unknown > 0 => (
                "部分文件无法判断",
                "这些文件缺少修改时间，可调整时间条件后重新搜索",
            ),
            SearchState::Complete => ("所选范围内没有匹配文件", "试试其他条件，或清除搜索返回目录"),
        }
    }

    fn consume_page(&mut self, entries: &mut Vec<ListingEntry>) {
        while self.round_checked < CHECK_LIMIT
            && let Some(entry) = self.pending.pop_front()
        {
            let ListingEntry::Object(object) = entry else {
                continue;
            };
            if is_directory_object(&object.key) || !self.seen.insert(object.key.clone()) {
                continue;
            }
            self.checked += 1;
            self.round_checked += 1;
            match self.conditions.matches(&object) {
                Match::Yes => entries.push(ListingEntry::Object(object)),
                Match::Unknown => self.unknown += 1,
                Match::No => {}
            }
        }
    }
}

impl WorkspaceView {
    pub(super) fn search_result_path<'a>(&self, key: &'a str) -> Option<&'a str> {
        let search = self.advanced_search.as_ref()?;
        if search.conditions.scope == Scope::Bucket {
            return Some(key);
        }
        let directory = self.current_prefix.as_deref().unwrap_or_default();
        Some(key.strip_prefix(directory).unwrap_or(key))
    }

    pub(super) fn advanced_search_overlay_open(&self) -> bool {
        self.search_form.is_some()
    }

    pub(super) fn open_advanced_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_bucket.is_none() || self.any_overlay_open() || self.renaming.is_some() {
            return;
        }
        let inputs = std::array::from_fn(|i| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(FIELDS[i].1));
            cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if !this
                    .search_form
                    .as_ref()
                    .is_some_and(|form| form.inputs.contains(input))
                {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. }
                        if !super::input_is_ime_composing(input, window, cx) =>
                    {
                        this.submit_advanced_search(window, cx);
                    }
                    InputEvent::Change => {
                        if let Some(form) = this.search_form.as_mut() {
                            form.error = None;
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            input
        });
        if let Some(prefix) = self.search_prefix.as_deref() {
            let directory = self.current_prefix.as_deref().unwrap_or_default();
            let (scope, prefix) = match prefix.strip_prefix(directory) {
                Some(prefix) if !prefix.contains('/') => (Scope::Current, prefix),
                Some(prefix) => (Scope::Recursive, prefix),
                None => (Scope::Bucket, prefix),
            };
            inputs[0].update(cx, |input, cx| input.set_value(prefix, window, cx));
            self.search_form = Some(SearchForm {
                inputs,
                scope,
                name_mode: NameMatch::Contains,
                case_sensitive: false,
                unit: 0,
                error: None,
                previous_focus: window.focused(cx),
            });
        } else {
            self.search_form = Some(SearchForm {
                inputs,
                scope: Scope::Current,
                name_mode: NameMatch::Contains,
                case_sensitive: false,
                unit: 0,
                error: None,
                previous_focus: window.focused(cx),
            });
        }
        if let Some(form) = self.search_form.as_ref() {
            form.inputs[1].update(cx, |state, cx| state.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn close_advanced_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.search_form.take() {
            if let Some(focus) = form.previous_focus {
                window.focus(&focus, cx);
            } else {
                self.restore_workspace_focus(window, cx);
            }
            cx.notify();
        }
    }

    fn clear_search_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.search_form.as_mut() {
            form.scope = Scope::Current;
            form.name_mode = NameMatch::Contains;
            form.case_sensitive = false;
            form.unit = 0;
            form.error = None;
            for input in &form.inputs {
                input.update(cx, |value, cx| value.set_value("", window, cx));
            }
            cx.notify();
        }
    }

    fn submit_advanced_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.search_form else {
            return;
        };
        let values = form.inputs.each_ref().map(|input| input.read(cx).value());
        let draft = Draft {
            scope: form.scope,
            directory: self.current_prefix.as_deref(),
            prefix: &values[0],
            name: &values[1],
            name_mode: form.name_mode,
            case_sensitive: form.case_sensitive,
            extensions: &values[2],
            min_bytes: &values[3],
            max_bytes: &values[4],
            size_unit: 1024_u64.pow(form.unit as u32),
            from: &values[5],
            through: &values[6],
        };
        let conditions = match draft.validate() {
            Ok(conditions) => conditions,
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        let Some((account, bucket)) = self.current_browse_target() else {
            return;
        };
        let before = if let Some(previous) = self.advanced_search.take() {
            previous.before
        } else {
            BeforeSearch {
                entries: std::mem::take(&mut self.entries),
                marker: self.next_marker.take(),
                selected: self.selected_object_keys.clone(),
                primary: self.selected_object_key.clone(),
                anchor: self.selection_anchor,
                scroll: self.object_list_scroll.clone(),
                needs_reload: self.objects_state != AsyncState::Idle
                    || self.search_prefix.is_some()
                    || self.loading_more,
            }
        };
        self.close_advanced_search(window, cx);
        self.restore_workspace_focus(window, cx);
        self.search_input = None;
        self.search_prefix = None;
        self.entries.clear();
        self.objects_state = AsyncState::Idle;
        self.loading_more = false;
        self.next_marker = None;
        self.object_list_scroll = UniformListScrollHandle::new();
        self.clear_object_selection();
        self.upload_sync.reset();
        self.object_gen += 1;
        self.browse_generation += 1;
        self.advanced_search = Some(AdvancedSearch {
            account,
            bucket,
            conditions,
            before,
            pending: VecDeque::new(),
            marker: None,
            known_markers: HashSet::new(),
            seen: HashSet::new(),
            rechecking: HashMap::new(),
            deferred_removal: None,
            reached_end: false,
            checked: 0,
            unknown: 0,
            round_checked: 0,
            round_pages: 0,
            generation: self.browse_generation,
            state: SearchState::Scanning,
        });
        eprintln!("[objects] event=search_started");
        self.scan_advanced_search(cx);
    }

    pub(super) fn exit_advanced_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = self.advanced_search.take() {
            self.object_gen += 1;
            if search.before.needs_reload {
                let selection = (
                    search.before.selected,
                    search.before.primary,
                    search.before.scroll,
                );
                self.reload_objects(cx);
                self.search_restore_selection = Some(selection);
            } else {
                self.clear_object_selection();
                self.entries = search.before.entries;
                self.next_marker = search.before.marker;
                self.selected_object_keys = search.before.selected;
                self.selected_object_key = search.before.primary;
                self.selection_anchor = search.before.anchor;
                self.object_list_scroll = search.before.scroll;
                cx.notify();
            }
        }
    }

    fn stop_advanced_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.advanced_search
            && search.state == SearchState::Scanning
        {
            self.browse_generation += 1;
            search.generation = self.browse_generation;
            search.state = SearchState::Stopped;
            cx.notify();
        }
    }

    fn continue_advanced_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.advanced_search
            && matches!(
                search.state,
                SearchState::Stopped | SearchState::Limited | SearchState::Failed(_)
            )
        {
            search.round_checked = 0;
            search.round_pages = 0;
            search.state = SearchState::Scanning;
            self.scan_advanced_search(cx);
        }
    }

    pub(super) fn restart_advanced_search(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.advanced_search {
            self.browse_generation += 1;
            search.generation = self.browse_generation;
            search.pending.clear();
            search.marker = None;
            search.known_markers.clear();
            search.seen.clear();
            search.rechecking.clear();
            search.deferred_removal = None;
            search.reached_end = false;
            search.checked = 0;
            search.unknown = 0;
            search.round_checked = 0;
            search.round_pages = 0;
            search.state = SearchState::Scanning;
            self.entries.clear();
            self.clear_object_selection();
            self.scan_advanced_search(cx);
        }
    }

    fn scan_advanced_search(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.advanced_search else {
            return;
        };
        if search.state != SearchState::Scanning {
            return;
        }
        search.consume_page(&mut self.entries);
        if search.reached_end && search.pending.is_empty() {
            search.state = SearchState::Complete;
            eprintln!(
                "[objects] event=search_finished checked={} matches={} unknown={}",
                search.checked,
                self.entries.len(),
                search.unknown
            );
            cx.notify();
            return;
        }
        if search.round_checked >= CHECK_LIMIT || search.round_pages >= PAGE_LIMIT {
            search.state = SearchState::Limited;
            eprintln!(
                "[objects] event=search_limit checked={} matches={}",
                search.checked,
                self.entries.len()
            );
            cx.notify();
            return;
        }
        let account = search.account.clone();
        let request = ListObjectsRequest {
            bucket: search.bucket.name.clone(),
            prefix: search.conditions.prefix.clone(),
            delimiter: (search.conditions.scope == Scope::Current).then(|| "/".into()),
            marker: search.marker.clone(),
            limit: 1000,
            region: search.bucket.region.clone(),
        };
        let generation = search.generation;
        let services = self.services.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { services.list_objects_for_account(&account, request) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.apply_search_page(generation, page.map_err(|e| e.to_string()), cx);
            });
        })
        .detach();
    }

    fn apply_search_page(
        &mut self,
        generation: u64,
        page: Result<object_storage_domain::ObjectPage, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = &mut self.advanced_search else {
            return;
        };
        if search.generation != generation || search.state != SearchState::Scanning {
            return;
        }
        match page {
            Ok(page) => {
                let next = page.next_marker.filter(|marker| !marker.is_empty());
                if let Some(marker) = &next
                    && !search.known_markers.insert(marker.clone())
                {
                    search.state = SearchState::Invalidated;
                    self.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: "服务商返回重复分页标记，已停止搜索".into(),
                    });
                    cx.notify();
                    return;
                }
                search.round_pages += 1;
                search.reached_end = next.is_none();
                search.marker = next;
                search.pending = page.entries.into();
                self.scan_advanced_search(cx);
            }
            Err(error) => {
                search.state = SearchState::Failed(format!("搜索未查完：{error}"));
                eprintln!(
                    "[objects] event=search_page_failed checked={}",
                    search.checked
                );
                cx.notify();
            }
        }
    }

    pub(super) fn observe_search_writes(
        &mut self,
        uploads: &[UploadedObject],
        saves: &[TextSaveResult],
        cx: &mut Context<Self>,
    ) {
        if uploads.is_empty() && saves.is_empty() {
            return;
        }
        let (Some(search), Some((account, bucket))) =
            (&self.advanced_search, self.current_browse_target())
        else {
            return;
        };
        if !remote_navigation::same_account_identity(&account, &search.account)
            || bucket != search.bucket
        {
            return;
        }
        let owner = UploadAccount::from(&account);
        let belongs = |account: &UploadAccount, name: &str, region: &Option<String>| {
            account == &owner
                && name == bucket.name
                && !matches!((region, &bucket.region), (Some(a), Some(b)) if a != b)
        };
        let mut keys = uploads
            .iter()
            .filter(|event| belongs(&event.account, &event.bucket, &event.region))
            .map(|event| event.key.clone())
            .collect::<Vec<_>>();
        for save in saves {
            if save.task.state == TransferState::Completed
                && let TransferKind::Upload { bucket, key, .. } = &save.task.kind
                && belongs(&save.account, bucket, &save.region)
            {
                keys.push(key.clone());
            }
        }
        self.advanced_targets_changed(Vec::new(), keys, cx);
    }

    pub(super) fn advanced_targets_changed(
        &mut self,
        stale: Vec<String>,
        added: Vec<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(search) = &mut self.advanced_search else {
            return false;
        };
        let relevant = |key: &str| {
            key.strip_prefix(search.conditions.prefix.as_deref().unwrap_or_default())
                .is_some_and(|rest| {
                    search.conditions.scope != Scope::Current || !rest.contains('/')
                })
        };
        let stale = stale
            .into_iter()
            .filter(|key| relevant(key))
            .collect::<HashSet<_>>();
        let added = added
            .into_iter()
            .filter(|key| relevant(key))
            .collect::<HashSet<_>>();
        if stale.is_empty() && added.is_empty() {
            return true;
        }
        let owner = UploadAccount::from(&search.account);
        let bucket = search.bucket.clone();
        let services = self.services.clone();
        self.browse_generation += 1;
        let generation = self.browse_generation;
        search.generation = generation;
        for key in &stale {
            search.rechecking.remove(key);
        }
        for key in &added {
            search.rechecking.insert(key.clone(), generation);
        }
        self.update_advanced_results(stale, Vec::new(), cx);
        if added.is_empty() {
            return true;
        }
        cx.spawn(async move |this, cx| {
            let requested = added.clone();
            let (found, failed) = cx
                .background_executor()
                .spawn(async move {
                    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
                    for key in added {
                        let parent = directory_of_prefix(Some(&key)).map(str::to_owned);
                        groups.entry(parent).or_default().push(key);
                    }
                    let mut found = Vec::new();
                    let mut failed = HashSet::new();
                    for (parent, keys) in groups {
                        let query = ListObjectsRequest {
                            prefix: parent,
                            delimiter: Some("/".into()),
                            region: bucket.region.clone(),
                            ..ListObjectsRequest::new(&bucket.name)
                        };
                        let result = services.list_uploaded_objects(&owner, query, keys);
                        found.extend(result.objects);
                        if let Some((missing, _)) = result.failure {
                            failed.extend(missing);
                        }
                    }
                    (found, failed)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let Some(search) = &mut view.advanced_search else {
                    return;
                };
                let mut current = requested;
                current.retain(|key| {
                    if search.rechecking.get(key) != Some(&generation) {
                        return false;
                    }
                    search.rechecking.remove(key);
                    true
                });
                if current.is_empty() {
                    return;
                }
                let matched = found
                    .into_iter()
                    .filter(|object| {
                        current.contains(&object.key)
                            && search.conditions.matches(object) == Match::Yes
                    })
                    .collect::<Vec<_>>();
                for object in &matched {
                    current.remove(&object.key);
                }
                let failed = !failed.is_disjoint(&current);
                view.update_advanced_results(current, matched, cx);
                if failed {
                    view.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: "未能确认所有新对象是否匹配，请重新搜索".into(),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    pub(super) fn invalidate_advanced_search(&mut self, cx: &mut Context<Self>) {
        self.browse_generation += 1;
        if let Some(search) = &mut self.advanced_search {
            search.generation = self.browse_generation;
            search.rechecking.clear();
        }
        self.update_advanced_results(HashSet::new(), Vec::new(), cx);
    }

    pub(super) fn finish_search_preview(&mut self, cx: &mut Context<Self>) {
        if let Some(search) = &mut self.advanced_search
            && let Some(key) = search.deferred_removal.take()
        {
            self.update_advanced_results(HashSet::from([key]), Vec::new(), cx);
        }
    }

    /// 写入后保留未受影响的行，旧请求和游标失效。
    fn update_advanced_results(
        &mut self,
        mut stale: HashSet<String>,
        added: Vec<CloudObject>,
        cx: &mut Context<Self>,
    ) {
        let Some(search) = &mut self.advanced_search else {
            return;
        };
        // 编辑器依赖当前行。已不匹配时等到用户离开预览再移除，避免丢掉后续输入。
        if let Some(key) = &search.deferred_removal
            && added.iter().any(|object| &object.key == key)
        {
            search.deferred_removal = None;
        }
        if self.preview_overlay_open
            && let Some(key) = &self.selected_object_key
            && stale.remove(key)
        {
            search.deferred_removal = Some(key.clone());
        }
        search.before.needs_reload = true;
        search.state = SearchState::Invalidated;
        search.pending.clear();
        search.marker = None;
        self.entries
            .retain(|entry| object_key(entry).is_none_or(|key| !stale.contains(key)));
        self.selected_object_keys.retain(|key| !stale.contains(key));
        if self
            .selected_object_key
            .as_ref()
            .is_some_and(|key| stale.contains(key))
        {
            self.selected_object_key = self.selected_object_keys.last().cloned();
        }
        self.selection_anchor = self
            .selected_object_key
            .as_deref()
            .and_then(|key| object_selection_ix(&self.entries, key));
        let new = added.into_iter().map(ListingEntry::Object).collect();
        append_object_page(&mut self.entries, new);
        cx.notify();
    }

    pub(super) fn render_advanced_search_status(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(search) = &self.advanced_search else {
            return div().into_any_element();
        };
        let status = match &search.state {
            SearchState::Scanning => "正在搜索，结果不完整".to_owned(),
            SearchState::Limited => "达到本轮上限，尚未查完".to_owned(),
            SearchState::Stopped => "搜索已停止，结果不完整".to_owned(),
            SearchState::Failed(message) => message.clone(),
            SearchState::Invalidated => "结果可能已变化，请重新搜索".to_owned(),
            SearchState::Complete if self.entries.is_empty() && search.unknown == 0 => {
                search.empty_message().0.to_owned()
            }
            SearchState::Complete => "已查完".to_owned(),
        };
        let control: Option<SearchControl> = match search.state {
            SearchState::Scanning => Some(("停止", Self::stop_advanced_search)),
            SearchState::Limited | SearchState::Stopped => {
                Some(("继续搜索", Self::continue_advanced_search))
            }
            SearchState::Failed(_) => Some(("重试该页", Self::continue_advanced_search)),
            SearchState::Invalidated => Some(("重新搜索", Self::restart_advanced_search)),
            SearchState::Complete => None,
        };
        let c = crate::theme::app_colors(theme.mode);
        let status_color = match &search.state {
            SearchState::Scanning => c.accent,
            SearchState::Limited | SearchState::Stopped | SearchState::Invalidated => c.warning,
            SearchState::Failed(_) => c.danger,
            SearchState::Complete => c.success,
        };
        let progress_text = format!(
            "{status} · 已检查 {} 项 · 匹配 {} 项{}",
            search.checked,
            self.entries.len(),
            if search.unknown > 0 {
                format!(" · {} 项缺少修改时间，无法判断", search.unknown)
            } else {
                String::new()
            }
        );
        h_flex()
            .id("advanced-search-status")
            .flex_wrap()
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
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(tokens::gap_micro())
                    .child(format!(
                        "{} · {}",
                        search.bucket.name,
                        search.conditions.summary()
                    ))
                    .child(
                        div()
                            .id("advanced-search-progress")
                            .debug_selector(|| "search-progress".into())
                            .role(gpui::Role::Status)
                            .child(ui::status_dot_label(theme, status_color, progress_text)),
                    ),
            )
            .child(
                h_flex()
                    .gap(tokens::gap_compact())
                    .when_some(control, |row, (label, handler)| {
                        row.child(
                            ui::btn_secondary(cx, "advanced-search-step", label)
                                .on_click(cx.listener(move |this, _, _, cx| handler(this, cx))),
                        )
                    })
                    .child(
                        ui::btn_ghost(cx, "advanced-search-clear", "清除搜索").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.exit_advanced_search(cx);
                                this.restore_workspace_focus(window, cx);
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_advanced_search_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(form) = &self.search_form else {
            return div().into_any_element();
        };
        let scope = [
            (Scope::Current, "当前层"),
            (Scope::Recursive, "含子目录"),
            (Scope::Bucket, "整个空间"),
        ];
        let modes = [
            (NameMatch::Contains, "包含"),
            (NameMatch::Equals, "等于"),
            (NameMatch::StartsWith, "开头是"),
            (NameMatch::Wildcard, "通配符"),
        ];
        let units = ["B", "KiB", "MiB", "GiB"];
        let invalid_fields = form
            .error
            .as_deref()
            .map(invalid_search_fields)
            .unwrap_or_default();
        let error_anchor = invalid_fields.last().copied();
        let label_width = tokens::layout(108.);
        let close = ui::icon_button("advanced-search-close", Icon::new(IconName::Close), "取消")
            .on_click(cx.listener(|this, _, window, cx| this.close_advanced_search(window, cx)));
        let mut content =
            v_flex()
                .id("advanced-search-fields")
                .debug_selector(|| "search-scroll".into())
                .min_h_0()
                .overflow_y_scroll()
                .px(tokens::pad_sheet())
                .pt(tokens::pad_menu())
                .pb(tokens::pad_sheet())
                .gap(tokens::gap_group())
                .child(
                    h_flex()
                        .w_full()
                        .gap(tokens::gap_item())
                        .items_center()
                        .child(
                            div()
                                .w(label_width)
                                .flex_shrink_0()
                                .child(ui::field_label(theme, "搜索范围")),
                        )
                        .child(ui::segmented_group(theme).children(
                            scope.into_iter().enumerate().map(|(i, (value, label))| {
                                ui::segmented_item(
                                    cx,
                                    theme,
                                    ("scope", i),
                                    label,
                                    value == form.scope,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(form) = this.search_form.as_mut() {
                                            form.scope = value;
                                            form.error = None;
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                        )),
                )
                .when(form.scope == Scope::Bucket, |el| {
                    el.child(
                        div()
                            .pl(label_width + tokens::gap_item())
                            .child(ui::field_hint(
                                theme,
                                "将递归列举整个空间。服务商可能按请求收费。",
                            )),
                    )
                });
        for (i, ((label, _), input)) in FIELDS.iter().zip(&form.inputs).enumerate() {
            let is_invalid = invalid_fields.contains(&i);
            let mut field_block = v_flex()
                .w_full()
                .min_w_0()
                .gap(tokens::gap_compact())
                .child(
                    h_flex()
                        .w_full()
                        .gap(tokens::gap_item())
                        .items_center()
                        .child(
                            div()
                                .w(label_width)
                                .flex_shrink_0()
                                .child(ui::field_label(theme, *label)),
                        )
                        .child(
                            div().flex_1().min_w_0().child(
                                ui::invalid_input_frame(
                                    theme,
                                    is_invalid,
                                    gpui::Styled::h(
                                        Input::new(input).small().aria_label(*label),
                                        px(28.),
                                    ),
                                )
                                .debug_selector(move || format!("search-input-{i}")),
                            ),
                        ),
                );
            if error_anchor == Some(i)
                && let Some(err) = &form.error
            {
                field_block = field_block.child(
                    div().pl(label_width + tokens::gap_item()).child(
                        ui::field_error(theme, err.clone())
                            .debug_selector(|| "search-field-error".into()),
                    ),
                );
            }
            content = content.child(field_block);
            if i == 1 {
                content = content.child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap(tokens::gap_item())
                        .pl(label_width + tokens::gap_item())
                        .child(ui::segmented_group(theme).children(
                            modes.into_iter().enumerate().map(|(ix, (value, label))| {
                                ui::segmented_item(
                                    cx,
                                    theme,
                                    ("name-mode", ix),
                                    label,
                                    form.name_mode == value,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(form) = this.search_form.as_mut() {
                                            form.name_mode = value;
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                        ))
                        .child(
                            Checkbox::new("search-case")
                                .label("区分大小写")
                                .checked(form.case_sensitive)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(form) = this.search_form.as_mut() {
                                        form.case_sensitive = *checked;
                                    }
                                    cx.notify();
                                })),
                        ),
                );
            }
            if i == 4 {
                content = content.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(tokens::gap_item())
                        .child(
                            div()
                                .w(label_width)
                                .flex_shrink_0()
                                .child(ui::field_label(theme, "大小单位")),
                        )
                        .child(ui::segmented_group(theme).children(
                            units.into_iter().enumerate().map(|(ix, label)| {
                                ui::segmented_item(
                                    cx,
                                    theme,
                                    ("size-unit", ix),
                                    label,
                                    form.unit == ix,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(form) = this.search_form.as_mut() {
                                            form.unit = ix;
                                            form.error = None;
                                        }
                                        cx.notify();
                                    },
                                ))
                            }),
                        )),
                );
            }
        }
        if error_anchor.is_none()
            && let Some(err) = &form.error
        {
            content = content.child(ui::field_error(theme, err.clone()));
        }
        let empty = form
            .inputs
            .iter()
            .all(|input| input.read(cx).value().is_empty());
        overlay::fade_in(
            "advanced-search-overlay",
            overlay::sheet_mask(theme)
                .occlude()
                .key_context("Overlay")
                .track_focus(&self.overlay_focus)
                .tab_group()
                .focus_trap("advanced-search-trap", &self.overlay_focus)
                .on_action(cx.listener(|this, _: &UnifiedDismiss, window, cx| {
                    this.close_advanced_search(window, cx)
                }))
                .child(
                    overlay::surface(theme)
                        .debug_selector(|| "advanced-search-sheet".into())
                        .w_full()
                        .max_w(px(580.))
                        .overflow_hidden()
                        .child(ui::modal_header(theme, "高级搜索", close))
                        .child(content)
                        .child(
                            ui::modal_footer(theme)
                                .flex_shrink_0()
                                .justify_between()
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(tokens::gap_item())
                                        .child(
                                            ui::btn_ghost(cx, "advanced-reset", "重置").on_click(
                                                cx.listener(|this, _, window, cx| {
                                                    this.clear_search_form(window, cx)
                                                }),
                                            ),
                                        )
                                        .when(empty && form.error.is_none(), |row| {
                                            row.child(
                                                ui::field_hint(theme, "填写至少一个条件").map(
                                                    |el| {
                                                        #[cfg(test)]
                                                        let el = super::test_ui::observe(
                                                            el,
                                                            "填写至少一个条件",
                                                        );
                                                        el
                                                    },
                                                ),
                                            )
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(tokens::gap_item())
                                        .child(
                                            ui::btn_secondary(cx, "advanced-cancel", "取消")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_advanced_search(window, cx)
                                                })),
                                        )
                                        .child(
                                            ui::btn_primary(cx, "advanced-submit", "搜索")
                                                .debug_selector(|| "advanced-search-submit".into())
                                                .disabled(empty)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.submit_advanced_search(window, cx)
                                                })),
                                        ),
                                ),
                        ),
                ),
        )
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn minimum_window_preserves_search_controls_and_ime_escape_order(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::EntityInputHandler as _;

        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let service = Arc::new(AppServices::open_at(":memory:").unwrap());
        let mut workspace = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| WorkspaceView::for_test(service, cx));
            workspace = Some(view.clone());
            gpui_component::Root::new(view, window, cx)
        });
        let view = workspace.unwrap();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.simulate_resize(gpui::size(px(720.), px(520.)));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.settings.ui_font_scale = 1.4;
                crate::theme::apply_settings(&view.settings, Some(window), cx);
                view.selected_bucket = Some("isolated".into());
                view.search_prefix = Some("kept-prefix".into());
                view.open_advanced_search(window, cx);
                let form = view.search_form.as_ref().unwrap();
                assert_eq!(form.inputs[0].read(cx).value().as_ref(), "kept-prefix");
                form.inputs[1].update(cx, |input, cx| {
                    input.replace_and_mark_text_in_range(None, "zhong", None, window, cx);
                });
            });
            _ = window.draw(cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            let view = view.read(cx);
            assert!(view.search_form.is_some(), "输入法候选回车不能提交");
            assert!(view.advanced_search.is_none());
            assert_eq!(view.search_prefix.as_deref(), Some("kept-prefix"));
            let field = view.search_form.as_ref().unwrap().inputs[1].clone();
            field.update(cx, |input, cx| {
                input.unmark_text(window, cx);
            });
            _ = window.draw(cx);
        });
        let submit = cx.debug_bounds("advanced-search-submit").unwrap();
        let sheet = cx.debug_bounds("advanced-search-sheet").unwrap();
        assert!(submit.right() <= sheet.right() && submit.bottom() <= sheet.bottom());
        assert!(sheet.right() <= px(720.) && sheet.bottom() <= px(520.));
        use crate::workspace::test_ui as harness;
        let footer = |cx: &mut gpui::VisualTestContext| {
            ["advanced-reset", "advanced-cancel", "advanced-submit"].map(|id| {
                let ctl = harness::control(cx, id);
                assert!(ctl.visible());
                let b = ctl.bounds();
                assert!(
                    b.top() >= harness::bounds(cx, "search-scroll").bottom()
                        && b.bottom() <= px(520.)
                        && b.left() >= px(0.)
                        && b.right() <= px(720.)
                );
                b
            })
        };
        let fixed = footer(cx);
        let first = harness::bounds(cx, "search-input-0");
        harness::scroll(cx, "search-scroll", -1800.);
        assert!(harness::bounds(cx, "search-input-0").top() < first.top());
        assert_eq!(footer(cx), fixed);
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |view, _| {
            assert!(view.search_form.is_none());
            assert_eq!(view.search_prefix.as_deref(), Some("kept-prefix"));
        });
        cx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.restore_workspace_focus(w, cx);
                v.open_advanced_search(w, cx);
            })
        });
        harness::draw(cx);
        harness::press(cx, "advanced-cancel");
        cx.update(|w, cx| {
            view.update(cx, |v, _| {
                assert!(v.search_form.is_none() && v.focus_handle.is_focused(w))
            })
        });
    }

    #[test]
    fn checking_budget_mid_page_resumes_at_the_first_unexamined_object() {
        let conditions = Draft {
            scope: Scope::Bucket,
            directory: None,
            prefix: "",
            name: "target",
            name_mode: NameMatch::Contains,
            case_sensitive: false,
            extensions: "",
            min_bytes: "",
            max_bytes: "",
            size_unit: 1,
            from: "",
            through: "",
        }
        .validate()
        .unwrap();
        let mut search = AdvancedSearch {
            account: Account {
                id: "isolated".into(),
                name: "测试".into(),
                provider: ProviderKind::Qiniu,
                access_key: "offline".into(),
                created_at_millis: 1,
            },
            bucket: Bucket {
                name: "assets".into(),
                kind: ProviderKind::Qiniu,
                region: None,
            },
            before: BeforeSearch {
                entries: Vec::new(),
                marker: None,
                selected: Default::default(),
                primary: None,
                anchor: None,
                scroll: UniformListScrollHandle::new(),
                needs_reload: false,
            },
            conditions,
            pending: (0..100)
                .map(|i| {
                    ListingEntry::Object(CloudObject {
                        key: if i == 99 {
                            "target.png".into()
                        } else {
                            format!("file-{i}")
                        },
                        size: 1,
                        mime_type: None,
                        etag: None,
                        put_time_millis: 1,
                    })
                })
                .collect(),
            marker: None,
            known_markers: HashSet::new(),
            seen: HashSet::new(),
            rechecking: HashMap::new(),
            deferred_removal: None,
            reached_end: true,
            checked: 4950,
            unknown: 0,
            round_checked: 4950,
            round_pages: 50,
            generation: 1,
            state: SearchState::Scanning,
        };
        let mut entries = Vec::new();
        search.consume_page(&mut entries);
        assert!(entries.is_empty());
        assert_eq!(search.checked, 5000);
        assert_eq!(search.pending.len(), 50);
        search.round_checked = 0;
        search.round_pages = 0;
        search.consume_page(&mut entries);
        assert_eq!(search.checked, 5050);
        assert!(search.pending.is_empty());
        assert_eq!(object_key(&entries[0]), Some("target.png"));
    }
}

#[cfg(test)]
pub(super) mod write_fixture {
    use super::*;
    use crate::workspace::test_ui as harness;
    use base64::{Engine, prelude::BASE64_URL_SAFE};
    use object_storage_domain::ObjectPage;
    use serde_json::json;
    use std::sync::Mutex;

    pub(in crate::workspace) struct SearchCloud {
        pub server: harness::Loopback,
        objects: Arc<Mutex<HashSet<String>>>,
    }
    impl SearchCloud {
        pub(in crate::workspace) fn new(keys: &[&str]) -> Self {
            Self::with_uncertain_moves(keys, 0)
        }
        pub(in crate::workspace) fn with_uncertain_moves(keys: &[&str], mut count: usize) -> Self {
            let objects = Arc::new(Mutex::new(
                keys.iter()
                    .map(|key| key.to_string())
                    .collect::<HashSet<_>>(),
            ));
            let storage = objects.clone();
            let server = harness::Loopback::with_handler(move |raw| {
                let mut words = raw.split_whitespace();
                let verb = words.next().unwrap();
                let path = words.next().unwrap();
                let mut keys = storage.lock().unwrap();
                if path.starts_with("/list?") && verb == "GET" {
                    let url = reqwest::Url::parse(&format!("http://127.0.0.1{path}")).unwrap();
                    let q = url.query_pairs().collect::<HashMap<_, _>>();
                    assert_eq!(q["bucket"], "assets");
                    let prefix = q.get("prefix").map(|p| p.as_ref()).unwrap_or_default();
                    let items=keys.iter().filter(|k|k.starts_with(prefix)).map(|k|json!({"key":k,"hash":"hash","lastModify":17175185400000000_i64,"fsize":6})).collect::<Vec<_>>();
                    return (200,json!({"items":items,"commonPrefixes":if prefix.is_empty(){vec!["dest/"]}else{vec![]}}).to_string());
                }
                let decode = |s: &str| {
                    let raw = String::from_utf8(BASE64_URL_SAFE.decode(s).unwrap()).unwrap();
                    raw.strip_prefix("assets:").unwrap().to_owned()
                };
                let parts = path.split('/').collect::<Vec<_>>();
                match (verb, parts.as_slice()) {
                    ("GET", ["", "stat", source]) if keys.contains(&decode(source)) => (
                        200,
                        json!({"fsize":6,"hash":"hash","lastModify":17175185400000000_i64})
                            .to_string(),
                    ),
                    ("POST", ["", "move", source, target, "force", "false"]) => {
                        let (from, to) = (decode(source), decode(target));
                        assert!(keys.remove(&from));
                        assert!(keys.insert(to));
                        if count > 0 {
                            count -= 1;
                            return (500, json!({"error":"response lost"}).to_string());
                        }
                        (200, "{}".into())
                    }
                    ("POST", ["", "delete", source]) => {
                        assert!(keys.remove(&decode(source)));
                        (200, "{}".into())
                    }
                    _ => (400, "unexpected".into()),
                }
            });
            Self { server, objects }
        }
        pub(in crate::workspace) fn keys(&self) -> Vec<String> {
            let mut keys = self
                .objects
                .lock()
                .unwrap()
                .iter()
                .cloned()
                .collect::<Vec<_>>();
            keys.sort();
            keys
        }
        pub(in crate::workspace) fn setup(
            &self,
            v: &mut WorkspaceView,
            keys: &[&str],
            cx: &mut Context<WorkspaceView>,
        ) -> u64 {
            let (services, account) =
                AppServices::loopback_fixture(self.server.address, ProviderKind::Qiniu);
            v.services = Arc::new(services);
            let bucket = Bucket {
                name: "assets".into(),
                kind: account.provider,
                region: Some("z0".into()),
            };
            v.accounts = vec![account.clone()];
            v.buckets = vec![bucket.clone()];
            v.selected_account_id = Some(account.id.clone());
            v.selected_bucket = Some(bucket.name.clone());
            v.browse_generation += 1;
            let generation = v.browse_generation;
            let conditions = Draft {
                scope: Scope::Bucket,
                directory: None,
                prefix: "",
                name: "",
                name_mode: NameMatch::Contains,
                case_sensitive: false,
                extensions: "png",
                min_bytes: "",
                max_bytes: "",
                size_unit: 1,
                from: "",
                through: "",
            }
            .validate()
            .unwrap();
            let mut search = AdvancedSearch {
                account,
                bucket,
                conditions,
                before: BeforeSearch {
                    entries: vec![],
                    marker: None,
                    selected: Default::default(),
                    primary: None,
                    anchor: None,
                    scroll: UniformListScrollHandle::new(),
                    needs_reload: false,
                },
                pending: page(keys).entries.into(),
                marker: Some("old".into()),
                known_markers: Default::default(),
                seen: Default::default(),
                rechecking: HashMap::new(),
                deferred_removal: None,
                reached_end: false,
                checked: 0,
                unknown: 0,
                round_checked: 0,
                round_pages: 1,
                generation,
                state: SearchState::Scanning,
            };
            v.clear_object_selection();
            v.entries.clear();
            search.consume_page(&mut v.entries);
            assert_eq!(v.entries.len(), keys.len());
            v.advanced_search = Some(search);
            for key in keys {
                v.toggle_object_key_selection(key, cx);
            }
            generation
        }
    }
    pub(in crate::workspace) fn set_text_filter(v: &mut WorkspaceView) {
        let search = v.advanced_search.as_mut().unwrap();
        search.conditions = Draft {
            scope: Scope::Bucket,
            directory: None,
            prefix: "",
            name: "",
            name_mode: NameMatch::Contains,
            case_sensitive: false,
            extensions: "txt",
            min_bytes: "",
            max_bytes: "10",
            size_unit: 1,
            from: "",
            through: "",
        }
        .validate()
        .unwrap();
        search.pending = page(&["x.txt"]).entries.into();
        search.marker = None;
        search.reached_end = true;
        search.consume_page(&mut v.entries);
        assert_eq!(v.entries.len(), 1);
        search.state = SearchState::Complete;
    }

    pub(in crate::workspace) fn assert_invalidated(v: &WorkspaceView, generation: u64) {
        let search = v.advanced_search.as_ref().unwrap();
        assert!(search.state == SearchState::Invalidated && search.before.needs_reload);
        assert_ne!(search.generation, generation);
        assert!(
            search.marker.is_none() && search.pending.is_empty() && search.rechecking.is_empty()
        );
    }

    pub(in crate::workspace) fn replay_page(
        v: &mut WorkspaceView,
        generation: u64,
        keys: &[&str],
        cx: &mut Context<WorkspaceView>,
    ) {
        v.apply_search_page(generation, Ok(page(keys)), cx);
    }

    pub(in crate::workspace) fn entry_id(key: &str) -> String {
        BASE64_URL_SAFE.encode(format!("assets:{key}"))
    }
    fn page(keys: &[&str]) -> ObjectPage {
        ObjectPage {
            entries: keys
                .iter()
                .map(|key| {
                    ListingEntry::Object(CloudObject {
                        key: key.to_string(),
                        size: 6,
                        mime_type: None,
                        etag: Some("hash".into()),
                        put_time_millis: 1717518540000,
                    })
                })
                .collect(),
            next_marker: None,
        }
    }
    pub(in crate::workspace) fn confirm_after_page(
        v: &mut WorkspaceView,
        generation: u64,
        expected: &str,
        accept: bool,
        w: &mut Window,
        cx: &mut Context<WorkspaceView>,
    ) {
        let note = |v: &WorkspaceView| {
            v.pending_prompt
                .as_ref()
                .expect("应有确认层")
                .note
                .as_ref()
                .unwrap()
                .text
                .to_string()
        };
        assert_eq!(note(v), expected);
        v.apply_search_page(generation, Ok(page(&["gamma/logo.png"])), cx);
        assert!(object_key_exists(&v.entries, "gamma/logo.png"));
        assert_eq!(note(v), expected);
        if accept {
            v.resolve_prompt(1, w, cx);
        } else {
            v.cancel_prompt(w, cx);
        }
    }

    #[gpui::test]
    fn ordinary_upload_rechecks_only_the_matching_search_owner_and_region(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx) = harness::setup(cx, 1.);
        let cloud = SearchCloud::new(&["a.png", "b.png", "other.png", "c.txt"]);
        let generation = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &[], cx);
                let mut previous = v.accounts[0].clone();
                previous.access_key = "previous".into();
                let upload = |account: &Account, key: &str, region: &str| UploadedObject {
                    task_id: object_storage_transfer::TransferId(1),
                    account: UploadAccount::from(account),
                    bucket: "assets".into(),
                    region: Some(region.into()),
                    key: key.into(),
                    single: false,
                };
                let events = vec![
                    upload(&v.accounts[0], "a.png", "z0"),
                    upload(&v.accounts[0], "b.png", "z1"),
                    upload(&previous, "other.png", "z0"),
                    upload(&v.accounts[0], "c.txt", "z0"),
                ];
                v.observe_transfer_writes(events, &[], cx);
                generation
            })
        });
        harness::draw(cx);
        workspace.read_with(cx, |v, _| {
            assert_invalidated(v, generation);
            assert_eq!(v.entries.len(), 1);
            assert!(object_key_exists(&v.entries, "a.png"));
            assert!(v.selected_object_key.is_none());
        });
        assert_eq!(cloud.server.take_requests().len(), 1);
    }

    #[gpui::test]
    fn overlapping_rechecks_keep_other_keys_and_ignore_retired_paths(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx) = harness::setup(cx, 1.);
        let cloud = SearchCloud::new(&["a.png", "b.png", "c.png"]);
        let generation = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &["c.png"], cx);
                v.advanced_targets_changed(vec![], vec!["a.png".into(), "c.png".into()], cx);
                v.advanced_targets_changed(vec!["c.png".into()], vec!["b.png".into()], cx);
                generation
            })
        });
        harness::draw(cx);
        workspace.read_with(cx, |v, _| {
            assert_invalidated(v, generation);
            assert_eq!(v.entries.len(), 2);
            assert!(object_key_exists(&v.entries, "a.png"));
            assert!(object_key_exists(&v.entries, "b.png"));
            assert!(!object_key_exists(&v.entries, "c.png"));
        });
        assert_eq!(cloud.server.take_requests().len(), 2);
    }

    #[gpui::test]
    fn failed_recheck_does_not_keep_old_metadata_as_a_hit(cx: &mut gpui::TestAppContext) {
        let (workspace, cx) = harness::setup(cx, 1.);
        let cloud = SearchCloud::new(&["x.txt"]);
        cloud.server.reply(500, json!({"error":"unavailable"}));
        let generation = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let generation = cloud.setup(v, &[], cx);
                set_text_filter(v);
                v.toggle_object_key_selection("x.txt", cx);
                v.advanced_targets_changed(vec![], vec!["x.txt".into()], cx);
                generation
            })
        });
        harness::draw(cx);
        workspace.read_with(cx, |v, _| {
            assert_invalidated(v, generation);
            assert!(v.entries.is_empty() && v.selected_object_keys.is_empty());
            let message = v.download_message.as_ref().unwrap();
            assert!(message.is_error && message.text.contains("重新搜索"));
        });
    }

    #[gpui::test]
    fn late_png_page_cannot_restore_a_successfully_renamed_object(cx: &mut gpui::TestAppContext) {
        let (workspace, cx) = harness::setup(cx, 1.);
        let cloud = SearchCloud::new(&["docs/a.png"]);
        let old = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let control = cloud.setup(v, &[], cx);
                v.apply_search_page(control, Ok(page(&["docs/a.png"])), cx);
                assert!(object_key_exists(&v.entries, "docs/a.png"));
                let generation = cloud.setup(v, &["docs/a.png"], cx);
                v.handle_rename_object(&RenameObject, w, cx);
                generation
            })
        });
        harness::draw(cx);
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let input = v.renaming.as_ref().unwrap().1.clone();
                input.update(cx, |s, cx| s.set_value("a.jpg", w, cx));
            })
        });
        cx.simulate_keystrokes("enter");
        harness::draw(cx);
        let requests = cloud.server.take_requests();
        assert_eq!(cloud.keys(), ["docs/a.jpg"], "{requests:?}");
        assert_eq!(requests.len(), 3, "{requests:?}");
        assert!(requests[1].starts_with(&format!(
            "POST /move/{}/{}/force/false ",
            entry_id("docs/a.png"),
            entry_id("docs/a.jpg")
        )));
        assert!(requests[2].contains("prefix=docs%2Fa.jpg"), "{requests:?}");
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                assert!(
                    v.download_message
                        .as_ref()
                        .is_some_and(|m| !m.is_error && m.text.contains("已重命名"))
                );
                v.apply_search_page(old, Ok(page(&["docs/a.png", "docs/other.png"])), cx);
                let search = v.advanced_search.as_ref().unwrap();
                assert_ne!(old, search.generation);
                assert!(search.state == SearchState::Invalidated);
                assert!(search.marker.is_none() && search.pending.is_empty());
                assert!(v.entries.is_empty());
                assert!(v.selected_object_keys_vec().is_empty() && v.selected_object_key.is_none());
            })
        });
    }
}

#[cfg(test)]
#[gpui::test]
fn empty_search_enter_and_click_never_request_a_page(cx: &mut gpui::TestAppContext) {
    use super::test_ui as harness;
    let (workspace, cx) = harness::setup(cx, 1.4);
    let server = harness::Loopback::new();
    let (services, account) = AppServices::loopback_fixture(server.address, ProviderKind::Qiniu);
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            v.services = Arc::new(services);
            v.selected_account_id = Some(account.id.clone());
            v.selected_bucket = Some("assets".into());
            v.buckets = vec![Bucket {
                name: "assets".into(),
                kind: account.provider,
                region: Some("z0".into()),
            }];
            v.accounts = vec![account];
            v.open_advanced_search(w, cx);
        })
    });
    harness::draw(cx);
    let icons = harness::icons(cx);
    for reset in [false, true] {
        if reset {
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    v.search_form.as_ref().unwrap().inputs[0]
                        .update(cx, |s, cx| s.set_value("dir", w, cx));
                })
            });
            harness::draw(cx);
            harness::press(cx, "advanced-reset");
        }
        for enter in [false, true] {
            icons.borrow_mut().clear();
            if enter {
                cx.update(|w, cx| {
                    workspace.update(cx, |v, cx| {
                        v.search_form.as_ref().unwrap().inputs[1]
                            .update(cx, |state, cx| state.focus(w, cx));
                    })
                });
                harness::draw(cx);
                cx.simulate_keystrokes("enter");
                harness::draw(cx);
            } else {
                harness::click(cx, "advanced-search-submit");
            }
            workspace.read_with(cx, |v, _| {
                let form = v.search_form.as_ref().unwrap();
                assert_eq!(form.error, None, "空表单 reset={reset} enter={enter}");
                assert!(v.advanced_search.is_none());
            });
            assert!(server.take_requests().is_empty());
            let hint_color =
                cx.update(|_, app| crate::theme::app_colors(app.theme().mode).faint_foreground);
            assert!(
                harness::labels()
                    .iter()
                    .any(|l| l.text == "填写至少一个条件" && l.color == Some(hint_color))
            );
            assert!(cx.debug_bounds("search-field-error").is_none());
            assert!(!icons.borrow().iter().any(|p| p.contains("triangle-alert")));
            harness::assert_frame(cx, "search-input-1", false);
        }
    }
    server.reply(200, r#"{"items":[]}"#);
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            v.search_form.as_ref().unwrap().inputs[0].update(cx, |s, cx| s.set_value("ok", w, cx));
        })
    });
    harness::draw(cx);
    cx.simulate_keystrokes("enter");
    harness::draw(cx);
    let requests = server.take_requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].contains("prefix=ok"));
    workspace.read_with(cx, |v, _| {
        assert!(v.advanced_search.as_ref().unwrap().state == SearchState::Complete)
    });
}

#[cfg(test)]
#[gpui::test]
fn search_status_discloses_incomplete_results_with_matching_dot(cx: &mut gpui::TestAppContext) {
    use super::test_ui as h;
    let (workspace, cx) = h::setup(cx, 1.);
    let cloud = write_fixture::SearchCloud::new(&[]);
    let c = cx.update(|_, app| crate::theme::app_colors(app.theme().mode));
    cx.update(|_, cx| workspace.update(cx, |v, cx| cloud.setup(v, &[], cx)));
    for (state, unknown, text, action, color, empty) in [
        (
            SearchState::Scanning,
            0,
            "正在搜索",
            "停止",
            c.accent,
            "正在搜索",
        ),
        (
            SearchState::Limited,
            0,
            "未查完",
            "继续搜索",
            c.warning,
            "本轮搜索已达上限",
        ),
        (
            SearchState::Stopped,
            0,
            "已停止",
            "继续搜索",
            c.warning,
            "搜索已停止",
        ),
        (
            SearchState::Failed("搜索未查完：失败".into()),
            0,
            "失败",
            "重试该页",
            c.danger,
            "搜索未完成",
        ),
        (
            SearchState::Invalidated,
            0,
            "请重新搜索",
            "重新搜索",
            c.warning,
            "结果可能已变化",
        ),
        (
            SearchState::Complete,
            1,
            "无法判断",
            "",
            c.success,
            "部分文件无法判断",
        ),
        (
            SearchState::Complete,
            0,
            "没有匹配文件",
            "",
            c.success,
            "所选范围内没有匹配文件",
        ),
    ] {
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let search = v.advanced_search.as_mut().unwrap();
                search.state = state;
                search.unknown = unknown;
                cx.notify();
            })
        });
        h::draw(cx);
        assert!(h::has(text), "{text} {:?}", h::labels());
        assert_eq!(h::has("没有匹配文件"), text == "没有匹配文件");
        h::assert_visible(cx, empty);
        assert!(!h::visible(cx, "此目录为空"));
        if action.is_empty() {
            assert!(!h::visible(cx, "advanced-search-step"));
        } else {
            assert_eq!(h::control(cx, "advanced-search-step").label(), Some(action));
        }
        let area = h::assert_visible(cx, "search-progress");
        assert_eq!(h::dots(cx, area, color), 1, "{text}");
    }
    for (prefix, expected) in [(None, "此目录为空"), (Some("foo"), "没有匹配的对象")] {
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.advanced_search = None;
                v.search_prefix = prefix.map(str::to_owned);
                cx.notify();
            })
        });
        h::draw(cx);
        h::assert_visible(cx, expected);
    }
}

#[cfg(test)]
#[gpui::test]
fn search_validation_marks_only_offending_fields_and_keeps_empty_neutral(
    cx: &mut gpui::TestAppContext,
) {
    use super::test_ui as h;
    let (workspace, cx) = h::setup(cx, 1.);
    let cloud = write_fixture::SearchCloud::new(&[]);
    let icons = h::icons(cx);
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            cloud.setup(v, &[], cx);
            v.advanced_search = None;
            v.open_advanced_search(w, cx);
        })
    });
    let set = |cx: &mut gpui::VisualTestContext, i: usize, t: &str| {
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.search_form.as_ref().unwrap().inputs[i].update(cx, |s, cx| s.set_value(t, w, cx));
            })
        });
        h::draw(cx);
    };
    let check = |cx: &mut gpui::VisualTestContext, errors: &[usize]| {
        icons.borrow_mut().clear();
        h::draw(cx);
        workspace.read_with(cx, |v, _| {
            assert_eq!(
                v.search_form
                    .as_ref()
                    .unwrap()
                    .error
                    .as_deref()
                    .map(invalid_search_fields)
                    .unwrap_or_default(),
                errors
            )
        });
        let ids = [
            "search-input-0",
            "search-input-1",
            "search-input-2",
            "search-input-3",
            "search-input-4",
            "search-input-5",
            "search-input-6",
        ];
        for (i, id) in ids.iter().enumerate() {
            h::assert_frame(cx, id, errors.contains(&i));
        }
        if let Some(last) = errors.last() {
            let message = h::bounds(cx, "search-field-error");
            assert!(message.top() >= h::bounds(cx, ids[*last]).bottom());
            assert!(
                icons
                    .borrow()
                    .iter()
                    .any(|name| name.contains("triangle-alert")),
                "{:?}",
                icons.borrow()
            );
        } else {
            assert!(cx.debug_bounds("search-field-error").is_none());
            assert!(
                !icons
                    .borrow()
                    .iter()
                    .any(|name| name.contains("triangle-alert"))
            );
        }
        assert!(cloud.server.take_requests().is_empty());
    };
    h::draw(cx);
    check(cx, &[]);
    for item in [("scope", 2usize), ("name-mode", 1usize)] {
        h::press(cx, item);
        assert_eq!(h::control(cx, item).selected(), Some(true));
    }
    h::press(cx, "search-case");
    assert_eq!(h::control(cx, "search-case").checked(), Some(true));
    h::scroll(cx, "search-scroll", -800.);
    h::press(cx, ("size-unit", 2usize));
    assert_eq!(h::control(cx, ("size-unit", 2usize)).selected(), Some(true));
    set(cx, 3, "4");
    set(cx, 4, "2");
    h::press(cx, "advanced-submit");
    check(cx, &[3, 4]);
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            v.search_form.as_ref().unwrap().inputs[4].update(cx, |s, cx| s.focus(w, cx))
        })
    });
    h::draw(cx);
    cx.simulate_keystrokes("cmd-a 6");
    h::draw(cx);
    check(cx, &[]);
    set(cx, 5, "2026-02-30");
    h::press(cx, "advanced-submit");
    check(cx, &[5]);
    h::press(cx, "advanced-reset");
    check(cx, &[]);
    workspace.read_with(cx, |v, _| {
        let form = v.search_form.as_ref().unwrap();
        assert!(form.error.is_none() && !form.case_sensitive && form.unit == 0);
        assert!(v.advanced_search.is_none());
    });
    h::scroll(cx, "search-scroll", 1500.);
    h::press(cx, ("scope", 2usize));
    h::press(cx, ("name-mode", 1usize));
    h::press(cx, "search-case");
    h::scroll(cx, "search-scroll", -1500.);
    h::press(cx, ("size-unit", 2usize));
    set(cx, 1, "Test.png");
    set(cx, 3, "4");
    set(cx, 4, "6");
    cloud.server.reply(
        200,
        serde_json::json!({"items":[
            {"key":"dir/Test.png","fsize":5242880},
            {"key":"dir/test.png","fsize":5242880},
            {"key":"dir/aTest.png","fsize":5242880},
            {"key":"small/Test.png","fsize":1000},
            {"key":"large/Test.png","fsize":8000000}
        ]}),
    );
    h::press(cx, "advanced-submit");
    let calls = cloud.server.take_requests();
    assert_eq!(calls.len(), 1);
    assert!(!calls[0].contains("delimiter="));
    workspace.read_with(cx, |v, _| {
        assert!(v.search_form.is_none());
        assert_eq!(v.entries.len(), 1);
        assert_eq!(object_key(&v.entries[0]), Some("dir/Test.png"));
        assert_eq!(v.advanced_search.as_ref().unwrap().checked, 5);
    });
}
