use super::*;

fn item(name: &str) -> TransferItem {
    TransferItem::new(
        TransferKind::Upload {
            account_id: "a".into(),
            bucket: "b".into(),
            key: name.into(),
            source: PathBuf::from(name),
        },
        name,
    )
}

/// 测试用 runner 只交出本次请求，不访问网络。测试精确控制每次成功、失败及迟到回调。
fn queued(parallel: usize) -> (TransferEngine, std::sync::mpsc::Receiver<TransferRequest>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let runner: TaskRunner = Arc::new(move |req| {
        tx.send(req).unwrap();
        Box::pin(std::future::pending())
    });
    (
        TransferEngine::new(tokio::runtime::Handle::current(), runner, parallel),
        rx,
    )
}
fn complete(req: &TransferRequest, result: Result<u64, String>) {
    let progress = &req.progress;
    progress
        .inner
        .complete(progress.id, progress.attempt, result);
}

#[test]
fn activity_is_interval_union_and_notification_threshold_is_inclusive() {
    let mut batch = Batch::new("batch".into(), &item("one").kind, 3, None);
    let t = Instant::now();
    batch.start(t);
    batch.start(t + Duration::from_secs(3));
    batch.stop(t + Duration::from_secs(11));
    batch.stop(t + Duration::from_secs(20));
    batch.start(t + Duration::from_secs(200));
    batch.stop(t + Duration::from_secs(210));
    let mut s = batch.summary;
    assert_eq!(s.running_millis, 30_000);
    s.counts.completed = 3;
    for (ms, notify) in [
        (29_000, false),
        (29_999, false),
        (30_000, true),
        (31_000, true),
    ] {
        s.running_millis = ms;
        assert_eq!(s.should_notify(false), notify);
        assert!(!s.should_notify(true));
    }
    s.counts.cancelled = 1;
    assert!(!s.should_notify(false));
    s.counts.completed = 0;
    assert!(!s.should_notify(false));
    s.counts.skipped = 1;
    assert!(s.should_notify(true));
    s.counts.failed = 1;
    s.counts.skipped = 0;
    assert!(s.should_notify(true));
    s.is_retry = true;
    assert!(!s.should_notify(false));
    s.is_retry = false;
    s.legacy = true;
    assert!(!s.should_notify(false));
}

#[tokio::test]
async fn hundreds_of_callbacks_settle_once_and_retry_only_structured_failures() {
    let (engine, rx) = queued(4);
    let ids = engine
        .enqueue_batch(
            (0..100)
                .map(|i| {
                    let file = item(&i.to_string());
                    if i == 99 {
                        file.skipped("超限")
                    } else {
                        file
                    }
                })
                .collect(),
        )
        .unwrap();
    for i in 0..99 {
        let req = rx.try_recv().unwrap();
        assert!(engine.drain_settled().is_empty());
        if i < 96 {
            complete(&req, Ok(20));
        } else {
            req.progress.mark_retryable();
            complete(&req, Err("服务端明确拒绝".into()));
        }
        complete(&req, Ok(999));
    }
    let summaries = engine.drain_settled();
    assert_eq!(summaries.len(), 1);
    assert_eq!(
        summaries[0].counts,
        BatchCounts {
            completed: 96,
            failed: 3,
            skipped: 1,
            cancelled: 0
        }
    );
    assert_eq!(engine.clear_completed(), 96);
    assert_eq!(engine.snapshot()[0].prior.completed, 96);
    let child = engine.retry_failed(&ids[96..]).unwrap();
    assert_eq!(child.len(), 3);
    assert!(engine.retry_failed(&ids[96..]).unwrap().is_empty());
    for _ in &child {
        let req = rx.try_recv().unwrap();
        assert!(req.is_retry);
        complete(&req, Ok(22));
    }
    let retry = engine.drain_settled().pop().unwrap();
    assert_eq!(retry.retry_successes, 3);
    assert_eq!(retry.retry_sources, vec![summaries[0].batch_id.clone()]);
    assert_ne!(retry.batch_id, summaries[0].batch_id);
    assert_eq!(engine.clear_completed(), 6);
    let rows = engine.snapshot();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, TransferState::Skipped);
    assert_eq!(rows[0].prior.completed, 99);
    assert!(engine.drain_settled().is_empty());
}

#[tokio::test]
async fn cancelling_retry_unlocks_only_last_leaf_and_early_retry_updates_checkpoint() {
    let (e, rx) = queued(2);
    let ids = e.enqueue_batch(vec![item("old"), item("running")]).unwrap();
    let old = rx.try_recv().unwrap();
    let _running = rx.try_recv().unwrap();
    old.progress.mark_retryable();
    complete(&old, Err("fail".into()));
    let retry = e.retry_failed(&ids).unwrap();
    let stale = rx.try_recv().unwrap();
    assert!(e.cancel(retry[0]));
    assert!(e.snapshot()[0].retryable);
    complete(&stale, Ok(1));
    let retry = e.retry_failed(&ids).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("fail".into()));
    assert!(e.retry_failed(&ids).unwrap().is_empty());
    assert_eq!(e.retry_failed(&retry).unwrap().len(), 1);
    complete(&rx.try_recv().unwrap(), Ok(2));
    assert_eq!(e.snapshot()[0].retry_status, Some(RetryStatus::Completed));
    e.hold_for_exit();
    let cp = e.checkpoints().unwrap();
    assert_eq!(cp.len(), 1);
    assert_eq!(cp[0].checkpoint.prior.completed, 1);
    assert_eq!(cp[0].checkpoint.prior.failed, 0);
    assert!(e.cancel(ids[1]));
    let results = e.drain_settled();
    assert_eq!(results.len(), 4);
    assert_eq!(results.last().unwrap().counts.completed, 1);
}

#[tokio::test]
async fn exit_and_network_holds_are_independent_and_bulk_operations_are_atomic() {
    let (e, rx) = queued(1);
    let ids = e
        .enqueue_batch(vec![item("a"), item("b"), item("c")])
        .unwrap();
    let stale = rx.try_recv().unwrap();
    assert!(e.pause(ids[1]));
    e.hold_for_exit();
    e.resume_all();
    assert!(rx.try_recv().is_err());
    e.suspend_all();
    e.release_exit_hold();
    assert!(rx.try_recv().is_err());
    assert_eq!(e.snapshot()[0].state, TransferState::Waiting);
    assert_eq!(e.snapshot()[1].state, TransferState::Paused);
    e.resume_all();
    let _new = rx.try_recv().unwrap();
    stale.progress.mark_retryable();
    stale.progress.report(100, None);
    complete(&stale, Err("网络已改变".into()));
    assert_eq!(e.snapshot()[0].bytes_done, 0);
    assert_eq!(e.pause_all(), 2);
    assert!(rx.try_recv().is_err());
    assert_eq!(e.resume_paused(), 3);
    assert_eq!(e.cancel_many(&[ids[0], ids[1], ids[1], ids[2]]), 3);
    assert_eq!(rx.try_iter().count(), 1);
    assert_eq!(e.drain_settled()[0].counts.cancelled, 3);
}

#[tokio::test]
async fn terminal_text_callbacks_survive_fast_clear_removal_and_account_deletion() {
    let (e, rx) = queued(1);
    let id = e.enqueue_batch(vec![item("text").text_save()]).unwrap()[0];
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("fail".into()));
    assert!(e.retry_failed(&[id]).unwrap().is_empty());
    assert!(e.remove(id));
    e.enqueue_batch(vec![item("text2").text_save()]).unwrap();
    complete(&rx.try_recv().unwrap(), Ok(4));
    assert_eq!(e.clear_completed(), 1);
    assert!(e.drain_uploaded_objects().is_empty());
    e.enqueue_batch(vec![item("text3").text_save()]).unwrap();
    let req = rx.try_recv().unwrap();
    assert_eq!(e.remove_account("a").len(), 3);
    complete(&req, Ok(5));
    let states: Vec<_> = e
        .drain_terminal_saves()
        .iter()
        .map(|row| row.state)
        .collect();
    assert_eq!(
        states,
        vec![
            TransferState::Failed,
            TransferState::Completed,
            TransferState::Cancelled
        ]
    );
    assert!(e.drain_terminal_saves().is_empty());
    assert!(e.drain_settled().is_empty());
    assert!(e.snapshot().is_empty());
}

#[tokio::test]
async fn download_commit_rejects_stale_attempts_and_replaces_once() {
    let (e, rx) = queued(1);
    let path = std::env::current_exe().unwrap();
    let identity = DownloadIdentity::file(&path).unwrap();
    let mut task = TransferItem::new(
        TransferKind::Download {
            account_id: "a".into(),
            bucket: "b".into(),
            key: "file".into(),
            dest: "file".into(),
        },
        "file",
    )
    .download_plan(DownloadPlan {
        replace: Some(identity.clone()),
        ..Default::default()
    });
    task.download_plan.directory = Some(path.parent().unwrap().into());
    let id = e.enqueue_batch(vec![task]).unwrap()[0];
    let first = rx.try_recv().unwrap();
    assert!(first.download_plan.replace.is_some());
    assert!(e.pause(id));
    assert!(e.resume(id));
    assert!(!first.progress.begin_download_commit());
    let req = rx.try_recv().unwrap();
    assert!(req.download_plan.replace.is_none());
    assert!(req.restarted);
    req.progress.begin_io().unwrap();
    assert!(req.progress.begin_download_commit());
    assert!(!e.cancel(id));
    assert!(!e.pause(id));
    e.hold_for_exit();
    assert!(e.checkpoints().is_err());
    req.progress
        .set_download_path(path.clone(), identity.clone());
    complete(&req, Ok(32));
    assert_eq!(e.snapshot()[0].downloaded, Some((path, identity)));
    assert!(e.drain_uploaded_objects().is_empty());
    assert!(e.remove(id));
}

#[tokio::test]
async fn source_and_account_change_refused_and_unknown_errors_never_retried() {
    let (e, rx) = queued(1);
    let mut account = Account {
        id: "a".into(),
        name: "test".into(),
        provider: object_storage_domain::ProviderKind::Qiniu,
        access_key: "key".into(),
        created_at_millis: 1,
    };
    let meta = std::env::current_exe().unwrap().metadata().unwrap();
    let ids = e
        .enqueue_batch(vec![
            item("file")
                .for_account(&account)
                .with_source_metadata(&meta),
        ])
        .unwrap();
    let req = rx.try_recv().unwrap();
    assert!(req.progress.validate_source(&account, Some(&meta)).is_ok());
    let other = std::fs::metadata("Cargo.toml").unwrap();
    assert!(
        req.progress
            .validate_source(&account, Some(&other))
            .is_err()
    );
    account.access_key = "other".into();
    assert!(req.progress.validate_source(&account, Some(&meta)).is_err());
    complete(&req, Err("503 看似可重试的原始文字".into()));
    assert!(e.retry_failed(&ids).unwrap().is_empty());
}

#[tokio::test]
async fn retry_mixed_generations_preserves_each_lineage_and_scope() {
    let (e, rx) = queued(4);
    let ids = e.enqueue_batch(vec![item("one"), item("two")]).unwrap();
    let other = e.enqueue_batch(vec![item("other")]).unwrap()[0];
    for _ in 0..3 {
        let req = rx.try_recv().unwrap();
        req.progress.mark_retryable();
        complete(&req, Err("retry".into()));
    }
    let child = e.retry_failed(&ids[..1]).unwrap()[0];
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("retry".into()));
    let selected = e.retry_failed(&[ids[1], child, child, other]).unwrap();
    assert_eq!(selected.len(), 2);
    assert_eq!(e.retry_failed(&[other]).unwrap().len(), 1);
    assert!(e.retry_failed(&ids).unwrap().is_empty());
    assert_eq!(e.cancel_many(&selected), 2);
    assert_eq!(e.retry_failed(&[child, ids[1]]).unwrap().len(), 2);
}

#[tokio::test]
async fn invalid_retry_checkpoint_is_refused_before_any_item_starts() {
    let (e, rx) = queued(2);
    let ids = e.enqueue_batch(vec![item("one"), item("two")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("fail".into()));
    e.retry_failed(&ids).unwrap();
    e.hold_for_exit();
    let mut rows = e.checkpoints().unwrap();
    let (second, requests) = queued(2);
    assert!(second.prepare_restore(e.checkpoints().unwrap()).is_ok());
    rows[0].checkpoint.prior.failed = 0;
    assert!(second.prepare_restore(rows).is_err());
    assert!(requests.try_recv().is_err());
    assert!(second.snapshot().is_empty());
}

#[tokio::test]
async fn changing_a_known_region_is_refused() {
    let (e, rx) = queued(1);
    let ids = e.enqueue_batch(vec![item("upload")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.validate_region(Some("region-1")).unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("retry".into()));
    e.retry_failed(&ids).unwrap();
    let req = rx.try_recv().unwrap();
    assert!(req.progress.validate_region(Some("region-2")).is_err());
    assert!(req.progress.validate_region(None).is_err());
    assert!(req.progress.validate_region(Some("region-1")).is_ok());
}

#[tokio::test]
async fn sensitive_errors_never_reach_task_or_text_save_callbacks() {
    let (e, rx) = queued(1);
    for detail in [
        "https://private.invalid/object?token=secret",
        "Authorization: Qiniu secret\ncontent",
        "custom Bearer secret",
        r#"{"accessKey": "secret"}"#,
        "q-signature=secret",
    ] {
        e.enqueue_batch(vec![item("save").text_save()]).unwrap();
        let req = rx.try_recv().unwrap();
        complete(&req, Err(format!("认证失败：{detail}；RequestId=rid-42")));
        let task = e.drain_terminal_saves().pop().unwrap();
        let error = task.error.unwrap();
        assert!(!error.contains("secret"));
        assert!(error.contains("认证失败"));
        assert!(error.ends_with("RequestId=rid-42"));
        assert_eq!(e.snapshot().last().unwrap().error.as_ref(), Some(&error));
    }
    let normal =
        "认证失败（AccessKey/SecretKey 错误或无权限）: [SignatureDoesNotMatch]；RequestId=abc";
    e.enqueue_batch(vec![item("normal")]).unwrap();
    complete(&rx.try_recv().unwrap(), Err(normal.into()));
    assert_eq!(e.snapshot().last().unwrap().error.as_deref(), Some(normal));
}

#[tokio::test]
async fn restored_activity_continues_without_replaying_legacy_or_skipped_only_batches() {
    let (e, rx) = queued(1);
    e.enqueue_batch(vec![item("too-large").skipped("超限")])
        .unwrap();
    let skipped = e.drain_settled().pop().unwrap();
    assert_eq!(skipped.running_millis, 0);
    assert!(!skipped.should_notify(false));
    assert!(rx.try_recv().is_err());
    e.suspend_all();
    e.enqueue_batch(vec![item("resume")]).unwrap();
    for legacy in [false, true] {
        let mut saved = e.checkpoints().unwrap();
        saved[0].checkpoint.running_millis = 30_000;
        saved[0].checkpoint.legacy = legacy;
        let (new, requests) = queued(1);
        let plan = new.prepare_restore(saved).unwrap();
        assert_eq!(new.restore(plan), 1);
        let req = requests.try_recv().unwrap();
        assert!(req.restored);
        complete(&req, Ok(1));
        let summary = new.drain_settled().pop().unwrap();
        assert!(summary.running_millis >= 30_000);
        assert_eq!(summary.should_notify(false), !legacy);
    }
}

#[tokio::test]
async fn preflight_does_not_start_the_clock_and_stale_attempt_cannot_start_it() {
    let (e, rx) = queued(1);
    let ids = e.enqueue_batch(vec![item("preflight")]).unwrap();
    let stale = rx.try_recv().unwrap();
    assert!(e.pause(ids[0]));
    assert!(e.resume(ids[0]));
    let req = rx.try_recv().unwrap();
    assert!(stale.progress.begin_io().is_err());
    assert!(req.progress.begin_upload_commit().is_err());
    tokio::time::sleep(Duration::from_millis(5)).await;
    complete(&req, Err("账号不可用".into()));
    assert_eq!(e.drain_settled()[0].running_millis, 0);
    e.enqueue_batch(vec![item("actual")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.begin_io().unwrap();
    assert!(req.progress.begin_io().is_err());
    tokio::time::sleep(Duration::from_millis(5)).await;
    complete(&req, Ok(4));
    assert!(e.drain_settled()[0].running_millis >= 1);
}

#[tokio::test]
async fn exit_freeze_rejects_submissions_without_consuming_retry_or_text_save() {
    let (e, rx) = queued(1);
    let ids = e.enqueue_batch(vec![item("recoverable")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("限流".into()));
    e.hold_for_exit();
    assert!(e.enqueue_batch(vec![item("edited").text_save()]).is_err());
    assert!(
        e.enqueue_download("a", "b", "file", "file".into(), "file")
            .is_err()
    );
    assert!(
        e.enqueue_upload("a", "b", "file", "file".into(), "file")
            .is_err()
    );
    assert!(e.retry_failed(&ids).is_err());
    assert!(e.drain_terminal_saves().is_empty());
    let rows = e.snapshot();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].retryable);
    assert!(rx.try_recv().is_err());
    e.release_exit_hold();
    assert_eq!(e.retry_failed(&ids).unwrap().len(), 1);
}

#[tokio::test]
async fn upload_final_chunk_cannot_be_cancelled_or_retried_before_acknowledgement() {
    let (e, rx) = queued(1);
    let ids = e.enqueue_batch(vec![item("final")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.begin_io().unwrap();
    req.progress.begin_upload_commit().unwrap();
    assert!(req.progress.begin_upload_commit().is_err());
    assert!(e.snapshot()[0].committing);
    assert!(!e.pause(ids[0]));
    assert_eq!(e.pause_all(), 0);
    assert_eq!(e.cancel_many(&ids), 0);
    assert!(!e.remove(ids[0]));
    e.suspend_all();
    assert!(!e.inner.lock().tasks[&ids[0]].counting_io);
    e.hold_for_exit();
    e.resume_all();
    assert!(!e.inner.lock().tasks[&ids[0]].counting_io);
    assert!(e.checkpoints().is_err());
    e.release_exit_hold();
    assert!(e.inner.lock().tasks[&ids[0]].counting_io);
    assert!(rx.try_recv().is_err());
    req.progress.mark_retryable();
    complete(
        &req,
        Err("网络错误: https://private.invalid/?token=abcdef".into()),
    );
    let row = e.snapshot().pop().unwrap();
    assert!(!row.committing);
    assert_eq!(row.state, TransferState::Failed);
    let error = row.error.unwrap();
    assert!(error.starts_with("结果尚未确认，请核对云端"));
    assert!(!error.contains("abcdef"));
    assert!(!row.retryable);
    assert!(e.retry_failed(&ids).unwrap().is_empty());
    assert_eq!(e.drain_settled()[0].counts.failed, 1);
}

#[tokio::test]
async fn account_delete_does_not_report_false_cancellation_for_inflight_text_commit() {
    let (e, rx) = queued(2);
    e.enqueue_batch(vec![item("snapshot").text_save()]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.begin_io().unwrap();
    req.progress.begin_upload_commit().unwrap();
    e.remove_account("a");
    assert!(e.snapshot().is_empty());
    assert!(e.drain_terminal_saves().is_empty());
    complete(&req, Ok(0));
    assert_eq!(e.drain_terminal_saves()[0].state, TransferState::Completed);
    assert!(e.drain_settled().is_empty());
    assert_eq!(e.inner.lock().running, 0);
}

#[tokio::test]
async fn cancel_winning_before_final_chunk_refuses_remote_commit() {
    let (e, rx) = queued(1);
    let ids = e.enqueue_batch(vec![item("cancel-first")]).unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.begin_io().unwrap();
    assert!(e.cancel(ids[0]));
    assert!(req.progress.begin_upload_commit().is_err());
    complete(&req, Ok(20));
    assert_eq!(e.snapshot()[0].state, TransferState::Cancelled);
    assert!(e.drain_uploaded_objects().is_empty());
}

#[tokio::test]
async fn held_exit_cannot_race_the_restore_transaction_or_drop_accepted_rows() {
    let (e, rx) = queued(1);
    let (old, _) = queued(1);
    old.suspend_all();
    old.enqueue_batch(vec![item("restored")]).unwrap();
    let plan = e.prepare_restore(old.checkpoints().unwrap()).unwrap();
    assert!(e.prepare_restore(old.checkpoints().unwrap()).is_err());
    assert!(e.checkpoints().is_err());
    drop(plan);
    let plan = e.prepare_restore(old.checkpoints().unwrap()).unwrap();
    e.hold_for_exit();
    assert!(e.checkpoints().is_err());
    assert_eq!(e.restore(plan), 1);
    assert_eq!(e.checkpoints().unwrap().len(), 1);
    assert!(rx.try_recv().is_err());
    assert!(e.prepare_restore(Vec::new()).is_err());
    e.release_exit_hold();
    assert!(rx.try_recv().unwrap().restored);
}

#[tokio::test]
async fn editor_writes_are_exclusive_across_enqueue_pause_retry_and_restore() {
    let (e, rx) = queued(2);
    let failed = e.enqueue_batch(vec![item("same")]).unwrap();
    let request = rx.try_recv().unwrap();
    request.progress.mark_retryable();
    complete(&request, Err("限流".into()));
    let save = e.enqueue_batch(vec![item("same").text_save()]).unwrap()[0];
    assert!(e.pause(save));
    assert!(e.retry_failed(&failed).is_err());
    assert!(
        e.enqueue_batch(vec![item("different"), item("same")])
            .is_err()
    );
    assert!(e.enqueue_batch(vec![item("same").text_save()]).is_err());
    assert_eq!(e.snapshot().len(), 2);
    let saved = e.checkpoints().unwrap();
    let second_snapshot = e.checkpoints().unwrap();
    assert!(e.cancel(save));
    let retry = e.retry_failed(&failed).unwrap()[0];
    assert!(e.enqueue_batch(vec![item("same").text_save()]).is_err());
    assert!(e.cancel(retry));
    let (e, _rx) = queued(2);
    let conflicting = e.enqueue_batch(vec![item("same")]).unwrap()[0];
    assert!(
        matches!(e.prepare_restore(second_snapshot),Err(reason) if reason.contains("同一对象"))
    );
    assert!(e.cancel(conflicting));
    let plan = e.prepare_restore(saved).unwrap();
    assert!(e.enqueue_batch(vec![item("same")]).is_err());
    assert_eq!(e.restore(plan), 1);
    assert!(e.enqueue_batch(vec![item("same")]).is_err());
    assert!(
        e.enqueue_batch(vec![item("same").skipped("超过限制")])
            .is_ok()
    );
    assert!(
        e.enqueue_upload("other", "b", "same", "s".into(), "s")
            .is_ok()
    );
    assert!(
        e.enqueue_batch(vec![item("new").text_save(), item("new")])
            .is_err()
    );
}

#[tokio::test]
async fn progress_updates_coalesce_but_do_not_mask_queue_or_commit_changes() {
    let (engine, rx) = queued(2);
    let ids = engine.enqueue_batch(vec![item("a"), item("b")]).unwrap();
    let a = rx.try_recv().unwrap();
    let b = rx.try_recv().unwrap();
    a.progress.begin_io().unwrap();
    b.progress.begin_io().unwrap();
    a.progress.report(1, Some(100));
    assert!(engine.take_progress().is_none());
    assert_eq!(engine.take_snapshot().len(), 2);
    b.progress.report(10, Some(100));
    b.progress.report(24, Some(100));
    let snapshot = engine.snapshot();
    assert_eq!(snapshot[1].bytes_done, 24);
    assert_eq!(
        engine.take_progress(),
        Some(vec![ProgressUpdate {
            speed: snapshot[1].speed,
            id: ids[1],
            done: 24,
            total: Some(100)
        }])
    );
    assert_eq!(engine.take_progress(), Some(vec![]));
    b.progress.begin_upload_commit().unwrap();
    a.progress.report(100, Some(100));
    assert!(engine.take_progress().is_none());
    assert!(engine.take_snapshot()[1].committing);
    complete(&b, Ok(100));
    assert!(engine.take_progress().is_none());
    assert_eq!(engine.take_snapshot()[1].state, TransferState::Completed);
}

#[tokio::test]
async fn restored_retries_replace_exactly_one_prior_failure_in_an_active_parent() {
    let (engine, rx) = queued(3);
    let ids = engine
        .enqueue_batch(vec![item("one"), item("two"), item("paused")])
        .unwrap();
    let root = engine.snapshot()[0].batch_id.clone();
    for _ in 0..2 {
        let req = rx.try_recv().unwrap();
        req.progress.mark_retryable();
        complete(&req, Err("限流".into()));
    }
    drop(rx.try_recv().unwrap());
    assert!(engine.pause(ids[2]));
    engine.retry_failed(&ids).unwrap();
    complete(&rx.try_recv().unwrap(), Ok(1));
    engine.hold_for_exit();
    // 一项已补传、另一项尚未完成。两条失败名额都还留在原始检查点。
    let cp = engine.checkpoints().unwrap();
    assert_eq!(cp[0].checkpoint.prior.failed, 2);
    let (fresh, rx2) = queued(2);
    fresh.restore(fresh.prepare_restore(cp).unwrap());
    let rows = fresh.take_snapshot();
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row.batch_id == root && row.prior.completed == 1 && row.prior.failed == 0)
    );
    let req = rx2.try_recv().unwrap();
    assert_eq!(req.key, "two");
    complete(&req, Ok(4));
    assert!(
        fresh
            .snapshot()
            .iter()
            .all(|row| row.prior.failed == 0 && row.batch_id == root)
    );
    fresh.hold_for_exit();
    let next = fresh.checkpoints().unwrap();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].checkpoint.prior.completed, 2);
    assert_eq!(next[0].checkpoint.prior.failed, 0);
    fresh.release_exit_hold();
    assert!(fresh.cancel(rows[0].id));
    assert_eq!(fresh.clear_completed(), 1);
    let visible = fresh.snapshot();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].prior.completed, 2);
}

#[tokio::test]
async fn cancelled_restored_retry_reveals_the_issue_and_retains_original_history_scope() {
    let (engine, rx) = queued(2);
    let ids = engine
        .enqueue_batch(vec![item("failed"), item("done")])
        .unwrap();
    let req = rx.try_recv().unwrap();
    req.progress.mark_retryable();
    complete(&req, Err("限流".into()));
    complete(&rx.try_recv().unwrap(), Ok(4));
    let history = engine.drain_settled();
    let root = history[0].batch_id.clone();
    engine.retry_failed(&ids).unwrap();
    engine.hold_for_exit();
    let (fresh, rx) = queued(2);
    let plan = fresh
        .prepare_restore(engine.checkpoints().unwrap())
        .unwrap();
    fresh.restore_with_history(plan, &history);
    let row = fresh.take_snapshot().pop().unwrap();
    assert_eq!(row.batch_id, root);
    assert_eq!(row.prior.completed, 1);
    assert_eq!(row.prior.failed, 0);
    drop(rx.try_recv().unwrap());
    assert!(fresh.cancel(row.id));
    let restored = fresh.snapshot().pop().unwrap();
    assert_eq!(restored.state, TransferState::Failed);
    assert!(restored.retryable);
    assert!(restored.error.as_ref().unwrap().contains("取消重试"));
    assert_eq!(fresh.retry_failed(&[row.id]).unwrap().len(), 1);
    complete(&rx.try_recv().unwrap(), Ok(3));
    let events = fresh.drain_settled();
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|event| !event.should_notify(false)));
    assert_eq!(events[1].retry_sources.last(), Some(&root));
    assert_eq!(events[1].retry_successes, 1);
    assert_eq!(fresh.clear_completed(), 2);
    assert!(fresh.snapshot().is_empty());
}

#[tokio::test]
async fn interruptions_keep_per_file_positions_without_faking_resumed_bytes() {
    let (engine, rx) = queued(2);
    let ids = engine.enqueue_batch(vec![item("a"), item("b")]).unwrap();
    let first = rx.try_recv().unwrap();
    let other = rx.try_recv().unwrap();
    first.progress.report(50, Some(100));
    other.progress.report(17, None);
    assert!(engine.pause(ids[0]));
    let last = InterruptedProgress {
        done: 50,
        total: Some(100),
    };
    assert_eq!(engine.snapshot()[0].interrupted, Some(last));
    assert!(engine.resume(ids[0]));
    let next = rx.try_recv().unwrap();
    assert!(next.restarted);
    first.progress.report(99, Some(100));
    assert_eq!(engine.snapshot()[0].bytes_done, 0);
    assert_eq!(engine.snapshot()[0].interrupted, Some(last));
    next.progress.report(23, Some(100));
    assert!(engine.pause(ids[0]));
    engine.hold_for_exit();
    let (fresh, restored) = queued(2);
    let rows = engine.checkpoints().unwrap();
    assert_eq!(rows[0].checkpoint.interrupted.unwrap().done, 23);
    assert_eq!(rows[1].checkpoint.interrupted.unwrap().total, None);
    let mut corrupt = engine.checkpoints().unwrap();
    corrupt[0].checkpoint.interrupted.as_mut().unwrap().done = 101;
    assert!(fresh.prepare_restore(corrupt).is_err());
    fresh.restore(fresh.prepare_restore(rows).unwrap());
    let current = fresh.snapshot();
    assert_eq!(current[0].state, TransferState::Paused);
    assert_eq!(
        (current[0].bytes_done, current[0].bytes_total),
        (23, Some(100))
    );
    assert_eq!(current[1].state, TransferState::Running);
    assert_eq!(current[1].bytes_done, 0);
    assert_eq!(
        current[1].interrupted,
        Some(InterruptedProgress {
            done: 17,
            total: None
        })
    );
    assert!(restored.try_recv().unwrap().restored);
    assert!(fresh.resume(current[0].id));
    let again = restored.try_recv().unwrap();
    again.progress.report(5, Some(100));
    assert_eq!(fresh.snapshot()[0].bytes_done, 5);
    assert_eq!(fresh.snapshot()[0].interrupted.unwrap().done, 23);
    complete(&again, Ok(100));
    assert!(fresh.snapshot()[0].interrupted.is_none());
}

#[tokio::test]
async fn clear_ended_preserves_active_batches_and_pending_retries() {
    let (e, rx) = queued(4);
    let ids = e
        .enqueue_batch(vec![
            item("fail"),
            item("skipped").skipped("skip"),
            item("cancel"),
        ])
        .unwrap();
    let failed = rx.try_recv().unwrap();
    let _cancel = rx.try_recv().unwrap();
    let batch = e.snapshot()[0].batch_id.clone();
    failed.progress.mark_retryable();
    complete(&failed, Err("offline".into()));
    assert!(e.pause(ids[2]));
    let selected = std::slice::from_ref(&batch);
    assert!(e.clear_ended_batches(selected).unwrap().is_empty());
    assert!(e.cancel(ids[2]));
    assert!(
        e.clear_ended_batches(selected).unwrap().is_empty(),
        "先保存结算事件"
    );
    assert_eq!(e.drain_settled().len(), 1);
    let retry = e.retry_failed(&ids).unwrap();
    let req = rx.try_recv().unwrap();
    assert!(e.clear_ended_batches(selected).unwrap().is_empty());
    assert!(e.pause(retry[0]));
    assert!(e.clear_ended_batches(selected).unwrap().is_empty());
    assert!(e.cancel(retry[0]));
    complete(&req, Ok(999));
    e.drain_settled();
    let active = e.enqueue_batch(vec![item("unrelated")]).unwrap();
    assert_eq!(e.clear_ended_batches(selected).unwrap(), selected);
    assert_eq!(e.snapshot().len(), 1);
    assert_eq!(e.snapshot()[0].id, active[0]);
    assert!(e.retry_failed(&ids).unwrap().is_empty());
    assert!(e.cancel(active[0]));
    let ended = e.drain_settled().pop().unwrap().batch_id;
    let all = [ended.clone(), "only-history".to_string()];
    assert_eq!(e.clear_ended_batches(&all).unwrap().len(), 2);
    assert!(e.snapshot().is_empty());
    e.hold_for_exit();
    assert!(e.clear_ended_batches(&all).is_err());
}

#[tokio::test]
async fn rebind_requires_source_issue_confirmation_and_cannot_bypass_a_commit() {
    let (e, rx) = queued(2);
    let file = std::env::current_exe().unwrap().metadata().unwrap();
    let id = e.enqueue_batch(vec![item("a")]).unwrap()[0];
    let failed = rx.try_recv().unwrap();
    failed.progress.mark_upload_source_issue();
    failed.progress.mark_retryable();
    complete(&failed, Err("source changed".into()));
    assert!(e.snapshot()[0].source_issue);
    assert!(e.retry_failed(&[id]).unwrap().is_empty());
    assert!(
        e.resubmit_upload(id, &std::fs::metadata(".").unwrap())
            .is_err()
    );
    let child = e.resubmit_upload(id, &file).unwrap()[0];
    assert!(e.resubmit_upload(id, &file).unwrap().is_empty());
    let first = rx.try_recv().unwrap();
    assert!(first.is_retry && !first.is_text_save);
    assert_eq!(first.key, failed.key);
    assert_eq!(first.dest, failed.dest);
    first
        .progress
        .validate_upload_handle(&(&file).into())
        .unwrap();
    assert!(e.cancel(child));
    assert!(e.retry_failed(&[id]).unwrap().is_empty());
    let child = e.resubmit_upload(id, &file).unwrap()[0];
    let attempt = rx.try_recv().unwrap();
    attempt.progress.begin_io().unwrap();
    attempt.progress.begin_upload_commit().unwrap();
    attempt.progress.mark_upload_source_issue();
    complete(&attempt, Err("ambiguous".into()));
    assert!(e.resubmit_upload(child, &file).unwrap().is_empty());
    assert!(e.resubmit_upload(id, &file).unwrap().is_empty());
    let draft = e.enqueue_batch(vec![item("text").text_save()]).unwrap()[0];
    let save = rx.try_recv().unwrap();
    save.progress.mark_upload_source_issue();
    complete(&save, Err("changed".into()));
    assert!(e.resubmit_upload(draft, &file).unwrap().is_empty());
}

#[tokio::test]
async fn uploaded_objects_survive_coalescing_and_clear_without_replaying_stale_attempts() {
    let (e, rx) = queued(2);
    let account = Account {
        id: "a".into(),
        name: "test".into(),
        provider: object_storage_domain::ProviderKind::Qiniu,
        access_key: "test-only".into(),
        created_at_millis: 1,
    };
    let ids = e
        .enqueue_batch(vec![
            item("folder/a (1).txt").for_account(&account),
            item("b"),
            item("skip").skipped("超限"),
        ])
        .unwrap();
    let stale = rx.try_recv().unwrap();
    let b = rx.try_recv().unwrap();
    assert!(e.pause(ids[0]));
    assert!(e.resume(ids[0]));
    let a = rx.try_recv().unwrap();
    a.progress.validate_region(Some("example")).unwrap();
    complete(&stale, Ok(0));
    assert!(e.drain_uploaded_objects().is_empty());
    complete(&a, Ok(4));
    complete(&a, Ok(4));
    // 第一项在整批结算前已经可见。即使先有一次快照，进度快路径也不能跳过它。
    assert!(e.drain_settled().is_empty());
    e.take_snapshot();
    b.progress.report(1, Some(10));
    assert!(e.take_progress().is_none());
    assert_eq!(
        e.drain_uploaded_objects(),
        vec![UploadedObject {
            task_id: ids[0],
            account: UploadAccount::from(&account),
            bucket: "b".into(),
            region: Some("example".into()),
            key: "folder/a (1).txt".into(),
            single: false,
        }]
    );
    assert_eq!(e.take_progress().unwrap().len(), 1);
    b.progress.mark_retryable();
    complete(&b, Err("限流".into()));
    assert!(e.drain_uploaded_objects().is_empty());
    assert_eq!(e.retry_failed(&ids).unwrap().len(), 1);
    complete(&rx.try_recv().unwrap(), Ok(10));
    e.enqueue_batch(vec![item("other")]).unwrap();
    complete(&rx.try_recv().unwrap(), Ok(0));
    e.drain_settled();
    assert!(e.clear_completed() > 0);
    let events = e.drain_uploaded_objects();
    assert_eq!(
        events.iter().map(|v| v.key.as_str()).collect::<Vec<_>>(),
        ["b", "other"]
    );
    assert!(events.iter().all(|v| v.single));
    assert!(e.drain_uploaded_objects().is_empty());
}

#[tokio::test]
async fn uploaded_objects_use_restored_batch_counts_and_never_replay_prior_successes() {
    let (old, rx) = queued(2);
    old.enqueue_batch(vec![item("one"), item("two")]).unwrap();
    complete(&rx.try_recv().unwrap(), Ok(2));
    let second = rx.try_recv().unwrap();
    second.progress.validate_region(Some("region")).unwrap();
    old.hold_for_exit();
    let (fresh, restored) = queued(1);
    fresh.restore(fresh.prepare_restore(old.checkpoints().unwrap()).unwrap());
    assert!(fresh.drain_uploaded_objects().is_empty());
    complete(&restored.try_recv().unwrap(), Ok(4));
    let events = fresh.drain_uploaded_objects();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].key, "two");
    assert_eq!(events[0].region.as_deref(), Some("region"));
    assert!(!events[0].single);
}

#[tokio::test]
async fn uploaded_objects_for_removed_account_exclude_pending_and_inflight_commits() {
    let (e, rx) = queued(2);
    e.enqueue_batch(vec![item("done"), item("committing")])
        .unwrap();
    e.enqueue_upload("other", "b", "keep", "source".into(), "keep")
        .unwrap();
    complete(&rx.try_recv().unwrap(), Ok(1));
    let committing = rx.try_recv().unwrap();
    committing.progress.begin_io().unwrap();
    committing.progress.begin_upload_commit().unwrap();
    complete(&rx.try_recv().unwrap(), Ok(2));
    e.remove_account("a");
    complete(&committing, Ok(3));
    let events = e.drain_uploaded_objects();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].account.id, "other");
}

#[tokio::test]
async fn pending_screenshot_name_holds_source_but_no_slot_or_reusable_authority() {
    let (engine, rx) = queued(1);
    let id = engine.enqueue_batch(vec![item("doc/screen.png")]).unwrap()[0];
    let other = engine.enqueue_batch(vec![item("other")]).unwrap()[0];
    let original = rx.try_recv().unwrap();
    original.progress.require_name_confirmation().unwrap();
    assert!(engine.snapshot()[0].needs_name_confirmation);
    assert!(!engine.resume(id));
    assert_eq!(engine.resume_paused(), 0);
    assert_eq!(rx.try_recv().unwrap().key, "other");
    assert!(engine.referenced_upload_paths().contains(&original.dest));
    assert!(engine.cancel(other));
    let confirm = |name: &str| engine.confirm_upload_name(id, "doc/screen.png", name.to_string());
    assert!(confirm("doc/screen.png").is_err());
    assert!(confirm("other/screen-1.png").is_err());
    assert!(confirm("doc/screen-1.png").is_ok());
    assert!(confirm("doc/screen-2.png").is_err());
    let next = rx.try_recv().unwrap();
    assert_eq!(next.key, "doc/screen-1.png");
    assert!(next.name_confirmed);
    assert!(original.progress.begin_io().is_err());
    engine.suspend_all();
    engine.resume_all();
    let retry = rx.try_recv().unwrap();
    assert!(!retry.name_confirmed);
    retry.progress.require_name_confirmation().unwrap();
    assert!(engine.checkpoints().unwrap()[0].paused);
    assert!(engine.cancel(id));
    assert!(engine.referenced_upload_paths().is_empty());
}

#[tokio::test]
async fn only_confirmed_conflicts_renumber_and_keep_the_final_identity() {
    let (engine, rx) = queued(1);
    let id = engine
        .enqueue_batch(vec![item("doc/x.png").confirmed_name()])
        .unwrap()[0];
    let a = rx.try_recv().unwrap();
    assert!(a.name_confirmed);
    a.progress.begin_io().unwrap();
    a.progress.begin_upload_commit().unwrap();
    a.progress.reject_occupied_screenshot_name().unwrap();
    complete(&a, Err("duplicate".into()));
    let b = rx.try_recv().unwrap();
    assert!(!b.name_confirmed);
    assert_eq!(b.key, "doc/x (1).png");
    assert_eq!(engine.snapshot()[0].display_name, "x (1).png");
    assert!(a.progress.reject_occupied_screenshot_name().is_err());
    assert_eq!(a.dest, b.dest);
    assert!(!engine.take_source_cleanup_due());
    complete(&b, Ok(5));
    let event = &engine.drain_uploaded_objects()[0];
    assert_eq!(event.task_id, id);
    assert_eq!(event.key, b.key);
    assert!(engine.take_source_cleanup_due());
    assert!(!engine.take_source_cleanup_due());
    assert!(engine.referenced_upload_paths().is_empty());
}

#[tokio::test]
async fn third_occupied_name_requires_user_action_even_across_restart() {
    let (engine, rx) = queued(1);
    engine.enqueue_batch(vec![item("x.png")]).unwrap();
    for key in ["x.png", "x (1).png"] {
        let r = rx.try_recv().unwrap();
        assert_eq!(r.key, key);
        r.progress.reject_occupied_screenshot_name().unwrap();
    }
    engine.hold_for_exit();
    let (fresh, rx) = queued(1);
    fresh.restore(
        fresh
            .prepare_restore(engine.checkpoints().unwrap())
            .unwrap(),
    );
    let last = rx.try_recv().unwrap();
    assert_eq!(last.key, "x (2).png");
    last.progress.reject_occupied_screenshot_name().unwrap();
    assert!(rx.try_recv().is_err());
    fresh.hold_for_exit();
    let (again, rx) = queued(1);
    again.restore(again.prepare_restore(fresh.checkpoints().unwrap()).unwrap());
    assert!(rx.try_recv().is_err());
    let task = &again.snapshot()[0];
    assert!(task.needs_name_confirmation);
    assert!(!again.resume(task.id));
    again
        .confirm_upload_name(task.id, "x (2).png", "different.png".into())
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().key, "different.png");
}

#[tokio::test]
async fn hidden_commit_releases_source_only_after_settlement() {
    let (engine, rx) = queued(1);
    engine.enqueue_batch(vec![item("x.png")]).unwrap();
    let r = rx.try_recv().unwrap();
    r.progress.begin_io().unwrap();
    r.progress.begin_upload_commit().unwrap();
    engine.remove_account("a");
    assert!(engine.referenced_upload_paths().contains(&r.dest));
    assert!(r.progress.reject_occupied_screenshot_name().is_err());
    complete(&r, Err("no ack".into()));
    assert!(rx.try_recv().is_err());
    assert!(engine.referenced_upload_paths().is_empty());
    assert!(engine.take_source_cleanup_due());
    assert!(engine.drain_uploaded_objects().is_empty());
}

#[tokio::test]
async fn renumbering_never_races_a_text_save() {
    let (engine, rx) = queued(2);
    let id = engine.enqueue_batch(vec![item("x.png")]).unwrap()[0];
    engine
        .enqueue_batch(vec![item("x (1).png").text_save()])
        .unwrap();
    let request = rx.try_recv().unwrap();
    let save = rx.try_recv().unwrap();
    assert!(save.is_text_save);
    request.progress.reject_occupied_screenshot_name().unwrap();
    assert!(rx.try_recv().is_err());
    assert!(engine.snapshot()[0].needs_name_confirmation);
    assert!(
        engine
            .confirm_upload_name(id, "x.png", "x (1).png".into())
            .is_err()
    );
    complete(&save, Ok(4));
    assert!(
        engine
            .confirm_upload_name(id, "x.png", "x (1).png".into())
            .is_ok()
    );
    assert_eq!(rx.try_recv().unwrap().key, "x (1).png");
}

#[tokio::test]
async fn name_recheck_binds_region_and_rejects_a_replaced_account() {
    let (engine, rx) = queued(1);
    let mut account = Account {
        id: "a".into(),
        name: "sample".into(),
        provider: object_storage_domain::ProviderKind::Tencent,
        access_key: "first".into(),
        created_at_millis: 1,
    };
    let id = engine
        .enqueue_batch(vec![item("x.png").for_account(&account)])
        .unwrap()[0];
    let request = rx.try_recv().unwrap();
    request.progress.validate_region(Some("region-x")).unwrap();
    request.progress.require_name_confirmation().unwrap();
    assert_eq!(
        engine
            .pending_upload_region(id, &account, "x.png")
            .unwrap()
            .as_deref(),
        Some("region-x")
    );
    assert!(
        engine
            .pending_upload_region(id, &account, "renamed.png")
            .is_err()
    );
    account.access_key = "different".into();
    assert!(engine.pending_upload_region(id, &account, "x.png").is_err());
    assert!(
        engine
            .confirm_upload_name(id, "x.png", format!("{}.png", "x".repeat(1024)))
            .is_err()
    );
    assert!(rx.try_recv().is_err());
}
