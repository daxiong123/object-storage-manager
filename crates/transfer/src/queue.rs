//! 引擎对外操作。按提交批次调用，保留单文件入队 API。
use super::*;

const EXIT_HOLD: &str = "正在保存队列并退出，未提交新传输。请在退出取消后重试。";

impl EngineState {
    // 所有写入路径都在引擎锁内按同一账号、桶、Key 做互斥检查。文本保存有明确的
    // 覆盖授权，不能与普通上传、失败重试或另一次文本保存交错提交。
    fn check_upload_conflicts<'a>(
        &'a self,
        incoming: impl Iterator<Item = (&'a TransferKind, bool)>,
    ) -> Result<(), String> {
        if self.restoring {
            return Err("正在恢复上次的队列，请稍后重试。".into());
        }
        let active = self
            .tasks
            .values()
            .filter(|slot| slot.task.state.is_active())
            .map(|slot| (&slot.task.kind, slot.task.is_text_save));
        let mut seen = HashMap::new();
        for (kind, text) in active.chain(incoming) {
            if let TransferKind::Upload {
                account_id,
                bucket,
                key,
                ..
            } = kind
                && let Some(other_text) = seen.insert((account_id, bucket, key), text)
                && (text || other_text)
            {
                return Err(
                    "同一对象已有上传或文本保存任务。请等待完成或取消原任务后重试。".into(),
                );
            }
        }
        Ok(())
    }
}

impl TaskSlot {
    fn display_batch(&self) -> &str {
        self.restored_origin
            .as_deref()
            .unwrap_or(&self.task.batch_id)
    }

    pub(super) fn snapshot(&self) -> TransferTask {
        let mut task = self.task.clone();
        if let Some(origin) = &self.restored_origin {
            task.batch_id.clone_from(origin);
        }
        task
    }

    fn eligible_retry(&self, batch_id: &str, rebind: bool) -> bool {
        let task = &self.task;
        self.retry_sources.last().unwrap_or(&task.batch_id) == batch_id
            && task.state == TransferState::Failed
            && if rebind {
                task.source_issue && task.kind.op() == TransferOp::Upload
            } else {
                task.retryable && !task.source_issue
            }
            && !task.is_text_save
            && task.retry_status.is_none()
    }
}

impl TransferEngine {
    /// 退出冻结与接收任务由同一把锁仲裁。Err 表示整批未接收，调用方保留草稿所有权。
    pub fn enqueue_batch(&self, items: Vec<TransferItem>) -> Result<Vec<TransferId>, String> {
        let mut st = self.inner.lock();
        if st.exit_hold {
            return Err(EXIT_HOLD.into());
        }
        st.check_upload_conflicts(
            items
                .iter()
                .filter(|i| i.skipped.is_none())
                .map(|i| (&i.kind, i.is_text_save)),
        )?;
        let ids = st.insert_batch(items, None);
        drop(st);
        if !ids.is_empty() {
            self.inner.pump_and_notify();
        }
        Ok(ids)
    }

    pub fn enqueue_download(
        &self,
        account_id: impl Into<String>,
        bucket: impl Into<String>,
        key: impl Into<String>,
        dest: PathBuf,
        display_name: impl Into<String>,
    ) -> Result<TransferId, String> {
        Ok(self.enqueue_batch(vec![TransferItem::new(
            TransferKind::Download {
                account_id: account_id.into(),
                bucket: bucket.into(),
                key: key.into(),
                dest,
            },
            display_name,
        )])?[0])
    }

    pub fn enqueue_upload(
        &self,
        account_id: impl Into<String>,
        bucket: impl Into<String>,
        key: impl Into<String>,
        source: PathBuf,
        display_name: impl Into<String>,
    ) -> Result<TransferId, String> {
        Ok(self.enqueue_batch(vec![TransferItem::new(
            TransferKind::Upload {
                account_id: account_id.into(),
                bucket: bucket.into(),
                key: key.into(),
                source,
            },
            display_name,
        )])?[0])
    }

    /// 引擎仅接受同一个原批次的重试。锁内复查并锁定父项，防止按钮连点重复入队。
    pub fn retry_failed(&self, ids: &[TransferId]) -> Result<Vec<TransferId>, String> {
        self.retry_inner(ids, None)
    }

    /// 仅限用户刚确认的普通上传。保留原来源路径、账号、目标和地域，重新绑定文件身份。
    pub fn resubmit_upload(
        &self,
        id: TransferId,
        source: &std::fs::Metadata,
    ) -> Result<Vec<TransferId>, String> {
        if !source.is_file() {
            return Err("请核对源文件，仅支持重新上传普通文件。".into());
        }
        self.retry_inner(&[id], Some(source))
    }

    fn retry_inner(
        &self,
        ids: &[TransferId],
        source: Option<&std::fs::Metadata>,
    ) -> Result<Vec<TransferId>, String> {
        let mut st = self.inner.lock();
        if st.exit_hold {
            return Err(EXIT_HOLD.into());
        }
        let Some(batch_id) = ids
            .first()
            .and_then(|id| st.tasks.get(id))
            .map(|s| s.retry_sources.last().unwrap_or(&s.task.batch_id).clone())
        else {
            return Ok(Vec::new());
        };
        st.check_upload_conflicts(
            ids.iter()
                .filter_map(|id| st.tasks.get(id))
                .filter(|slot| slot.eligible_retry(&batch_id, source.is_some()))
                .map(|slot| (&slot.task.kind, false)),
        )?;
        // 面板把重试结果合并到原行，同组里可能同时存在不同层级的失败。
        let mut groups = BTreeMap::<String, Vec<TransferItem>>::new();
        for &id in ids {
            let Some(slot) = st.slot_mut(id) else {
                continue;
            };
            if !slot.eligible_retry(&batch_id, source.is_some()) {
                continue;
            }
            let t = &mut slot.task;
            t.retryable = false;
            t.retry_status = Some(RetryStatus::Running);
            let mut item = TransferItem::new(t.kind.clone(), t.display_name.clone());
            item.binding = slot.binding.clone();
            if let Some(metadata) = source {
                item = item.with_source_metadata(metadata);
            }
            item.retry_of = Some(id);
            item.retry_sources.push(t.batch_id.clone());
            item.retry_sources.extend_from_slice(&slot.retry_sources);
            item.download_plan = t.download_plan.clone();
            item.download_plan.replace = None;
            groups.entry(t.batch_id.clone()).or_default().push(item);
        }
        let created: Vec<_> = groups
            .into_values()
            .flat_map(|items| st.insert_batch(items, None))
            .collect();
        eprintln!(
            "[transfer] event=retry source={batch_id} requested={} accepted={}",
            ids.len(),
            created.len()
        );
        drop(st);
        if !created.is_empty() {
            self.inner.pump_and_notify();
        }
        Ok(created)
    }

    pub fn pause(&self, id: TransferId) -> bool {
        self.pause_or_cancel(Some(&[id]), false) > 0
    }

    pub fn pause_all(&self) -> usize {
        self.pause_or_cancel(None, false)
    }

    pub fn cancel(&self, id: TransferId) -> bool {
        self.cancel_many(&[id]) > 0
    }

    pub fn cancel_many(&self, ids: &[TransferId]) -> usize {
        self.pause_or_cancel(Some(ids), true)
    }

    // 在同一把锁下操作整批，不能暂停一条就让下一条排队项抢先执行。
    fn pause_or_cancel(&self, ids: Option<&[TransferId]>, cancel: bool) -> usize {
        let mut st = self.inner.lock();
        let all;
        let ids = match ids {
            Some(ids) => ids,
            None => {
                all = st.tasks.keys().copied().collect::<Vec<_>>();
                &all
            }
        };
        let mut handles = Vec::new();
        let mut count = 0;
        for &id in ids {
            let Some(slot) = st.tasks.get(&id) else {
                continue;
            };
            if slot.task.committing
                || !slot.task.state.is_active()
                || !cancel && slot.task.state == TransferState::Paused
            {
                continue;
            }
            let handle = if cancel {
                st.finish(id, TransferState::Cancelled, None)
            } else {
                let handle = st.stop(id);
                st.slot_mut(id).expect("已核对任务").task.state = TransferState::Paused;
                handle
            };
            if let Some(handle) = handle {
                handles.push(handle);
            }
            count += 1;
        }
        if count > 0 {
            let EngineState { order, tasks, .. } = &mut *st;
            order.retain(|id| {
                tasks
                    .get(id)
                    .is_some_and(|slot| slot.task.state == TransferState::Queued)
            });
        }
        drop(st);
        for handle in handles {
            handle.abort();
        }
        if count > 0 {
            self.inner.pump_and_notify();
        }
        count
    }

    /// 只有手动暂停的任务可继续。失败必须经过 retry_failed 的安全判定。
    pub fn resume(&self, id: TransferId) -> bool {
        self.resume_matching(Some(id)) > 0
    }

    /// 重命名预检前先核对原上传的身份与地域，不能向当前选中的其他桶列举候选。
    pub fn pending_upload_region(
        &self,
        id: TransferId,
        account: &Account,
        key: &str,
    ) -> Result<Option<String>, String> {
        let st = self.inner.lock();
        let slot = st.tasks.get(&id).ok_or("原传输已移除")?;
        if !slot.task.needs_name_confirmation
            || slot.task.state != TransferState::Paused
            || !matches!(&slot.task.kind,TransferKind::Upload{account_id,key:k,..} if account_id==&account.id&&k==key)
            || slot.binding.account != Some(batch::account_binding(account))
        {
            return Err("原任务或账号身份已变化，请重新粘贴截图".into());
        }
        Ok(slot.binding.region.clone())
    }

    /// 未提交时允许原账号与原桶在同一目录内确认一个新名称。
    /// 授权仅在内存中保留至下一次派发，不进检查点。
    pub fn confirm_upload_name(
        &self,
        id: TransferId,
        expected_key: &str,
        new_key: String,
    ) -> Result<(), String> {
        let mut st = self.inner.lock();
        if st.exit_hold {
            return Err(EXIT_HOLD.into());
        }
        let original = st.tasks.get(&id).ok_or("原上传任务已移除")?;
        let TransferKind::Upload {
            account_id,
            bucket,
            key,
            ..
        } = &original.task.kind
        else {
            return Err("不是上传任务".into());
        };
        let (folder, file) = new_key
            .rsplit_once('/')
            .map_or((None, new_key.as_str()), |(p, f)| (Some(p), f));
        if !original.task.needs_name_confirmation
            || original.task.state != TransferState::Paused
            || key != expected_key
            || key == &new_key
            || new_key.len() > 1024
            || key.rsplit_once('/').map(|(p, _)| p) != folder
            || file
                .strip_suffix(".png")
                .is_none_or(|stem| matches!(stem.trim(), "" | "." | ".."))
            || file.contains('\\')
            || file.chars().any(char::is_control)
        {
            return Err("原任务或目标名称已变化，请重新确认".into());
        }
        if st.upload_in_use(account_id, bucket, &new_key) {
            return Err("新名称正被其他上传使用，请重新确认".into());
        }
        let slot = st.slot_mut(id).expect("已核对上传任务");
        slot.task.display_name = file.to_owned();
        if let TransferKind::Upload { key, .. } = &mut slot.task.kind {
            *key = new_key;
        }
        slot.task.needs_name_confirmation = false;
        slot.task.state = TransferState::Queued;
        slot.name_confirmed = true;
        slot.name_conflict = None;
        st.order.push_back(id);
        drop(st);
        self.inner.pump_and_notify();
        Ok(())
    }

    /// 只在批次结算、隐藏提交结束或移除记录时交付一次回收请求。
    pub fn take_source_cleanup_due(&self) -> bool {
        std::mem::take(&mut self.inner.lock().source_cleanup_due)
    }

    /// 不能用界面可见快照决定临时来源能否清理。这里包含删号后仍等待回执的隐藏任务。
    pub fn referenced_upload_paths(&self) -> std::collections::HashSet<PathBuf> {
        self.inner
            .lock()
            .tasks
            .values()
            .filter_map(|slot| {
                let task = &slot.task;
                if let TransferKind::Upload { source, .. } = &task.kind
                    && (task.state.is_active() || (task.retryable && task.retry_status.is_none()))
                {
                    Some(source.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn resume_paused(&self) -> usize {
        self.resume_matching(None)
    }

    fn resume_matching(&self, only: Option<TransferId>) -> usize {
        let mut st = self.inner.lock();
        let EngineState { tasks, order, .. } = &mut *st;
        let mut count = 0;
        for (&id, slot) in tasks.iter_mut() {
            if only.is_none_or(|one| one == id)
                && slot.task.state == TransferState::Paused
                && !slot.task.needs_name_confirmation
            {
                slot.task.state = TransferState::Queued;
                order.push_back(id);
                count += 1;
            }
        }
        drop(st);
        if count > 0 {
            self.inner.pump_and_notify();
        }
        count
    }

    pub fn remove(&self, id: TransferId) -> bool {
        let mut st = self.inner.lock();
        let Some(slot) = st.tasks.get(&id) else {
            return false;
        };
        if slot.task.committing || slot.task.retry_status == Some(RetryStatus::Running) {
            return false;
        }
        let handle = if slot.task.state.is_active() {
            st.finish(id, TransferState::Cancelled, None)
        } else {
            None
        };
        st.discard(id);
        drop(st);
        if let Some(h) = handle {
            h.abort()
        }
        self.inner.pump_and_notify();
        true
    }

    /// 删除账号不产生完成通知。未消费的结算与内存条目一起清掉。
    pub fn remove_account(&self, account_id: &str) -> Vec<String> {
        let mut st = self.inner.lock();
        let mut removed = std::collections::BTreeSet::new();
        let ids: Vec<_> = st
            .tasks
            .values()
            .filter(|s| s.task.kind.account_id() == account_id)
            .map(|s| {
                removed.insert(s.task.batch_id.clone());
                s.task.id
            })
            .collect();
        st.uploaded_objects
            .retain(|object| object.account.id != account_id);
        st.settled.retain(|summary| {
            if summary.account_id == account_id {
                removed.insert(summary.batch_id.clone());
                false
            } else {
                true
            }
        });
        let handles: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let slot = st.slot_mut(id).expect("刚刚取得的账号任务");
                // 末块可能已经写入远端。等真实确认再释放快照，不能凭账号删除伪造取消。
                if slot.task.committing {
                    slot.removed = true;
                    None
                } else {
                    st.discard(id)
                }
            })
            .collect();
        drop(st);
        for handle in handles {
            handle.abort()
        }
        self.inner.pump_and_notify();
        removed.into_iter().collect()
    }

    /// 清除已选展示批次的全部记录。重试会合并到父行，不能孤立清掉父项。
    /// 仅有历史摘要的 ID 也交回调用方，用于同步清理持久化摘要。
    pub fn clear_ended_batches(&self, ids: &[String]) -> Result<Vec<String>, String> {
        let mut st = self.inner.lock();
        if st.restoring || st.exit_hold {
            return Err("正在恢复或保存队列，请稍后再清除记录。".into());
        }
        let mut clear = ids.iter().cloned().collect::<BTreeSet<_>>();
        // 一次性核对活动批次、所有补传祖先，以及尚未交给前台写入历史的结算。
        for batch in st.batches.values().map(|b| &b.summary).chain(&st.settled) {
            clear.remove(&batch.batch_id);
            for source in &batch.retry_sources {
                clear.remove(source);
            }
        }
        let mut removed = BTreeSet::new();
        st.tasks.retain(|id, slot| {
            let delete = !slot.task.state.is_active()
                && (clear.contains(slot.display_batch())
                    || slot
                        .task
                        .retry_of
                        .is_some_and(|parent| removed.contains(&parent)));
            if delete {
                removed.insert(*id);
            }
            !delete
        });
        st.changed_progress.retain(|id| !removed.contains(id));
        st.source_cleanup_due |= !removed.is_empty();
        drop(st);
        eprintln!(
            "[transfer] event=clear_ended batches={} rows={}",
            clear.len(),
            removed.len()
        );
        if !removed.is_empty() {
            self.inner.pump_and_notify();
        }
        Ok(clear.into_iter().collect())
    }

    /// 仅清理已结束批次的成功行。混合批次保留原总数；失败、跳过以及取消均不删。
    pub fn clear_completed(&self) -> usize {
        let mut st = self.inner.lock();
        let before = st.tasks.len();
        let mut cleared = HashMap::<String, usize>::new();
        let EngineState { tasks, batches, .. } = &mut *st;
        // 活跃补传仍属于原来的展示批次，不能清理其父项或正在使用的索引。
        let active = batches
            .iter()
            .flat_map(|(id, batch)| std::iter::once(id).chain(&batch.summary.retry_sources))
            .collect::<std::collections::HashSet<_>>();
        let mut resolved = std::collections::HashSet::new();
        tasks.retain(|_, slot| {
            let t = &slot.task;
            // 已取消的补传本来就折回原失败行。原行后来成功并删除时不能再复活它。
            if t.state == TransferState::Cancelled
                && t.retry_of.is_some_and(|id| resolved.contains(&id))
            {
                return false;
            }
            if !active.contains(&t.batch_id)
                && slot.retry_sources.iter().all(|id| !active.contains(id))
                && (t.state == TransferState::Completed
                    || t.retry_status == Some(RetryStatus::Completed))
            {
                resolved.insert(t.id);
                // 补传链仅首行占据展示名额，不能把一次成功叠加多次。
                if t.retry_of.is_none() {
                    *cleared.entry(slot.display_batch().to_owned()).or_default() += 1;
                }
                false
            } else {
                true
            }
        });
        for slot in tasks.values_mut() {
            if let Some(count) = cleared.get(slot.display_batch()) {
                slot.task.prior.completed += count;
            }
        }
        let n = before - tasks.len();
        st.source_cleanup_due |= n > 0;
        drop(st);
        if n > 0 {
            self.inner.pump_and_notify();
        }
        n
    }

    pub fn clear_finished(&self) -> usize {
        self.clear_completed()
    }

    /// 由工作区消费，独立于面板行和批次结算。清理历史或合并通知令牌均不影响投递。
    pub fn drain_uploaded_objects(&self) -> Vec<UploadedObject> {
        std::mem::take(&mut self.inner.lock().uploaded_objects)
    }

    pub fn drain_settled(&self) -> Vec<BatchSummary> {
        std::mem::take(&mut self.inner.lock().settled)
    }
    pub fn drain_terminal_saves(&self) -> Vec<TransferTask> {
        self.drain_text_save_results()
            .into_iter()
            .map(|save| save.task)
            .collect()
    }

    /// 与 drain_terminal_saves 消费同一队列，需按身份刷新结果时使用。
    pub fn drain_text_save_results(&self) -> Vec<TextSaveResult> {
        std::mem::take(&mut self.inner.lock().terminal_saves)
    }

    /// 在 hold_for_exit 后读取一次一致快照；仍处于原子提交区时拒绝保存，避免重复恢复。
    pub fn checkpoints(&self) -> Result<Vec<RestoreItem>, String> {
        let st = self.inner.lock();
        if st.restoring {
            return Err("正在恢复传输队列，请稍后重试".into());
        }
        if st.running > 0 {
            return Err("仍有文件正在提交，请稍后重试".into());
        }
        Ok(st
            .tasks
            .values()
            .filter(|s| s.task.state.is_active())
            .map(|slot| {
                let t = &slot.task;
                RestoreItem {
                    kind: t.kind.clone(),
                    display_name: t.display_name.clone(),
                    paused: t.state == TransferState::Paused,
                    enqueued_at_millis: t.enqueued_at_millis,
                    checkpoint: TransferCheckpoint::from_slot(slot, &st.batches[&t.batch_id]),
                }
            })
            .collect())
    }

    /// 先检查所有批次的一致性，原子入队。Paused 从创建开始即不进入 FIFO。
    pub fn prepare_restore(&self, rows: Vec<RestoreItem>) -> Result<RestorePlan, String> {
        let mut groups = Vec::<(TransferCheckpoint, Vec<TransferItem>)>::new();
        let mut positions = HashMap::new();
        let count = rows.len();
        for row in rows {
            let cp = &row.checkpoint;
            if uuid::Uuid::parse_str(&cp.batch_id).is_err()
                || cp.name_conflict.is_some()
                    && (cp.is_text_save
                        || !matches!(&row.kind,TransferKind::Upload {key,..} if key.ends_with(".png")))
                || cp.name_conflict == Some(NameConflict::AwaitingConfirmation) && !row.paused
                || cp
                    .interrupted
                    .is_some_and(|p| p.total.is_some_and(|total| p.done > total))
                || cp.running_millis > i64::MAX as u64
                || cp
                    .retry_sources
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    != cp.retry_sources.len()
                || cp.retry_successes > cp.prior.completed
                || cp.retry_sources.is_empty() && cp.retry_successes > 0
                || cp.is_text_save
                    && (row.kind.op() != TransferOp::Upload || !cp.retry_sources.is_empty())
                || cp
                    .retry_sources
                    .iter()
                    .any(|id| id == &cp.batch_id || uuid::Uuid::parse_str(id).is_err())
                || cp
                    .prior
                    .completed
                    .checked_add(cp.prior.failed)
                    .and_then(|n| n.checked_add(cp.prior.skipped))
                    .and_then(|n| n.checked_add(cp.prior.cancelled))
                    .and_then(|n| n.checked_add(count))
                    .is_none_or(|total| total > u32::MAX as usize)
            {
                return Err("恢复批次元数据损坏".into());
            }
            let &mut index = positions.entry(cp.batch_id.clone()).or_insert_with(|| {
                groups.push((cp.clone(), Vec::new()));
                groups.len() - 1
            });
            let (saved, items) = &mut groups[index];
            if cp.running_millis != saved.running_millis
                || cp.prior != saved.prior
                || cp.legacy != saved.legacy
                || cp.retry_successes != saved.retry_successes
                || cp.retry_sources != saved.retry_sources
                || items.first().is_some_and(|first| {
                    first.kind.op() != row.kind.op()
                        || first.kind.account_id() != row.kind.account_id()
                        || first.kind.bucket() != row.kind.bucket()
                })
            {
                return Err("同批传输的账号、方向或进度不一致".into());
            }
            items.push(row.into_item());
        }
        // 若父子批同时恢复，校验每一级的方向、祖先和最多可补传数量。
        // 已结算的祖先仅有历史摘要，无活动行，不在这里重新创建。
        let mut capacities: Vec<_> = groups.iter().map(|(cp, _)| cp.prior.failed).collect();
        for (cp, items) in &groups {
            for (level, source) in cp.retry_sources.iter().enumerate() {
                if let Some(&parent) = positions.get(source) {
                    let (ancestor, originals) = &groups[parent];
                    let kind = &items[0].kind;
                    let original = &originals[0].kind;
                    if ancestor.retry_sources != cp.retry_sources[level + 1..]
                        || kind.account_id() != original.account_id()
                        || kind.bucket() != original.bucket()
                        || kind.op() != original.op()
                    {
                        return Err("重试批次来源不一致".into());
                    }
                    capacities[parent] = capacities[parent]
                        .checked_sub(items.len() + cp.retry_successes)
                        .ok_or("恢复的重试数超出原批失败数")?;
                }
            }
        }
        let mut st = self.inner.lock();
        if st.restoring {
            return Err("传输队列正在恢复，不能重复入队".into());
        }
        if st.exit_hold {
            return Err(EXIT_HOLD.into());
        }
        if st
            .tasks
            .values()
            .any(|slot| positions.contains_key(&slot.task.batch_id))
        {
            return Err("队列已恢复，不能重复入队".into());
        }
        st.check_upload_conflicts(
            groups
                .iter()
                .flat_map(|(_, items)| items.iter())
                .map(|i| (&i.kind, i.is_text_save)),
        )?;
        // 这里是恢复接收的原子边界。之后 SQLite 可能成功删除旧行，退出保存不能先写空队列。
        st.restoring = true;
        Ok(RestorePlan {
            groups,
            count,
            owner: self.inner.clone(),
        })
    }

    /// 事务读取并清空成功后才能启动 runner。
    pub fn restore(&self, plan: RestorePlan) -> usize {
        self.restore_with_history(plan, &[])
    }

    /// 恢复时从原任务的历史失败数里为每个未完成的重试腾出一个明细位置。
    /// 只修正本次展示基数。引擎中的实际批次计数仍由结算驱动，绝不能在此提前报成功。
    pub fn restore_with_history(&self, mut plan: RestorePlan, history: &[BatchSummary]) -> usize {
        assert!(
            Arc::ptr_eq(&self.inner, &plan.owner),
            "恢复计划必须由原引擎接收"
        );
        let count = plan.count;
        let presentation = plan.presentation_groups(history);
        let mut st = self.inner.lock();
        for (cp, items) in plan.groups.drain(..) {
            let ids = st.insert_batch(items, Some(&cp));
            let root = cp.retry_sources.last().unwrap_or(&cp.batch_id);
            if let Some(prior) = presentation.get(root) {
                for id in ids {
                    let slot = st.tasks.get_mut(&id).expect("刚恢复的任务必须存在");
                    slot.task.prior = *prior;
                    if root != &cp.batch_id {
                        slot.restored_origin = Some(root.clone());
                    }
                }
            }
        }
        drop(st);
        drop(plan);
        if count > 0 {
            self.inner.pump_and_notify();
        }
        count
    }
}

/// 尚未派发的恢复计划。只能通过 prepare_restore 构造。
pub struct RestorePlan {
    owner: Arc<EngineInner>,
    groups: Vec<(TransferCheckpoint, Vec<TransferItem>)>,
    count: usize,
}

impl RestorePlan {
    fn presentation_groups(&self, history: &[BatchSummary]) -> HashMap<String, BatchCounts> {
        // 一个原批可以有多层并行补传。成功但所在补传批次尚未结算的项仍计在
        // 原批 failed 中，用持久化的 retry_successes 修正，不能拿子批的总成功数代替。
        let mut roots: HashMap<_, _> = self
            .groups
            .iter()
            .filter(|(cp, _)| cp.retry_sources.is_empty())
            .map(|(cp, _)| (cp.batch_id.clone(), cp.prior))
            .collect();
        let mut needed: HashMap<&str, (usize, usize)> = HashMap::new();
        for (cp, items) in &self.groups {
            let Some(root) = cp.retry_sources.last() else {
                continue;
            };
            let kind = &items[0].kind;
            if !roots.contains_key(root)
                && let Some(original) = history.iter().find(|entry| {
                    entry.batch_id == *root
                        && entry.account_id == kind.account_id()
                        && entry.op == kind.op()
                })
            {
                roots.insert(root.clone(), original.counts);
            }
            let (rows, done) = needed.entry(root).or_default();
            *rows += items.len();
            *done += cp.retry_successes;
        }
        for (root, (rows, done)) in needed {
            let Some(prior) = roots.get_mut(root) else {
                continue;
            };
            if let Some(remaining) = prior.failed.checked_sub(rows + done) {
                prior.failed = remaining;
                prior.completed += done;
            } else {
                // 历史摘要可能被清理或来自较早的进程，不能据此删除活动明细。
                eprintln!(
                    "[transfer] event=history_retry_mismatch batch={root} active={rows} success={done}"
                );
                roots.remove(root);
            }
        }
        roots
    }
}

impl Drop for RestorePlan {
    fn drop(&mut self) {
        // 正常接收与事务回滚都解除占用。提交失败时旧队列仍在数据库中。
        self.owner.lock().restoring = false;
    }
}
