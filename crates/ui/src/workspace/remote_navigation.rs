use super::*;

#[derive(Clone)]
pub(super) struct RemoteLocation {
    account: Account,
    bucket: Bucket,
    prefix: Option<String>,
    key: Option<String>,
}

impl WorkspaceView {
    pub(super) fn locate_selected_remote_object(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((account, bucket)) = self.current_browse_target() else {
            return;
        };
        let keys = self.action_target_keys();
        if let [key] = keys.as_slice() {
            self.locate_remote_object(account, bucket, key.clone(), window, cx);
        }
    }

    pub(super) fn current_browse_target(&self) -> Option<(Account, Bucket)> {
        let account = self
            .accounts
            .iter()
            .find(|a| Some(a.id.as_str()) == self.selected_account_id.as_deref())?;
        let bucket = self
            .buckets
            .iter()
            .find(|b| Some(b.name.as_str()) == self.selected_bucket.as_deref())?;
        Some((account.clone(), bucket.clone()))
    }

    pub(super) fn locate_remote_object(
        &mut self,
        account: Account,
        bucket: Bucket,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prefix = directory_of_prefix(Some(&key)).map(str::to_owned);
        self.open_remote_location(account, bucket, prefix, Some(key), window, cx);
    }

    pub(super) fn open_remote_location(
        &mut self,
        account: Account,
        bucket: Bucket,
        prefix: Option<String>,
        key: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some()
            || self.preview_overlay_open
            || self.renaming.is_some()
            || self.account_modal.is_some()
            || self.advanced_search_overlay_open()
        {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先完成当前编辑或确认，再打开目标位置".into(),
            });
            cx.notify();
            return;
        }

        self.failed_location = None;
        self.browse_generation += 1;
        let navigation = self.browse_generation;
        if !self
            .accounts
            .iter()
            .any(|live| same_account_identity(live, &account))
        {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "账号身份已变，无法定位此对象".into(),
            });
            cx.notify();
            return;
        }
        let generation = self.object_gen;
        let services = self.services.clone();
        let load_account = account.clone();
        let exact = key.clone();
        let request = ListObjectsRequest {
            bucket: bucket.name.clone(),
            prefix: prefix.clone(),
            delimiter: Some("/".into()),
            marker: None,
            limit: self.page_limit,
            region: bucket.region.clone(),
        };
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    load_remote_location(
                        &load_account,
                        request,
                        exact.as_deref(),
                        |account, request| {
                            services
                                .list_objects_for_account(account, request)
                                .map_err(|e| e.to_string())
                        },
                    )
                })
                .await;

            let _ = this.update_in(cx, |view, window, cx| {
                view.apply_location(
                    RemoteLocation {
                        account,
                        bucket,
                        prefix,
                        key,
                    },
                    (navigation, generation),
                    loaded,
                    window,
                    cx,
                );
            });
        })
        .detach();
    }
    fn apply_location(
        &mut self,
        location: RemoteLocation,
        versions: (u64, u64),
        loaded: Result<object_storage_domain::ObjectPage, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RemoteLocation {
            account,
            bucket,
            prefix,
            key,
        } = location;
        let account_id = account.id.clone();
        let (navigation, generation) = versions;
        if self.browse_generation != navigation
            || self.object_gen != generation
            || self.pending_prompt.is_some()
            || self.preview_overlay_open
            || self.renaming.is_some()
            || self.account_modal.is_some()
            || !self
                .accounts
                .iter()
                .any(|a| same_account_identity(a, &account))
        {
            eprintln!("[objects] event=location_stale");
            return;
        }
        match loaded {
            Ok(page) => {
                let same_bucket = self.selected_account_id.as_deref() == Some(&account_id)
                    && self.selected_bucket.as_deref() == Some(&bucket.name);
                if same_bucket {
                    if self.current_prefix != prefix {
                        self.push_nav_history();
                    }
                } else {
                    self.nav_back.clear();
                    self.nav_forward.clear();
                    self.buckets = self
                        .account_nodes
                        .get(&account_id)
                        .map(|node| node.buckets.clone())
                        .unwrap_or_default();
                    self.buckets_state = AsyncState::Idle;
                }
                if !self.buckets.iter().any(|item| item.name == bucket.name) {
                    self.buckets.push(bucket.clone());
                }
                self.node_mut(&account_id).expanded = true;
                self.selected_account_id = Some(account_id);
                self.selected_bucket = Some(bucket.name);
                self.current_prefix = prefix;
                self.reset_prefix_search();
                self.clear_object_selection();
                self.breadcrumb_menu_open = false;
                self.object_gen += 1;
                self.upload_sync.reset();
                self.entries = page.entries;
                self.next_marker = page.next_marker;
                self.loading_more = false;
                self.objects_state = AsyncState::Idle;
                self.download_message = None;
                self.object_list_scroll = UniformListScrollHandle::new();
                if let Some(key) = key {
                    self.select_object_for_row_action(&key);
                    let order = display_entry_order(&self.entries, self.object_sort);
                    if let Some(slot) = display_slot_of_key(&self.entries, &order, &key) {
                        self.object_list_scroll
                            .scroll_to_item(slot, ScrollStrategy::Nearest);
                    }
                }
                self.restore_workspace_focus(window, cx);
                eprintln!("[objects] event=location_opened");
            }
            Err(message) => {
                self.failed_location = Some(RemoteLocation {
                    account,
                    bucket,
                    prefix,
                    key,
                });
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: message,
                });
                eprintln!("[objects] event=location_failed");
            }
        }
        cx.notify();
    }
    pub(super) fn retry_remote_location(
        &mut self,
        directory_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(location) = self.failed_location.take() else {
            return;
        };
        let key = if directory_only { None } else { location.key };
        self.open_remote_location(
            location.account,
            location.bucket,
            location.prefix,
            key,
            window,
            cx,
        );
    }

    pub(super) fn failed_object_location(&self) -> bool {
        self.failed_location
            .as_ref()
            .is_some_and(|location| location.key.is_some())
    }
}

pub(super) fn same_account_identity(left: &Account, right: &Account) -> bool {
    left.id == right.id && left.provider == right.provider && left.access_key == right.access_key
}

fn load_remote_location(
    account: &Account,
    request: ListObjectsRequest,
    key: Option<&str>,
    mut fetch: impl FnMut(
        &Account,
        ListObjectsRequest,
    ) -> Result<object_storage_domain::ObjectPage, String>,
) -> Result<object_storage_domain::ObjectPage, String> {
    let mut result =
        fetch(account, request.clone()).map_err(|err| format!("无法打开所在目录：{err}"))?;
    result.entries.retain(|entry| match entry {
        ListingEntry::Object(object) => !is_directory_object(&object.key),
        _ => true,
    });
    if let Some(key) = key
        && !object_key_exists(&result.entries, key)
    {
        let mut exact = ListObjectsRequest {
            prefix: Some(key.to_owned()),
            delimiter: None,
            marker: None,
            limit: request.limit.max(100),
            ..request
        };
        let mut markers = std::collections::HashSet::new();
        for _ in 0..50 {
            let page =
                fetch(account, exact.clone()).map_err(|err| format!("无法核对目标对象：{err}"))?;
            if let Some(found) = page
                .entries
                .into_iter()
                .find(|entry| object_key(entry) == Some(key))
            {
                result.entries.push(found);
                return Ok(result);
            }
            let Some(marker) = page.next_marker.filter(|marker| !marker.is_empty()) else {
                return Err("找不到原对象。请重试，或打开所在目录查看。".into());
            };
            if !markers.insert(marker.clone()) {
                return Err("目标查询返回了重复分页标记".into());
            }
            exact.marker = Some(marker);
        }
        return Err("超过定位查询上限，无法确认目标".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_domain::ObjectPage;

    #[gpui::test]
    fn location_pins_identity_region_and_commits_only_fresh_exact_target(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx) = super::super::test_ui::setup(cx, 1.);
        let identity = |id: &str| Account {
            id: id.into(),
            name: id.into(),
            access_key: id.into(),
            provider: ProviderKind::Aliyun,
            created_at_millis: 1,
        };
        let account = identity("甲");
        let bucket = Bucket {
            name: "media".into(),
            kind: account.provider,
            region: Some("oss-cn-hangzhou".into()),
        };
        let key = "dir/图片 (1).png";
        let request = ListObjectsRequest {
            bucket: bucket.name.clone(),
            prefix: Some("dir/".into()),
            region: bucket.region.clone(),
            marker: None,
            delimiter: Some("/".into()),
            limit: 10,
        };
        let location = RemoteLocation {
            account: account.clone(),
            bucket: bucket.clone(),
            key: Some(key.into()),
            prefix: request.prefix.clone(),
        };
        let page = |key: &str, marker: Option<&str>| ObjectPage {
            entries: vec![ListingEntry::Object(CloudObject {
                key: key.into(),
                size: 42,
                mime_type: None,
                etag: None,
                put_time_millis: 0,
            })],
            next_marker: marker.map(str::to_owned),
        };
        let mut calls = 0;
        let loaded = load_remote_location(&account, request.clone(), Some(key), |a, r| {
            assert!(same_account_identity(a, &account));
            assert_eq!(r.bucket, bucket.name);
            assert_eq!(r.region, bucket.region);
            assert_eq!(
                r.prefix.as_deref(),
                Some(if calls == 0 { "dir/" } else { key })
            );
            assert_eq!(r.delimiter.as_deref(), (calls == 0).then_some("/"));
            assert_eq!(r.marker.as_deref(), (calls == 2).then_some("exact"));
            calls += 1;
            Ok(match calls {
                1 => page("dir/图片.png", Some("directory")),
                2 => page("dir/图片 (1).png.bak", Some("exact")),
                3 => page(key, None),
                _ => panic!("意外分页"),
            })
        })
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(loaded.entries.len(), 2);
        let mut calls = 0;
        let looping = load_remote_location(&account, request.clone(), Some(key), |_, _| {
            calls += 1;
            Ok(page("other", Some("repeat")))
        });
        assert!(looping.unwrap_err().contains("重复分页标记"));
        assert_eq!(calls, 3);
        let mut calls = 0;
        let favorite = load_remote_location(&account, request.clone(), None, |a, r| {
            assert_eq!(a.id, "甲");
            assert_eq!(r.prefix, request.prefix);
            assert_eq!(r.region, request.region);
            calls += 1;
            Ok(page("dir/other", Some("next")))
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(favorite.next_marker.as_deref(), Some("next"));
        let failed =
            load_remote_location(&account, request, Some(key), |_, _| Err("拒绝读取".into()));
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.accounts = vec![account, identity("乙"), identity("丙")];
                v.selected_account_id = Some("乙".into());
                v.selected_bucket = Some("before".into());
                v.entries = page("old", None).entries;
                v.select_object_for_row_action("old");
                let versions = (v.browse_generation, v.object_gen);
                v.apply_location(location.clone(), versions, failed, w, cx);
                assert!(v.failed_object_location());
                assert!(
                    v.download_message
                        .as_ref()
                        .unwrap()
                        .text
                        .contains("拒绝读取")
                );
                assert_eq!(v.selected_account_id.as_deref(), Some("乙"));
                assert_eq!(v.selected_object_keys_vec(), ["old"]);
                v.apply_location(location.clone(), versions, Ok(loaded.clone()), w, cx);
                assert_eq!(v.selected_account_id.as_deref(), Some("甲"));
                assert_eq!(v.current_browse_target().unwrap().1, bucket);
                assert_eq!(v.current_prefix.as_deref(), Some("dir/"));
                assert_eq!(v.next_marker.as_deref(), Some("directory"));
                assert_eq!(v.selected_object_keys_vec(), [key]);
                assert_eq!(v.entries.len(), 2);
                assert!(object_key_exists(&v.entries, "dir/图片.png"));
                v.selected_account_id = Some("丙".into());
                v.selected_bucket = Some("other".into());
                v.entries = page("c/new", None).entries;
                v.clear_object_selection();
                v.select_object_for_row_action("c/new");
                v.current_prefix = Some("c/".into());
                v.next_marker = Some("third".into());
                for test in ["对象代次", "导航代次", "账号变化"] {
                    let prior = (v.browse_generation, v.object_gen);
                    match test {
                        "对象代次" => v.object_gen += 1,
                        "导航代次" => v.browse_generation += 1,
                        _ => v.accounts[0].access_key = "new".into(),
                    }
                    v.apply_location(location.clone(), prior, Ok(loaded.clone()), w, cx);
                    assert_eq!(v.selected_account_id.as_deref(), Some("丙"));
                    assert_eq!(v.selected_bucket.as_deref(), Some("other"));
                    assert_eq!(v.current_prefix.as_deref(), Some("c/"));
                    assert_eq!(v.next_marker.as_deref(), Some("third"));
                    assert_eq!(v.entries.len(), 1);
                    assert_eq!(v.selected_object_keys_vec(), ["c/new"]);
                }
            })
        });
    }
}
