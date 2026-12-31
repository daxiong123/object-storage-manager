//! 上传完成后只合并受影响的行。后台列举使用独立游标，不改变用户的翻页请求。
use super::*;
use object_storage_app::UploadListing;
use object_storage_transfer::{TextSaveResult, UploadAccount, UploadedObject};
use std::{collections::BTreeSet, time::Duration};

#[cfg(test)]
type TestLookup =
    fn(&AppServices, &UploadAccount, ListObjectsRequest, Vec<String>) -> UploadListing;

#[derive(Default)]
pub(in crate::workspace) struct UploadSync {
    // 翻页会改变 object_gen，但同一列表上的定向查询仍应生效。
    epoch: u64,
    pending: BTreeSet<String>,
    single: bool,
    failed: BTreeSet<String>,
    pub(in crate::workspace) error: Option<String>,
    // 等待查询时，翻页可能先带回对象，改名也可能让原键失效。
    in_flight: Option<BTreeSet<String>>,
    #[cfg(test)]
    lookup: Option<TestLookup>,
    cooldown: Option<gpui::Task<()>>,
    interleaved: bool,
    highlight: Option<String>,
    clear_highlight: Option<gpui::Task<()>>,
    fading: bool,
}

impl UploadSync {
    pub(in crate::workspace) fn reset(&mut self) {
        *self = Self {
            epoch: self.epoch + 1,
            ..Default::default()
        };
    }

    pub(in crate::workspace) fn forget_renamed_key(&mut self, key: &str) {
        self.pending.remove(key);
        self.failed.remove(key);
        if self.failed.is_empty() {
            self.error = None;
        }
        if let Some(targets) = &mut self.in_flight {
            targets.remove(key);
        }
    }

    fn queue(&mut self, key: String, single: bool) {
        self.single = self.pending.is_empty() && single;
        self.pending.insert(key);
    }

    pub(in crate::workspace) fn highlight(&self, key: &str) -> Option<bool> {
        (self.highlight.as_deref() == Some(key)).then_some(self.fading)
    }
}

/// delimiter="/" 只展示搜索前缀之后的第一层，包括尚未出现的公共目录。
fn visible_key<'a>(key: &'a str, prefix: &str) -> Option<&'a str> {
    if key.is_empty() || key.ends_with('/') {
        return None;
    }
    let suffix = key.strip_prefix(prefix)?;
    Some(match suffix.find('/') {
        Some(i) => &key[..prefix.len() + i + 1],
        None => key,
    })
}

/// 只把新行插入各自的目录组或文件组。旧行可能经过原地改名，不能重新排列。
fn insert_listing_rows(loaded: &mut Vec<ListingEntry>, incoming: Vec<ListingEntry>) {
    let old_len = loaded.len();
    append_object_page(loaded, incoming);
    if old_len == loaded.len() {
        return;
    }
    let mut added = loaded.split_off(old_len);
    added.sort_by(|a, b| listing_key(a).cmp(listing_key(b)));
    let (dirs, files): (Vec<_>, Vec<_>) = added
        .into_iter()
        .partition(|e| matches!(e, ListingEntry::CommonPrefix(_)));
    let mut dirs = dirs.into_iter().peekable();
    let mut files = files.into_iter().peekable();
    let mut result = Vec::with_capacity(old_len + dirs.len() + files.len());
    for old in loaded.drain(..) {
        let group = if matches!(old, ListingEntry::CommonPrefix(_)) {
            &mut dirs
        } else {
            &mut files
        };
        while let Some(next) = group.next_if(|new| listing_key(new) < listing_key(&old)) {
            result.push(next);
        }
        result.push(old);
    }
    result.extend(dirs);
    result.extend(files);
    *loaded = result;
}

impl WorkspaceView {
    fn upload_owner(&self) -> Option<UploadAccount> {
        let id = self.selected_account_id.as_ref()?;
        self.accounts
            .iter()
            .find(|a| &a.id == id)
            .map(UploadAccount::from)
    }

    pub(in crate::workspace) fn observe_transfer_writes(
        &mut self,
        uploads: Vec<UploadedObject>,
        saves: &[TextSaveResult],
        cx: &mut Context<Self>,
    ) {
        if self.advanced_search.is_some() {
            self.observe_search_writes(&uploads, saves, cx);
        } else {
            self.observe_uploads(uploads, cx);
        }
    }

    fn observe_uploads(&mut self, events: Vec<UploadedObject>, cx: &mut Context<Self>) {
        if events.is_empty() {
            return;
        }
        let (Some(account), Some(bucket)) = (self.upload_owner(), &self.selected_bucket) else {
            return;
        };
        let request = self.listing_request(bucket.clone(), None);
        let prefix = request.prefix.as_deref().unwrap_or_default();
        for event in events {
            if event.account != account
                || &event.bucket != bucket
                || matches!((&event.region, &request.region), (Some(a), Some(b)) if a != b)
            {
                continue;
            }
            if let Some(key) = visible_key(&event.key, prefix) {
                self.upload_sync.queue(key.to_owned(), event.single);
            }
        }
        self.flush_uploads(cx);
    }

    pub(in crate::workspace) fn retry_upload_listing(&mut self, cx: &mut Context<Self>) {
        let sync = &mut self.upload_sync;
        sync.error = None;
        sync.pending.append(&mut sync.failed);
        sync.single = false;
        sync.cooldown = None;
        self.flush_uploads(cx);
        cx.notify();
    }

    pub(super) fn flush_uploads(&mut self, cx: &mut Context<Self>) {
        let sync = &self.upload_sync;
        if sync.pending.is_empty()
            || sync.in_flight.is_some()
            || self.objects_state == AsyncState::Loading
            || (matches!(self.objects_state, AsyncState::Failed(_)) && self.next_marker.is_none())
            || (sync.cooldown.is_some() && !sync.single)
        {
            return;
        }
        let (Some(account), Some(bucket)) = (self.upload_owner(), self.selected_bucket.clone())
        else {
            return;
        };
        let sync = &mut self.upload_sync;
        let single = std::mem::take(&mut sync.single);
        let epoch = sync.epoch;
        let mut keys = std::mem::take(&mut sync.pending);
        if !single {
            // 只在完成事件到达时启动一个单次定时器。冷却期内新到的成功项合并到末次同步。
            sync.cooldown = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |view, cx| {
                    if view.upload_sync.epoch == epoch {
                        view.upload_sync.cooldown = None;
                        view.flush_uploads(cx);
                    }
                });
            }));
        }

        // 目录一旦可见无需再插入；已有同名文件仍需更新其大小、时间和 ETag。
        if keys.iter().any(|k| k.ends_with('/')) {
            for entry in &self.entries {
                if let ListingEntry::CommonPrefix(dir) = entry {
                    keys.remove(dir);
                }
            }
        }
        // 已成功的子对象足以确认虚拟目录存在，无需列举整棵树。
        let (dirs, keys): (Vec<_>, Vec<_>) = keys.into_iter().partition(|key| key.ends_with('/'));
        if !dirs.is_empty() {
            self.merge_listing_rows(
                dirs.into_iter().map(ListingEntry::CommonPrefix).collect(),
                false,
                cx,
            );
        }
        if keys.is_empty() {
            return;
        }

        let request = self.listing_request(bucket, None);
        let services = self.services.clone();
        let fetch = AppServices::list_uploaded_objects;
        #[cfg(test)]
        let fetch = self.upload_sync.lookup.unwrap_or(fetch);
        self.upload_sync.in_flight = Some(keys.iter().cloned().collect());
        cx.spawn(async move |this, cx| {
            let (owner, query, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = fetch(&services, &account, request.clone(), keys);
                    (account, request, result)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.upload_sync.epoch != epoch {
                    return;
                }
                if view.upload_owner().as_ref() != Some(&owner)
                    || view.selected_bucket.as_ref() != Some(&query.bucket)
                    || view.listing_request(query.bucket.clone(), None) != query
                {
                    view.upload_sync.reset();
                    return;
                }
                view.finish_upload_listing(result, single, cx);
            });
        })
        .detach();
    }

    fn finish_upload_listing(
        &mut self,
        result: UploadListing,
        single: bool,
        cx: &mut Context<Self>,
    ) {
        let targets = self
            .upload_sync
            .in_flight
            .take()
            .expect("同步回调缺少对应的查询");
        let entries: Vec<_> = result
            .objects
            .into_iter()
            .filter(|o| targets.contains(&o.key))
            .map(ListingEntry::Object)
            .collect();
        if !entries.is_empty() {
            self.merge_listing_rows(entries, single, cx);
        }
        if let Some((mut keys, reason)) = result.failure {
            keys.retain(|key| targets.contains(key));
            if !keys.is_empty() {
                eprintln!(
                    "[objects] event=upload_sync_failed targets={} reason={reason}",
                    keys.len()
                );
                self.upload_sync.failed.extend(keys);
                self.upload_sync.error = Some(reason);
                cx.notify();
            }
        }
        self.flush_uploads(cx);
    }

    /// 上传的目标可能排在未加载的页。之后翻页时也要合并同一个键，并保持首个可见行的位置。
    pub(super) fn append_listing_page(
        &mut self,
        entries: Vec<ListingEntry>,
        cx: &mut Context<Self>,
    ) {
        if self.upload_sync.interleaved {
            self.merge_listing_rows(entries, false, cx);
        } else {
            self.resolve_uploaded_entries(&entries);
            append_object_page(&mut self.entries, entries);
        }
    }

    fn resolve_uploaded_entries(&mut self, entries: &[ListingEntry]) {
        let sync = &mut self.upload_sync;
        if sync.failed.is_empty() && sync.in_flight.is_none() {
            return;
        }
        for entry in entries {
            let key = listing_key(entry);
            sync.failed.remove(key);
            if let Some(targets) = &mut sync.in_flight {
                targets.remove(key);
            }
        }
        if sync.failed.is_empty() {
            sync.error = None;
        }
    }

    fn merge_listing_rows(
        &mut self,
        entries: Vec<ListingEntry>,
        single: bool,
        cx: &mut Context<Self>,
    ) {
        let candidate =
            if single && entries.len() == 1 && !cx.reduce_motion() && !self.preview_overlay_open {
                object_key(&entries[0])
                    .filter(|key| !object_key_exists(&self.entries, key))
                    .map(str::to_owned)
            } else {
                None
            };
        let anchor = self
            .selection_anchor
            .and_then(|ix| self.entries.iter().filter_map(object_key).nth(ix))
            .map(str::to_owned);
        let before = display_entry_order(&self.entries, self.object_sort);
        let scroll = self.object_list_scroll.0.borrow();
        let offset = scroll.base_handle.offset();
        let height = tokens::row_height();
        let top = (-offset.y / height).floor().max(0.) as usize;
        let key_at = |slot: usize| {
            before
                .get(slot)
                .map(|&ix| listing_key(&self.entries[ix]).to_owned())
        };
        let first = (offset.y < px(0.)).then(|| key_at(top)).flatten();
        let deferred = scroll
            .deferred_scroll_to_item
            .and_then(|item| key_at(item.item_index));
        drop(scroll);
        self.resolve_uploaded_entries(&entries);
        insert_listing_rows(&mut self.entries, entries);
        self.upload_sync.interleaved = self.next_marker.is_some();
        self.selection_anchor = anchor.and_then(|key| object_selection_ix(&self.entries, &key));
        let after = display_entry_order(&self.entries, self.object_sort);
        let index = |key: &str| {
            after
                .iter()
                .position(|&ix| listing_key(&self.entries[ix]) == key)
        };
        let mut scroll = self.object_list_scroll.0.borrow_mut();
        if let Some(ix) = first.as_deref().and_then(index) {
            scroll.base_handle.set_offset(point(
                offset.x,
                offset.y + height * (top as f32 - ix as f32),
            ));
        }
        if let Some(ix) = deferred.as_deref().and_then(index)
            && let Some(item) = scroll.deferred_scroll_to_item.as_mut()
        {
            item.item_index = ix;
        }
        let visible = candidate.filter(|key| {
            let Some(ix) = index(key) else {
                return false;
            };
            let y = scroll.base_handle.offset().y + height * ix;
            scroll
                .last_item_size
                .map_or(ix == 0, |size| y < size.item.height && y + height > px(0.))
        });
        drop(scroll);
        if let Some(key) = visible {
            self.highlight_uploaded_file(key, cx);
        }
        cx.notify();
    }

    fn highlight_uploaded_file(&mut self, key: String, cx: &mut Context<Self>) {
        use crate::ui::motion::{UPLOAD_FADE, UPLOAD_HOLD};
        self.upload_sync.highlight = Some(key);
        self.upload_sync.fading = false;
        self.upload_sync.clear_highlight = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(UPLOAD_HOLD).await;
            if this
                .update(cx, |view, cx| {
                    view.upload_sync.fading = true;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            cx.background_executor().timer(UPLOAD_FADE).await;
            let _ = this.update(cx, |view, cx| {
                view.upload_sync.highlight = None;
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
mod tests;
