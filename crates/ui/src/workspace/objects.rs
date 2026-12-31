//! 对象分页加载与桶内导航历史（⌘[ / ⌘] / ⌘L 的落点）。

use super::*;

pub(super) mod upload_sync;

fn listing_key(entry: &ListingEntry) -> &str {
    match entry {
        ListingEntry::CommonPrefix(prefix) => prefix,
        ListingEntry::Object(file) => &file.key,
    }
}

/// 把查询解析成服务端使用的完整键前缀。普通输入相对当前目录，
/// 前导斜杠从空间根目录开始。保留用户的尾斜杠，不将文件前缀转为目录。
pub(super) fn normalize_prefix_query(directory: Option<&str>, raw: &str) -> Option<String> {
    let input = raw.trim();
    let term = input.trim_start_matches('/').trim();
    if term.is_empty() {
        return None;
    }
    let base = if input.starts_with('/') {
        ""
    } else {
        directory.unwrap_or_default()
    };
    Some(format!("{base}{term}"))
}

/// 目录前缀的上一级（保持结尾 `/`）；已是根级返回 None。
pub fn parent_prefix(prefix: &str) -> Option<&str> {
    let trimmed = prefix.trim_end_matches('/');
    let idx = trimmed.rfind('/')?;
    Some(&prefix[..=idx])
}

/// 当前前缀所在的**目录**（截到最后一个 `/`）。前缀搜索允许不以 `/` 结尾的前缀
/// （如 `2025`），那只是列举过滤，不是目录；上传 / 新建目录 / 复制移动的落点必须
/// 取目录，否则 key 会被拼成 `2025a.txt`。
pub fn directory_of_prefix(prefix: Option<&str>) -> Option<&str> {
    let prefix = prefix?;
    prefix.rfind('/').map(|idx| &prefix[..=idx])
}

/// 已改名的文件可能落在后续分页。用服务商返回的新元数据替换已有行，
/// 其余行按返回顺序追加。临时索引仅保存本次新页，避免复制整桶的键。
pub(super) fn append_object_page(loaded: &mut Vec<ListingEntry>, page: Vec<ListingEntry>) {
    let mut incoming: HashMap<_, _> = page
        .iter()
        .enumerate()
        .map(|(i, e)| (listing_key(e), i))
        .collect();
    let mut replaced = vec![false; page.len()];
    for entry in loaded.iter_mut() {
        if let Some(i) = incoming.remove(listing_key(entry)) {
            *entry = page[i].clone();
            replaced[i] = true;
        }
    }
    loaded.extend(
        page.into_iter()
            .zip(replaced)
            .filter_map(|(entry, updated)| (!updated).then_some(entry)),
    );
}

impl WorkspaceView {
    /// 从头（当前前缀的第一页）重新加载对象。
    pub(super) fn reload_objects(&mut self, cx: &mut Context<Self>) {
        self.browse_generation += 1;
        self.upload_sync.reset();
        self.advanced_search = None;
        self.failed_location = None;
        self.search_restore_selection = None;
        self.entries.clear();
        self.next_marker = None;
        self.loading_more = false;
        // 每次导航/重新列举都收起面包屑祖先菜单（所有位置跳转都汇到这里）。
        self.breadcrumb_menu_open = false;
        self.clear_object_selection();
        self.download_message = None;
        self.objects_state = AsyncState::Loading;
        cx.notify();
        self.request_objects(None, cx);
    }

    /// 当前位置未变。保留首次加载期间已确认的上传，等首页可用后再合并。
    pub(super) fn retry_first_page(&mut self, cx: &mut Context<Self>) {
        self.objects_state = AsyncState::Loading;
        cx.notify();
        self.request_objects(None, cx);
    }

    /// 下钻到某个目录前缀（压导航历史，⌘[ 可回退）。
    pub(super) fn open_prefix(&mut self, prefix: String, cx: &mut Context<Self>) {
        self.reset_prefix_search();
        self.push_nav_history();
        self.current_prefix = Some(prefix);
        self.reload_objects(cx);
    }

    /// 确保前缀搜索框存在（首次渲染时创建并订阅 Enter）。
    pub(super) fn ensure_search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search_input.is_some() {
            return;
        }
        let editor = cx.new(|cx| InputState::new(window, cx).placeholder("在当前目录搜索"));
        cx.subscribe_in(
            &editor,
            window,
            |this, editor, event: &InputEvent, window, cx| {
                if this.search_input.as_ref() != Some(editor) {
                    return;
                }
                match event {
                    InputEvent::PressEnter { .. }
                        if !super::input_is_ime_composing(editor, window, cx) =>
                    {
                        this.commit_prefix_search(window, cx)
                    }
                    InputEvent::Change => {
                        // 清除按钮和手动删除都发出 Change；只有清空时退出已提交的搜索。
                        if editor.read(cx).value().is_empty() {
                            this.clear_submitted_search(cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                }
            },
        )
        .detach();
        self.search_input = Some(editor);
    }

    /// 在当前空间内搜索；保留浏览目录和导航历史。
    pub(super) fn commit_prefix_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_bucket.is_none() {
            return;
        }
        let Some(editor) = self.search_input.as_ref() else {
            return;
        };
        let value = editor.read(cx).value();
        let Some(prefix) = normalize_prefix_query(self.current_prefix.as_deref(), &value) else {
            self.clear_prefix_search(window, cx);
            return;
        };
        if self.advanced_search.is_some() || self.search_prefix.as_ref() != Some(&prefix) {
            self.search_prefix = Some(prefix);
            self.reload_objects(cx);
        }
    }

    pub(super) fn listing_prefix(&self) -> Option<&str> {
        self.search_prefix
            .as_deref()
            .or(self.current_prefix.as_deref())
    }

    /// 导航会重新创建搜索框，和已提交查询一起清空。
    pub(super) fn reset_prefix_search(&mut self) {
        self.advanced_search = None;
        self.search_form = None;
        self.search_restore_selection = None;
        self.search_input = None;
        self.search_prefix = None;
    }

    pub(super) fn clear_prefix_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = &self.search_input {
            editor.update(cx, |state, cx| state.set_value("", window, cx));
        }
        // set_value 不发 Change，需要显式恢复列表及搜索框提示。
        self.clear_submitted_search(cx);
        cx.notify();
    }

    fn clear_submitted_search(&mut self, cx: &mut Context<Self>) {
        if self.advanced_search.is_some() {
            self.exit_advanced_search(cx);
        } else if self.search_prefix.take().is_some() {
            self.reload_objects(cx);
        }
    }

    /// 新目录跳转使前进历史失效。
    pub(super) fn push_nav_history(&mut self) {
        self.nav_back.push(self.current_prefix.clone());
        self.nav_forward.clear();
    }

    /// ⌘[：回退到上一个位置（桶内前缀栈，栈空不动）。
    pub(super) fn handle_nav_back(&mut self, cx: &mut Context<Self>) {
        if self.create_folder_input.is_some() {
            return;
        }
        let Some(previous) = self.nav_back.pop() else {
            return;
        };
        self.nav_forward.push(self.current_prefix.clone());
        self.current_prefix = previous;
        self.reset_prefix_search();
        self.reload_objects(cx);
    }

    /// ⌘]：前进（回退后又点过新位置则 forward 已清空，不动）。
    pub(super) fn handle_nav_forward(&mut self, cx: &mut Context<Self>) {
        if self.create_folder_input.is_some() {
            return;
        }
        let Some(next) = self.nav_forward.pop() else {
            return;
        };
        self.nav_back.push(self.current_prefix.clone());
        self.current_prefix = next;
        self.reset_prefix_search();
        self.reload_objects(cx);
    }

    pub(super) fn open_bucket_root(&mut self, cx: &mut Context<Self>) {
        if self.current_prefix.is_none() {
            return;
        }
        self.reset_prefix_search();
        self.push_nav_history();
        self.current_prefix = None;
        self.reload_objects(cx);
    }

    /// 返回上一级目录（压历史）；已在根目录则无操作。
    #[allow(dead_code)]
    pub(super) fn go_up(&mut self, cx: &mut Context<Self>) {
        let Some(prefix) = self.current_prefix.clone() else {
            return;
        };
        if let Some(parent) = parent_prefix(&prefix).map(str::to_string) {
            self.open_prefix(parent, cx);
        }
    }

    /// 「加载更多」：带 marker 请求下一页并追加（错误时保留已加载内容）。
    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading_more || self.next_marker.is_none() {
            return;
        }
        self.request_objects(self.next_marker.clone(), cx);
    }

    /// 首次列举、刷新和翻页共用已提交的前缀，不读尚在编辑的搜索框。
    fn listing_request(&self, bucket: String, marker: Option<String>) -> ListObjectsRequest {
        let region = self
            .buckets
            .iter()
            .find(|b| b.name == bucket)
            .and_then(|b| b.region.clone());
        ListObjectsRequest {
            bucket,
            prefix: self.listing_prefix().map(str::to_owned),
            delimiter: Some("/".into()),
            marker,
            limit: self.page_limit,
            region,
        }
    }

    /// 对象列表请求核心：携带代号发起后台加载；marker 非空表示翻页追加。
    pub(super) fn request_objects(&mut self, marker: Option<String>, cx: &mut Context<Self>) {
        let is_more = marker.is_some();
        if is_more {
            self.loading_more = true;
        }
        self.object_gen += 1;
        let generation = self.object_gen;

        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let request = self.listing_request(bucket, marker);
        let services = Arc::clone(&self.services);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.list_objects(&account_id, request) })
                .await;
            this.update(cx, |this, cx| {
                if this.object_gen != generation {
                    return; // 已切换桶/前缀，丢弃过期结果
                }
                this.loading_more = false;
                match result {
                    Ok(page) => {
                        let marker = if page.has_more() {
                            page.next_marker.clone()
                        } else {
                            None
                        };
                        // 目录占位对象（key 以 / 结尾）：与 CommonPrefix 语义重复、
                        // 无文件内容（下载/预览/URL 均 404），列表不展示
                        let entries: Vec<ListingEntry> = page
                            .entries
                            .into_iter()
                            .filter(|entry| match entry {
                                ListingEntry::Object(object) => !is_directory_object(&object.key),
                                ListingEntry::CommonPrefix(_) => true,
                            })
                            .collect();
                        if is_more {
                            this.append_listing_page(entries, cx);
                        } else {
                            this.entries = entries;
                            if let Some((mut keys, primary, scroll)) =
                                this.search_restore_selection.take()
                            {
                                keys.retain(|key| object_key_exists(&this.entries, key));
                                this.selected_object_key = primary
                                    .filter(|key| keys.contains(key))
                                    .or_else(|| keys.last().cloned());
                                this.selected_object_keys = keys;
                                this.selection_anchor = this
                                    .selected_object_key
                                    .as_deref()
                                    .and_then(|key| object_selection_ix(&this.entries, key));
                                this.object_list_scroll = scroll;
                            }
                        }
                        this.next_marker = marker;
                        this.objects_state = AsyncState::Idle;
                    }
                    Err(e) => {
                        // 整页失败清空；翻页失败保留已加载数据（见 render_objects）
                        if !is_more {
                            this.entries.clear();
                        }
                        this.objects_state = AsyncState::Failed(e.to_string());
                    }
                }
                this.flush_uploads(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// ⌘R：有选中空间则重载当前前缀的对象列表；否则刷新空间/账号。
    pub(super) fn handle_refresh(
        &mut self,
        _: &Refresh,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() || self.preview_overlay_open {
            return;
        }
        if self.advanced_search.is_some() {
            self.restart_advanced_search(cx);
        } else if self.selected_bucket.is_some() {
            self.reload_objects(cx);
        } else if self.selected_account_id.is_some() {
            self.buckets_state = AsyncState::Loading;
            cx.notify();
            self.start_bucket_load(cx);
        } else {
            self.load_accounts(cx);
        }
    }

    pub(super) fn handle_navigate_back(
        &mut self,
        _: &NavigateBack,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some()
            || self.preview_overlay_open
            || self.palette.is_some()
            || self.account_modal.is_some()
        {
            return;
        }
        self.handle_nav_back(cx);
    }

    pub(super) fn handle_navigate_forward(
        &mut self,
        _: &NavigateForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some()
            || self.preview_overlay_open
            || self.palette.is_some()
            || self.account_modal.is_some()
        {
            return;
        }
        self.handle_nav_forward(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn prefix_search_preserves_directory_and_restores_it_on_clear(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        let input = cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_bucket = Some("bucket".into());
                view.current_prefix = Some("docs/".into());
                view.nav_back = vec![None];
                view.nav_forward = vec![Some("photos/".into())];
                view.handle_focus_object_search(&FocusObjectSearch, window, cx);
                view.search_input.clone().unwrap()
            })
        });

        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.replace_all("images/2025", window, cx));
        });
        view.read_with(cx, |view, _| {
            assert!(view.search_prefix.is_none());
            assert_eq!(view.object_gen, 0, "输入非空前缀不发起请求");
        });
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |view, _| {
            assert_eq!(view.listing_prefix(), Some("docs/images/2025"));
            assert_eq!(view.current_prefix.as_deref(), Some("docs/"));
            assert_eq!(view.object_gen, 1);
            assert_eq!(view.nav_back, vec![None]);
            assert_eq!(view.nav_forward, vec![Some("photos/".into())]);
        });

        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.replace_all("images/2026", window, cx));
        });
        view.read_with(cx, |view, _| {
            assert_eq!(view.listing_prefix(), Some("docs/images/2025"));
            assert_eq!(view.object_gen, 1, "提交之前仍显示上次搜索结果");
        });

        // 和清除按钮共用输入组件的 clean 方法。它会发出 Change。
        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.clean(window, cx));
        });
        view.read_with(cx, |view, _| {
            assert!(view.search_prefix.is_none());
            assert_eq!(view.listing_prefix(), Some("docs/"));
            assert_eq!(view.object_gen, 2);
            assert_eq!(view.nav_back, vec![None]);
            assert_eq!(view.nav_forward, vec![Some("photos/".into())]);
        });

        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.replace_all("elsewhere", window, cx));
        });
        cx.simulate_keystrokes("enter cmd-a backspace");
        view.read_with(cx, |view, _| {
            assert!(view.search_prefix.is_none());
            assert_eq!(view.listing_prefix(), Some("docs/"));
            assert_eq!(view.object_gen, 4);
        });

        cx.update(|window, cx| {
            input.update(cx, |input, cx| input.replace_all("more", window, cx));
        });
        cx.simulate_keystrokes("enter escape");
        view.read_with(cx, |view, cx| {
            assert!(input.read(cx).value().is_empty());
            assert!(view.search_prefix.is_none());
            assert_eq!(view.listing_prefix(), Some("docs/"));
            assert_eq!(view.object_gen, 6);
        });
    }

    #[gpui::test]
    fn prefix_search_lists_relative_matches_and_explicit_root_across_pages(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        let input = cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.selected_bucket = Some("bucket".into());
                view.current_prefix = Some("docs/2026/".into());
                view.handle_focus_object_search(&FocusObjectSearch, window, cx);
                view.search_input.clone().unwrap()
            })
        });
        let mut keys: Vec<_> = (0..17).map(|i| format!("docs/2026/report-{i}")).collect();
        keys.extend((0..5).map(|i| format!("docs/2026/other-{i}")));
        keys.push("report-at-root".to_owned());
        for (raw, expected, matches) in [
            ("report", "docs/2026/report", 17),
            ("other", "docs/2026/other", 5),
            ("/report", "report", 1),
            ("/docs/2026/report", "docs/2026/report", 17),
            ("missing", "docs/2026/missing", 0),
            ("/", "docs/2026/", 22),
        ] {
            cx.update(|window, cx| {
                input.update(cx, |input, cx| input.replace_all(raw, window, cx));
            });
            cx.simulate_keystrokes("enter");
            view.read_with(cx, |view, _| {
                assert_eq!(view.current_prefix.as_deref(), Some("docs/2026/"));
                assert!(view.nav_back.is_empty() && view.nav_forward.is_empty());
                let first = view.listing_request("bucket".into(), None);
                let next = view.listing_request("bucket".into(), Some("page-2".into()));
                assert_eq!(next.marker.as_deref(), Some("page-2"));
                assert_eq!(first.prefix, next.prefix);
                let prefix = first.prefix.unwrap();
                assert_eq!(prefix, expected);
                assert_eq!(
                    keys.iter().filter(|k| k.starts_with(&prefix)).count(),
                    matches
                );
            });
        }
    }

    #[gpui::test]
    fn prefix_search_navigation_discards_input_and_invalidates_loading_page(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
            let services = Arc::new(AppServices::open_at(":memory:").unwrap());
            let view = cx.new(|cx| WorkspaceView::for_test(services, cx));
            view.update(cx, |view, cx| {
                view.selected_bucket = Some("bucket".into());
                view.current_prefix = Some("docs/".into());
                view.search_prefix = Some("other".into());
                view.nav_back = vec![None];
                view.next_marker = Some("page2".into());
                view.loading_more = true;
                view.handle_nav_back(cx);
                assert_eq!(view.listing_prefix(), None);
                assert_eq!(view.nav_forward, vec![Some("docs/".into())]);
                assert_eq!(view.object_gen, 1);
                assert!(view.next_marker.is_none() && !view.loading_more);

                view.handle_nav_forward(cx);
                assert_eq!(view.listing_prefix(), Some("docs/"));
                view.search_prefix = Some("elsewhere".into());
                view.select_bucket("other-bucket", cx);
                assert!(view.search_prefix.is_none());
                assert!(view.listing_prefix().is_none());
                assert!(view.nav_back.is_empty());
                assert_eq!(view.object_gen, 3);
            });
        });
    }

    #[gpui::test]
    fn create_folder_blocks_history_navigation_until_closed(cx: &mut gpui::TestAppContext) {
        use super::{advanced_search::write_fixture::SearchCloud, test_ui as harness};

        let (workspace, cx) = harness::setup(cx, 1.);
        let cloud = SearchCloud::new(&[]);
        cx.update(|_, cx| {
            workspace.update(cx, |view, cx| {
                cloud.setup(view, &[], cx);
                view.advanced_search = None;
                view.current_prefix = Some("team-a/".into());
                view.nav_back = vec![Some("team-b/".into())];
                view.nav_forward = vec![Some("team-c/".into())];
                cx.notify();
            });
        });
        harness::draw(cx);

        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| {
                view.open_create_folder_overlay(window, cx);
                let input = view.create_folder_input.clone().unwrap();
                input.update(cx, |input, cx| input.replace_all("report", window, cx));
            });
        });
        harness::draw(cx);

        let check_blocked = |view: &WorkspaceView, cx: &gpui::App, step: &str| {
            assert!(
                view.create_folder_input.is_some(),
                "{step} 不应关闭新建目录弹层"
            );
            assert_eq!(
                view.current_prefix.as_deref(),
                Some("team-a/"),
                "{step} 不应改变当前目录"
            );
            assert_eq!(
                view.nav_back,
                vec![Some("team-b/".into())],
                "{step} 不应改动回退历史"
            );
            assert_eq!(
                view.nav_forward,
                vec![Some("team-c/".into())],
                "{step} 不应改动前进历史"
            );
            assert_eq!(
                view.create_folder_input
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .value()
                    .as_ref(),
                "report",
                "{step} 不应清空输入"
            );
        };
        workspace.read_with(cx, |view, cx| check_blocked(view, cx, "打开弹层"));
        for keys in ["cmd-[", "cmd-]"] {
            cx.simulate_keystrokes(keys);
            harness::draw(cx);
            workspace.read_with(cx, |view, cx| check_blocked(view, cx, keys));
        }

        cx.update(|window, cx| {
            workspace.update(cx, |view, cx| view.close_create_folder_overlay(window, cx));
        });
        harness::draw(cx);
        cx.simulate_keystrokes("cmd-[");
        harness::draw(cx);
        workspace.read_with(cx, |view, _| {
            assert!(view.create_folder_input.is_none());
            assert_eq!(view.current_prefix.as_deref(), Some("team-b/"));
            assert!(view.nav_back.is_empty());
            assert_eq!(
                view.nav_forward,
                vec![Some("team-c/".into()), Some("team-a/".into())]
            );
        });
    }
}
