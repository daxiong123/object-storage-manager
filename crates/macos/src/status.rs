//! 系统菜单栏只接收汇总文案。原生菜单按单向事件交付命令，不在 AppKit 回调中重入工作区。
use objc2::{AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send, rc::Retained, sel};
use objc2_app_kit::{
    NSAccessibility, NSImage, NSMenu, NSMenuItem, NSSquareStatusItemLength, NSStatusBar,
    NSStatusBarButton, NSStatusItem,
};
use objc2_foundation::{NSObject, NSObjectProtocol, NSString};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

#[derive(Debug, Clone, Copy)]
pub enum Command {
    Transfers,
    Settings,
}

define_class!(
    // SAFETY: NSObject 子类只持有发送端，两个方法与 NSMenuItem 的 target/action 签名一致。
    #[unsafe(super = NSObject)]
    #[name = "StratumStatusMenuTarget"]
    #[ivars = UnboundedSender<Command>]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(showTransfers:))]
        fn transfers(&self,_:&NSMenuItem){
            if self.ivars().send(Command::Transfers).is_err(){
                eprintln!("[菜单栏] 工作区已关闭，无法打开传输面板");
            }
        }
        #[unsafe(method(showPreferences:))]
        fn settings(&self,_:&NSMenuItem){
            if self.ivars().send(Command::Settings).is_err(){
                eprintln!("[菜单栏] 工作区已关闭，无法打开设置");
            }
        }
    }
);

pub struct StatusItem {
    item: Retained<NSStatusItem>,
    button: Retained<NSStatusBarButton>,
    // NSMenuItem 不拥有 target。保留至从状态栏移除后。
    _target: Retained<Target>,
    summaries: [Retained<NSMenuItem>; 4],
    state: Option<(&'static str, &'static str)>,
    lines: [String; 4],
}

impl StatusItem {
    pub fn install() -> Result<(Self, UnboundedReceiver<Command>), &'static str> {
        let mtm = MainThreadMarker::new().ok_or("菜单栏图标只能在主线程创建")?;
        let (tx, rx) = unbounded_channel();
        let allocated = Target::alloc().set_ivars(tx);
        // SAFETY: 调用 NSObject 的指定初始化方法，返回值由 Retained 管理。
        let target: Retained<Target> = unsafe { msg_send![super(allocated), init] };
        let menu = NSMenu::new(mtm);
        menu.setAutoenablesItems(false);
        let summaries = std::array::from_fn(|_| {
            let line = NSMenuItem::new(mtm);
            line.setEnabled(false);
            line.setHidden(true);
            menu.addItem(&line);
            line
        });
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        for (label, action) in [
            ("打开传输面板", sel!(showTransfers:)),
            ("设置…", sel!(showPreferences:)),
        ] {
            let row = NSMenuItem::new(mtm);
            row.setTitle(&NSString::from_str(label));
            // SAFETY: 两个选择器均在 Target 注册，只由主线程菜单项发送。
            unsafe {
                row.setTarget(Some(&target));
                row.setAction(Some(action));
            }
            menu.addItem(&row);
        }
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSSquareStatusItemLength);
        let Some(button) = item.button(mtm) else {
            bar.removeStatusItem(&item);
            return Err("系统没有创建菜单栏按钮");
        };
        item.setMenu(Some(&menu));
        Ok((
            Self {
                item,
                button,
                _target: target,
                summaries,
                state: None,
                lines: Default::default(),
            },
            rx,
        ))
    }

    pub fn update(
        &mut self,
        symbol: &'static str,
        label: &'static str,
        lines: [String; 4],
    ) -> Result<(), String> {
        if self.state != Some((symbol, label)) {
            let label_text = NSString::from_str(&format!("Stratum · {label}"));
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&label_text),
            )
            .ok_or_else(|| format!("无法加载传输状态图标 {symbol}"))?;
            image.setTemplate(true);
            self.button.setImage(Some(&image));
            self.button.setAccessibilityLabel(Some(&label_text));
            self.button.setToolTip(Some(&label_text));
            self.state = Some((symbol, label));
        }
        for ((row, old), line) in self.summaries.iter().zip(&self.lines).zip(&lines) {
            if old != line {
                row.setTitle(&NSString::from_str(line));
                row.setHidden(line.is_empty());
            }
        }
        self.lines = lines;
        Ok(())
    }
}
impl Drop for StatusItem {
    fn drop(&mut self) {
        self.item.setMenu(None);
        NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
    }
}
