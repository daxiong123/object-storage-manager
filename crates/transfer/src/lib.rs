//! Transfer Engine：传输队列 + 状态机 + 事件驱动通知。
//!
//! 引擎只负责任务排队、并发调度、状态流转和
//! 事件广播。云服务商与网络细节由调用方通过
//! [`TaskRunner`] 闭包注入（UI 层组装：闭包里调 AppServices → provider），
//! 运行时句柄由调用方提供（AppServices 的 tokio Runtime）。因此本 crate
//! 可用假 runner 做全状态机单测，不依赖 app/provider/gpui。
//!
//! 系统事件与进度通知必须遵守以下约束。
//! - 系统睡眠 / 断网 → [`TransferEngine::suspend_all`] 把 Running 置为
//!   **Waiting**（绝不误标 Failed），唤醒/网络恢复 → [`TransferEngine::resume_all`]
//!   自动恢复。这两个入口由系统事件 NSWorkspace willSleep/willWake 与
//!   NWPathMonitor 驱动，并与退出冻结独立。
//! - 事件驱动，不轮询：状态每次变更 bump 一枚 watch 令牌，UI 订阅
//!   [`TransferEngine::subscribe`]，`changed().await` 后取快照刷新（gpui
//!   侧由常驻 async 任务接收变化，单次计时器只负责样本到期）。
//!
//! 取消/暂停语义：每个运行尝试的 wrapper 任务持 [`tokio::task::JoinHandle`]，
//! 尚未提交的任务在暂停/挂起/取消时 `abort()`——future 在下一个 await 点被丢弃，reqwest 连接
//! 随之 teardown。下载每次从零写独立临时文件，最终提交阶段不可中断。完成回调带
//! attempt 代号，过期回调（abort 与重跑竞态）直接丢弃，防旧结果覆盖新状态。

mod batch;
mod speed;
pub use speed::Speed;
mod queue;
pub use queue::RestorePlan;
mod state;
use batch::{Batch, Binding, NameConflict};
pub use batch::{
    BatchCounts, BatchSummary, InterruptedProgress, RestoreItem, RetryStatus, TransferCheckpoint,
    TransferItem,
};
use object_storage_core::{Bandwidth, DownloadIdentity, DownloadPlan};
use object_storage_domain::Account;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 进度通知最短间隔：块回调可能每 64KiB 一次，不能每次都 bump watch（会拖垮 UI）。
const MIN_PROGRESS_NOTIFY: Duration = Duration::from_millis(100);

use tokio::sync::watch;
use tokio::task::JoinHandle;

/// 传输任务唯一标识（引擎内自增，进程内唯一）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(pub u64);

/// 任务状态机。
///
/// 状态转移：
/// ```text
/// Queued → Running → Completed | Failed
///   ↑          │(abort)
///   └─ Paused / Waiting ←─ 用户暂停 / 系统挂起
/// 任意活动态 → Cancelled（用户取消）
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    /// 排队中（等并发槽位或引擎挂起）
    Queued,
    /// 传输中
    Running,
    /// 因系统睡眠/断网被引擎挂起（P0：恢复后自动继续，绝不是 Failed）
    Waiting,
    /// 用户手动暂停
    Paused,
    /// 已完成
    Completed,
    /// 已失败（`error` 字段为人话原因）
    Failed,
    /// 准备阶段跳过，详情见 error
    Skipped,
    /// 用户取消
    Cancelled,
}

impl TransferState {
    /// 中文展示标签（UI 直接用，不在此处染样式）。
    pub fn label(self) -> &'static str {
        match self {
            TransferState::Queued => "排队中",
            TransferState::Running => "传输中",
            TransferState::Waiting => "等待恢复",
            TransferState::Paused => "已暂停",
            TransferState::Completed => "已完成",
            TransferState::Failed => "失败",
            TransferState::Cancelled => "已取消",
            TransferState::Skipped => "已跳过",
        }
    }

    /// 是否处于可中止的活动状态（非终态）。
    pub fn is_active(self) -> bool {
        matches!(
            self,
            TransferState::Queued
                | TransferState::Running
                | TransferState::Waiting
                | TransferState::Paused
        )
    }

    /// 是否为终态（Completed/Failed/Skipped/Cancelled）。
    pub fn is_finished(self) -> bool {
        !self.is_active()
    }
}

/// 任务类型。下载 / 上传都携带云端三元组与一条本地路径。
#[derive(Debug, Clone)]
pub enum TransferKind {
    /// 下载远端对象到本地文件（`dest` 为本地 `PathBuf`，`key` 为云端 `String`）
    Download {
        account_id: String,
        bucket: String,
        key: String,
        dest: PathBuf,
    },
    /// 上传本地文件到远端对象（`source` 为本地 `PathBuf`）
    Upload {
        account_id: String,
        bucket: String,
        key: String,
        source: PathBuf,
    },
}

/// 引擎调用 runner 时提取的执行参数。
/// `dest` 对下载是目标文件、对上传是源文件（都是本地 PathBuf）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferOp {
    Download,
    Upload,
}

/// 同一轮界面更新中，每个任务只携带一次最新进度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressUpdate {
    pub speed: Option<Speed>,
    pub id: TransferId,
    pub done: u64,
    pub total: Option<u64>,
}

/// 任务进度回写。可从 runner 的 future 里调用；**禁止在 runner 闭包的同步部分调用**
/// （pump 持锁调用 runner 构造 future，同步 report 会自锁）。
#[derive(Clone)]
pub struct ProgressSink {
    inner: Arc<EngineInner>,
    id: TransferId,
    attempt: u64,
}

impl std::fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProgressSink")
            .field("id", &self.id)
            .field("attempt", &self.attempt)
            .finish()
    }
}

impl ProgressSink {
    /// 回写已完成字节。总大小未知传 `None`。过期 attempt / 已移除任务直接丢弃。
    pub fn report(&self, done: u64, total: Option<u64>) {
        let notify = {
            let mut st = self.inner.lock();
            let Some(slot) = self.current(&mut st) else {
                return;
            };
            slot.task.bytes_done = done;
            slot.task.bytes_total = total;
            let now = Instant::now();
            let due = slot
                .last_progress_notify
                .is_none_or(|t| now.duration_since(t) >= MIN_PROGRESS_NOTIFY)
                || total.is_some_and(|t| done >= t);
            if due {
                slot.last_progress_notify = Some(now);
                slot.task.speed = Some(slot.sampler.record(now, done));
                st.changed_progress.insert(self.id);
                true
            } else {
                false
            }
        };
        if notify {
            let _ = self.inner.changes.send(());
        }
    }
}

#[derive(Debug, Clone)]
pub struct TransferRequest {
    pub account_id: String,
    pub bucket: String,
    pub key: String,
    pub dest: PathBuf,
    pub op: TransferOp,
    pub progress: ProgressSink,
    pub is_text_save: bool,
    pub restored: bool,
    pub is_retry: bool,
    /// 同一任务暂停、断网后从头重传。
    pub restarted: bool,
    pub name_confirmed: bool,
    pub download_plan: DownloadPlan,
}

/// 任务执行体：引擎把 future spawn 到调用方提供的 tokio 运行时上。
/// 返回 `Ok(写入字节数)` / `Err(人话错误信息)`。
///
/// 暂停/挂起/取消 = 引擎 abort 该 future（下一个 await 点丢弃），
/// 不需要 runner 自觉配合取消。
pub type TaskRunner = Arc<
    dyn Fn(TransferRequest) -> Pin<Box<dyn Future<Output = Result<u64, String>> + Send>>
        + Send
        + Sync,
>;

/// 与提交时同一服务商和凭据身份，防止本地记录被编辑后误用旧上传结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadAccount {
    pub id: String,
    binding: Option<[u8; 32]>,
}

impl From<&Account> for UploadAccount {
    fn from(value: &Account) -> Self {
        Self {
            id: value.id.clone(),
            binding: Some(batch::account_binding(value)),
        }
    }
}

/// 单个普通上传确认成功时的列表同步事件，仅供工作区在内存中消费。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadedObject {
    pub task_id: TransferId,
    pub account: UploadAccount,
    pub bucket: String,
    pub region: Option<String>,
    /// 实际提交的对象键，包含冲突处理后的名称。
    pub key: String,
    /// 本次提交只有一个成员，恢复批次计入上次运行已结束的成员。
    pub single: bool,
}

/// 文本保存独立结算，保留本次尝试的身份与地域，不依赖仍在面板里的任务。
pub struct TextSaveResult {
    pub task: TransferTask,
    pub account: UploadAccount,
    pub region: Option<String>,
}

impl TextSaveResult {
    fn new(task: &TransferTask, binding: &Binding) -> Self {
        Self {
            task: task.clone(),
            account: UploadAccount {
                id: task.kind.account_id().to_owned(),
                binding: binding.account,
            },
            region: binding.region.clone(),
        }
    }
}

/// 传输任务（对外只读快照）。
#[derive(Debug, Clone)]
pub struct TransferTask {
    /// 仅限当前运行尝试的内存信息。
    pub speed: Option<Speed>,
    pub quota_wait: Option<Arc<AtomicBool>>,
    pub uploaded: Option<UploadedObject>,
    pub needs_name_confirmation: bool,
    pub id: TransferId,
    pub kind: TransferKind,
    pub batch_id: String,
    pub retry_of: Option<TransferId>,
    pub retry_status: Option<RetryStatus>,
    pub retryable: bool,
    /// 仅普通上传在提交之前出现的源文件问题，须经用户确认才能重新绑定来源。
    pub source_issue: bool,
    /// 上次中断的本地读写位置，不表示服务端已确认的偏移。
    pub interrupted: Option<InterruptedProgress>,
    /// 已到达不可安全中断的提交阶段。
    pub committing: bool,
    pub is_text_save: bool,
    pub legacy: bool,
    /// 本批已结算但不在当前明细中的计数，按批次取一次。
    pub prior: BatchCounts,
    pub download_plan: DownloadPlan,
    pub downloaded: Option<(PathBuf, DownloadIdentity)>,
    /// UI 展示名（调用方入队时给定，如对象名末段）
    pub display_name: String,
    pub state: TransferState,
    /// 失败原因（Failed 或 Skipped 非空；人话文本，可直接展示）
    pub error: Option<String>,
    pub enqueued_at_millis: u64,
    pub finished_at_millis: Option<u64>,
    /// 本轮已传输字节（暂停/重试会清零，因为当前实现从零重传）
    pub bytes_done: u64,
    /// 已知总大小（上传=本地文件长度；下载=Content-Length，可能未知）
    pub bytes_total: Option<u64>,
}

struct TaskSlot {
    task: TransferTask,
    /// 从快照恢复的补传缺少进程内父行 ID。展示时把它放回原批次，调度与结算仍独立。
    restored_origin: Option<String>,
    /// 当前运行尝试的 wrapper 任务句柄（仅 Running 持有；abort 即中止）
    handle: Option<JoinHandle<()>>,
    /// 当前运行尝试代号：完成回调据此丢弃过期结果（防旧 abort 竞态覆盖新状态）
    attempt: u64,
    last_progress_notify: Option<Instant>,
    sampler: speed::Sampler,
    name_confirmed: bool,
    name_conflict: Option<NameConflict>,
    counting_io: bool,
    removed: bool,
    downloaded: Option<(PathBuf, DownloadIdentity)>,
    can_retry: bool,
    binding: Binding,
    retry_sources: Vec<String>,
    restored: bool,
}

#[derive(Default)]
struct EngineState {
    tasks: BTreeMap<TransferId, TaskSlot>,
    batches: HashMap<String, Batch>,
    running: usize,
    settled: Vec<BatchSummary>,
    terminal_saves: Vec<TextSaveResult>,
    uploaded_objects: Vec<UploadedObject>,
    source_cleanup_due: bool,
    /// 进度订阅与状态变更共用 watch。令牌可以合并，结构变化不能被后来的进度覆盖。
    needs_snapshot: bool,
    changed_progress: BTreeSet<TransferId>,
    /// FIFO 待启动队列（存 id；pump 时校验状态仍为 Queued）
    order: VecDeque<TransferId>,
    next_id: u64,
    next_attempt: u64,
    /// 引擎级挂起（系统睡眠/断网）：true 时不启动任何新任务
    suspended: bool,
    exit_hold: bool,
    /// 已在 SQLite 事务内确认接收，尚未发布到可见队列。
    restoring: bool,
}

struct EngineInner {
    upload: Bandwidth,
    download: Bandwidth,
    max_parallel: AtomicUsize,
    runner: TaskRunner,
    handle: tokio::runtime::Handle,
    state: Mutex<EngineState>,
    /// 状态变更令牌：每次 mutation bump 一枚；UI changed().await 后取快照
    changes: watch::Sender<()>,
}

impl EngineInner {
    fn lock(&self) -> MutexGuard<'_, EngineState> {
        // 锁毒化 = 持锁线程 panic：大声响应报，不静默（项目纪律）
        self.state
            .lock()
            .unwrap_or_else(|poisoned| panic!("TransferEngine 状态锁已毒化: {poisoned}"))
    }

    /// 完成回调（wrapper 任务在 fut 结束后调用）。
    /// 过期尝试（attempt 不符）与已移除任务的结果直接丢弃。
    fn complete(self: &Arc<Self>, id: TransferId, attempt: u64, result: Result<u64, String>) {
        {
            let mut st = self.lock();
            let Some(slot) = st.slot_mut(id) else {
                return; // 任务已被移除
            };
            if slot.attempt != attempt {
                return; // 过期回调（此轮已被 abort 并可能已重跑）
            }
            // pause / cancel / suspend_all 只改状态并 abort，不作废 attempt：future 若已在
            // abort 前返回，这里会抢在它们之后拿到锁。非 Running 说明状态已被外部事件
            // 接管（Paused / Cancelled / Waiting），结果必须丢弃，否则断网瞬间的网络错误
            // 会把 Waiting 覆盖成 Failed（P0）。
            if slot.task.state != TransferState::Running {
                return;
            }
            match result {
                Ok(n) => {
                    slot.task.bytes_done = n;
                    slot.task.bytes_total = Some(n);
                    st.finish(id, TransferState::Completed, None);
                }
                Err(message) => {
                    st.finish(id, TransferState::Failed, Some(message));
                }
            }
        }
        self.pump_and_notify();
    }

    /// 尽量启动 Queued 任务填满并发槽位；未挂起才会真正启动。
    fn pump(self: &Arc<Self>) {
        let mut st = self.lock();
        st.needs_snapshot = true;
        if st.suspended || st.exit_hold {
            return; // 挂起期间不启动任何任务（Queued 原地等待恢复）
        }
        let max_parallel = self.max_parallel.load(Ordering::Relaxed);
        while st.running < max_parallel {
            let Some(id) = st.order.pop_front() else {
                break;
            };
            if !st
                .tasks
                .get(&id)
                .is_some_and(|slot| slot.task.state == TransferState::Queued)
            {
                continue;
            }
            st.next_attempt += 1;
            let attempt = st.next_attempt;
            let EngineState { tasks, running, .. } = &mut *st;
            let slot = tasks.get_mut(&id).expect("已核对排队项");
            let t = &mut slot.task;
            let (key, local) = match &t.kind {
                TransferKind::Download { key, dest, .. } => (key, dest),
                TransferKind::Upload { key, source, .. } => (key, source),
            };
            // 覆盖许可仅能交给第一次尝试；恢复和显式重试永不带出旧许可。
            let download_plan = t.download_plan.clone();
            t.download_plan.replace = None;
            let request = TransferRequest {
                account_id: t.kind.account_id().to_owned(),
                bucket: t.kind.bucket().to_owned(),
                key: key.clone(),
                dest: local.clone(),
                op: t.kind.op(),
                progress: ProgressSink {
                    inner: Arc::clone(self),
                    id,
                    attempt,
                },
                is_text_save: t.is_text_save,
                restored: slot.restored,
                is_retry: !slot.retry_sources.is_empty(),
                restarted: slot.attempt != 0,
                name_confirmed: std::mem::take(&mut slot.name_confirmed),
                download_plan,
            };
            *running += 1;
            slot.attempt = attempt;
            slot.can_retry = false;
            slot.last_progress_notify = None;
            slot.downloaded = None;
            t.state = TransferState::Running;
            t.source_issue = false;
            if let Some(last) = t.interrupted {
                eprintln!(
                    "[transfer] event=restart_from_zero task={} previous_bytes={}",
                    id.0, last.done
                );
            }
            t.bytes_done = 0;
            t.bytes_total = None;
            let budget = match request.op {
                TransferOp::Upload => self.upload.clone(),
                TransferOp::Download => self.download.clone(),
            };
            let waiting = Arc::new(AtomicBool::new(false));
            t.quota_wait = Some(waiting.clone());
            let future = (self.runner)(request);
            let engine = Arc::clone(self);
            // wrapper：fut 结束后回引擎登记结果；引擎 abort wrapper 即中止 fut
            let join = self.handle.spawn(async move {
                let result = budget.scope(waiting, future).await;
                engine.complete(id, attempt, result);
            });
            slot.handle = Some(join);
        }
    }

    /// pump + 广播变更令牌（每次状态突变统一出口）。
    fn pump_and_notify(self: &Arc<Self>) {
        self.pump();
        let _ = self.changes.send(());
    }
}

/// 传输引擎。克隆 [`Arc<TransferEngine>`] 或直接共享 `&self` 即可跨任务使用。
#[derive(Clone)]
pub struct TransferEngine {
    inner: Arc<EngineInner>,
}

impl TransferEngine {
    /// 创建引擎。`handle` 为任务执行运行时（AppServices 的 tokio Runtime），
    /// `runner` 为任务执行体，`max_parallel` 为并发上限（0 会被钳到 1）。
    pub fn new(handle: tokio::runtime::Handle, runner: TaskRunner, max_parallel: usize) -> Self {
        let (changes, _) = watch::channel(());
        Self {
            inner: Arc::new(EngineInner {
                upload: Bandwidth::default(),
                download: Bandwidth::default(),
                max_parallel: AtomicUsize::new(max_parallel.max(1)),
                runner,
                handle,
                state: Mutex::new(EngineState::default()),
                changes,
            }),
        }
    }

    /// 以 KiB/s 为单位更新两个方向的共享额度，0 表示不限速。
    pub fn set_bandwidth(&self, upload: u32, download: u32) {
        let upload_changed = self.inner.upload.set_kib_per_second(upload);
        let download_changed = self.inner.download.set_kib_per_second(download);
        if upload_changed || download_changed {
            eprintln!(
                "[transfer] event=limit_changed upload_kib_s={upload} download_kib_s={download}"
            );
        }
    }

    /// 调整并发上限。调小不 abort 已运行任务；调大会立即尝试填满空闲槽位。
    pub fn set_max_parallel(&self, max_parallel: usize) {
        self.inner
            .max_parallel
            .store(max_parallel.max(1), Ordering::Relaxed);
        self.inner.pump_and_notify();
    }

    /// **P0 入口**：系统睡眠 / 网络断开时调用。
    /// 可中断的 Running 任务被 abort 并置为 **Waiting**。已提交项等待真实结果；
    /// Queued 任务保持排队，挂起期间不启动。唤醒/网络恢复调用
    /// [`Self::resume_all`] 自动继续。
    pub fn suspend_all(&self) {
        self.hold(false);
    }

    /// 冻结到队列落盘或安装完成。期间恢复网络不能解除退出冻结。
    pub fn hold_for_exit(&self) {
        self.hold(true);
    }

    fn hold(&self, exiting: bool) {
        let handles: Vec<JoinHandle<()>> = {
            let mut st = self.inner.lock();
            if exiting {
                st.exit_hold = true
            } else {
                st.suspended = true
            }
            st.time_commits(false);
            let ids: Vec<_> = st
                .tasks
                .values()
                .filter_map(|s| {
                    (s.task.state == TransferState::Running && !s.task.committing)
                        .then_some(s.task.id)
                })
                .collect();
            ids.into_iter()
                .filter_map(|id| {
                    let handle = st.stop(id);
                    st.slot_mut(id).unwrap().task.state = TransferState::Waiting;
                    handle
                })
                .collect()
        };
        for handle in handles {
            handle.abort();
        }
        self.inner.pump_and_notify();
    }

    /// **P0 入口**：系统唤醒 / 网络恢复时调用。
    /// 解除挂起，所有 Waiting 任务回到 Queued 并按并发上限继续。
    pub fn resume_all(&self) {
        self.release(false);
    }

    /// 保存或安装失败，只解除当前退出冻结。断网和用户手动暂停的任务仍不启动。
    pub fn release_exit_hold(&self) {
        self.release(true);
    }

    fn release(&self, exiting: bool) {
        {
            let mut st = self.inner.lock();
            if exiting {
                st.exit_hold = false
            } else {
                st.suspended = false
            }
            if st.suspended || st.exit_hold {
                return;
            }
            st.time_commits(true);
            let waiting: Vec<TransferId> = st
                .tasks
                .values()
                .filter(|slot| slot.task.state == TransferState::Waiting)
                .map(|slot| slot.task.id)
                .collect();
            for id in waiting {
                if let Some(slot) = st.slot_mut(id) {
                    slot.task.state = TransferState::Queued;
                    slot.task.error = None;
                    st.order.push_back(id);
                }
            }
        }
        self.inner.pump_and_notify();
    }

    /// 当前全部任务快照（入队顺序）。
    pub fn snapshot(&self) -> Vec<TransferTask> {
        self.inner
            .lock()
            .tasks
            .values()
            .filter(|slot| !slot.removed)
            .map(TaskSlot::snapshot)
            .collect()
    }

    /// 仅供消费结算事件的同一个界面订阅者使用。涉及增删、提交和状态变更时
    /// 返回 None，调用方必须取全量快照。普通进度不克隆不相关行及其路径和错误。
    pub fn take_progress(&self) -> Option<Vec<ProgressUpdate>> {
        let mut st = self.inner.lock();
        if st.needs_snapshot
            || !st.terminal_saves.is_empty()
            || !st.settled.is_empty()
            || !st.uploaded_objects.is_empty()
        {
            return None;
        }
        std::mem::take(&mut st.changed_progress)
            .into_iter()
            .map(|id| {
                let task = &st.tasks.get(&id)?.task;
                (task.state == TransferState::Running).then_some(ProgressUpdate {
                    id,
                    speed: task.speed,
                    done: task.bytes_done,
                    total: task.bytes_total,
                })
            })
            .collect()
    }

    /// 与 take_progress 配对，普通 snapshot 与退出落盘不会确认界面进度。
    pub fn take_snapshot(&self) -> Vec<TransferTask> {
        let mut st = self.inner.lock();
        st.changed_progress.clear();
        st.needs_snapshot = false;
        st.tasks
            .values()
            .filter(|slot| !slot.removed)
            .map(TaskSlot::snapshot)
            .collect()
    }

    /// 订阅状态变更令牌。每次任务状态突变 `changed()` 返回一次；
    /// UI 据此取 [`Self::snapshot`] 刷新（事件驱动，不轮询）。
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.inner.changes.subscribe()
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("传输时间不能早于 Unix 纪元")
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// 等待快照满足条件；超时即 panic（测试兜底，生产无轮询）。
    /// 必须用 await 让出 worker：#[tokio::test] 的用例跑在运行时上，
    /// 同步 sleep 会阻凋调度。
    async fn wait_for(
        engine: &TransferEngine,
        timeout_ms: u64,
        pred: impl Fn(&[TransferTask]) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        loop {
            if pred(&engine.snapshot()) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "等待状态超时：{:?}",
                engine.snapshot()
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    }

    /// 立即成功的 runner（记录每次执行的 key）。
    fn instant_runner(log: Arc<Mutex<Vec<String>>>) -> TaskRunner {
        Arc::new(move |req: TransferRequest| {
            log.lock().unwrap().push(req.key);
            Box::pin(async move { Ok(42) })
        })
    }

    /// 带闸门的 runner：第 `block_on_call` 次（1 起）执行时挂在 Notify 上，
    /// 其余次数立即成功。返回控制句柄用于放行。
    fn gated_runner(
        log: Arc<Mutex<Vec<String>>>,
        block_on_call: usize,
    ) -> (TaskRunner, Arc<tokio::sync::Notify>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let gate_for_runner = Arc::clone(&gate);
        let runner: TaskRunner = Arc::new(move |req: TransferRequest| {
            log.lock().unwrap().push(req.key);
            let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == block_on_call {
                let gate = Arc::clone(&gate_for_runner);
                Box::pin(async move {
                    gate.notified().await;
                    Ok(7)
                })
            } else {
                Box::pin(async move { Ok(7) })
            }
        });
        (runner, gate)
    }

    fn download_key(kind: &TransferKind) -> &str {
        match kind {
            TransferKind::Download { key, .. } | TransferKind::Upload { key, .. } => key,
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enqueue_runs_to_completion_and_reports_bytes() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let engine = TransferEngine::new(
            tokio::runtime::Handle::current(),
            instant_runner(Arc::clone(&log)),
            2,
        );
        let mut rx = engine.subscribe();
        let id1 = engine
            .enqueue_download("a1", "bkt", "k1.txt", PathBuf::from("/tmp/x1"), "k1.txt")
            .unwrap();
        let id2 = engine
            .enqueue_download("a1", "bkt", "k2.txt", PathBuf::from("/tmp/x2"), "k2.txt")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.len() == 2 && tasks.iter().all(|t| t.state == TransferState::Completed)
        })
        .await;
        assert_eq!(log.lock().unwrap().len(), 2);
        let tasks = engine.snapshot();
        assert!(tasks.iter().all(|t| t.finished_at_millis.is_some()));
        assert_eq!(tasks[0].id, id1);
        assert_eq!(tasks[1].id, id2);
        rx.changed().await.expect("变更令牌应仍在");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrency_limit_holds_queue() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (runner, gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let id1 = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        let id2 = engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| t.state == TransferState::Running)
        })
        .await;
        // 第一个挂在闸门上，第二个必须保持 Queued
        let tasks = engine.snapshot();
        let t2 = tasks.iter().find(|t| t.id == id2).unwrap();
        assert_eq!(t2.state, TransferState::Queued);
        assert_eq!(log.lock().unwrap().len(), 1);
        // 放行 → 两个都完成
        gate.notify_one();
        wait_for(&engine, 2000, |tasks| {
            tasks.len() == 2 && tasks.iter().all(|t| t.state == TransferState::Completed)
        })
        .await;
        assert_eq!(log.lock().unwrap().len(), 2);
        assert_ne!(id1, id2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn set_max_parallel_starts_more_without_aborting_running_tasks() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let released = Arc::new(AtomicBool::new(false));
        let released_for_runner = Arc::clone(&released);
        let log_for_runner = Arc::clone(&log);
        let runner: TaskRunner = Arc::new(move |req: TransferRequest| {
            log_for_runner.lock().unwrap().push(req.key);
            let released = Arc::clone(&released_for_runner);
            Box::pin(async move {
                while !released.load(Ordering::SeqCst) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                Ok(7)
            })
        });
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks
                .iter()
                .filter(|t| t.state == TransferState::Running)
                .count()
                == 1
                && tasks.iter().any(|t| t.state == TransferState::Queued)
        })
        .await;

        engine.set_max_parallel(2);
        wait_for(&engine, 2000, |tasks| {
            tasks
                .iter()
                .filter(|t| t.state == TransferState::Running)
                .count()
                == 2
        })
        .await;
        assert_eq!(log.lock().unwrap().len(), 2);

        engine.set_max_parallel(1);
        assert_eq!(
            engine
                .snapshot()
                .iter()
                .filter(|t| t.state == TransferState::Running)
                .count(),
            2,
            "调小并发不应 abort 已运行任务"
        );
        released.store(true, Ordering::SeqCst);
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().all(|t| t.state == TransferState::Completed)
        })
        .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pause_running_then_resume_completes() {
        let log = Arc::new(Mutex::new(Vec::new()));
        // 第 1 次调用挂起（被 abort 也不会返回），第 2 次（resume 后重跑）直接成功
        let (runner, _gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let id = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks
                .first()
                .is_some_and(|t| t.state == TransferState::Running)
        })
        .await;
        assert!(engine.pause(id));
        assert_eq!(engine.snapshot()[0].state, TransferState::Paused);
        assert!(engine.resume(id));
        wait_for(&engine, 2000, |tasks| {
            tasks
                .first()
                .is_some_and(|t| t.state == TransferState::Completed)
        })
        .await;
        // 重跑 = runner 被调用了两次
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    /// P0 回归：future 已在 abort 前返回、`complete` 才抢到锁时，不得把 Waiting
    /// 覆盖成 Failed（断网瞬间的在途请求错误）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn late_completion_never_overwrites_suspended_state() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (runner, _gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let id = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        wait_for(&engine, 2000, |t| {
            t.first().is_some_and(|t| t.state == TransferState::Running)
        })
        .await;
        let attempt = engine.inner.lock().slot_mut(id).unwrap().attempt;
        engine.suspend_all();
        engine
            .inner
            .complete(id, attempt, Err("connection reset".into()));
        assert_eq!(engine.snapshot()[0].state, TransferState::Waiting);
    }

    /// P0：挂起后必须是 Waiting，绝不允许出现 Failed。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn suspend_marks_waiting_never_failed_and_resume_all_recovers() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (runner, gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 2);
        let id1 = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        let id2 = engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| t.state == TransferState::Running)
        })
        .await;
        engine.suspend_all();
        let tasks = engine.snapshot();
        // 挂起后：Running→Waiting，Queued 保持排队；没有任何 Failed
        assert!(tasks.iter().all(|t| t.state != TransferState::Failed));
        assert!(
            tasks
                .iter()
                .any(|t| t.state == TransferState::Waiting || t.state == TransferState::Queued)
        );
        assert_eq!(
            tasks.iter().find(|t| t.id == id1).map(|t| t.state).unwrap(),
            TransferState::Waiting
        );
        // 挂起期间新入队也不启动：runner 调用次数不增长（挂起前 k1/k2 可能
        // 都已开跑，基线取实测值）
        engine
            .enqueue_download("a1", "bkt", "k3", PathBuf::from("/tmp/c"), "k3")
            .unwrap();
        let baseline = log.lock().unwrap().len();
        assert!(baseline >= 1, "挂起前至少 k1 已开跑");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(log.lock().unwrap().len(), baseline);
        // 恢复：全部继续并完成（k1 重跑 + k3 首跑，共 +2）
        engine.resume_all();
        gate.notify_one();
        wait_for(&engine, 2000, |tasks| {
            tasks.len() == 3 && tasks.iter().all(|t| t.state == TransferState::Completed)
        })
        .await;
        // 恢复后确实重跑了任务：终量在 (baseline, baseline+3] 之间
        //（k1/k2 挂起时若仍在 Running 则重跑一次，k3 首跑；竞态下不超上界）
        let final_len = log.lock().unwrap().len();
        assert!(final_len > baseline, "恢复后应有任务重跑");
        assert!(
            final_len <= baseline + 3,
            "重跑次数不得超界：{final_len} vs {baseline}"
        );
        assert!(
            log.lock().unwrap().contains(&"k3".to_string()),
            "挂起后入队的 k3 只能在恢复后开跑"
        );
        let _ = id2;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn failure_records_error_and_retry_requeues() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_runner = Arc::clone(&calls);
        let runner: TaskRunner = Arc::new(move |req: TransferRequest| {
            log.lock().unwrap().push(req.key);
            let call = calls_for_runner.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if call == 0 {
                    req.progress.mark_retryable();
                    Err("网络中断：连接被重置".to_string())
                } else {
                    Ok(9)
                }
            })
        });
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let id = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks
                .first()
                .is_some_and(|t| t.state == TransferState::Failed)
        })
        .await;
        let task = &engine.snapshot()[0];
        assert_eq!(task.error.as_deref(), Some("网络中断：连接被重置"));
        assert!(task.finished_at_millis.is_some());
        assert!(!engine.resume(id));
        let retry = engine.retry_failed(&[id]).unwrap();
        assert_eq!(retry.len(), 1);
        wait_for(&engine, 2000, |tasks| {
            tasks
                .last()
                .is_some_and(|t| t.state == TransferState::Completed)
        })
        .await;
        let snapshot = engine.snapshot();
        assert_eq!(snapshot[0].state, TransferState::Failed);
        assert_eq!(snapshot[0].retry_status, Some(RetryStatus::Completed));
        assert_ne!(snapshot[0].batch_id, snapshot[1].batch_id);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_active_and_queued_without_running_them() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (runner, gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let id1 = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        let id2 = engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| t.state == TransferState::Running)
        })
        .await;
        // 取消排队中的任务：runner 不应被调用
        assert!(engine.cancel(id2));
        // 取消运行中的任务
        assert!(engine.cancel(id1));
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().all(|t| t.state == TransferState::Cancelled)
        })
        .await;
        assert_eq!(log.lock().unwrap().len(), 1); // 只有 k1 跑过
        // 终态任务再取消/暂停：无操作
        assert!(!engine.cancel(id1));
        assert!(!engine.pause(id1));
        assert_eq!(
            engine.snapshot()[0].state,
            TransferState::Cancelled,
            "终态不得被改写"
        );
        gate.notify_one();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn remove_and_clear_finished() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let engine = TransferEngine::new(
            tokio::runtime::Handle::current(),
            instant_runner(Arc::clone(&log)),
            1,
        );
        let id1 = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.len() == 2 && tasks.iter().all(|t| t.state == TransferState::Completed)
        })
        .await;
        assert_eq!(engine.clear_finished(), 2);
        assert!(engine.snapshot().is_empty());
        // 移除不存在的任务：false
        assert!(!engine.remove(id1));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pause_while_queued_never_starts() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let (runner, gate) = gated_runner(Arc::clone(&log), 1);
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        let _id1 = engine
            .enqueue_download("a1", "bkt", "k1", PathBuf::from("/tmp/a"), "k1")
            .unwrap();
        let id2 = engine
            .enqueue_download("a1", "bkt", "k2", PathBuf::from("/tmp/b"), "k2")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| t.state == TransferState::Running)
        })
        .await;
        assert!(engine.pause(id2));
        gate.notify_one(); // 第一个完成，腾出槽位
        wait_for(&engine, 2000, |tasks| {
            tasks
                .first()
                .is_some_and(|t| t.state == TransferState::Completed)
        })
        .await;
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // 排队中被暂停的任务不被 pump 启动
        let task = &engine.snapshot()[1];
        assert_eq!(task.state, TransferState::Paused);
        assert!(log.lock().unwrap().contains(&"k1".to_string()));
        assert!(!log.lock().unwrap().contains(&"k2".to_string()));
    }

    #[test]
    fn state_labels_are_chinese_and_transition_helpers_agree() {
        assert_eq!(TransferState::Queued.label(), "排队中");
        assert_eq!(TransferState::Waiting.label(), "等待恢复");
        assert_eq!(TransferState::Failed.label(), "失败");
        for state in [
            TransferState::Queued,
            TransferState::Running,
            TransferState::Waiting,
            TransferState::Paused,
        ] {
            assert!(state.is_active());
            assert!(!state.is_finished());
        }
        for state in [
            TransferState::Completed,
            TransferState::Failed,
            TransferState::Cancelled,
        ] {
            assert!(!state.is_active());
            assert!(state.is_finished());
        }
    }

    #[test]
    fn download_kind_key_extraction() {
        let kind = TransferKind::Download {
            account_id: "a".into(),
            bucket: "b".into(),
            key: "photos/cat.jpg".into(),
            dest: PathBuf::from("/tmp/cat.jpg"),
        };
        assert_eq!(download_key(&kind), "photos/cat.jpg");
        let up = TransferKind::Upload {
            account_id: "a".into(),
            bucket: "b".into(),
            key: "photos/cat.jpg".into(),
            source: PathBuf::from("/tmp/cat.jpg"),
        };
        assert_eq!(download_key(&up), "photos/cat.jpg");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn enqueue_upload_runs_to_completion() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let engine = TransferEngine::new(
            tokio::runtime::Handle::current(),
            instant_runner(Arc::clone(&log)),
            2,
        );
        engine
            .enqueue_upload(
                "a1",
                "bkt",
                "up.bin",
                PathBuf::from("/tmp/up.bin"),
                "up.bin",
            )
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.len() == 1 && tasks[0].state == TransferState::Completed
        })
        .await;
        assert_eq!(log.lock().unwrap().as_slice(), ["up.bin".to_string()]);
        assert!(matches!(
            engine.snapshot()[0].kind,
            TransferKind::Upload { .. }
        ));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn progress_sink_updates_snapshot_while_running() {
        let gate = Arc::new(tokio::sync::Notify::new());
        let gate_r = Arc::clone(&gate);
        let runner: TaskRunner = Arc::new(move |req: TransferRequest| {
            let gate = Arc::clone(&gate_r);
            Box::pin(async move {
                req.progress.report(50, Some(200));
                gate.notified().await;
                Ok(7)
            })
        });
        let engine = TransferEngine::new(tokio::runtime::Handle::current(), runner, 1);
        engine
            .enqueue_upload("a1", "bkt", "p.bin", PathBuf::from("/tmp/p.bin"), "p.bin")
            .unwrap();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| {
                t.state == TransferState::Running
                    && t.bytes_done == 50
                    && t.bytes_total == Some(200)
            })
        })
        .await;
        gate.notify_one();
        wait_for(&engine, 2000, |tasks| {
            tasks.iter().any(|t| t.state == TransferState::Completed)
        })
        .await;
        let task = &engine.snapshot()[0];
        assert_eq!(task.bytes_done, 7); // complete 用 Ok(n) 覆盖最终值
        assert_eq!(task.bytes_total, Some(7));
    }
}

#[cfg(test)]
mod batch_tests;
