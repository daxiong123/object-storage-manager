use super::*;
use gpui::{Entity, Focusable, TestAppContext, VisualTestContext};

fn account() -> Account {
    Account {
        id: "test".into(),
        name: "Test".into(),
        provider: ProviderKind::Qiniu,
        access_key: "test-only".into(),
        created_at_millis: 0,
    }
}

fn uploaded(key: &str) -> UploadedObject {
    UploadedObject {
        task_id: object_storage_transfer::TransferId(1),
        account: UploadAccount::from(&account()),
        bucket: "bucket".into(),
        region: Some("test-zone".into()),
        key: key.into(),
        single: true,
    }
}

fn object(key: &str) -> CloudObject {
    CloudObject {
        key: key.into(),
        size: 8192,
        etag: Some("new".into()),
        mime_type: None,
        put_time_millis: 123,
    }
}

fn file(key: &str) -> ListingEntry {
    ListingEntry::Object(object(key))
}

fn keys(v: &WorkspaceView) -> Vec<&str> {
    v.entries.iter().map(listing_key).collect()
}

fn lookup(
    _: &AppServices,
    owner: &UploadAccount,
    request: ListObjectsRequest,
    keys: Vec<String>,
) -> UploadListing {
    assert_eq!(owner, &UploadAccount::from(&account()));
    assert_eq!(request.bucket, "bucket");
    assert_eq!(request.marker, None);
    assert_eq!(request.region.as_deref(), Some("test-zone"));
    assert!(
        keys.iter()
            .all(|k| !k.ends_with('/') && k.starts_with(request.prefix.as_deref().unwrap_or("")))
    );
    UploadListing {
        objects: keys.iter().map(|k| object(k)).collect(),
        failure: None,
    }
}

fn workspace(cx: &mut TestAppContext) -> (Entity<WorkspaceView>, &mut VisualTestContext) {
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
    cx.update(|window, _| window.activate_window());
    cx.simulate_resize(gpui::size(px(1024.), px(680.)));
    cx.run_until_parked();
    let view = workspace.unwrap();
    view.update(cx, |v, cx| {
        v.accounts.push(account());
        v.selected_account_id = Some("test".into());
        v.buckets.push(Bucket {
            name: "bucket".into(),
            kind: ProviderKind::Qiniu,
            region: Some("test-zone".into()),
        });
        v.selected_bucket = Some("bucket".into());
        v.objects_state = AsyncState::Idle;
        v.upload_sync.lookup = Some(lookup);
        cx.notify();
    });
    cx.run_until_parked();
    (view, cx)
}

#[gpui::test]
fn scope_checks_identity_region_bucket_and_committed_prefix(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        v.current_prefix = Some("other/".into());
        v.search_prefix = Some("docs/a".into());
        let mut other = account();
        other.provider = ProviderKind::Aliyun;
        let mut different = account();
        different.access_key = "different".into();
        let mut id = account();
        id.id = "other".into();
        let wrong = uploaded("docs/absent/sub/file");
        v.observe_uploads(
            vec![
                UploadedObject {
                    account: UploadAccount::from(&other),
                    region: None,
                    ..wrong.clone()
                },
                UploadedObject {
                    account: UploadAccount::from(&different),
                    ..wrong.clone()
                },
                UploadedObject {
                    account: UploadAccount::from(&id),
                    ..wrong.clone()
                },
                UploadedObject {
                    region: Some("elsewhere".into()),
                    ..wrong.clone()
                },
                UploadedObject {
                    bucket: "another".into(),
                    ..wrong
                },
                uploaded("docs/b"),
                uploaded("documents/a"),
                uploaded("docs/archive/"),
                uploaded("docs/archive/day/file"),
                uploaded("docs/archive/item"),
                uploaded("docs/a (1).pdf"),
            ],
            cx,
        );
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["docs/archive/", "docs/a (1).pdf"]);
        assert_eq!(v.current_prefix.as_deref(), Some("other/"));
        assert_eq!(v.search_prefix.as_deref(), Some("docs/a"));
        assert!(v.upload_sync.highlight.is_none());
    });
}

#[gpui::test]
fn batch_updates_first_then_coalesces_and_flushes_tail(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    let batch = |key| UploadedObject {
        single: false,
        ..uploaded(key)
    };
    view.update(cx, |v, cx| v.observe_uploads(vec![batch("a")], cx));
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        assert_eq!(keys(v), ["a"]);
        v.observe_uploads(vec![batch("b"), batch("c")], cx);
        v.observe_uploads(vec![batch("c"), batch("d/x")], cx);
        assert_eq!(v.upload_sync.pending.len(), 3);
    });
    cx.executor().advance_clock(Duration::from_millis(999));
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert_eq!(keys(v), ["a"]));
    cx.executor().advance_clock(Duration::from_millis(1));
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        let visible: Vec<_> = display_entry_order(&v.entries, v.object_sort)
            .into_iter()
            .map(|i| listing_key(&v.entries[i]))
            .collect();
        assert_eq!(visible, ["d/", "a", "b", "c"]);
        assert!(v.upload_sync.pending.is_empty());
        assert!(v.upload_sync.highlight.is_none());
    });
}

#[gpui::test]
fn single_visible_file_hint_expires_and_does_not_select(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| v.observe_uploads(vec![uploaded("first")], cx));
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(keys(v), ["first"]);
        assert!(v.selected_object_keys.is_empty());
        assert_eq!(
            v.upload_sync.highlight("first"),
            (!cx.reduce_motion()).then_some(false)
        );
    });
    cx.executor().advance_clock(crate::ui::motion::UPLOAD_HOLD);
    cx.run_until_parked();
    view.read_with(cx, |v, cx| {
        assert_eq!(
            v.upload_sync.highlight("first"),
            (!cx.reduce_motion()).then_some(true)
        )
    });
    cx.executor().advance_clock(crate::ui::motion::UPLOAD_FADE);
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert!(v.upload_sync.highlight.is_none()));
}

#[gpui::test]
fn pagination_retains_selection_scroll_point_and_avoids_duplicate_rows(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        v.entries = (0..80).map(|n| file(&format!("b{n:02}"))).collect();
        v.object_sort = ObjectSort::NameDesc;
        v.select_object_for_row_action("b55");
        v.next_marker = Some("page-3".into());
        cx.notify();
    });
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        v.object_list_scroll
            .0
            .borrow()
            .base_handle
            .set_offset(point(px(0.), -tokens::row_height() * 20. - px(4.)));
        v.observe_uploads(vec![uploaded("z")], cx);
    });
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        assert_eq!(v.next_marker.as_deref(), Some("page-3"));
        assert_eq!(
            v.object_list_scroll.0.borrow().base_handle.offset().y,
            -tokens::row_height() * 21. - px(4.)
        );
        assert!(v.upload_sync.highlight.is_none());
        v.append_listing_page(
            vec![
                file("z"),
                file("a"),
                ListingEntry::CommonPrefix("archive/".into()),
            ],
            cx,
        );
        v.append_listing_page(vec![ListingEntry::CommonPrefix("archive/".into())], cx);
        assert_eq!(v.entries.len(), 83);
        assert_eq!(v.selection_anchor, Some(56));
        assert_eq!(v.selected_object_key.as_deref(), Some("b55"));
        assert_eq!(v.selected_object_keys.len(), 1);
        assert_eq!(v.object_sort, ObjectSort::NameDesc);
        assert_eq!(
            v.object_list_scroll.0.borrow().base_handle.offset().y,
            -tokens::row_height() * 22. - px(4.)
        );
    });
}

#[gpui::test]
fn late_result_is_discarded_after_leaving_and_returning_to_same_bucket(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        v.observe_uploads(vec![uploaded("a")], cx);
        assert!(v.upload_sync.in_flight.is_some());
        v.clear_bucket_selection();
        v.selected_bucket = Some("bucket".into());
        v.entries = vec![file("current")];
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["current"]);
        assert!(v.upload_sync.error.is_none());
        assert!(v.upload_sync.in_flight.is_none());
    });
}

#[gpui::test]
fn first_page_failure_keeps_pending_uploads_until_loaded(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        v.objects_state = AsyncState::Loading;
        v.observe_uploads(vec![uploaded("dir/item")], cx);
        v.objects_state = AsyncState::Failed("first".into());
        v.flush_uploads(cx);
        v.observe_uploads(vec![uploaded("new")], cx);
        assert!(v.entries.is_empty());
        assert_eq!(v.upload_sync.pending.len(), 2);
        v.objects_state = AsyncState::Idle;
        v.entries = vec![file("old")];
        v.flush_uploads(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| assert_eq!(keys(v), ["new", "old", "dir/"]));
}

#[gpui::test]
fn partial_error_retry_click_looks_up_only_missing_object(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    cx.simulate_resize(gpui::size(px(720.), px(520.)));
    view.update(cx, |v, cx| {
        v.next_marker = Some("next-page".into());
        v.object_sort = ObjectSort::NameAsc;
        v.entries = vec![file("old")];
        v.select_object_for_row_action("old");
        v.upload_sync.lookup = Some(|_, _, _, keys| {
            assert_eq!(keys, ["a", "b"]);
            UploadListing {
                objects: vec![object("a")],
                failure: Some((vec!["b".into()], "missing".into())),
            }
        });
        v.observe_uploads(vec![uploaded("a"), uploaded("b")], cx);
    });
    cx.run_until_parked();
    view.update(cx, |v, _| {
        assert_eq!(keys(v), ["a", "old"]);
        assert_eq!(v.upload_sync.error.as_deref(), Some("missing"));
        v.upload_sync.lookup = Some(|services, owner, query, keys| {
            assert_eq!(keys, ["b"]);
            lookup(services, owner, query, keys)
        });
    });
    let button = cx
        .debug_bounds("retry-upload-listing")
        .expect("status bar retry");
    let page_limit = cx.debug_bounds("objects-page-limit").unwrap();
    assert!(button.right() <= page_limit.left() && button.size.width > px(0.));
    cx.simulate_click(button.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["a", "b", "old"]);
        assert_eq!(v.selected_object_key.as_deref(), Some("old"));
        assert!(v.upload_sync.failed.is_empty() && v.upload_sync.error.is_none());
        assert!(v.engine.snapshot().is_empty());
    });
}

#[gpui::test]
fn same_name_replaces_metadata_and_keeps_existing_natural_order(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        let mut old = object("z");
        old.size = 1;
        old.etag = None;
        v.entries = vec![ListingEntry::Object(old), file("b")];
        v.observe_uploads(vec![uploaded("z"), uploaded("y")], cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["y", "z", "b"]);
        assert_eq!(v.entries[1], file("z"));
        assert!(v.upload_sync.highlight.is_none());
    });
}

#[gpui::test]
fn rename_focus_and_unsaved_input_survive_a_new_row(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    cx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.entries = vec![file("old.txt")];
            v.select_object_for_row_action("old.txt");
            v.restore_workspace_focus(w, cx);
            cx.notify();
        });
        _ = w.draw(cx);
    });
    cx.simulate_keystrokes("enter");
    let editor = cx.update(|w, cx| {
        _ = w.draw(cx);
        let editor = view.read(cx).renaming.as_ref().unwrap().1.clone();
        editor.update(cx, |input, cx| input.set_value("in progress.txt", w, cx));
        view.update(cx, |v, cx| v.observe_uploads(vec![uploaded("aaa.txt")], cx));
        editor
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        let v = view.read(cx);
        assert_eq!(keys(v), ["aaa.txt", "old.txt"]);
        assert_eq!(v.selection_anchor, Some(1));
        assert_eq!(v.renaming.as_ref().unwrap().1, editor);
        assert_eq!(editor.read(cx).value().as_ref(), "in progress.txt");
        assert!(editor.read(cx).focus_handle(cx).is_focused(w));
    });
}

#[gpui::test]
fn completed_transfer_reaches_list_even_if_history_is_cleared(cx: &mut TestAppContext) {
    use object_storage_transfer::{TransferItem, TransferKind};
    let (view, cx) = workspace(cx);
    let runtime = view.read_with(cx, |v, _| v.services.runtime_handle());
    let engine = Arc::new(TransferEngine::new(
        runtime.clone(),
        Arc::new(|_| Box::pin(async { Ok(8192) })),
        1,
    ));
    let mut changed = engine.subscribe();
    let item = TransferItem::new(
        TransferKind::Upload {
            account_id: "test".into(),
            bucket: "bucket".into(),
            key: "file (1).txt".into(),
            source: "local.txt".into(),
        },
        "local.txt",
    )
    .for_account(&account());
    engine.enqueue_batch(vec![item]).unwrap();
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(3), async {
            while engine.snapshot()[0].state.is_active() {
                changed.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
    });
    assert_eq!(engine.clear_completed(), 1);
    view.update(cx, |v, cx| {
        v.engine = engine;
        v.consume_transfers(cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["file (1).txt"]);
        assert!(v.transfers.is_empty());
    });
}

#[gpui::test]
fn reduced_motion_and_preview_keep_overlay_focus_without_highlight(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    cx.update(|_, app| app.set_reduce_motion(true));
    view.update(cx, |v, cx| {
        v.observe_uploads(vec![uploaded("frame.png")], cx)
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        cx.set_reduce_motion(false);
        view.update(cx, |v, cx| {
            assert!(v.upload_sync.highlight.is_none());
            v.select_object_for_row_action("frame.png");
            v.preview_overlay_open = true;
            v.preview_needs_focus = true;
            cx.notify();
        });
        _ = w.draw(cx);
        assert!(view.read(cx).overlay_focus.is_focused(w));
    });
    view.update(cx, |v, cx| v.observe_uploads(vec![uploaded("a.png")], cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        let v = view.read(cx);
        assert_eq!(keys(v), ["a.png", "frame.png"]);
        assert!(v.preview_overlay_open && v.overlay_focus.is_focused(w));
        assert!(v.upload_sync.highlight.is_none());
        assert_eq!(v.selected_object_key.as_deref(), Some("frame.png"));
    });
}

#[gpui::test]
fn paging_and_rename_supersede_late_refresh_errors(cx: &mut TestAppContext) {
    let (view, cx) = workspace(cx);
    view.update(cx, |v, cx| {
        v.next_marker = Some("page-2".into());
        v.upload_sync.lookup = Some(|_, _, _, keys| UploadListing {
            objects: vec![],
            failure: Some((keys, "missing".into())),
        });
        v.observe_uploads(vec![uploaded("paged"), uploaded("renamed")], cx);
        v.append_listing_page(vec![file("paged")], cx);
        v.upload_sync.forget_renamed_key("renamed");
    });
    cx.run_until_parked();
    view.read_with(cx, |v, _| {
        assert_eq!(keys(v), ["paged"]);
        assert!(v.upload_sync.error.is_none() && v.upload_sync.failed.is_empty());
    });
}
