//! 生命周期的原子边界。所有方法在唯一的状态锁下执行，绝不在锁内做 IO。
use super::*;

impl TransferKind {
    pub fn account_id(&self) -> &str {
        match self {
            Self::Download { account_id, .. } | Self::Upload { account_id, .. } => account_id,
        }
    }
    pub fn op(&self) -> TransferOp {
        match self {
            Self::Download { .. } => TransferOp::Download,
            Self::Upload { .. } => TransferOp::Upload,
        }
    }
    pub fn bucket(&self) -> &str {
        match self {
            Self::Download { bucket, .. } | Self::Upload { bucket, .. } => bucket,
        }
    }
}

impl ProgressSink {
    pub(super) fn current<'a>(&self, st: &'a mut EngineState) -> Option<&'a mut TaskSlot> {
        st.slot_mut(self.id)
            .filter(|s| s.attempt == self.attempt && s.task.state == TransferState::Running)
    }
    pub fn mark_upload_source_issue(&self) {
        if let Some(slot) = self.current(&mut self.inner.lock())
            && slot.task.kind.op() == TransferOp::Upload
            && !slot.task.is_text_save
            && !slot.task.committing
        {
            slot.task.source_issue = true;
            slot.can_retry = false;
        }
    }

    /// 仅有结构化的错误分类能证明重做安全；不从报错文案推断。仅在 Err 结算时发布。
    pub fn mark_retryable(&self) {
        if let Some(slot) = self.current(&mut self.inner.lock()) {
            slot.can_retry = !slot.task.is_text_save && !slot.task.committing;
        }
    }
    /// 只在账号、路径与冲突检查完成后开始计时。Running 仅表示占用并发槽位。
    pub fn begin_io(&self) -> Result<(), String> {
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("传输尝试已失效")?;
        if slot.counting_io || slot.task.committing {
            return Err("本次传输已开始".into());
        }
        let now = Instant::now();
        slot.task.speed = Some(slot.sampler.record(now, 0));
        st.time_io(self.id, true, now);
        st.changed_progress.insert(self.id);
        drop(st);
        let _ = self.inner.changes.send(());
        Ok(())
    }

    /// 写入前拦住缺少授权的尝试。调用方随后立即结束 runner。
    pub fn require_name_confirmation(&self) -> Result<(), String> {
        self.transition_name(false)
    }

    /// 只在仅新建有保证且明确确认同名时调用，禁止把网络错误当成重名。
    pub fn reject_occupied_screenshot_name(&self) -> Result<(), String> {
        self.transition_name(true)
    }

    fn transition_name(&self, confirmed_conflict: bool) -> Result<(), String> {
        use NameConflict::*;
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("上传尝试已停止")?;
        if slot.removed
            || slot.task.is_text_save
            || !matches!(&slot.task.kind,TransferKind::Upload {key,..} if key.ends_with(".png"))
            || (!confirmed_conflict && (slot.counting_io || slot.task.committing))
        {
            return Err("当前任务不能改变上传名称".into());
        }
        let TransferKind::Upload {
            account_id,
            bucket,
            key,
            ..
        } = &slot.task.kind
        else {
            unreachable!()
        };
        let base = key.strip_suffix(".png").expect("已核对 PNG 扩展名");
        let (mut conflict, next_key) = match (confirmed_conflict, slot.name_conflict) {
            (true, None) => (First, format!("{base} (1).png")),
            (true, Some(First)) => (
                Second,
                format!("{} (2).png", base.strip_suffix(" (1)").unwrap_or(base)),
            ),
            _ => (AwaitingConfirmation, String::new()),
        };
        // 同一把引擎锁下核对另一个任务（含允许覆盖的文本保存）正在写入的名称。
        if conflict != AwaitingConfirmation {
            let account = account_id.clone();
            let bucket = bucket.clone();
            if next_key.len() > 1024 || st.upload_in_use(&account, &bucket, &next_key) {
                conflict = AwaitingConfirmation;
            }
        }
        // 确定的同名拒绝没有提交成功。保留任务、批次、来源绑定，由下一次派发重新校验。
        // 旧 runner 退出时 attempt 或状态已变，迟到的完成回调无法覆盖新状态。
        drop(st.stop(self.id));
        let slot = st.slot_mut(self.id).expect("已核对任务");
        let task = &mut slot.task;
        task.committing = false;
        task.interrupted = None;
        task.bytes_done = 0;
        task.bytes_total = None;
        slot.name_conflict = Some(conflict);
        if conflict == AwaitingConfirmation {
            task.state = TransferState::Paused;
            task.needs_name_confirmation = true;
        } else {
            let TransferKind::Upload { key, .. } = &mut task.kind else {
                unreachable!()
            };
            *key = next_key;
            task.display_name = key.rsplit('/').next().expect("文件名").to_owned();
            task.state = TransferState::Queued;
            st.order.push_back(self.id);
        }
        drop(st);
        eprintln!("[transfer] event=upload_name_changed attempt={self:?} state={conflict:?}");
        self.inner.pump_and_notify();
        Ok(())
    }

    /// 最后一段字节或零字节请求发出前，由上传流调用一次。
    pub fn begin_upload_commit(&self) -> Result<(), String> {
        self.begin_commit(TransferOp::Upload)
    }

    /// 调用方需在此之后同步完成落盘并返回结果。
    pub fn begin_download_commit(&self) -> bool {
        self.begin_commit(TransferOp::Download).is_ok()
    }

    fn begin_commit(&self, op: TransferOp) -> Result<(), String> {
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("传输已停止，不能提交")?;
        if slot.task.committing || !slot.counting_io || slot.task.kind.op() != op {
            return Err("当前传输状态不允许提交".into());
        }
        slot.can_retry = false;
        slot.task.source_issue = false;
        slot.task.committing = true;
        st.needs_snapshot = true;
        drop(st);
        let _ = self.inner.changes.send(());
        Ok(())
    }
    pub fn set_download_path(&self, path: PathBuf, identity: DownloadIdentity) {
        if let Some(slot) = self.current(&mut self.inner.lock()) {
            slot.downloaded = Some((path, identity));
        }
    }
}

impl EngineState {
    pub(super) fn upload_in_use(&self, account: &str, bucket: &str, key: &str) -> bool {
        self.tasks.values().any(|slot|{
            slot.task.state.is_active() && matches!(&slot.task.kind,
              TransferKind::Upload{account_id,bucket:b,key:k,..} if account_id==account&&b==bucket&&k==key)
        })
    }

    pub(super) fn slot_mut(&mut self, id: TransferId) -> Option<&mut TaskSlot> {
        self.tasks.get_mut(&id)
    }

    pub(super) fn insert_batch(
        &mut self,
        items: Vec<TransferItem>,
        saved: Option<&TransferCheckpoint>,
    ) -> Vec<TransferId> {
        let Some(first) = items.first() else {
            return Vec::new();
        };
        let kind = &first.kind;
        assert!(
            items
                .iter()
                .all(|i| i.kind.account_id() == kind.account_id()
                    && i.kind.op() == kind.op()
                    && i.kind.bucket() == kind.bucket()),
            "同一批次必须对应同一账号、方向、空间"
        );
        let batch_id = saved
            .map(|s| s.batch_id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let mut batch = Batch::new(batch_id.clone(), kind, items.len(), saved);
        batch.summary.retry_sources = first.retry_sources.clone();
        batch.summary.is_retry = !first.retry_sources.is_empty();
        let prior = batch.summary.counts;
        let legacy = batch.summary.legacy;
        assert!(self.batches.insert(batch_id.clone(), batch).is_none());
        let mut ids = Vec::with_capacity(items.len());
        for item in items {
            self.next_id += 1;
            let id = TransferId(self.next_id);
            ids.push(id);
            let state = if item.paused {
                TransferState::Paused
            } else {
                TransferState::Queued
            };
            let task = TransferTask {
                id,
                batch_id: batch_id.clone(),
                kind: item.kind,
                display_name: item.display_name,
                state,
                error: None,
                bytes_done: item.interrupted.map_or(0, |p| p.done),
                bytes_total: item.interrupted.and_then(|p| p.total),
                interrupted: item.interrupted,
                source_issue: false,
                enqueued_at_millis: item.enqueued_at_millis,
                finished_at_millis: None,
                retry_of: item.retry_of,
                retry_status: None,
                retryable: false,
                committing: false,
                is_text_save: item.is_text_save,
                download_plan: item.download_plan,
                needs_name_confirmation: item.name_conflict
                    == Some(NameConflict::AwaitingConfirmation),
                uploaded: None,
                speed: None,
                quota_wait: None,
                downloaded: None,
                prior,
                legacy,
            };
            self.tasks.insert(
                id,
                TaskSlot {
                    task,
                    restored_origin: None,
                    attempt: 0,
                    handle: None,
                    last_progress_notify: None,
                    sampler: Default::default(),
                    name_confirmed: item.name_confirmed,
                    name_conflict: item.name_conflict,
                    counting_io: false,
                    removed: false,
                    can_retry: false,
                    downloaded: None,
                    binding: item.binding,
                    retry_sources: item.retry_sources,
                    restored: item.restored,
                },
            );
            if let Some(reason) = item.skipped {
                self.finish(id, TransferState::Skipped, Some(reason));
            } else if !item.paused {
                self.order.push_back(id);
            }
        }
        eprintln!(
            "[transfer] event=batch_created batch={batch_id} items={} restored={}",
            ids.len(),
            saved.is_some()
        );
        ids
    }

    pub(super) fn time_commits(&mut self, counting: bool) {
        let ids: Vec<_> = self
            .tasks
            .values()
            .filter(|s| s.task.committing)
            .map(|s| s.task.id)
            .collect();
        let now = Instant::now();
        for id in ids {
            self.time_io(id, counting, now);
        }
    }

    fn time_io(&mut self, id: TransferId, counting: bool, now: Instant) {
        let slot = self.tasks.get_mut(&id).expect("计时任务必须存在");
        if slot.counting_io == counting {
            return;
        }
        slot.counting_io = counting;
        let batch = self
            .batches
            .get_mut(&slot.task.batch_id)
            .expect("缺失活动批次");
        if counting {
            batch.start(now)
        } else {
            batch.stop(now)
        }
    }

    /// 离开 Running 的唯一路径，结束本次计时并释放并发槽。
    pub(super) fn stop(&mut self, id: TransferId) -> Option<JoinHandle<()>> {
        self.time_io(id, false, Instant::now());
        let slot = self.tasks.get_mut(&id).expect("活动任务必须存在");
        if slot.task.state == TransferState::Running {
            slot.task.interrupted = (slot.task.bytes_done > 0 || slot.task.bytes_total.is_some())
                .then_some(InterruptedProgress {
                    done: slot.task.bytes_done,
                    total: slot.task.bytes_total,
                });
            self.running -= 1;
        }
        slot.sampler = Default::default();
        slot.task.quota_wait = None;
        slot.task.speed = None;
        slot.handle.take()
    }

    /// 此前只有活动项会进入这里。结算入 FIFO 和终态可见是同一把锁，不依赖 watch 采样。
    pub(super) fn finish(
        &mut self,
        id: TransferId,
        state: TransferState,
        error: Option<String>,
    ) -> Option<JoinHandle<()>> {
        let handle = self.stop(id);
        let slot = self.tasks.get_mut(&id).expect("终态前任务必须存在");
        let task = &mut slot.task;
        assert!(task.state.is_active() && state.is_finished());
        // 恢复后没有原进程的失败行可供回退。取消补传时，这一行回到原来的
        // 可重试失败状态，既保留来源核验，也不把整批原有问题变成“已取消”。
        let (state, error) =
            if state == TransferState::Cancelled && slot.restored && !slot.retry_sources.is_empty()
            {
                slot.can_retry = true;
                (
                    TransferState::Failed,
                    Some("已取消重试，原任务仍未完成。".into()),
                )
            } else {
                (state, error)
            };
        let uncertain_upload = task.committing && task.kind.op() == TransferOp::Upload;
        task.needs_name_confirmation = false;
        task.committing = false;
        task.state = state;
        task.error = error.map(display_error).map(|message| {
            if uncertain_upload {
                format!("结果尚未确认，请核对云端。{message}")
            } else {
                message
            }
        });
        task.interrupted = None;
        task.source_issue &= state == TransferState::Failed && !uncertain_upload;
        task.retryable = state == TransferState::Failed && slot.can_retry && !task.source_issue;
        let now = now_millis();
        task.finished_at_millis = Some(now);
        if state == TransferState::Completed
            && let Some((path, identity)) = slot.downloaded.take()
        {
            if let TransferKind::Download { dest, .. } = &mut task.kind {
                *dest = path.clone();
            }
            if let Some(name) = path.file_name() {
                task.display_name = name.to_string_lossy().into_owned();
            }
            task.downloaded = Some((path, identity));
        }
        if task.is_text_save {
            self.terminal_saves
                .push(TextSaveResult::new(task, &slot.binding));
        }
        let batch_id = task.batch_id.clone();
        let batch = self.batches.get_mut(&batch_id).expect("缺失待结算批次");
        batch.remaining -= 1;
        batch.summary.counts.record(state);
        // 按成功对象投递，不等待同批的慢任务，也不从可能被清除的面板快照反推。
        if state == TransferState::Completed
            && !slot.removed
            && !task.is_text_save
            && let TransferKind::Upload {
                account_id,
                bucket,
                key,
                ..
            } = &task.kind
        {
            let uploaded = UploadedObject {
                task_id: id,
                account: UploadAccount {
                    id: account_id.clone(),
                    binding: slot.binding.account,
                },
                bucket: bucket.clone(),
                region: slot.binding.region.clone(),
                key: key.clone(),
                single: batch.remaining == 0 && batch.summary.counts.total() == 1,
            };
            task.uploaded = Some(uploaded.clone());
            self.uploaded_objects.push(uploaded);
        }
        if state == TransferState::Completed && batch.summary.is_retry {
            batch.summary.retry_successes += 1;
        }
        if (slot.removed || batch.remaining == 0)
            && task.kind.op() == TransferOp::Upload
            && !task.is_text_save
        {
            self.source_cleanup_due = true;
        }
        if batch.remaining == 0 {
            let mut summary = self
                .batches
                .remove(&batch_id)
                .expect("缺失结算批次")
                .summary;
            summary.finished_at_millis = now as i64;
            // 父批尚未结算时直接修正它的计数，退出检查点也能看到最新结果。
            // 已结算的父批交给摘要事务处理，避免二次通知或重复累计。
            summary.retry_sources.retain(|source| {
                let Some(parent) = self.batches.get_mut(source) else {
                    return true;
                };
                parent.summary.counts.failed -= summary.retry_successes;
                parent.summary.counts.completed += summary.retry_successes;
                false
            });
            eprintln!(
                "[transfer] event=settled batch={batch_id} op={:?} counts={:?} run_ms={}",
                summary.op, summary.counts, summary.running_millis
            );
            if !slot.removed {
                self.settled.push(summary);
            }
        }
        if slot.removed {
            self.tasks.remove(&id);
            return handle;
        }
        // 取消只解锁最近一次失败的父任务；多级补传成功则整条链都标记成功。
        let mut parent = task.retry_of;
        while let Some(p) = parent.and_then(|p| self.tasks.get_mut(&p)) {
            p.task.retry_status = match state {
                TransferState::Cancelled => {
                    p.task.retryable = !p.task.source_issue;
                    None
                }
                TransferState::Completed => Some(RetryStatus::Completed),
                _ => Some(RetryStatus::Failed),
            };
            if state != TransferState::Completed {
                break;
            }
            parent = p.task.retry_of;
        }
        handle
    }

    pub(super) fn discard(&mut self, id: TransferId) -> Option<JoinHandle<()>> {
        let handle = self.stop(id);
        let mut slot = self.tasks.remove(&id).expect("待移除任务必须存在");
        let task = &mut slot.task;
        self.source_cleanup_due |= task.kind.op() == TransferOp::Upload && !task.is_text_save;
        if task.state.is_active() {
            let batch = self
                .batches
                .get_mut(&task.batch_id)
                .expect("缺失待移除批次");
            batch.remaining -= 1;
            batch.summary.counts.cancelled += 1;
            if batch.remaining == 0 {
                self.batches.remove(&task.batch_id);
            }
            if task.is_text_save {
                task.state = TransferState::Cancelled;
                task.finished_at_millis = Some(now_millis());
                self.terminal_saves
                    .push(TextSaveResult::new(task, &slot.binding));
            }
        }
        handle
    }
}

/// 供应商可能回显签名 URL 或多行请求头。只要出现凭据标记，就整段隐藏，
/// 不靠猜测值的结束位置截断。保留可信的错误分类和服务商单独提供的 RequestId。
fn display_error(message: String) -> String {
    let compact = message
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\''))
        .map(|c| c.to_ascii_lowercase())
        .collect::<String>();
    if ![
        "http://",
        "https://",
        "authorization",
        "accesskey=",
        "accesskey:",
        "access_key=",
        "secretkey=",
        "secretkey:",
        "secret_key=",
        "<accesskey",
        "<secretkey",
        "token=",
        "token:",
        "<token>",
        "signature=",
        "signature:",
        "<signature>",
        "credential=",
        "q-ak=",
        "x-oss-security-token",
        "x-cos-security-token",
    ]
    .iter()
    .any(|field| compact.contains(field))
        && !message.to_ascii_lowercase().contains("bearer ")
    {
        return message;
    }
    let category = [
        "网络错误",
        "认证失败",
        "请求被限流",
        "API 错误",
        "响应解析失败",
        "无效输入",
        "本地 IO 错误",
    ]
    .into_iter()
    .find(|prefix| message.starts_with(prefix))
    .unwrap_or("传输失败");
    let mut safe = format!("{category}（已隐藏包含链接或凭据的错误详情）");
    if let Some((_, id)) = message.rsplit_once("；RequestId=")
        && (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        safe.push_str("；RequestId=");
        safe.push_str(id);
    }
    safe
}
