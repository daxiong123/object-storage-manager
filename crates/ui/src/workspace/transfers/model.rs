//! 从引擎的只读快照生成批次和可见行。渲染只访问视口中的行。
//! 重试子任务投影回原位置，失败链只暴露最后一次结果，取消重试恢复前一个问题。
use super::*;
use gpui::{ListAlignment, ListState};
use std::collections::HashSet;

#[derive(Default, Debug, PartialEq)]
pub(in crate::workspace) struct Activity {
    pub active: usize,
    pub paused: usize,
    pub confirm: usize,
    pub pausable: usize,
    pub(super) waiting: usize,
    running: usize,
    known: usize,
    total: u128,
    done: u128,
}

impl Activity {
    fn add(&mut self, task: &TransferTask) {
        if !task.state.is_active() {
            return;
        }
        self.active += 1;
        if !task.committing && task.state != TransferState::Paused {
            self.pausable += 1;
        }
        match task.state {
            TransferState::Paused => {
                self.paused += 1;
                if task.needs_name_confirmation {
                    self.confirm += 1;
                }
                return;
            }
            TransferState::Waiting => {
                self.waiting += 1;
                return;
            }
            // 排队项可能保留上次中断的字节。新请求开始前，汇总不能把它当作已传。
            TransferState::Queued => return,
            TransferState::Running => self.running += 1,
            _ => {}
        }
        self.add_bytes(task);
    }

    fn add_bytes(&mut self, task: &TransferTask) {
        if let Some(total) = task.bytes_total {
            self.known += 1;
            self.total += u128::from(total);
            self.done += u128::from(task.bytes_done.min(total));
        }
    }

    pub fn label(&self) -> String {
        let state = if self.confirm > 0 {
            return format!("{} 项待确认名称", self.confirm);
        } else if self.running > 0 {
            "传输中"
        } else if self.waiting > 0 {
            "等待网络"
        } else if self.active == self.paused {
            "已暂停"
        } else {
            "排队中"
        };
        let n = if self.running > 0 {
            self.running
        } else if self.waiting > 0 {
            self.waiting
        } else if self.paused == self.active {
            self.paused
        } else {
            self.active - self.paused
        };
        format!("{n} 项{state}")
    }

    pub fn progress(&self) -> Option<f32> {
        (self.running > 0
            && self.known == self.active - self.paused - self.waiting
            && self.total > 0)
            .then(|| self.done as f32 / self.total as f32)
    }
}

#[derive(Debug)]
pub(super) struct Group {
    pub id: String,
    pub op: TransferOp,
    pub members: Vec<usize>,
    pub counts: BatchCounts,
    pub active: Vec<TransferId>,
    pub cancellable: bool,
    pub retry: Vec<TransferId>,
    pub saved: Option<usize>,
    pub history_time: Option<i64>,
    pub prior: BatchCounts,
}

impl Group {
    pub fn total(&self) -> usize {
        self.counts.total() + self.active.len()
    }
    pub fn history(&self) -> bool {
        self.history_time.is_some()
    }
    /// 恢复队列时仅继续未完成的文件。问题如果全部来自匿名摘要，筛选后没有可展开的明细。
    pub fn can_expand(&self, problems_only: bool) -> bool {
        !self.history()
            && !self.members.is_empty()
            && (!problems_only
                || self.counts.failed > self.prior.failed
                || self.counts.skipped > self.prior.skipped)
    }
    pub fn has_success(&self) -> bool {
        self.active.is_empty() && self.counts.completed > self.prior.completed
    }
    pub fn success_only(&self) -> bool {
        self.total() > 0 && self.total() == self.counts.completed
    }
}

pub(super) fn problem(task: &TransferTask) -> bool {
    task.needs_name_confirmation
        || matches!(task.state, TransferState::Failed | TransferState::Skipped)
            && task.retry_status.is_none()
}

pub(super) fn is_screenshot_upload(services: &AppServices, task: &TransferTask) -> bool {
    matches!(&task.kind, TransferKind::Upload { source, .. } if services.is_screenshot(source))
}

pub(super) fn may_resubmit(services: &AppServices, task: &TransferTask) -> bool {
    task.state == TransferState::Failed
        && task.source_issue
        && !is_screenshot_upload(services, task)
        && task.retry_status.is_none()
        && !task.is_text_save
        && task.kind.op() == TransferOp::Upload
}

pub(super) fn may_retry(task: &TransferTask) -> bool {
    task.state == TransferState::Failed
        && task.retryable
        && !task.source_issue
        && task.retry_status.is_none()
        && !task.is_text_save
}

pub(super) fn project(tasks: &[TransferTask], history: &[BatchSummary]) -> Vec<Group> {
    let mut groups = Vec::<Group>::new();
    let mut group_index = HashMap::new();
    let mut positions = HashMap::<TransferId, (usize, usize)>::new();
    // snapshot 由提交顺序返回，重试链的父任务先于子任务。
    for (ix, task) in tasks.iter().enumerate() {
        if let Some((g, j)) = task.retry_of.and_then(|id| positions.get(&id).copied()) {
            if task.state != TransferState::Cancelled {
                groups[g].members[j] = ix;
                positions.insert(task.id, (g, j));
            }
            continue;
        }
        // 恢复后不一定持有原会话的父行，子任务仍需可操作。
        let g = *group_index
            .entry(task.batch_id.as_str())
            .or_insert_with(|| {
                groups.push(Group {
                    id: task.batch_id.clone(),
                    op: task.kind.op(),
                    members: Vec::new(),
                    counts: task.prior,
                    active: Vec::new(),
                    cancellable: false,
                    retry: Vec::new(),
                    saved: None,
                    history_time: None,
                    prior: task.prior,
                });
                groups.len() - 1
            });
        positions.insert(task.id, (g, groups[g].members.len()));
        groups[g].members.push(ix);
    }
    for group in &mut groups {
        for &ix in &group.members {
            let task = &tasks[ix];
            match task.state {
                TransferState::Completed => {
                    group.counts.completed += 1;
                    if task.downloaded.is_some() && group.saved.is_none() {
                        group.saved = Some(ix);
                    }
                }
                TransferState::Failed if task.retry_status == Some(RetryStatus::Completed) => {
                    group.counts.completed += 1
                }
                TransferState::Failed => group.counts.failed += 1,
                TransferState::Skipped => group.counts.skipped += 1,
                TransferState::Cancelled => group.counts.cancelled += 1,
                _ => {
                    group.active.push(task.id);
                    group.cancellable |= !task.committing;
                }
            }
            if may_retry(task) {
                group.retry.push(task.id);
            }
        }
    }
    groups.reverse();
    for summary in history {
        if group_index.contains_key(summary.batch_id.as_str()) {
            continue;
        }
        groups.push(Group {
            id: summary.batch_id.clone(),
            op: summary.op,
            members: Vec::new(),
            counts: summary.counts,
            active: Vec::new(),
            cancellable: false,
            retry: Vec::new(),
            saved: None,
            history_time: Some(summary.finished_at_millis),
            prior: BatchCounts::default(),
        });
    }
    groups
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Row {
    Summary(usize),
    Task { index: usize, nested: bool },
}

pub(in crate::workspace) struct TransferPanelState {
    pub list: ListState,
    pub focus: FocusHandle,
    pub previous: Option<FocusHandle>,
    pub needs_focus: bool,
    pub more: bool,
    pub upload_menu: Option<TransferId>,
    pub menu_focus: Option<FocusHandle>,
    pub problems_only: bool,
    pub expanded: HashSet<String>,
    pub(super) groups: Vec<Group>,
    pub(super) rows: Vec<Row>,
    pub(super) unread: HashSet<TransferId>,
    read: HashSet<TransferId>,
    pub activity: Activity,
    pub history: Vec<BatchSummary>,
    pub history_writes: Option<gpui::Task<()>>,
    pub restoring: bool,
    pub restore_error: Option<String>,
    pub pending_target: Option<String>,
    pub message: Option<String>,
    pub notice: super::notifications::NoticeState,
    pub foreground: bool,
    pub(super) status: super::status::Status,
}

impl TransferPanelState {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            list: ListState::new(0, ListAlignment::Top, px(64.)),
            focus,
            previous: None,
            needs_focus: false,
            more: false,
            upload_menu: None,
            menu_focus: None,
            problems_only: false,
            expanded: HashSet::new(),
            groups: Vec::new(),
            rows: Vec::new(),
            unread: HashSet::new(),
            read: HashSet::new(),
            activity: Activity::default(),
            history: vec![],
            history_writes: None,
            restoring: true,
            restore_error: None,
            pending_target: None,
            message: None,
            notice: Default::default(),
            foreground: true,
            status: Default::default(),
        }
    }

    pub fn update(&mut self, tasks: &[TransferTask]) {
        self.activity = Activity::default();
        self.status.running.clear();
        for (index, task) in tasks.iter().enumerate() {
            if task.state == TransferState::Running {
                self.status.running.push(index);
            }
            self.activity.add(task);
        }
        self.groups = project(tasks, &self.history);
        self.unread = tasks
            .iter()
            .filter(|t| problem(t) && !self.read.contains(&t.id))
            .map(|t| t.id)
            .collect();
        self.rebuild(tasks, false);
    }

    pub fn apply_progress(
        &mut self,
        tasks: &mut [TransferTask],
        changes: Vec<object_storage_transfer::ProgressUpdate>,
    ) -> bool {
        for update in changes {
            let Ok(index) = tasks.binary_search_by_key(&update.id, |task| task.id) else {
                return false;
            };
            let task = &mut tasks[index];
            if task.state != TransferState::Running {
                return false;
            }
            if let Some(total) = task.bytes_total {
                self.activity.known -= 1;
                self.activity.total -= u128::from(total);
                self.activity.done -= u128::from(task.bytes_done.min(total));
            }
            task.speed = update.speed;
            task.bytes_done = update.done;
            task.bytes_total = update.total;
            self.activity.add_bytes(task);
        }
        true
    }

    pub fn unread_count(&self) -> usize {
        self.unread.len()
    }

    pub fn rebuild(&mut self, tasks: &[TransferTask], to_top: bool) {
        let mut rows = Vec::new();
        for (ix, group) in self.groups.iter().enumerate() {
            if self.problems_only
                && !group.counts.has_issues()
                && !group
                    .members
                    .iter()
                    .any(|&i| tasks[i].needs_name_confirmation)
            {
                continue;
            }
            if !group.history() && group.total() == 1 && !group.members.is_empty() {
                rows.push(Row::Task {
                    index: group.members[0],
                    nested: false,
                });
            } else {
                rows.push(Row::Summary(ix));
                if self.expanded.contains(&group.id) && group.can_expand(self.problems_only) {
                    rows.extend(
                        group
                            .members
                            .iter()
                            .copied()
                            .filter(|&index| !self.problems_only || problem(&tasks[index]))
                            .map(|index| Row::Task {
                                index,
                                nested: true,
                            }),
                    );
                }
            }
        }
        if to_top || rows != self.rows {
            let offset = self.list.logical_scroll_top();
            self.list.reset(rows.len());
            if !to_top && !rows.is_empty() {
                self.list.scroll_to(gpui::ListOffset {
                    item_ix: offset.item_ix.min(rows.len() - 1),
                    offset_in_item: offset.offset_in_item,
                });
            }
        }
        self.rows = rows;
    }

    /// 不把 overdraw、折叠组头、遮罩下方或后台窗口中的条目算作已读。
    pub fn read_visible(&mut self, tasks: &[TransferTask]) -> bool {
        let view = self.list.viewport_bounds();
        let mut changed = false;
        for ix in self.list.logical_scroll_top().item_ix..self.rows.len() {
            let Some(bounds) = self.list.bounds_for_item(ix) else {
                break;
            };
            if bounds.top() >= view.bottom() {
                break;
            }
            if bounds.bottom() > view.top()
                && let Row::Task { index, .. } = self.rows[ix]
                && let Some(task) = tasks.get(index)
                && self.unread.remove(&task.id)
            {
                self.read.insert(task.id);
                changed = true;
            }
        }
        changed
    }

    pub fn locate(&mut self, id: &str, tasks: &[TransferTask]) {
        self.more = false;
        self.message = None;
        let Some(ix) = self.groups.iter().position(|group| group.id == id) else {
            self.message = Some("这批传输记录已清除或已过期。".into());
            self.problems_only = false;
            self.rebuild(tasks, true);
            return;
        };
        let group = &self.groups[ix];
        self.problems_only = group.counts.has_issues();
        if group.can_expand(self.problems_only) {
            self.expanded.insert(id.to_owned());
        }
        self.rebuild(tasks, true);
        if let Some(item_ix) = self.rows.iter().position(|row| match *row {
            Row::Summary(index) => ix == index,
            Row::Task { index, .. } => self.groups[ix].members.contains(&index),
        }) {
            self.list.scroll_to(gpui::ListOffset {
                item_ix,
                offset_in_item: px(0.),
            });
        }
    }
}
