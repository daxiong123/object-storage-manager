//! 只在主线程启动及 AppKit 偏好变化时读取外观。渲染路径只使用已缓存的颜色。
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSColor, NSColorSpace, NSSystemColorsDidChangeNotification, NSWorkspace,
    NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
};
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol, NSOperationQueue,
};
use std::ptr::NonNull;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayPreferences {
    pub accent: [f32; 3],
    pub increase_contrast: bool,
    pub reduce_transparency: bool,
}

impl DisplayPreferences {
    pub fn read() -> Result<Self, &'static str> {
        let _main = MainThreadMarker::new().ok_or("系统外观必须在主线程读取")?;
        let rgb = NSColor::controlAccentColor()
            .colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())
            .ok_or("无法将系统强调色转换到 sRGB")?;
        let workspace = NSWorkspace::sharedWorkspace();
        Ok(Self {
            accent: [
                rgb.redComponent(),
                rgb.greenComponent(),
                rgb.blueComponent(),
            ]
            .map(|channel| channel.clamp(0.0, 1.0) as f32),
            increase_contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
            reduce_transparency: workspace.accessibilityDisplayShouldReduceTransparency(),
        })
    }
}

struct Observer {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Drop for Observer {
    fn drop(&mut self) {
        // 令牌与产生它的通知中心一起保活，取消订阅后再释放。
        unsafe { self.center.removeObserver(self.token.as_ref()) };
    }
}

/// 由应用持有，随应用退出或重新初始化自动退订。
pub struct DisplayObserver {
    _observers: [Observer; 2],
}

impl DisplayObserver {
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        let _main = MainThreadMarker::new().expect("系统外观监听必须在主线程初始化");
        let changed = RcBlock::new(move |_: NonNull<NSNotification>| notify());
        let queue = NSOperationQueue::mainQueue();
        let observe = |center: Retained<NSNotificationCenter>, name: &NSNotificationName| {
            // 不筛选通知对象。回调只发送变更信号，避免在 AppKit 回调中重入 GPUI。
            let token = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    Some(&queue),
                    &changed,
                )
            };
            Observer { center, token }
        };
        Self {
            _observers: [
                observe(NSNotificationCenter::defaultCenter(), unsafe {
                    NSSystemColorsDidChangeNotification
                }),
                observe(
                    NSWorkspace::sharedWorkspace().notificationCenter(),
                    unsafe { NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification },
                ),
            ],
        }
    }
}
