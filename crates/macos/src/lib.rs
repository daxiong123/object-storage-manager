#![allow(unexpected_cfgs)]

//! macOS native integration：Keychain / NSWorkspace / QuickLook / Pasteboard / 通知
//!
//! 依赖方向：Security.framework（Rust binding：security-framework 3）、AppKit
//! （objc 0.2）、Network.framework（NWPathMonitor，C API）等系统框架。
//! 文件对话框使用 GPUI 的异步接口。事件处理器同步打开 NSPanel
//! 会重入 GPUI 的借用并导致崩溃。其他系统能力通过 macOS 框架提供。

pub mod about;
pub mod appearance;
pub mod clipboard;
pub mod keychain;
pub mod notifications;
pub mod quicklook;
pub mod status;
pub mod system_events;
pub mod termination;

pub use about::{set_application_icon, show_about_panel};
pub use clipboard::{clear_if_equals as clear_clipboard_if_equals, copy_text as copy_to_clipboard};
pub use keychain::{
    KEYCHAIN_SERVICE, KeychainCredentialStore, KeychainError, LEGACY_KEYCHAIN_SERVICE,
};
pub use quicklook::quick_look;
pub use system_events::{EventCallback, start_network_monitor, start_sleep_wake_monitor};

/// 系统设置里的双击间隔（`NSEvent.doubleClickInterval`，秒）。
/// 用于「单击选择 / 双击编辑」的仲裁：单击要等过这个窗口才提交，
/// 避免双击的第一次点击先触发选中/加载。
pub fn double_click_interval() -> std::time::Duration {
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let seconds: f64 = msg_send![class!(NSEvent), doubleClickInterval];
        let seconds = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.5
        };
        std::time::Duration::from_secs_f64(seconds)
    }
}

/// 交给 macOS 默认应用打开本地文件（预览/编辑入口）。
/// 使用 NSWorkspace，不通过 shell 拼接路径，避免路径注入与空格转义问题。
pub fn open_with_default_app(path: &std::path::Path) -> Result<(), String> {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CString;

    let path = path
        .to_str()
        .ok_or_else(|| format!("文件路径不是有效 UTF-8：{}", path.display()))?;
    let path = CString::new(path).map_err(|_| "文件路径包含 NUL 字节".to_string())?;
    unsafe {
        let ns_path: *mut Object = msg_send![class!(NSString), alloc];
        let ns_path: *mut Object = msg_send![ns_path, initWithUTF8String: path.as_ptr()];
        if ns_path.is_null() {
            return Err("创建 macOS 文件路径对象失败".into());
        }
        let url: *mut Object = msg_send![class!(NSURL), fileURLWithPath: ns_path];
        if url.is_null() {
            return Err("创建 macOS 文件 URL 失败".into());
        }
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return Err("获取 NSWorkspace 失败".into());
        }
        let opened: bool = msg_send![workspace, openURL: url];
        if opened {
            Ok(())
        } else {
            Err(format!(
                "macOS 没有可打开文件的应用：{}",
                path.to_string_lossy()
            ))
        }
    }
}

/// 让 Finder 进入已核验的下载目录。目录可能是云端创建的应用包，
/// 禁止交给 openURL 或默认应用打开，避免将定位操作变成启动应用。
pub fn open_directory_in_finder(path: &std::path::Path) -> Result<(), String> {
    use objc::runtime::{BOOL, Object, YES};
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::CString;
    if !path.is_absolute() {
        return Err("下载目录必须使用绝对路径".into());
    }
    let name = path.to_str().ok_or("下载目录不是有效的 UTF-8 路径")?;
    let name = CString::new(name).map_err(|_| "下载目录包含 NUL 字节")?;
    // SAFETY: NSString 在当前 autorelease pool 内保持有效。根据 AppKit NSWorkspace.h，
    // 第一个参数为 nil 时打开第二个参数指定的目录，不会运行或选中其中的文件。
    unsafe {
        let directory: *mut Object = msg_send![class!(NSString),stringWithUTF8String:name.as_ptr()];
        if directory.is_null() {
            return Err("无法创建 Finder 目录路径".into());
        }
        let workspace: *mut Object = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return Err("获取 NSWorkspace 失败".into());
        }
        let no_selection = std::ptr::null_mut::<Object>();
        let opened: BOOL =
            msg_send![workspace, selectFile:no_selection inFileViewerRootedAtPath:directory];
        if opened != YES {
            return Err(format!("Finder 无法打开下载目录：{}", path.display()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod finder_tests {
    use super::*;
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

    #[test]
    fn finder_rejects_invalid_download_directories_before_calling_appkit() {
        for path in [
            Path::new("relative.app"),
            Path::new("/x\0y"),
            Path::new(OsStr::from_bytes(b"/x\xff")),
        ] {
            assert!(open_directory_in_finder(path).is_err());
        }
    }
}
