//! macOS 用户通知。委托在应用启动前安装；通知只携带随机批次 ID 和分类计数。
//! 裸二进制没有可用的 UNUserNotificationCenter，不能向它发送消息（会抛异常）。

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};

use block2::{DynBlock, RcBlock};
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{Bool, ProtocolObject},
};
use objc2_foundation::{NSArray, NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationDefaultActionIdentifier, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

const PREFIX: &str = "stratum.transfer.";
pub const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=io.stratum.app";

/// macOS 在主窗口隐藏但应用仍在前台时也走 willPresent。事件回调可能在非主线程。
static WINDOW_FOREGROUND: AtomicBool = AtomicBool::new(true);

pub fn set_window_foreground(visible_and_active: bool) {
    WINDOW_FOREGROUND.store(visible_and_active, Ordering::Release);
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Permission {
    #[default]
    Checking,
    Unavailable,
    NotRequested,
    Denied,
    Allowed,
}

fn batch_id(identifier: &str) -> Option<String> {
    let id = identifier.strip_prefix(PREFIX)?;
    let canonical = Uuid::parse_str(id).ok()?.to_string();
    (canonical == id).then_some(canonical)
}

fn identifier(id: &str) -> Result<Retained<NSString>, String> {
    let value = format!("{PREFIX}{id}");
    if batch_id(&value).is_none() {
        return Err("通知批次标识无效".into());
    }
    Ok(NSString::from_str(&value))
}

define_class!(
    // SAFETY: NSObject 无额外子类约束。跨线程的委托只持有线程安全的发送端。
    #[unsafe(super = NSObject)]
    #[name = "StratumTransferNotificationDelegate"]
    #[ivars = UnboundedSender<String>]
    struct NotificationDelegate;

    unsafe impl NSObjectProtocol for NotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for NotificationDelegate {
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn on_response(&self, _: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &DynBlock<dyn Fn()>) {
            // SAFETY: 常量由 UserNotifications 导出，最低系统为 macOS 14。
            if *response.actionIdentifier() == *unsafe { UNNotificationDefaultActionIdentifier } {
                let identifier = response.notification().request().identifier().to_string();
                if let Some(id) = batch_id(&identifier)
                    && self.ivars().send(id).is_err() {
                    eprintln!("[通知] 窗口已退出，无法定位批次");
                }
            }
            done.call(());
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn on_presentation(&self, _: &UNUserNotificationCenter, _: &UNNotification, done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            let options = if WINDOW_FOREGROUND.load(Ordering::Acquire) {
                UNNotificationPresentationOptions::empty()
            } else {
                UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List
            };
            done.call((options,));
        }
    }
);

/// 系统弱持有委托，这里强持有至窗口监听任务结束。冷启动点击可先排队。
pub struct Inbox {
    _delegate: Retained<NotificationDelegate>,
    receiver: UnboundedReceiver<String>,
}

impl Inbox {
    pub fn install() -> Option<Self> {
        let center = center()?;
        let (sender, receiver) = unbounded_channel();
        let allocated = NotificationDelegate::alloc().set_ivars(sender);
        // SAFETY: 完成 NSObject 的指定初始化，返回的 +1 引用受 Retained 管理。
        let delegate: Retained<NotificationDelegate> = unsafe { msg_send![super(allocated), init] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Some(Self {
            _delegate: delegate,
            receiver,
        })
    }

    pub async fn next_batch(&mut self) -> Option<String> {
        self.receiver.recv().await
    }
}

fn center() -> Option<Retained<UNUserNotificationCenter>> {
    (NSBundle::mainBundle().bundleIdentifier()?.to_string() == "io.stratum.app")
        .then(UNUserNotificationCenter::currentNotificationCenter)
}

fn system_result(error: *mut NSError) -> Result<(), String> {
    // SAFETY: 只在系统 completion 的生命周期内借用，错误仅取域和代码，不输出 userInfo。
    if let Some(error) = unsafe { error.as_ref() } {
        Err(format!("{} ({})", error.domain(), error.code()))
    } else {
        Ok(())
    }
}

pub async fn permission(request: bool) -> Result<Permission, String> {
    let Some(center) = center() else {
        return Ok(Permission::Unavailable);
    };
    if request {
        let (send, mut receive) = unbounded_channel();
        let handler = RcBlock::new(move |_: Bool, error: *mut NSError| {
            if send.send(system_result(error)).is_err() {
                eprintln!("[通知] 授权请求的接收端已关闭");
            }
        });
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert,
            &handler,
        );
        drop(handler);
        receive.recv().await.ok_or("系统未返回授权结果")??;
    }
    let (send, mut receive) = unbounded_channel();
    let handler = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: settings 在此回调作用域内由系统保证有效。
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let permission = match status {
            UNAuthorizationStatus::Authorized | UNAuthorizationStatus::Provisional => {
                Ok(Permission::Allowed)
            }
            UNAuthorizationStatus::NotDetermined => Ok(Permission::NotRequested),
            UNAuthorizationStatus::Denied => Ok(Permission::Denied),
            _ => Err(format!("无法识别系统通知授权状态 ({})", status.0)),
        };
        if send.send(permission).is_err() {
            eprintln!("[通知] 授权查询的接收端已关闭");
        }
    });
    center.getNotificationSettingsWithCompletionHandler(&handler);
    drop(handler);
    receive.recv().await.ok_or("系统未返回通知设置")?
}

pub struct TransferNotice {
    pub upload: bool,
    pub completed: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
}

impl TransferNotice {
    fn text(&self) -> (String, String) {
        let op = if self.upload { "上传" } else { "下载" };
        let result = if self.failed + self.skipped > 0 {
            "有项目需处理"
        } else {
            "已完成"
        };
        let body = [
            ("成功", self.completed),
            ("失败", self.failed),
            ("跳过", self.skipped),
            ("取消", self.cancelled),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(label, n)| format!("{label} {n} 项"))
        .collect::<Vec<_>>()
        .join(" · ");
        (format!("{op}{result}"), body)
    }

    pub async fn post(self, id: &str) -> Result<(), String> {
        let center = center().ok_or("通知仅在 Stratum.app 中可用")?;
        let content = UNMutableNotificationContent::new();
        let (title, body) = self.text();
        content.setTitle(&NSString::from_str(&title));
        content.setBody(&NSString::from_str(&body));
        let id = identifier(id)?;
        let request =
            UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let (send, mut receive) = unbounded_channel();
        let handler = RcBlock::new(move |error: *mut NSError| {
            if send.send(system_result(error)).is_err() {
                eprintln!("[通知] 提交结果的接收端已关闭");
            }
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&handler));
        drop(handler);
        receive.recv().await.ok_or("系统未返回通知提交结果")?
    }
}

pub fn remove(ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let Some(center) = center() else { return };
    let identifiers: Vec<_> = ids
        .iter()
        .filter_map(|id| match identifier(id) {
            Ok(value) => Some(value),
            Err(err) => {
                eprintln!("[通知] 清理失败：{err}");
                None
            }
        })
        .collect();
    let values = NSArray::from_retained_slice(&identifiers);
    center.removePendingNotificationRequestsWithIdentifiers(&values);
    center.removeDeliveredNotificationsWithIdentifiers(&values);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_canonical_transfer_identifiers() {
        let id = Uuid::new_v4().to_string();
        assert_eq!(batch_id(&format!("{PREFIX}{id}")), Some(id));
        for other in [
            "stratum.transfer.bucket/a.png",
            "stratum.update.1",
            "",
            "stratum.transfer.",
        ] {
            assert!(batch_id(other).is_none());
        }
    }

    #[test]
    fn notification_text_contains_only_direction_and_counts() {
        let notice = TransferNotice {
            upload: false,
            completed: 7,
            failed: 1,
            skipped: 0,
            cancelled: 2,
        };
        assert_eq!(
            notice.text(),
            (
                "下载有项目需处理".into(),
                "成功 7 项 · 失败 1 项 · 取消 2 项".into()
            )
        );
    }
}
