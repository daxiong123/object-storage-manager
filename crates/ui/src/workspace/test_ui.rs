//! 隔离工作区的渲染与控件操作。每例只往自己的假窗口派发事件。
use super::*;
use gpui::{Bounds, TestAppContext, VisualTestContext};

pub(crate) fn setup(
    cx: &mut TestAppContext,
    scale: f32,
) -> (Entity<WorkspaceView>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        crate::init(cx);
        cx.set_reduce_motion(true);
    });
    let workspace = cx
        .new(|cx| WorkspaceView::for_test(Arc::new(AppServices::open_at(":memory:").unwrap()), cx));
    let (_, cx) = cx.add_window_view(|w, cx| gpui_component::Root::new(workspace.clone(), w, cx));
    cx.run_until_parked();
    cx.simulate_resize(gpui::size(px(720.), px(520.)));
    cx.update(|w, cx| {
        w.activate_window();
        workspace.update(cx, |v, cx| {
            v.settings.ui_font_scale = scale;
            crate::theme::apply_settings(&v.settings, Some(w), cx);
            v.restore_workspace_focus(w, cx);
            cx.notify();
        });
        assert_eq!(tokens::ui_font_scale(), scale);
    });
    cx.simulate_accessibility_activation();
    draw(cx);
    (workspace, cx)
}

pub(crate) fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|w, cx| {
        LABELS.with_borrow_mut(Vec::clear);
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

#[track_caller]
pub(crate) fn bounds(cx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(id)
        .unwrap_or_else(|| panic!("未找到控件 {id}"))
}

#[track_caller]
pub(crate) fn assert_visible(cx: &mut VisualTestContext, id: &'static str) -> Bounds<Pixels> {
    let b = bounds(cx, id);
    let size = cx.update(|w, _| w.viewport_size());
    assert!(
        b.size.width > px(0.)
            && b.size.height > px(0.)
            && b.left() >= px(0.)
            && b.top() >= px(0.)
            && b.right() <= size.width
            && b.bottom() <= size.height,
        "{id} 超出视口 {size:?} 或无尺寸 {b:?}"
    );
    b
}

#[track_caller]
pub(crate) fn click(cx: &mut VisualTestContext, id: &'static str) {
    let position = assert_visible(cx, id).center();
    cx.simulate_click(position, Default::default());
    draw(cx);
}

#[track_caller]
pub(crate) fn scroll(cx: &mut VisualTestContext, id: &'static str, delta_y: f32) {
    let position = bounds(cx, id).center();
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta_y))),
        ..Default::default()
    });
    draw(cx);
}

/// 每个窗口独占一个服务端，按请求顺序返回预置应答。未预置的请求立即失败。
pub(crate) struct Loopback {
    pub address: std::net::SocketAddr,
    script: std::sync::mpsc::Sender<(u16, String)>,
    requests: std::sync::mpsc::Receiver<String>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Loopback {
    pub(crate) fn new() -> Self {
        Self::with_handler(|_| (500, "unexpected request".into()))
    }
    pub(crate) fn with_handler(
        mut respond: impl FnMut(&str) -> (u16, String) + Send + 'static,
    ) -> Self {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::mpsc,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (script, replies) = mpsc::channel::<(u16, String)>();
        let (record, requests) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 {
                        return;
                    }
                    if line == "\r\n" {
                        break;
                    }
                    if request.is_empty()
                        || line.to_ascii_lowercase().starts_with("x-acs-action:")
                        || line.to_ascii_lowercase().starts_with("x-oss-copy-source:")
                    {
                        request.push_str(line.trim_end());
                        request.push('\n');
                    }
                }
                let (code, body) = replies.try_recv().unwrap_or_else(|_| respond(&request));
                record.send(request).unwrap();
                write!(stream,"HTTP/1.1 {code} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        Self {
            address,
            script,
            requests,
            worker: Some(worker),
        }
    }
    pub(crate) fn reply(&self, code: u16, body: impl ToString) {
        self.script.send((code, body.to_string())).unwrap()
    }
    pub(crate) fn take_requests(&self) -> Vec<String> {
        self.requests.try_iter().collect()
    }
}
impl Drop for Loopback {
    fn drop(&mut self) {
        if self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            drop(std::net::TcpStream::connect(self.address).unwrap());
        }
        if let Err(e) = self.worker.take().unwrap().join() {
            if !std::thread::panicking() {
                std::panic::resume_unwind(e)
            }
            eprintln!("本地应答线程异常退出");
        }
    }
}

#[track_caller]
pub(crate) fn control(
    cx: &mut VisualTestContext,
    id: impl Into<gpui::ElementId>,
) -> gpui_base::test_support::ElementSnapshot {
    let id = id.into();
    cx.update(|w, _| {
        gpui_base::test_support::find(w, &[], &id).unwrap_or_else(|| {
            panic!(
                "没有控件 {id:?}，可见路径 {}",
                gpui_base::test_support::registered_paths(w)
            )
        })
    })
}

#[track_caller]
pub(crate) fn press(cx: &mut VisualTestContext, id: impl Into<gpui::ElementId>) {
    let b = control(cx, id);
    assert!(b.visible(), "不可见的控件 {:?}", b.path());
    cx.simulate_click(b.bounds().center(), Default::default());
    draw(cx);
}

pub(crate) fn reveal(
    cx: &mut VisualTestContext,
    body: &'static str,
    id: &'static str,
) -> Bounds<Pixels> {
    let viewport = bounds(cx, body);
    for _ in 0..4 {
        let b = control(cx, id).bounds();
        if b.top() >= viewport.top() && b.bottom() <= viewport.bottom() {
            return b;
        }
        scroll(cx, body, (viewport.center().y - b.center().y).as_f32());
    }
    panic!(
        "滚动无法显示 {id}，正文 {viewport:?} 控件 {:?}",
        control(cx, id).bounds()
    );
}

pub(crate) fn icons(cx: &mut VisualTestContext) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    let icons = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let capture = icons.clone();
    cx.update(|_, app| {
        gpui_component::set_icon_resolver(app, move |path, _| {
            capture.borrow_mut().push(path.into());
            None
        })
    });
    icons
}

pub(crate) fn visible(cx: &mut VisualTestContext, id: impl Into<gpui::ElementId>) -> bool {
    let id = id.into();
    cx.update(|w, _| gpui_base::test_support::find(w, &[], &id).is_some_and(|s| s.visible()))
}

/// 记录当前测试线程最近一帧实际交给布局器的文本和字体。每帧开头重置。
#[derive(Clone, Debug)]
pub(crate) struct Label {
    pub text: String,
    pub font: Option<gpui::SharedString>,
    pub size: Option<gpui::AbsoluteLength>,
    pub color: Option<gpui::Hsla>,
}
thread_local! {
    static LABELS:std::cell::RefCell<Vec<Label>>=const {std::cell::RefCell::new(Vec::new())};
}
pub(crate) fn observe(mut el: gpui::Div, text: &str) -> gpui::Div {
    let style = el.text_style();
    LABELS.with_borrow_mut(|labels| {
        labels.push(Label {
            text: text.into(),
            font: style.font_family.clone(),
            size: style.font_size,
            color: style.color,
        })
    });
    el
}
pub(crate) fn labels() -> Vec<Label> {
    LABELS.with_borrow(Clone::clone)
}
pub(crate) fn has(text: &str) -> bool {
    LABELS.with_borrow(|labels| labels.iter().any(|l| l.text.contains(text)))
}

#[track_caller]
pub(crate) fn dots(cx: &mut VisualTestContext, area: Bounds<Pixels>, color: gpui::Hsla) -> usize {
    cx.update(|w, _| {
        let scale = w.scale_factor();
        let area = area.scale(scale);
        let d = px(6.).scale(scale);
        w.rendered_scene()
            .quads
            .iter()
            .filter(|q| {
                q.bounds.size.width == d
                    && q.bounds.size.height == d
                    && area.contains(&q.bounds.center())
                    && q.corner_radii.top_left.0 >= d.0 / 2.
                    && q.background.as_solid() == Some(color)
            })
            .map(|q| (q.bounds.origin.x.0.to_bits(), q.bounds.origin.y.0.to_bits()))
            .collect::<std::collections::HashSet<_>>()
            .len()
    })
}

#[track_caller]
pub(crate) fn assert_frame(cx: &mut VisualTestContext, id: &'static str, invalid: bool) {
    let b = bounds(cx, id);
    cx.update(|w, app| {
        let c = crate::theme::app_colors(app.theme().mode);
        let area = b.scale(w.scale_factor());
        let next = b.dilate(px(3.)).scale(w.scale_factor());
        let scene = w.rendered_scene();
        let border = scene
            .quads
            .iter()
            .any(|q| q.bounds == area && q.border_color == c.danger && q.border_widths.top.0 > 0.);
        let shadow = scene
            .shadows
            .iter()
            .any(|s| s.color == c.danger_soft && s.bounds == next);
        assert_eq!((border, shadow), (invalid, invalid), "{id} {b:?}");
    });
}

#[track_caller]
pub(crate) fn footer(
    cx: &mut VisualTestContext,
    body: &'static str,
    ids: &[&'static str],
) -> Vec<Bounds<Pixels>> {
    let body = assert_visible(cx, body);
    let size = cx.update(|w, _| w.viewport_size());
    ids.iter()
        .map(|&id| {
            let ctl = control(cx, id);
            let b = ctl.bounds();
            assert!(
                ctl.visible()
                    && b.left() >= px(0.)
                    && b.right() <= size.width
                    && b.top() >= body.bottom()
                    && b.bottom() <= size.height
                    && b.size.height > px(0.),
                "{id} {b:?} 正文 {body:?}"
            );
            b
        })
        .collect()
}

#[track_caller]
pub(crate) fn sharing_scroll(
    cx: &mut VisualTestContext,
    anchor: &'static str,
    ids: &[&'static str],
) {
    let sheet = assert_visible(cx, "sharing-sheet");
    assert!(sheet.size.width <= px(600.));
    let before = footer(cx, "sharing-body", ids);
    let first = bounds(cx, anchor);
    scroll(cx, "sharing-body", -3000.);
    assert!(
        bounds(cx, anchor).top() < first.top(),
        "正文没滚动 {first:?}"
    );
    assert_eq!(before, footer(cx, "sharing-body", ids));
    scroll(cx, "sharing-body", 3000.);
    assert_eq!(before, footer(cx, "sharing-body", ids));
}

pub(crate) fn center_on(cx: &mut VisualTestContext, body: &'static str, id: &'static str) {
    let area = bounds(cx, body);
    let b = bounds(cx, id);
    if b.top() < area.top() || b.bottom() > area.bottom() {
        scroll(cx, body, (area.center().y - b.center().y).as_f32());
    }
    assert!(area.contains(&bounds(cx, id).center()), "{id}");
}

pub(crate) fn assert_loading(cx: &mut VisualTestContext) {
    let painted = icons(cx);
    draw(cx);
    assert!(
        painted.borrow().iter().any(|path| path.contains("loader")),
        "未绘制忙碌指示器 {:?}",
        painted.borrow()
    );
}
