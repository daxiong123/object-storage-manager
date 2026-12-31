use super::*;
use gpui::Modifiers;
use model::{Row, project};

pub(in crate::workspace) fn item(id: u64, batch: &str, state: TransferState) -> TransferTask {
    let name = format!("image-{id:02}.jpg");
    TransferTask {
        id: TransferId(id),
        batch_id: batch.into(),
        kind: TransferKind::Download {
            account_id: "test".into(),
            bucket: "images".into(),
            key: name.clone(),
            dest: name.clone().into(),
        },
        display_name: name,
        state,
        retry_of: None,
        retry_status: None,
        interrupted: None,
        source_issue: false,
        retryable: state == TransferState::Failed,
        committing: false,
        is_text_save: false,
        legacy: false,
        prior: BatchCounts::default(),
        needs_name_confirmation: false,
        uploaded: None,
        speed: None,
        quota_wait: None,
        downloaded: None,
        download_plan: Default::default(),
        error: (state == TransferState::Failed)
            .then(|| "无法连接服务器。请检查网络后重试。 RequestId=abc123".into()),
        enqueued_at_millis: 1,
        finished_at_millis: (!state.is_active()).then_some(42),
        bytes_done: if state == TransferState::Completed {
            100
        } else {
            34
        },
        bytes_total: Some(100),
    }
}

#[test]
fn retry_attempts_never_inflate_counts_or_hide_a_cancelled_retry() {
    let mut first = item(1, "original", TransferState::Failed);
    first.retry_status = Some(RetryStatus::Failed);
    let mut second = item(2, "retry", TransferState::Failed);
    second.retry_of = Some(first.id);
    let mut third = item(3, "retry2", TransferState::Cancelled);
    third.retry_of = Some(second.id);
    let mut tasks = vec![first, second, third];
    let groups = project(&tasks, &[]);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].members, vec![1]);
    assert_eq!(groups[0].counts.failed, 1);
    assert_eq!(groups[0].retry, vec![TransferId(2)]);
    tasks[2].state = TransferState::Completed;
    tasks[1].retry_status = Some(RetryStatus::Completed);
    let groups = project(&tasks, &[]);
    assert_eq!(groups[0].counts.completed, 1);
    assert_eq!(groups[0].counts.failed, 0);
    assert!(groups[0].retry.is_empty());
}

#[gpui::test]
fn mixed_groups_and_unread_counts_are_independent(cx: &mut gpui::TestAppContext) {
    let mut panel = cx.update(|cx| TransferPanelState::new(cx.focus_handle()));
    let mut tasks = vec![
        item(1, "A", TransferState::Completed),
        item(2, "A", TransferState::Failed),
        item(3, "B", TransferState::Skipped),
        item(4, "B", TransferState::Paused),
    ];
    panel.update(&tasks);
    assert_eq!(panel.unread_count(), 2);
    assert_eq!(panel.rows.len(), 2);
    assert_eq!(panel.activity.label(), "1 项已暂停");
    assert_eq!(panel.activity.progress(), None);
    panel.locate("A", &tasks);
    assert_eq!(
        panel.rows,
        vec![
            Row::Summary(0),
            Row::Summary(1),
            Row::Task {
                index: 1,
                nested: true
            }
        ]
    );
    assert!(panel.problems_only);
    assert_eq!(panel.unread_count(), 2, "定位不代表已读");
    panel.locate("B", &tasks);
    assert_eq!(
        panel.rows,
        vec![
            Row::Summary(0),
            Row::Task {
                index: 2,
                nested: true
            },
            Row::Summary(1),
            Row::Task {
                index: 1,
                nested: true
            }
        ]
    );
    panel.locate("expired", &tasks);
    assert!(panel.message.as_deref().unwrap().contains("已过期"));
    tasks[3].state = TransferState::Running;
    panel.update(&tasks);
    assert_eq!(panel.activity.label(), "1 项传输中");
    assert_eq!(panel.activity.progress(), Some(0.34));
    tasks[3].bytes_total = None;
    panel.update(&tasks);
    assert_eq!(panel.activity.progress(), None);
}

#[gpui::test]
fn popover_preserves_object_selection_and_blocks_shortcuts(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let services = Arc::new(AppServices::open_at(":memory:").unwrap());
    let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(1024.), px(680.)));
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.selected_bucket = Some("images".into());
            view.entries = (1..=30)
                .map(|i| {
                    ListingEntry::Object(CloudObject {
                        key: format!("image-{i:02}.jpg"),
                        size: 1024,
                        mime_type: None,
                        etag: None,
                        put_time_millis: 1,
                    })
                })
                .collect();
            view.selected_object_key = Some("image-03.jpg".into());
            view.selected_object_keys.insert("image-03.jpg".into());
            view.transfers = (1..=160)
                .map(|i| item(i, &i.to_string(), TransferState::Failed))
                .collect();
            view.transfer_panel.update(&view.transfers);
            view.restore_workspace_focus(window, cx);
            cx.notify();
        });
        _ = window.draw(cx);
    });
    cx.dispatch_action(OpenTransferDrawer);
    cx.update(|w, cx| {
        _ = w.draw(cx);
        workspace.update(cx, |view, cx| {
            assert!(view.transfers_expanded);
            assert!(view.transfer_panel.focus.is_focused(w));
            let rect = view.transfer_panel.list.viewport_bounds();
            assert!(
                rect.size.height > px(20.) && rect.size.height <= px(446.),
                "{rect:?}"
            );
            view.transfer_panel.read_visible(&view.transfers);
            assert!(view.transfer_panel.unread_count() < 160);
            assert!(view.transfer_panel.unread_count() > 140, "预渲染不代表已读");
            view.transfer_panel.more = true;
            cx.notify();
        });
        _ = w.draw(cx);
    });
    cx.simulate_keystrokes("cmd-backspace down cmd-a");
    workspace.read_with(cx, |view, _| {
        assert!(view.pending_prompt.is_none());
        assert_eq!(view.selected_object_keys.len(), 1);
        assert_eq!(view.selected_object_key.as_deref(), Some("image-03.jpg"));
    });
    cx.simulate_keystrokes("escape");
    assert!(workspace.read_with(cx, |v, _| v.transfers_expanded && !v.transfer_panel.more));
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| {
        _ = window.draw(cx);
        let view = workspace.read(cx);
        assert!(!view.transfers_expanded);
        assert!(view.focus_handle.is_focused(window));
    });
    cx.dispatch_action(OpenTransferDrawer);
    cx.simulate_click(point(px(284.), px(164.)), Modifiers::default());
    workspace.read_with(cx, |v, _| {
        assert!(!v.transfers_expanded);
        assert_eq!(v.selected_object_key.as_deref(), Some("image-03.jpg"));
    });
}

#[gpui::test]
fn notification_waits_for_editor_and_opens_only_the_requested_group(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let services = Arc::new(AppServices::open_at(":memory:").unwrap());
    let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            v.selected_account_id = Some("different".into());
            v.transfers = vec![
                item(1, "A", TransferState::Failed),
                item(2, "A", TransferState::Completed),
            ];
            v.transfer_panel.update(&v.transfers);
            v.preview_overlay_open = true;
            v.transfer_panel.pending_target = Some("A".into());
            v.follow_pending_notification(w, cx);
            assert!(!v.transfers_expanded);
            v.preview_overlay_open = false;
            v.follow_pending_notification(w, cx);
            assert!(v.transfers_expanded && v.transfer_panel.problems_only);
            assert!(v.transfer_panel.expanded.contains("A"));
            assert_eq!(v.selected_account_id.as_deref(), Some("different"));
            assert!(v.engine.snapshot().is_empty());
        });
    });
}

#[gpui::test]
fn partial_progress_ignores_paused_bytes_and_preserves_selection(cx: &mut gpui::TestAppContext) {
    use object_storage_transfer::ProgressUpdate;
    let mut panel = cx.update(|cx| TransferPanelState::new(cx.focus_handle()));
    let mut tasks = vec![
        item(7, "A", TransferState::Running),
        item(11, "B", TransferState::Paused),
        item(14, "C", TransferState::Waiting),
        item(22, "D", TransferState::Failed),
    ];
    tasks[1].bytes_total = Some(100000);
    panel.update(&tasks);
    assert_eq!(panel.activity.progress(), Some(0.34));
    let rows = panel.rows.clone();
    assert!(panel.apply_progress(
        &mut tasks,
        vec![ProgressUpdate {
            speed: None,
            id: TransferId(7),
            done: 150,
            total: Some(200)
        }]
    ));
    assert_eq!(panel.activity.progress(), Some(0.75));
    assert_eq!(panel.rows, rows);
    assert_eq!(panel.unread_count(), 1);
    assert!(!panel.apply_progress(
        &mut tasks,
        vec![ProgressUpdate {
            speed: None,
            id: TransferId(8),
            done: 1,
            total: None
        }]
    ));
    tasks[1].state = TransferState::Queued;
    tasks[1].bytes_done = 90_000;
    panel.update(&tasks);
    assert_eq!(
        panel.activity.progress(),
        None,
        "排队中断记录不计入本次进度"
    );
    tasks.push(item(23, "E", TransferState::Queued));
    panel.update(&tasks);
    assert_eq!(panel.activity.progress(), None);
    tasks.pop();
    tasks[1].state = TransferState::Paused;
    tasks[0].committing = true;
    tasks[2].state = TransferState::Completed;
    panel.update(&tasks);
    assert_eq!(panel.activity.pausable, 0);
    assert!(!panel.groups.iter().any(|g| g.id == "A" && g.cancellable));
}

fn press(cx: &mut gpui::VisualTestContext, key: &str) {
    let keystroke =
        cx.update(|_, cx| gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
}

#[gpui::test]
fn empty_panel_filters_and_more_menu_are_reachable_without_any_tasks(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let services = Arc::new(AppServices::open_at(":memory:").unwrap());
    let workspace = cx.new(|cx| WorkspaceView::for_test(services, cx));
    let (_, cx) = cx.add_window_view(|w, cx| gpui_component::Root::new(workspace.clone(), w, cx));
    cx.simulate_resize(gpui::size(px(720.), px(520.)));
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.restore_workspace_focus(window, cx);
            view.toggle_transfers(window, cx);
        });
        _ = window.draw(cx);
    });
    cx.simulate_keystrokes("tab tab");
    press(cx, "enter");
    workspace.read_with(cx, |view, _| {
        assert!(view.transfer_panel.problems_only);
        assert!(view.transfer_panel.rows.is_empty());
    });
    cx.simulate_keystrokes("tab");
    press(cx, "enter");
    cx.update(|w, cx| {
        _ = w.draw(cx);
        assert!(workspace.read(cx).transfer_panel.more);
    });
    cx.simulate_keystrokes("escape");
    workspace.read_with(cx, |view, _| {
        assert!(view.transfers_expanded);
        assert!(!view.transfer_panel.more);
    });
    cx.simulate_keystrokes("escape");
    assert!(!workspace.read_with(cx, |view, _| view.transfers_expanded));
    cx.dispatch_action(OpenTransferDrawer);
    workspace.read_with(cx, |view, _| {
        assert!(view.transfers_expanded);
        assert!(!view.transfer_panel.problems_only);
        assert!(view.transfers.is_empty());
    });
}

#[gpui::test]
fn tab_stays_inside_the_panel_and_enter_expands_a_group(cx: &mut gpui::TestAppContext) {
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
    let workspace = workspace.unwrap();
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(1024.), px(680.)));
    cx.update(|window, cx| {
        workspace.update(cx, |view, cx| {
            view.transfers = vec![
                item(1, "group", TransferState::Completed),
                item(2, "group", TransferState::Completed),
            ];
            view.transfer_panel.update(&view.transfers);
            view.restore_workspace_focus(window, cx);
            view.toggle_transfers(window, cx);
        });
        _ = window.draw(cx);
    });
    for _ in 0..5 {
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            assert!(
                workspace
                    .read(cx)
                    .transfer_panel
                    .focus
                    .contains_focused(w, cx)
            )
        });
    }
    press(cx, "enter");
    assert!(workspace.read_with(cx, |view, _| view.transfer_panel.expanded.contains("group")));
    press(cx, "space");
    assert!(!workspace.read_with(cx, |view, _| view.transfer_panel.expanded.contains("group")));
    for _ in 0..8 {
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            assert!(
                workspace
                    .read(cx)
                    .transfer_panel
                    .focus
                    .contains_focused(w, cx)
            )
        });
    }
    press(cx, "enter");
    cx.update(|w, cx| {
        _ = w.draw(cx);
        assert!(workspace.read(cx).transfer_panel.more);
    });
    for key in ["tab", "shift-tab", "tab"] {
        cx.simulate_keystrokes(key);
        cx.update(|w, cx| {
            assert!(
                workspace
                    .read(cx)
                    .transfer_panel
                    .menu_focus
                    .as_ref()
                    .unwrap()
                    .contains_focused(w, cx)
            )
        });
    }
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| {
        _ = w.draw(cx);
        assert!(workspace.read(cx).transfer_panel.focus.is_focused(w));
    });
    cx.simulate_keystrokes("escape");
    assert!(!workspace.read_with(cx, |view, _| view.transfers_expanded));
}

#[gpui::test]
fn restored_issues_without_details_do_not_show_empty_disclosures(cx: &mut gpui::TestAppContext) {
    let mut panel = cx.update(|cx| TransferPanelState::new(cx.focus_handle()));
    let mut active = item(1, "restored", TransferState::Running);
    active.prior.failed = 1;
    let mut tasks = vec![active];
    panel.update(&tasks);
    panel.locate("restored", &tasks);
    assert!(panel.problems_only);
    assert_eq!(panel.rows, vec![Row::Summary(0)]);
    assert!(!panel.groups[0].can_expand(true));
    assert!(panel.groups[0].can_expand(false));
    assert_eq!(panel.unread_count(), 0);
    tasks.push(item(2, "restored", TransferState::Skipped));
    panel.update(&tasks);
    panel.locate("restored", &tasks);
    assert!(panel.groups[0].can_expand(true));
    assert_eq!(panel.unread_count(), 1);
    assert_eq!(
        panel.rows,
        vec![
            Row::Summary(0),
            Row::Task {
                index: 1,
                nested: true
            }
        ]
    );
}

#[gpui::test]
fn source_issue_requires_explicit_confirmation_and_escape_returns_to_panel(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let services = Arc::new(AppServices::open_at(":memory:").unwrap());
    let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        workspace.update(cx, |view, cx| {
            let mut failed = item(1, "source", TransferState::Failed);
            failed.kind = TransferKind::Upload {
                account_id: "test".into(),
                bucket: "sample".into(),
                key: "target.zip".into(),
                source: std::env::current_exe().unwrap(),
            };
            failed.source_issue = true;
            assert!(!model::may_retry(&failed));
            assert!(model::may_resubmit(&view.services, &failed));
            let mut ordinary = failed.clone();
            if let TransferKind::Upload { source, .. } = &mut ordinary.kind {
                *source =
                    "Finder/pictures.ScreenshotSources/11737289-a6a7-4d89-863d-54653e57bafc.png"
                        .into();
            }
            assert!(!model::is_screenshot_upload(&view.services, &ordinary));
            assert!(model::may_resubmit(&view.services, &ordinary));
            view.settings.max_upload_size_mb = 0;
            view.transfers = vec![failed.clone()];
            view.transfer_panel.update(&view.transfers);
            view.open_transfers(w, cx);
            view.confirm_resubmit_upload(failed, w, cx);
        });
        _ = w.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        _ = w.draw(cx);
        let view = workspace.read(cx);
        let prompt = view.pending_prompt.as_ref().unwrap();
        assert_eq!(prompt.id.as_ref(), "resubmit-upload");
        assert!(
            prompt
                .note
                .as_ref()
                .unwrap()
                .text
                .contains("sample/target.zip")
        );
        assert_eq!(prompt.cancel_index, 0);
        assert!(!view.transfers_expanded);
        assert!(view.engine.snapshot().is_empty());
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    workspace.read_with(cx, |view, _| {
        assert!(view.pending_prompt.is_none());
        assert!(view.transfers_expanded);
        assert!(view.engine.snapshot().is_empty());
        assert_eq!(view.transfers.len(), 1);
    });
}

#[gpui::test]
fn clear_records_removes_only_finished_groups_and_waits_for_history_writes(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
    });
    let storage = tempfile::tempdir().unwrap();
    let db = storage.path().join("clear.sqlite");
    object_storage_persistence::AccountRepository::open(&db)
        .unwrap()
        .insert(&Account {
            id: "test".into(),
            name: "local".into(),
            provider: ProviderKind::Tencent,
            access_key: "synthetic".into(),
            created_at_millis: 1,
        })
        .unwrap();
    let services = Arc::new(AppServices::open_at(&db).unwrap());
    let (workspace, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
    cx.run_until_parked();
    cx.update(|w, cx| {
        workspace.update(cx, |view, cx| {
            view.engine.suspend_all();
            let gone = view
                .engine
                .enqueue_download("test", "b", "cancelled", "x".into(), "file")
                .unwrap();
            let paused = view
                .engine
                .enqueue_download("test", "b", "paused", "y".into(), "file")
                .unwrap();
            assert!(view.engine.cancel(gone));
            assert!(view.engine.pause(paused));
            view.consume_transfers(cx);
            view.open_transfers(w, cx);
            view.transfer_panel.more = true;
            assert_eq!(view.transfer_panel.groups.len(), 2);
        });
        _ = w.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        workspace.update(cx, |view, cx| {
            let history = view.services.transfer_history().unwrap();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].counts.cancelled, 1);
            // 第二次结算尚未完成后台写入就清除，清除必须排在保存之后。
            let last = view
                .engine
                .enqueue_download("test", "b", "last", "z".into(), "last")
                .unwrap();
            view.engine.cancel(last);
            view.clear_ended(None, cx);
            assert!(!view.transfer_panel.more);
            assert_eq!(view.transfers.len(), 1);
            assert_eq!(view.transfers[0].state, TransferState::Paused);
            assert_eq!(view.transfer_panel.groups.len(), 1);
        });
    });
    cx.run_until_parked();
    workspace.read_with(cx, |view, _| {
        assert!(
            view.transfer_panel.message.is_none(),
            "{:?}",
            view.transfer_panel.message
        );
        assert!(view.services.transfer_history().unwrap().is_empty());
    });
}

#[gpui::test]
fn transfer_panel_draws_title_status_and_request_id_at_expected_width(
    cx: &mut gpui::TestAppContext,
) {
    use crate::workspace::test_ui as h;
    use object_storage_transfer::Speed;
    use std::time::{Duration, Instant};
    let (workspace, cx) = h::setup(cx, 1.);
    for scale in [1., 1.4] {
        let (c, mono) = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.settings.ui_font_scale = scale;
                crate::theme::apply_settings(&v.settings, Some(w), cx);
                if !v.transfers_expanded {
                    v.toggle_transfers(w, cx);
                }
                (
                    crate::theme::app_colors(cx.theme().mode),
                    cx.theme().mono_font_family.clone(),
                )
            })
        });
        for (state, label, color) in [
            (
                TransferState::Failed,
                TransferState::Failed.label(),
                c.danger,
            ),
            (TransferState::Waiting, "等待网络", c.warning),
            (
                TransferState::Completed,
                TransferState::Completed.label(),
                c.success,
            ),
            (
                TransferState::Running,
                TransferState::Running.label(),
                c.accent,
            ),
            (
                TransferState::Paused,
                TransferState::Paused.label(),
                c.warning,
            ),
        ] {
            cx.update(|_, cx| {
                workspace.update(cx, |v, cx| {
                    let mut t = item(1, "files", state);
                    let now = Instant::now();
                    t.bytes_total = Some(100 << 20);
                    t.bytes_done = 20 << 20;
                    t.speed = Some(Speed::from_samples(
                        &(0..=5)
                            .map(|i| (now - Duration::from_secs(5 - i), i * 4 * 1024 * 1024))
                            .collect::<Vec<_>>(),
                    ));
                    v.transfers = vec![t, item(2, "files", state)];
                    v.transfer_panel.expanded.insert("files".into());
                    v.transfer_panel.update(&v.transfers);
                    assert!(
                        v.transfer_panel
                            .rows
                            .iter()
                            .any(|r| matches!(r, Row::Task { nested: true, .. }))
                    );
                    cx.notify();
                })
            });
            h::draw(cx);
            let panel = h::assert_visible(cx, "transfer-card");
            assert!((panel.size.width - tokens::layout(424.).min(px(696.))).abs() <= px(0.5));
            assert_eq!((panel.right(), panel.top()), (px(708.), px(48.)));
            assert!(
                h::labels()
                    .iter()
                    .any(|l| l.text == "传输" && l.size == Some(tokens::title().into()))
            );
            assert!(h::has(label), "{label} {:?}", h::labels());
            let area = h::bounds(cx, "transfer-item-1");
            assert!(panel.contains(&area.center()));
            assert_eq!(h::dots(cx, area, color), 1);
            if state == TransferState::Failed {
                assert!(
                    h::labels()
                        .iter()
                        .any(|l| l.text == "RequestId=abc123" && l.font.as_ref() == Some(&mono))
                );
            }
            if state == TransferState::Running {
                assert!(h::has("4.0 MiB/s · 约 20 秒"), "{:?}", h::labels());
            } else {
                assert!(!h::has("约 20 秒"));
            }
        }
    }
}
