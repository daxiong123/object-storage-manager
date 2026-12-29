//! 让 Dock、注销等 AppKit 退出请求也经过应用自己的异步队列保护。
use objc::{
    runtime::{Class, Imp, Object, Sel, YES, class_addMethod},
    sel, sel_impl,
};
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

struct Gate {
    requests: UnboundedSender<()>,
    approved: AtomicBool,
}

impl Gate {
    fn new() -> (Self, UnboundedReceiver<()>) {
        let (requests, rx) = unbounded_channel();
        (
            Self {
                requests,
                approved: AtomicBool::new(false),
            },
            rx,
        )
    }
    // NSApplicationTerminateReply 是 NSUInteger。取消本次系统请求，之后由
    // GPUI 在成功保存后重新发起；不要用嵌套的 AppKit 模态循环重入 GPUI。
    fn reply(&self) -> usize {
        if self.approved.swap(false, Ordering::AcqRel) {
            return 1; // NSTerminateNow
        }
        if self.requests.send(()).is_err() {
            eprintln!("[退出] 主窗口未接收系统退出请求，拒绝跳过队列检查");
        }
        0 // NSTerminateCancel
    }
}

static GATE: OnceLock<Gate> = OnceLock::new();

unsafe extern "C" fn should_terminate(_: *mut Object, _: Sel, _: *mut Object) -> usize {
    match GATE.get() {
        Some(gate) => gate.reply(),
        None => {
            eprintln!("[退出] 系统退出委托尚未初始化");
            0
        }
    }
}

/// 仅桌面入口在主线程、Application::run 之前安装。GPUI 0.3.0 在进程启动时
/// 注册此类，但只实现 willTerminate。将来框架接管 shouldTerminate 时显式报错，
/// 不替换框架实现，也不改变 NSApplication 的委托对象。
pub fn install() -> Result<UnboundedReceiver<()>, &'static str> {
    if objc2::MainThreadMarker::new().is_none() {
        return Err("必须从主线程注册系统退出委托");
    }
    let delegate = Class::get("GPUIApplicationDelegate").ok_or("未找到 GPUI 应用委托")?;
    let selector = sel!(applicationShouldTerminate:);
    if delegate.instance_method(selector).is_some() {
        return Err("GPUI 已实现系统退出委托，请核对队列保护逻辑");
    }
    let (gate, rx) = Gate::new();
    GATE.set(gate).map_err(|_| "系统退出委托已初始化")?;
    // SAFETY: 仅在已注册类上追加一个缺失方法。签名来自 NSApplication.h，64 位
    // NSUInteger、self、_cmd、NSApplication *，回调不借用 GPUI 状态，不跨 FFI 展开。
    let added = unsafe {
        let imp = std::mem::transmute::<
            unsafe extern "C" fn(*mut Object, Sel, *mut Object) -> usize,
            Imp,
        >(should_terminate);
        class_addMethod(
            (delegate as *const Class).cast_mut(),
            selector,
            imp,
            c"Q@:@".as_ptr(),
        )
    };
    if added != YES {
        return Err("注册系统退出委托失败");
    }
    Ok(rx)
}

/// 只能在所有检查和落盘完成后、调用 gpui::App::quit 之前调用一次。
pub fn approve_once() {
    GATE.get()
        .expect("未注册系统退出委托")
        .approved
        .store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termination_is_cancelled_until_checked_and_approval_is_consumed_once() {
        let (gate, mut rx) = Gate::new();
        assert_eq!(gate.reply(), 0);
        rx.try_recv().unwrap();
        gate.approved.store(true, Ordering::Release);
        assert_eq!(gate.reply(), 1);
        assert!(rx.try_recv().is_err());
        assert_eq!(gate.reply(), 0);
        rx.try_recv().unwrap();
        drop(rx);
        assert_eq!(gate.reply(), 0);
    }
}
