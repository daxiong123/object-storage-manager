//! 菜单栏和面板使用同一份活动任务快照。摘要读取不触发窗口操作或异常已读。
use super::*;
use object_storage_macos::status::{Command, StatusItem};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Status {
    item: Option<StatusItem>,
    commands: Option<gpui::Task<()>>,
    expiry: Option<(Instant, gpui::Task<()>)>,
    pending: bool,
    pub running: Vec<usize>,
}

impl Status {
    // 激活和重新显示的通知顺序不固定，只有本次变化的属性转为 false 才取消。
    pub(super) fn window_changed(&mut self, entered: bool) -> bool {
        self.pending &= entered;
        self.pending
    }

    pub(super) fn take_open_request(&mut self, foreground: bool, blocked: bool) -> bool {
        foreground && !blocked && std::mem::take(&mut self.pending)
    }
}

#[derive(Default)]
struct Direction {
    count: usize,
    measured: usize,
    speed: f64,
}

pub(super) fn format_rate(bytes: f64) -> String {
    let kib = bytes / 1024.;
    if kib >= 1024. * 1024. {
        format!("{:.1} GiB/s", kib / (1024. * 1024.))
    } else if kib >= 1024. {
        format!("{:.1} MiB/s", kib / 1024.)
    } else if kib < 0.1 {
        "< 0.1 KiB/s".into()
    } else {
        format!("{kib:.1} KiB/s")
    }
}

fn duration(s: u64) -> String {
    match s {
        0..60 => format!("{s} 秒"),
        60..3600 => format!("{} 分 {} 秒", s / 60, s % 60),
        _ => format!("{} 小时 {} 分", s / 3600, s / 60 % 60),
    }
}

pub(super) fn task_rate(task: &TransferTask, now: Instant) -> String {
    let Some(speed) = task.speed else {
        return "正在准备".into();
    };
    if speed.expires() <= now {
        return if task
            .quota_wait
            .as_ref()
            .is_some_and(|w| w.load(Ordering::Acquire))
        {
            "限速等待".into()
        } else {
            "等待数据".into()
        };
    }
    let Some(rate) = speed.bytes_per_second(now) else {
        return "正在计算".into();
    };
    let mut label = format_rate(rate);
    if let Some(left) = speed.remaining(now, task.bytes_done, task.bytes_total) {
        label.push_str(&format!(" · 约 {}", duration(left)));
    }
    label
}

impl Direction {
    fn text(&self, label: &str) -> String {
        let mut text = format!("{label} {} 项", self.count);
        if self.count > 0 {
            text.push_str(" · ");
            if self.measured == 0 {
                text.push_str("速率待定");
            } else {
                text.push_str(&format_rate(self.speed));
                if self.measured != self.count {
                    text.push_str(&format!("（{} 项）", self.measured));
                }
            }
        }
        text
    }
}

impl TransferPanelState {
    pub(super) fn rate_text(&self, tasks: &[TransferTask], now: Instant) -> [String; 2] {
        let mut up = Direction::default();
        let mut down = Direction::default();
        for &ix in &self.status.running {
            let task = &tasks[ix];
            let dir = match task.kind.op() {
                TransferOp::Upload => &mut up,
                TransferOp::Download => &mut down,
            };
            dir.count += 1;
            if !task.committing
                && let Some(rate) = task.speed.and_then(|s| s.bytes_per_second(now))
            {
                dir.measured += 1;
                dir.speed += rate;
            }
        }
        [up.text("上传"), down.text("下载")]
    }

    fn summary(
        &self,
        tasks: &[TransferTask],
        now: Instant,
    ) -> (&'static str, &'static str, [String; 4]) {
        let a = &self.activity;
        let unread = self.unread_count();
        let queued = a.active - self.status.running.len() - a.paused - a.waiting;
        let (icon, state) = if self.restoring {
            ("arrow.clockwise", "正在恢复传输记录")
        } else if self.restore_error.is_some() {
            ("exclamationmark.triangle", "未能恢复传输记录")
        } else if unread > 0 || a.confirm > 0 {
            ("exclamationmark.circle", "需要处理")
        } else if !self.status.running.is_empty() {
            ("arrow.up.arrow.down.circle.fill", "传输中")
        } else if a.waiting > 0 {
            ("wifi.slash", "等待恢复")
        } else if a.paused > 0 {
            ("pause.circle", "手动暂停")
        } else if queued > 0 {
            ("clock", "排队中")
        } else {
            ("arrow.up.arrow.down.circle", "当前没有传输")
        };
        let mut lines: [String; 4] = Default::default();
        lines[0] = format!("Stratum · {state}");
        if !self.restoring && (self.restore_error.is_none() || a.active > 0 || unread > 0) {
            if a.active > 0 {
                let [up, down] = self.rate_text(tasks, now);
                lines[1] = up;
                lines[2] = down;
            }
            if a.active > 0 || unread > 0 {
                lines[3] = format!(
                    "排队 {queued} · 等待 {} · 暂停 {} · 未读异常 {unread}",
                    a.waiting,
                    a.paused - a.confirm
                );
                if a.confirm > 0 {
                    lines[3].push_str(&format!(" · 待确认 {}", a.confirm));
                }
            }
        }
        (icon, state, lines)
    }
}

impl WorkspaceView {
    pub(in crate::workspace) fn configure_status_item(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = &mut self.transfer_panel.status;
        if !self.settings.show_transfer_status {
            status.pending = false;
            status.commands = None;
            status.item = None;
            return;
        }
        if status.item.is_some() || cfg!(test) {
            return;
        }
        let (item, mut rx) = match StatusItem::install() {
            Ok(pair) => pair,
            Err(error) => {
                self.transfer_error(format!("菜单栏未启用：{error}"));
                cx.notify();
                return;
            }
        };
        status.item = Some(item);
        status.commands = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(action) = rx.recv().await {
                if let Err(error) = this.update_in(cx, |view, w, cx| {
                    view.handle_status_item_command(action, w, cx);
                }) {
                    eprintln!("[菜单栏] 主窗口已关闭：{error}");
                    break;
                }
            }
        }));
        self.sync_status(cx);
    }

    pub(in crate::workspace) fn handle_status_item_command(
        &mut self,
        action: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.show_transfer_status {
            return;
        }
        match action {
            Command::Transfers => {
                window.activate_window();
                cx.activate(true);
                if !self.transfers_expanded {
                    self.transfer_panel.status.pending = true;
                    cx.notify();
                }
            }
            Command::Settings => {
                self.transfer_panel.status.pending = false;
                self.open_settings_from_status_menu(window, cx);
            }
        }
    }

    pub(super) fn sync_status(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if self.transfer_panel.status.item.is_some() {
            let (symbol, label, lines) = self.transfer_panel.summary(&self.transfers, now);
            if let Some(item) = &mut self.transfer_panel.status.item
                && let Err(error) = item.update(symbol, label, lines)
            {
                self.transfer_panel.status.item = None;
                self.transfer_error(error);
            }
        }
        // 只在最近一次有效样本到期时失效。保留更早已挂的唤醒，避免每个数据块创建计时器。
        let status = &mut self.transfer_panel.status;
        let next = status
            .running
            .iter()
            .filter_map(|&i| {
                let task = &self.transfers[i];
                if task.committing {
                    return None;
                }
                task.speed.map(|s| s.expires()).filter(|&when| when > now)
            })
            .min();
        let Some(next) = next else {
            status.expiry = None;
            return;
        };
        if status.expiry.as_ref().is_some_and(|(at, _)| *at <= next) {
            return;
        }
        status.expiry = Some((
            next,
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(next.saturating_duration_since(Instant::now()))
                    .await;
                if let Err(error) = this.update(cx, |this, cx| {
                    this.transfer_panel.status.expiry = None;
                    this.sync_status(cx);
                    cx.notify();
                }) {
                    eprintln!("[传输] 速率到期时工作区已关闭：{error}")
                }
            }),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::item;
    use super::*;

    #[gpui::test]
    fn menu_counts_only_running_and_never_includes_names(cx: &mut gpui::TestAppContext) {
        let mut panel = cx.update(|cx| TransferPanelState::new(cx.focus_handle()));
        let mut tasks: Vec<_> = (1..=7)
            .map(|id| {
                item(
                    id,
                    "B",
                    match id {
                        1 | 2 => TransferState::Running,
                        7 => TransferState::Paused,
                        _ => TransferState::Queued,
                    },
                )
            })
            .collect();
        panel.update(&tasks);
        assert_eq!(panel.summary(&tasks, Instant::now()).1, "正在恢复传输记录");
        panel.restoring = false;
        let (_, state, lines) = panel.summary(&tasks, Instant::now());
        assert_eq!(state, "传输中");
        assert!(lines[2].starts_with("下载 2 项"));
        assert_eq!(lines[3], "排队 4 · 等待 0 · 暂停 1 · 未读异常 0");
        assert!(!lines.join("").contains("jpg"));
        tasks[0].state = TransferState::Failed;
        panel.update(&tasks);
        assert_eq!(panel.summary(&tasks, Instant::now()).1, "需要处理");
        assert_eq!(panel.unread_count(), 1);
        panel.restore_error = Some("secret".into());
        assert_eq!(panel.summary(&tasks, Instant::now()).1, "未能恢复传输记录");
    }
    #[test]
    fn menu_request_only_survives_while_the_user_stays() {
        let mut status = Status {
            pending: true,
            ..Default::default()
        };
        assert!(status.window_changed(true));
        assert!(!status.take_open_request(false, false));
        assert!(!status.take_open_request(true, true));
        assert!(!status.window_changed(false));
        assert!(!status.window_changed(true));
        assert!(!status.take_open_request(true, false));
        status.pending = true;
        assert!(status.take_open_request(true, false));
        assert!(!status.take_open_request(true, false));
    }

    #[test]
    fn partial_aggregate_marks_its_measured_subset() {
        let direction = Direction {
            count: 3,
            measured: 2,
            speed: 4194304.,
        };
        assert_eq!(direction.text("下载"), "下载 3 项 · 4.0 MiB/s（2 项）");
    }
    #[test]
    fn binary_rate_units_and_duration() {
        assert_eq!(format_rate(4194304.), "4.0 MiB/s");
        assert_eq!(duration(135), "2 分 15 秒");
        assert_eq!(duration(3601), "1 小时 0 分");
    }
}
