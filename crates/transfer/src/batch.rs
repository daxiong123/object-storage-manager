//! 同一次提交只结算一次。计时取有运行中任务的区间并集，不依赖 UI 是否在线、
//! 进度回调次数或 watch 消费频率。跨进程只恢复未完成成员及其批次累计量。
use super::*;
use object_storage_core::UploadIdentity;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatchCounts {
    pub completed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
}

impl BatchCounts {
    pub fn total(self) -> usize {
        self.completed + self.failed + self.skipped + self.cancelled
    }
    pub fn has_issues(self) -> bool {
        self.failed > 0 || self.skipped > 0
    }
    pub(crate) fn record(&mut self, state: TransferState) {
        match state {
            TransferState::Completed => self.completed += 1,
            TransferState::Failed => self.failed += 1,
            TransferState::Skipped => self.skipped += 1,
            TransferState::Cancelled => self.cancelled += 1,
            _ => panic!("活动任务不应计入已结算数量"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSummary {
    pub batch_id: String,
    pub account_id: String,
    pub op: TransferOp,
    pub counts: BatchCounts,
    pub running_millis: u64,
    pub finished_at_millis: i64,
    pub legacy: bool,
    /// 从最近一次失败溯至原提交。只用于修正匿名摘要，重试批次不重复通知。
    pub retry_sources: Vec<String>,
    pub is_retry: bool,
    /// 只计本批亲自完成的补传，后续重试链已单独修正祖先，不能重复相加。
    pub retry_successes: usize,
}

impl BatchSummary {
    /// 应用是否前台、系统授权、应用偏好是否关闭由调用方判断。
    pub fn should_notify(&self, problems_only: bool) -> bool {
        !self.legacy
            && !self.is_retry
            && self.running_millis >= 30_000
            && (self.counts.has_issues()
                || (!problems_only && self.counts.completed > 0 && self.counts.cancelled == 0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryStatus {
    Running,
    Failed,
    Completed,
}

/// 仅绑定服务商与 AK。SK 不经过本模块，验证走 Keychain 与实际服务端鉴权。
pub(super) fn account_binding(account: &Account) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(account.provider.as_str());
    digest.update([0]);
    digest.update(account.access_key.as_bytes());
    digest.finalize().into()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub(super) region: Option<String>,
    pub(super) account: Option<[u8; 32]>,
    source: Option<UploadIdentity>,
}

/// 入队边界，先完整收集一批（包括跳过项），再交给引擎统一调度。
#[derive(Clone, Debug)]
pub struct TransferItem {
    pub(crate) kind: TransferKind,
    pub(crate) display_name: String,
    pub(crate) skipped: Option<String>,
    pub(crate) is_text_save: bool,
    pub(crate) download_plan: DownloadPlan,
    pub(crate) retry_of: Option<TransferId>,
    pub(crate) retry_sources: Vec<String>,
    pub(crate) restored: bool,
    pub(crate) paused: bool,
    pub(crate) name_confirmed: bool,
    pub(crate) name_conflict: Option<NameConflict>,
    pub(crate) interrupted: Option<InterruptedProgress>,
    pub(crate) enqueued_at_millis: u64,
    pub(crate) binding: Binding,
}

impl TransferItem {
    pub fn new(kind: TransferKind, display_name: impl Into<String>) -> Self {
        Self {
            kind,
            display_name: display_name.into(),
            skipped: None,
            is_text_save: false,
            download_plan: DownloadPlan::default(),
            retry_of: None,
            retry_sources: Vec::new(),
            paused: false,
            name_confirmed: false,
            name_conflict: None,
            interrupted: None,
            restored: false,
            enqueued_at_millis: now_millis(),
            binding: Binding::default(),
        }
    }
    /// 用户已明确接受此上传名称的风险，许可只用于首次派发。
    pub fn confirmed_name(mut self) -> Self {
        self.name_confirmed = true;
        self
    }

    pub fn skipped(mut self, reason: impl Into<String>) -> Self {
        self.skipped = Some(reason.into());
        self
    }
    pub fn text_save(mut self) -> Self {
        assert_eq!(self.kind.op(), TransferOp::Upload);
        self.is_text_save = true;
        self
    }
    pub fn for_account(mut self, account: &Account) -> Self {
        assert_eq!(self.kind.account_id(), account.id);
        self.binding.account = Some(account_binding(account));
        self
    }
    pub fn download_plan(mut self, plan: DownloadPlan) -> Self {
        assert_eq!(self.kind.op(), TransferOp::Download);
        self.download_plan = plan;
        self
    }
    /// 目录扫描已经拿到元数据时即可绑定，防止排队期间文件被替换。
    pub fn with_source_metadata(mut self, metadata: &std::fs::Metadata) -> Self {
        self.binding.source = Some(metadata.into());
        self
    }
}

impl ProgressSink {
    /// 上次执行时已知的地域也需要一致。已绑定的地域如果丢失，不使用其他地域代替。
    pub fn validate_region(&self, region: Option<&str>) -> Result<(), String> {
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("传输尝试已失效")?;
        if slot.binding.region.is_some() && slot.binding.region.as_deref() != region {
            return Err("空间所属地域已改变，请重新选择空间后提交".into());
        }
        slot.binding.region = region.map(str::to_owned);
        Ok(())
    }

    /// 首次打开时保留已核对的句柄身份，供中断、恢复和重试复用。
    pub fn validate_upload_handle(&self, current: &UploadIdentity) -> Result<(), String> {
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("传输尝试已失效")?;
        if slot.task.kind.op() != TransferOp::Upload {
            return Err("非上传任务，无法校验源文件".into());
        }
        let bound = slot.binding.source.as_mut().ok_or("上传源尚未绑定")?;
        bound.verify_handle(current).map_err(|reason| {
            slot.task.source_issue = !slot.task.is_text_save && !slot.task.committing;
            format!("上传源{reason}，请核对后重新提交")
        })?;
        bound.clone_from(current);
        Ok(())
    }

    /// runner 在后台打开 provider 后、发起对象读写前调用。来源先在锁外 stat。
    pub fn validate_source(
        &self,
        account: &Account,
        metadata: Option<&std::fs::Metadata>,
    ) -> Result<(), String> {
        let binding = account_binding(account);
        let mut st = self.inner.lock();
        let slot = self.current(&mut st).ok_or("传输尝试已失效")?;
        if slot.task.kind.account_id() != account.id
            || *slot.binding.account.get_or_insert(binding) != binding
        {
            return Err("账号或服务商已变更，请核对后重新提交".into());
        }
        if slot.task.kind.op() == TransferOp::Upload {
            let metadata = metadata.ok_or("无法核对上传源文件")?;
            if !metadata.is_file() {
                slot.task.source_issue = !slot.task.is_text_save && !slot.task.committing;
                return Err("上传源不是普通文件，请核对后重新提交".into());
            }
            let bound = slot.binding.source.get_or_insert_with(|| metadata.into());
            bound.preflight(metadata).map_err(|reason| {
                slot.task.source_issue = !slot.task.is_text_save && !slot.task.committing;
                format!("上传源{reason}，请核对后重新提交")
            })?;
        }
        Ok(())
    }
}

/// 上次中断时的进度，不能用于跳读源文件或跳写目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterruptedProgress {
    pub done: u64,
    pub total: Option<u64>,
}

/// 只保存重名处理进度，不保存用户的一次性写入许可。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum NameConflict {
    First,
    Second,
    AwaitingConfirmation,
}

/// 持久化白名单，不保存 runner、单次替换许可、URL、原始错误、通知正文。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferCheckpoint {
    pub batch_id: String,
    pub running_millis: u64,
    pub prior: BatchCounts,
    pub legacy: bool,
    pub is_text_save: bool,
    pub(crate) retry_sources: Vec<String>,
    pub(crate) retry_successes: usize,
    binding: Binding,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name_conflict: Option<NameConflict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) interrupted: Option<InterruptedProgress>,
    directory: Option<PathBuf>,
    parent: Option<DownloadIdentity>,
}

impl TransferCheckpoint {
    pub fn has_name_conflict(&self) -> bool {
        self.name_conflict.is_some()
    }

    pub fn legacy(batch_id: String) -> Self {
        Self {
            batch_id,
            running_millis: 0,
            prior: BatchCounts::default(),
            legacy: true,
            is_text_save: false,
            retry_sources: Vec::new(),
            retry_successes: 0,
            binding: Binding::default(),
            name_conflict: None,
            interrupted: None,
            directory: None,
            parent: None,
        }
    }
    pub(crate) fn from_slot(slot: &TaskSlot, batch: &Batch) -> Self {
        Self {
            batch_id: slot.task.batch_id.clone(),
            running_millis: batch.summary.running_millis,
            prior: batch.summary.counts,
            legacy: batch.summary.legacy,
            is_text_save: slot.task.is_text_save,
            retry_sources: slot.retry_sources.clone(),
            retry_successes: batch.summary.retry_successes,
            binding: slot.binding.clone(),
            name_conflict: slot.name_conflict,
            interrupted: slot.task.interrupted,
            directory: slot.task.download_plan.directory.clone(),
            parent: slot.task.download_plan.parent.clone(),
        }
    }
}

pub struct RestoreItem {
    pub kind: TransferKind,
    pub display_name: String,
    pub paused: bool,
    pub enqueued_at_millis: u64,
    pub checkpoint: TransferCheckpoint,
}

impl RestoreItem {
    pub(crate) fn into_item(self) -> TransferItem {
        let mut item = TransferItem::new(self.kind, self.display_name);
        let cp = self.checkpoint;
        item.restored = true;
        item.paused = self.paused;
        item.name_conflict = cp.name_conflict;
        item.interrupted = cp.interrupted;
        item.enqueued_at_millis = self.enqueued_at_millis;
        item.binding = cp.binding;
        item.is_text_save = cp.is_text_save;
        item.retry_sources = cp.retry_sources;
        item.download_plan = DownloadPlan {
            directory: cp.directory,
            parent: cp.parent,
            replace: None,
        };
        item
    }
}

/// 每个尚未结算的批次恰有一份；最后一个成员结束时移交给事件队列。
pub(crate) struct Batch {
    pub summary: BatchSummary,
    pub remaining: usize,
    running: usize,
    since: Option<Instant>,
    elapsed: Duration,
}

impl Batch {
    pub fn new(
        batch_id: String,
        kind: &TransferKind,
        remaining: usize,
        checkpoint: Option<&TransferCheckpoint>,
    ) -> Self {
        let running_millis = checkpoint.map_or(0, |cp| cp.running_millis);
        Self {
            summary: BatchSummary {
                batch_id,
                account_id: kind.account_id().to_owned(),
                op: kind.op(),
                counts: checkpoint.map_or_else(BatchCounts::default, |cp| cp.prior),
                running_millis,
                finished_at_millis: 0,
                legacy: checkpoint.is_some_and(|cp| cp.legacy),
                retry_sources: Vec::new(),
                is_retry: false,
                retry_successes: checkpoint.map_or(0, |cp| cp.retry_successes),
            },
            remaining,
            running: 0,
            since: None,
            elapsed: Duration::from_millis(running_millis),
        }
    }
    pub fn start(&mut self, now: Instant) {
        if self.running == 0 {
            self.since = Some(now);
        }
        self.running += 1;
    }
    pub fn stop(&mut self, now: Instant) {
        self.running -= 1;
        if self.running == 0 {
            self.elapsed += now.duration_since(self.since.take().expect("运行批次必须有起点"));
            self.summary.running_millis = self.elapsed.as_millis() as u64;
        }
    }
}
