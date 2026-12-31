//! 传输执行前核对、事务性恢复，以及跨会话的只读摘要。所有操作均由后台调用。
use super::*;
use object_storage_core::UploadIdentity;
use object_storage_domain::ListingEntry;
use object_storage_persistence::{PersistedSummary, PersistenceError};
use object_storage_transfer::{
    BatchCounts, BatchSummary, RestoreItem, TransferCheckpoint, TransferEngine, TransferKind,
    TransferOp, TransferRequest,
};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

impl AppServices {
    /// 仅供引擎的异步 runner 使用。不能在已有 Tokio 运行时内再调用阻塞版 list_objects。
    pub async fn build_transfer_provider(
        &self,
        request: &TransferRequest,
    ) -> Result<(Account, BuiltProvider), AppServicesError> {
        let (account, provider, regions) = {
            let accounts = self.lock_accounts();
            let (account, provider) = accounts.session_provider(&request.account_id)?;
            (
                account,
                provider,
                accounts.bucket_regions(&request.account_id),
            )
        };
        let region = regions.get(&request.bucket);
        request
            .progress
            .validate_region(region.as_deref())
            .map_err(StorageError::InvalidInput)?;
        let metadata = if request.op == TransferOp::Upload {
            Some(
                tokio::fs::symlink_metadata(&request.dest)
                    .await
                    .inspect_err(|_| request.progress.mark_upload_source_issue())
                    .map_err(|e| StorageError::Io(format!("无法核对上传源文件：{e}")))?,
            )
        } else {
            None
        };
        request
            .progress
            .validate_source(&account, metadata.as_ref())
            .map_err(StorageError::InvalidInput)?;
        // 普通恢复、继续与重试不沿用原覆盖许可。编辑保存另由其内容快照判冲突。
        let screenshot = request.op == TransferOp::Upload
            && !request.is_text_save
            && self.is_screenshot(&request.dest);
        if request.op == TransferOp::Upload
            && !request.is_text_save
            && (screenshot || request.restored || request.is_retry || request.restarted)
        {
            if screenshot && account.provider != ProviderKind::Qiniu && !request.name_confirmed {
                request
                    .progress
                    .require_name_confirmation()
                    .map_err(StorageError::InvalidInput)?;
                return Err(StorageError::InvalidInput("需要重新确认截图名称".into()).into());
            }
            let mut query = ListObjectsRequest::new(&request.bucket);
            query.prefix = Some(request.key.clone());
            query.region = region;
            query.limit = 1000;
            let mut markers = HashSet::new();
            loop {
                let page = provider
                    .list_objects(query.clone())
                    .await
                    .inspect_err(|e| mark_preflight_failure(request, e))?;
                if let Err(error) = check_upload_page(&page, &request.key) {
                    if screenshot && matches!(error, StorageError::InvalidInput(_)) {
                        let reset = if account.provider == ProviderKind::Qiniu {
                            request.progress.reject_occupied_screenshot_name()
                        } else {
                            request.progress.require_name_confirmation()
                        };
                        reset.map_err(StorageError::InvalidInput)?;
                    }
                    return Err(error.into());
                }
                if !page.has_more() {
                    break;
                }
                let marker = page.next_marker.expect("有下一页必须有 marker");
                if !markers.insert(marker.clone()) {
                    return Err(StorageError::InvalidResponse(
                        "无法完整核对上传目标，分页标记重复".into(),
                    )
                    .into());
                }
                query.marker = Some(marker);
            }
        }
        Ok((account, provider))
    }

    /// 只有七牛仅新建请求明确返回同名拒绝才继续编号。连接失败或不明回执不能重发。
    pub fn record_upload_error(
        &self,
        provider: ProviderKind,
        request: &TransferRequest,
        error: StorageError,
    ) -> String {
        if provider == ProviderKind::Qiniu
            && !request.is_text_save
            && matches!(error, StorageError::Api { status: 614, .. })
            && self.is_screenshot(&request.dest)
        {
            if let Err(reason) = request.progress.reject_occupied_screenshot_name() {
                return format!("截图名称冲突：{reason}");
            }
        } else if matches!(error, StorageError::Io(_)) {
            request.progress.mark_upload_source_issue();
        } else if !request.is_text_save
            && matches!(
                error,
                StorageError::Network(_) | StorageError::RateLimited(_)
            )
        {
            request.progress.mark_retryable();
        }
        error.to_string()
    }

    /// 从这个已验证的只读句柄上传，中间不再按路径重新打开。
    /// O_NONBLOCK 防止路径被替换成 FIFO 时永久卡住；常规文件读写行为不受影响。
    pub async fn open_upload_source(
        &self,
        request: &TransferRequest,
    ) -> Result<tokio::fs::File, String> {
        if request.op != TransferOp::Upload {
            return Err("只有上传任务可读取本地源文件".into());
        }
        let file = tokio::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&request.dest)
            .await
            .inspect_err(|_| request.progress.mark_upload_source_issue())
            .map_err(|e| format!("无法安全打开上传源文件：{e}"))?;
        let identity = UploadIdentity::read(&file)
            .await
            .inspect_err(|_| request.progress.mark_upload_source_issue())
            .map_err(|e| format!("无法核对上传源文件：{e}"))?;
        request.progress.validate_upload_handle(&identity)?;
        Ok(file)
    }

    /// 先冻结引擎再调用。元数据任一项转换失败都不覆盖已有队列。
    pub fn save_transfer_queue(&self, engine: &TransferEngine) -> Result<(), AppServicesError> {
        let rows = engine
            .checkpoints()
            .map_err(StorageError::InvalidInput)?
            .into_iter()
            .map(|item| self.persisted_transfer(item))
            .collect::<Result<Vec<_>, _>>()?;
        let accounts = self.lock_accounts();
        let mut seen = HashSet::new();
        for row in &rows {
            if seen.insert(&row.account_id)
                && accounts
                    .repo
                    .get(&row.account_id)
                    .map_err(AccountError::from)?
                    .is_none()
            {
                return Err(AccountError::NotFound(row.account_id.clone()).into());
            }
        }
        accounts.replace_transfers(&rows)?;
        eprintln!("[transfer] event=checkpoint_saved items={}", rows.len());
        Ok(())
    }

    fn persisted_transfer(&self, item: RestoreItem) -> Result<PersistedTransfer, AppServicesError> {
        let op = item.kind.op();
        let (account_id, bucket, key, local) = match item.kind {
            TransferKind::Download {
                account_id,
                bucket,
                key,
                dest,
            } => (account_id, bucket, key, dest),
            TransferKind::Upload {
                account_id,
                bucket,
                key,
                source,
            } => (account_id, bucket, key, source),
        };
        let checkpoint = serde_json::to_string(&item.checkpoint)
            .map_err(|e| StorageError::InvalidInput(format!("无法保存传输元数据：{e}")))?;
        Ok(PersistedTransfer {
            kind: op_name(op).into(),
            region: self.bucket_region(&account_id, &bucket),
            account_id,
            bucket,
            object_key: key,
            dest: local
                .into_os_string()
                .into_string()
                .map_err(|_| StorageError::InvalidInput("传输路径无法无损保存".into()))?,
            display_name: item.display_name,
            state: if item.paused { "paused" } else { "queued" }.into(),
            enqueued_at_millis: item
                .enqueued_at_millis
                .try_into()
                .map_err(|_| StorageError::InvalidInput("传输入队时间超限".into()))?,
            checkpoint: Some(checkpoint),
        })
    }

    /// 先校验整个快照，事务提交成功后才允许引擎派发。旧队列没有批次信息，
    /// 按账号、空间、方向合并成静默恢复组，不根据旧时间猜测或补发通知。
    pub fn restore_transfer_queue(
        &self,
        engine: &TransferEngine,
    ) -> Result<usize, AppServicesError> {
        self.restore_transfer_queue_with_history(engine, &[])
    }

    pub fn restore_transfer_queue_with_history(
        &self,
        engine: &TransferEngine,
        history: &[BatchSummary],
    ) -> Result<usize, AppServicesError> {
        let accounts = self.lock_accounts();
        let (plan, regions) = accounts
            .repo
            .take_validated_transfers(|rows| {
                let mut groups = HashMap::new();
                let mut regions = HashMap::new();
                let mut items = Vec::with_capacity(rows.len());
                for row in rows {
                    if let Some(region) = row.region {
                        let old = regions
                            .insert((row.account_id.clone(), row.bucket.clone()), region.clone());
                        if old.is_some_and(|r| r != region) {
                            return Err(PersistenceError::Corrupt(
                                "恢复队列中同一空间的地域不一致".into(),
                            ));
                        }
                    }
                    let checkpoint = match row.checkpoint {
                        Some(json) => serde_json::from_str(&json).map_err(|e| {
                            PersistenceError::Corrupt(format!("传输元数据读取失败：{e}"))
                        })?,
                        None => {
                            let key =
                                (row.account_id.clone(), row.bucket.clone(), row.kind.clone());
                            let id = groups
                                .entry(key)
                                .or_insert_with(|| uuid::Uuid::new_v4().to_string());
                            TransferCheckpoint::legacy(id.clone())
                        }
                    };
                    if checkpoint.has_name_conflict() && !self.is_screenshot(Path::new(&row.dest)) {
                        return Err(PersistenceError::Corrupt(
                            "恢复队列中的截图名称确认记录与当前副本目录不匹配".into(),
                        ));
                    }
                    let kind = match parse_op(&row.kind)? {
                        TransferOp::Download => TransferKind::Download {
                            account_id: row.account_id,
                            bucket: row.bucket,
                            key: row.object_key,
                            dest: row.dest.into(),
                        },
                        TransferOp::Upload => TransferKind::Upload {
                            account_id: row.account_id,
                            bucket: row.bucket,
                            key: row.object_key,
                            source: row.dest.into(),
                        },
                    };
                    items.push(RestoreItem {
                        kind,
                        display_name: row.display_name,
                        paused: row.state == "paused",
                        enqueued_at_millis: row
                            .enqueued_at_millis
                            .try_into()
                            .map_err(|_| PersistenceError::Corrupt("传输入队时间非法".into()))?,
                        checkpoint,
                    });
                }
                let plan = engine
                    .prepare_restore(items)
                    .map_err(PersistenceError::Corrupt)?;
                Ok((plan, regions))
            })
            .map_err(AccountError::from)?;
        // 仅回填接收计划时的账号身份，不能因换密钥把旧地域写给新客户端。
        let updates: Vec<_> = regions
            .into_iter()
            .map(|((account, bucket), region)| (accounts.bucket_regions(&account), bucket, region))
            .collect();
        drop(accounts);
        for (table, bucket, region) in updates {
            table.insert(&bucket, &region);
        }
        let count = engine.restore_with_history(plan, history);
        eprintln!("[transfer] event=queue_restored items={count}");
        Ok(count)
    }

    pub fn save_transfer_summary(&self, entry: &BatchSummary) -> Result<bool, AppServicesError> {
        // 已直接修正活动父批，或重试没有成功，不另存一条重复的只读记录。
        if entry.is_retry && (entry.retry_sources.is_empty() || entry.retry_successes == 0) {
            return Ok(false);
        }
        let item = PersistedSummary {
            batch_id: entry.batch_id.clone(),
            account_id: entry.account_id.clone(),
            kind: op_name(entry.op).to_owned(),
            completed: u32::try_from(entry.counts.completed)
                .map_err(|_| StorageError::InvalidInput("批次计数溢出".into()))?,
            failed: u32::try_from(entry.counts.failed)
                .map_err(|_| StorageError::InvalidInput("批次计数溢出".into()))?,
            skipped: u32::try_from(entry.counts.skipped)
                .map_err(|_| StorageError::InvalidInput("批次计数溢出".into()))?,
            cancelled: u32::try_from(entry.counts.cancelled)
                .map_err(|_| StorageError::InvalidInput("批次计数溢出".into()))?,
            finished_at_millis: entry.finished_at_millis,
        };
        Ok(self
            .lock_accounts()
            .repo
            .save_transfer_summary(
                &item,
                &entry.retry_sources,
                u32::try_from(entry.retry_successes)
                    .map_err(|_| StorageError::InvalidInput("补传计数溢出".into()))?,
                now()?,
            )
            .map_err(AccountError::from)?)
    }

    pub fn transfer_history(&self) -> Result<Vec<BatchSummary>, AppServicesError> {
        self.lock_accounts()
            .repo
            .transfer_history(now()?)
            .map_err(AccountError::from)?
            .into_iter()
            .map(|entry| {
                Ok(BatchSummary {
                    batch_id: entry.batch_id,
                    account_id: entry.account_id,
                    op: parse_op(&entry.kind).map_err(AccountError::from)?,
                    counts: BatchCounts {
                        completed: entry.completed as usize,
                        failed: entry.failed as usize,
                        skipped: entry.skipped as usize,
                        cancelled: entry.cancelled as usize,
                    },
                    running_millis: 0,
                    legacy: true,
                    retry_sources: Vec::new(),
                    retry_successes: 0,
                    is_retry: false,
                    finished_at_millis: entry.finished_at_millis,
                })
            })
            .collect()
    }

    pub fn clear_completed_history_before(
        &self,
        cutoff_millis: i64,
    ) -> Result<(), AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .clear_completed_history(cutoff_millis)
            .map_err(AccountError::from)?)
    }
}

fn now() -> Result<i64, AppServicesError> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| StorageError::InvalidInput(format!("系统时间异常：{e}")))?;
    Ok(elapsed
        .as_millis()
        .try_into()
        .map_err(|_| StorageError::InvalidInput("传输时间超限".into()))?)
}

/// 未开始写入的目标核对可以重试。账号、权限、解析、目标已存在等情况仍需人工核对。
fn mark_preflight_failure(request: &TransferRequest, error: &StorageError) {
    if matches!(
        error,
        StorageError::Network(_) | StorageError::RateLimited(_)
    ) {
        request.progress.mark_retryable();
    }
}

fn check_upload_page(page: &ObjectPage, key: &str) -> Result<(), StorageError> {
    for entry in &page.entries {
        match entry {
            ListingEntry::Object(object) if object.key == key => {
                return Err(StorageError::InvalidInput(
                    "云端已存在同名对象，请核对后重新上传".into(),
                ));
            }
            ListingEntry::Object(object) if object.key.starts_with(key) => {}
            _ => {
                return Err(StorageError::InvalidResponse(
                    "无法确认上传目标是否已存在，请核对后重新上传".into(),
                ));
            }
        }
    }
    Ok(())
}
fn op_name(op: TransferOp) -> &'static str {
    match op {
        TransferOp::Upload => "upload",
        TransferOp::Download => "download",
    }
}
fn parse_op(op: &str) -> Result<TransferOp, PersistenceError> {
    match op {
        "upload" => Ok(TransferOp::Upload),
        "download" => Ok(TransferOp::Download),
        _ => Err(PersistenceError::Corrupt("传输方向非法".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_transfer::{TransferItem, TransferState};
    use std::sync::Arc;

    fn services() -> AppServices {
        services_at(Path::new(":memory:"))
    }

    fn services_at(path: &Path) -> AppServices {
        let app = AppServices::open_at(path).unwrap();
        app.lock_accounts()
            .repo
            .insert(&Account {
                id: "a".into(),
                name: "测试".into(),
                provider: ProviderKind::Tencent,
                access_key: "test-only".into(),
                created_at_millis: 1,
            })
            .unwrap();
        app
    }
    fn download(key: &str) -> TransferItem {
        TransferItem::new(
            TransferKind::Download {
                account_id: "a".into(),
                bucket: "b".into(),
                key: key.into(),
                dest: key.into(),
            },
            key,
        )
    }
    fn frozen(app: &AppServices) -> TransferEngine {
        let engine = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(|_| panic!("冻结时绝不允许派发任务")),
            2,
        );
        engine.suspend_all();
        engine
    }

    #[test]
    fn restore_keeps_original_batch_prior_counts_pause_and_region() {
        let app = services();
        let e = frozen(&app);
        app.remember_bucket_region("a", "b", "ap-test");
        let ids = e
            .enqueue_batch(vec![
                download("first"),
                download("paused"),
                download("skip").skipped("超限"),
                download("cancel"),
            ])
            .unwrap();
        let batch = e.snapshot()[0].batch_id.clone();
        assert!(e.pause(ids[1]));
        assert!(e.cancel(ids[3]));
        app.save_transfer_queue(&e).unwrap();
        app.lock_accounts().invalidate_identity("a");
        let second = frozen(&app);
        assert_eq!(app.restore_transfer_queue(&second).unwrap(), 2);
        assert_eq!(app.bucket_region("a", "b").as_deref(), Some("ap-test"));
        let rows = second.snapshot();
        assert_eq!(rows[0].batch_id, batch);
        assert_eq!(rows[0].prior.skipped, 1);
        assert_eq!(rows[0].prior.cancelled, 1);
        assert_eq!(rows[1].state, TransferState::Paused);
        assert_eq!(app.restore_transfer_queue(&second).unwrap(), 0);
        assert_eq!(second.cancel_many(&[rows[0].id, rows[1].id]), 2);
        let summary = second.drain_settled().pop().unwrap();
        assert_eq!(summary.counts.total(), 4);
        assert!(app.save_transfer_summary(&summary).unwrap());
        let history = app.transfer_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].counts, summary.counts);
        assert!(!history[0].should_notify(false));
    }

    #[test]
    fn corrupt_metadata_never_drops_rows_and_legacy_rows_do_not_replay_notifications() {
        let app = services();
        let e = frozen(&app);
        e.enqueue_batch(vec![download("one"), download("two")])
            .unwrap();
        app.save_transfer_queue(&e).unwrap();
        let mut saved = app.take_transfers().unwrap();
        saved[0].checkpoint = Some("{invalid".into());
        app.replace_transfers(&saved).unwrap();
        let restored = frozen(&app);
        assert!(app.restore_transfer_queue(&restored).is_err());
        assert!(restored.snapshot().is_empty());
        let mut rows = app.take_transfers().unwrap();
        assert_eq!(rows, saved);
        for row in &mut rows {
            row.checkpoint = None;
            row.state = "paused".into();
        }
        app.replace_transfers(&rows).unwrap();
        assert_eq!(app.restore_transfer_queue(&restored).unwrap(), 2);
        restored.resume_all();
        let rows = restored.snapshot();
        assert_eq!(rows[0].batch_id, rows[1].batch_id);
        assert!(
            rows.iter()
                .all(|row| row.legacy && row.state == TransferState::Paused)
        );
    }

    #[test]
    fn upload_recheck_distinguishes_exact_target_different_suffix_and_uncertain_listing() {
        let object = |key: &str| {
            ListingEntry::Object(object_storage_domain::CloudObject {
                key: key.into(),
                size: 0,
                mime_type: None,
                etag: None,
                put_time_millis: 0,
            })
        };
        let mut page = ObjectPage {
            entries: vec![object("target-other")],
            next_marker: None,
        };
        assert!(check_upload_page(&page, "target").is_ok());
        page.entries.push(object("target"));
        assert!(check_upload_page(&page, "target").is_err());
        page.entries = vec![ListingEntry::CommonPrefix("target/".into())];
        assert!(check_upload_page(&page, "target").is_err());
    }

    struct Sandbox(std::path::PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("stratum-xfer-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn settle(app: &AppServices, engine: &TransferEngine) -> BatchSummary {
        let mut rx = engine.subscribe();
        app.runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if let Some(summary) = engine.drain_settled().pop() {
                        return summary;
                    }
                    rx.changed().await.unwrap();
                }
            })
            .await
            .expect("等待测试批次结算超时")
        })
    }

    #[test]
    fn partial_bytes_and_selective_history_clear_survive_database_reopen() {
        let dir = Sandbox::new();
        let db = dir.0.join("checkpoints.sqlite");
        {
            let app = services_at(&db);
            let (engine, rx) = capture_upload(&app);
            let ids = engine
                .enqueue_batch(vec![download("paused"), download("active")])
                .unwrap();
            rx.try_recv().unwrap().progress.report(32, Some(128));
            assert!(engine.pause(ids[0]));
            rx.try_recv().unwrap().progress.report(9, Some(60));
            engine.hold_for_exit();
            app.save_transfer_queue(&engine).unwrap();
        }
        {
            let app = AppServices::open_at(&db).unwrap();
            let engine = frozen(&app);
            assert_eq!(app.restore_transfer_queue(&engine).unwrap(), 2);
            let tasks = engine.snapshot();
            assert_eq!(tasks[0].state, TransferState::Paused);
            assert_eq!((tasks[0].bytes_done, tasks[0].bytes_total), (32, Some(128)));
            assert_eq!((tasks[1].bytes_done, tasks[1].bytes_total), (9, Some(60)));
            assert_eq!(engine.cancel_many(&[tasks[0].id, tasks[1].id]), 2);
            let cancelled = settle(&app, &engine);
            app.save_transfer_summary(&cancelled).unwrap();
            engine
                .enqueue_batch(vec![download("skipped").skipped("unsupported")])
                .unwrap();
            let keep = settle(&app, &engine);
            app.save_transfer_summary(&keep).unwrap();
            let selected = engine.clear_ended_batches(&[cancelled.batch_id]).unwrap();
            app.clear_transfer_batches(&selected).unwrap();
            assert_eq!(engine.snapshot().len(), 1);
        }
        let app = AppServices::open_at(&db).unwrap();
        let kept = app.transfer_history().unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].counts.skipped, 1);
        assert!(app.take_transfers().unwrap().is_empty());
    }

    #[test]
    fn restoring_retry_updates_only_the_original_history_row_after_process_restart() {
        let dir = Sandbox::new();
        let db = dir.0.join("history.sqlite");
        let parent = {
            let app = services_at(&db);
            let engine = TransferEngine::new(
                app.runtime_handle(),
                Arc::new(|request| {
                    Box::pin(async move {
                        request.progress.mark_retryable();
                        Err("暂时无法连接".into())
                    })
                }),
                1,
            );
            let ids = engine.enqueue_batch(vec![download("one")]).unwrap();
            let summary = settle(&app, &engine);
            assert_eq!(summary.counts.failed, 1);
            assert!(app.save_transfer_summary(&summary).unwrap());
            engine.suspend_all();
            let retry = engine.retry_failed(&ids).unwrap();
            assert!(engine.pause(retry[0]));
            app.save_transfer_queue(&engine).unwrap();
            summary.batch_id
        };
        let app = AppServices::open_at(&db).unwrap();
        let engine = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(|request| {
                Box::pin(async move {
                    assert!(request.restored && request.is_retry);
                    assert!(request.download_plan.replace.is_none());
                    Ok(8)
                })
            }),
            1,
        );
        assert_eq!(app.restore_transfer_queue(&engine).unwrap(), 1);
        assert_eq!(engine.snapshot()[0].state, TransferState::Paused);
        assert_eq!(engine.resume_paused(), 1);
        let summary = settle(&app, &engine);
        assert!(summary.is_retry);
        assert_eq!(summary.retry_sources, vec![parent.clone()]);
        app.save_transfer_summary(&summary).unwrap();
        app.save_transfer_summary(&summary).unwrap();
        drop(engine);
        drop(app);
        let persisted = AppServices::open_at(db)
            .unwrap()
            .transfer_history()
            .unwrap();
        assert_eq!(persisted.len(), 1);
        assert_eq!(persisted[0].batch_id, parent);
        assert_eq!(persisted[0].counts.completed, 1);
        assert_eq!(persisted[0].counts.failed, 0);
    }

    #[test]
    fn failed_save_preserves_previous_queue_and_exit_release_respects_manual_pause() {
        use std::os::unix::ffi::OsStringExt;
        let app = services();
        let old = frozen(&app);
        old.enqueue_batch(vec![download("old")]).unwrap();
        app.save_transfer_queue(&old).unwrap();
        let running = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(|_| Box::pin(std::future::pending())),
            1,
        );
        let bad = TransferItem::new(
            TransferKind::Download {
                account_id: "a".into(),
                bucket: "b".into(),
                key: "new".into(),
                dest: std::ffi::OsString::from_vec(vec![0xff]).into(),
            },
            "new",
        );
        let ids = running
            .enqueue_batch(vec![bad, download("manual")])
            .unwrap();
        assert!(running.pause(ids[1]));
        running.hold_for_exit();
        running.resume_all();
        assert!(app.save_transfer_queue(&running).is_err());
        assert_eq!(app.take_transfers().unwrap()[0].object_key, "old");
        running.release_exit_hold();
        let rows = running.snapshot();
        assert_eq!(rows[0].state, TransferState::Running);
        assert_eq!(rows[1].state, TransferState::Paused);
        assert_eq!(running.cancel_many(&ids), 2);
    }

    #[test]
    fn destination_created_mid_download_keeps_both_and_reports_exact_path() {
        use std::io::{Read, Write};
        let app = services();
        let dir = Sandbox::new();
        let dest = dir.0.join("a.txt");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buffer = [0; 2048];
            assert!(socket.read(&mut buffer).unwrap() > 0);
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nnew")
                .unwrap();
        });
        let engine = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(move |request| {
                Box::pin(async move {
                    let response = reqwest::Client::builder()
                        .no_proxy()
                        .build()
                        .unwrap()
                        .get(format!("http://{address}/"))
                        .send()
                        .await
                        .unwrap();
                    let staged = object_storage_core::StagedDownload::receive(
                        response,
                        &request.dest,
                        &request.download_plan,
                        None,
                    )
                    .await
                    .unwrap();
                    std::fs::write(&request.dest, b"original").unwrap();
                    request.progress.begin_io().unwrap();
                    assert!(request.progress.begin_download_commit());
                    let (path, identity) = staged.commit(&request.key).unwrap();
                    request.progress.set_download_path(path, identity);
                    Ok(3)
                })
            }),
            1,
        );
        engine
            .enqueue_download("a", "b", "a.txt", dest.clone(), "a.txt")
            .unwrap();
        assert_eq!(settle(&app, &engine).counts.completed, 1);
        server.join().unwrap();
        let row = engine.snapshot().pop().unwrap();
        let (actual, identity) = row.downloaded.unwrap();
        assert_eq!(row.display_name, "a (1).txt");
        assert_eq!(actual, dir.0.join("a (1).txt"));
        assert_eq!(
            identity,
            object_storage_core::DownloadIdentity::file(&actual).unwrap()
        );
        assert_eq!(std::fs::read(actual).unwrap(), b"new");
        assert_eq!(std::fs::read(dest).unwrap(), b"original");
    }

    fn capture_upload(
        app: &AppServices,
    ) -> (TransferEngine, std::sync::mpsc::Receiver<TransferRequest>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let engine = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(move |req| {
                tx.send(req).unwrap();
                Box::pin(std::future::pending())
            }),
            1,
        );
        (engine, rx)
    }

    fn upload_item(path: &Path) -> TransferItem {
        TransferItem::new(
            TransferKind::Upload {
                account_id: "a".into(),
                bucket: "b".into(),
                key: "k".into(),
                source: path.to_owned(),
            },
            "draft",
        )
        .with_source_metadata(&path.metadata().unwrap())
    }

    #[test]
    fn screenshot_restore_and_cleanup_are_bound_to_the_same_database() {
        let dir = Sandbox::new();
        let db = dir.0.join("queue.sqlite");
        let source = {
            let app = services_at(&db);
            let account = app.list_accounts().unwrap().remove(0);
            let (engine, rx) = capture_upload(&app);
            app.enqueue_screenshot(&engine, &account, "b", "shot.png", b"private")
                .unwrap();
            let req = rx.try_recv().unwrap();
            req.progress.require_name_confirmation().unwrap();
            assert!(app.is_screenshot(&req.dest));
            app.save_transfer_queue(&engine).unwrap();
            req.dest
        };
        let finder_dir = dir
            .0
            .join("Finder")
            .join(source.parent().unwrap().file_name().unwrap());
        std::fs::create_dir_all(&finder_dir).unwrap();
        let ordinary = finder_dir.join(source.file_name().unwrap());
        std::fs::write(&ordinary, b"file").unwrap();

        let app = AppServices::open_at(&db).unwrap();
        let engine = frozen(&app);
        assert!(app.is_screenshot(&source));
        assert!(!app.is_screenshot(&ordinary));
        app.clean_screenshots(&engine, false).unwrap();
        assert_eq!(std::fs::read(&source).unwrap(), b"private");
        assert_eq!(app.restore_transfer_queue(&engine).unwrap(), 1);
        let task = engine.snapshot().remove(0);
        assert!(task.needs_name_confirmation);
        assert_eq!(task.state, TransferState::Paused);
        app.clean_screenshots(&engine, false).unwrap();
        assert!(source.exists());
        assert!(engine.cancel(task.id));
        app.clean_screenshots(&engine, false).unwrap();
        assert!(!source.exists());
        assert_eq!(std::fs::read(&ordinary).unwrap(), b"file");
    }

    #[test]
    fn misplaced_name_confirmation_rolls_back_queue_handoff() {
        let dir = Sandbox::new();
        let app = services_at(&dir.0.join("queue.sqlite"));
        let account = app.list_accounts().unwrap().remove(0);
        let (engine, rx) = capture_upload(&app);
        app.enqueue_screenshot(&engine, &account, "b", "shot.png", b"private")
            .unwrap();
        let req = rx.try_recv().unwrap();
        req.progress.require_name_confirmation().unwrap();
        app.save_transfer_queue(&engine).unwrap();
        let mut rows = app.take_transfers().unwrap();
        let foreign = dir
            .0
            .join("other.ScreenshotSources")
            .join(req.dest.file_name().unwrap());
        rows[0].dest = foreign.to_str().unwrap().to_string();
        app.replace_transfers(&rows).unwrap();
        let restored = frozen(&app);
        let error = app
            .restore_transfer_queue(&restored)
            .unwrap_err()
            .to_string();
        assert!(error.contains("副本目录不匹配"), "{error}");
        assert!(restored.snapshot().is_empty());
        assert_eq!(app.take_transfers().unwrap()[0].dest, rows[0].dest);
        assert!(req.dest.exists());
    }

    #[test]
    fn only_qiniu_screenshot_api_conflict_can_renumber() {
        let app = services();
        for (provider, status, private, retry) in [
            (ProviderKind::Qiniu, 614, true, true),
            (ProviderKind::Qiniu, 500, true, false),
            (ProviderKind::Qiniu, 614, false, false),
            (ProviderKind::Aliyun, 614, true, false),
            (ProviderKind::Tencent, 614, true, false),
        ] {
            let (engine, rx) = capture_upload(&app);
            let directory = if private {
                app.screenshot_dir.clone()
            } else {
                Path::new("Finder").join("photos.ScreenshotSources")
            };
            let source = directory.join("11737289-a6a7-4d89-863d-54653e57bafc.png");
            let id = engine
                .enqueue_upload("a", "b", "x.png", source, "x.png")
                .unwrap();
            let request = rx.try_recv().unwrap();
            request.progress.begin_io().unwrap();
            request.progress.begin_upload_commit().unwrap();
            app.record_upload_error(
                provider,
                &request,
                StorageError::Api {
                    status,
                    message: "test".into(),
                },
            );
            if retry {
                assert_eq!(rx.try_recv().unwrap().key, "x (1).png");
                assert!(engine.cancel(id));
            } else {
                assert!(rx.try_recv().is_err());
                assert!(engine.snapshot()[0].committing);
            }
        }
    }

    #[test]
    fn upload_checkpoint_keeps_content_generation_and_accepts_older_identity() {
        use std::os::unix::fs::{FileExt, PermissionsExt};
        let app = services();
        let account = app.list_accounts().unwrap().remove(0);
        let dir = Sandbox::new();
        let path = dir.0.join("source");
        std::fs::write(&path, b"original").unwrap();
        let (engine, rx) = capture_upload(&app);
        let id = engine.enqueue_batch(vec![upload_item(&path)]).unwrap()[0];
        let request = rx.try_recv().unwrap();
        app.runtime
            .block_on(app.open_upload_source(&request))
            .unwrap();
        assert!(engine.pause(id));
        app.save_transfer_queue(&engine).unwrap();
        let mut rows = app.take_transfers().unwrap();
        let saved = rows[0].checkpoint.clone().unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert!(
            old["binding"]["source"]
                .as_object_mut()
                .unwrap()
                .remove("generation")
                .unwrap()
                .is_u64()
        );
        old.as_object_mut().unwrap().remove("interrupted");
        let legacy = old.to_string();
        let original = path.metadata().unwrap();
        let mut restore = |checkpoint: &str| {
            let (engine, rx) = capture_upload(&app);
            rows[0].checkpoint = Some(checkpoint.to_owned());
            app.replace_transfers(&rows).unwrap();
            assert_eq!(app.restore_transfer_queue(&engine).unwrap(), 1);
            let id = engine.snapshot()[0].id;
            assert!(engine.resume(id));
            let req = rx.try_recv().unwrap();
            let opened = req
                .progress
                .validate_source(&account, Some(&path.metadata().unwrap()))
                .and_then(|_| app.runtime.block_on(app.open_upload_source(&req)));
            assert_eq!(engine.snapshot()[0].source_issue, opened.is_err());
            assert!(engine.cancel(id));
            opened
        };
        restore(&legacy).unwrap();
        std::fs::set_permissions(
            &path,
            std::fs::Permissions::from_mode(original.permissions().mode() ^ 0o040),
        )
        .unwrap();
        assert!(restore(&legacy).unwrap_err().contains("状态时间"));
        restore(&saved).unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.write_all_at(b"modified", 0).unwrap();
        file.set_modified(original.modified().unwrap()).unwrap();
        assert!(restore(&saved).unwrap_err().contains("内容版本"));
    }

    #[test]
    fn upload_reads_checked_read_only_descriptor_and_refuses_replaced_path() {
        use std::os::unix::fs::symlink;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let app = services();
        let dir = Sandbox::new();
        let path = dir.0.join("draft");
        std::fs::write(&path, b"original").unwrap();
        let (engine, rx) = capture_upload(&app);
        let ids = engine.enqueue_batch(vec![upload_item(&path)]).unwrap();
        let req = rx.try_recv().unwrap();
        app.runtime.block_on(async {
            let mut checked = app.open_upload_source(&req).await.unwrap();
            let old_path = dir.0.join("old");
            std::fs::rename(&path, &old_path).unwrap();
            std::fs::write(&path, b"new").unwrap();
            let mut bytes = Vec::new();
            checked.read_to_end(&mut bytes).await.unwrap();
            assert_eq!(bytes, b"original");
            assert!(checked.write_all(b"x").await.is_err() || checked.flush().await.is_err());
            assert_eq!(std::fs::read(&old_path).unwrap(), b"original");
            assert!(app.open_upload_source(&req).await.is_err());
            std::fs::remove_file(&path).unwrap();
            symlink(&old_path, &path).unwrap();
            assert!(app.open_upload_source(&req).await.is_err());
            std::fs::write(&old_path, b"edited in place").unwrap();
            assert!(
                req.progress
                    .validate_upload_handle(&UploadIdentity::read(&checked).await.unwrap())
                    .is_err()
            );
        });
        assert!(engine.cancel(ids[0]));
    }

    #[test]
    fn only_temporary_upload_preflight_errors_allow_retry_without_starting_the_timer() {
        let app = services();
        let engine = TransferEngine::new(
            app.runtime_handle(),
            Arc::new(|req| {
                Box::pin(async move {
                    let error = match req.key.as_str() {
                        "network" => StorageError::Network("断网".into()),
                        "limited" => StorageError::RateLimited("稍后重试".into()),
                        _ => StorageError::Auth("权限不足".into()),
                    };
                    mark_preflight_failure(&req, &error);
                    Err(error.to_string())
                })
            }),
            3,
        );
        let items = ["network", "limited", "forbidden"].map(|key| {
            TransferItem::new(
                TransferKind::Upload {
                    account_id: "a".into(),
                    bucket: "b".into(),
                    key: key.into(),
                    source: key.into(),
                },
                key,
            )
        });
        let ids = engine.enqueue_batch(items.to_vec()).unwrap();
        let summary = settle(&app, &engine);
        assert_eq!(summary.running_millis, 0);
        assert_eq!(summary.counts.failed, 3);
        engine.suspend_all();
        assert_eq!(engine.retry_failed(&ids).unwrap().len(), 2);
    }
}
