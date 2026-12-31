//! NSPasteboard 支持复制对象链接、读取单张剪贴板图片，并可在指定时间后清除仍在剪贴板里的签名链接。
//!
//! 直接走 AppKit `NSPasteboard`，不经 shell / pbcopy。类型用
//! `public.utf8-plain-text`（即 `NSPasteboardTypeString`）。

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

use objc::rc::{StrongPtr, autoreleasepool};
use objc::runtime::Object;
use objc::{class, msg_send, sel, sel_impl};
use std::ffi::CString;

const PASTEBOARD_TYPE_UTF8: &str = "public.utf8-plain-text";
const PASTEBOARD_TYPE_URL: &str = "public.url";
const PASTEBOARD_TYPE_LEGACY_URL: &str = "NSURLPboardType";
const PASTEBOARD_TYPE_FILE_URL: &str = "public.file-url";
const PASTEBOARD_TYPE_PROMISED_FILE_URL: &str = "com.apple.pasteboard.promised-file-url";
const PASTEBOARD_TYPE_FILENAMES: &str = "NSFilenamesPboardType";
const PASTEBOARD_TYPE_FILES_PROMISE: &str = "NSFilesPromisePboardType";
const PASTEBOARD_TYPE_PNG: &str = "public.png";
const PASTEBOARD_TYPE_TIFF: &str = "public.tiff";
const PASTEBOARD_TYPE_JPEG: &str = "public.jpeg";
const PASTEBOARD_TEXT_TYPES: [&str; 4] = [
    PASTEBOARD_TYPE_UTF8,
    "public.utf16-plain-text",
    "public.plain-text",
    "NSStringPboardType",
];
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

fn ns_string(text: &str) -> Result<StrongPtr, String> {
    let cstr = CString::new(text).map_err(|_| "剪贴板文本包含 NUL 字节".to_string())?;
    // SAFETY: init 复制以 NUL 结尾的 UTF-8，StrongPtr 接管 alloc 返回的 +1 引用。
    unsafe {
        let ns: *mut Object = msg_send![class!(NSString), alloc];
        if ns.is_null() {
            return Err("创建 NSString 失败".into());
        }
        let ns: *mut Object = msg_send![ns, initWithUTF8String: cstr.as_ptr()];
        if ns.is_null() {
            return Err("创建 NSString 失败".into());
        }
        Ok(StrongPtr::new(ns))
    }
}

fn pasteboard_type() -> Result<StrongPtr, String> {
    ns_string(PASTEBOARD_TYPE_UTF8)
}

fn general_pasteboard() -> Result<*mut Object, String> {
    unsafe {
        let pb: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
        if pb.is_null() {
            return Err("获取 NSPasteboard 失败".into());
        }
        Ok(pb)
    }
}

fn change_count_of(pb: *mut Object) -> i64 {
    unsafe {
        let count: i64 = msg_send![pb, changeCount];
        count
    }
}

fn ns_utf8_string(obj: *mut Object) -> Result<Option<String>, String> {
    if obj.is_null() {
        return Ok(None);
    }
    unsafe {
        let ptr: *const std::os::raw::c_char = msg_send![obj, UTF8String];
        if ptr.is_null() {
            return Err("剪贴板内容不能转换为 UTF-8".into());
        }
        // NSString 可以包含 NUL，CStr 会把它之后的文本丢掉，导致比较误判。
        // SAFETY: 4 为 NSUTF8StringEncoding。UTF8String 在当前自动释放池内有效。
        let len: usize = msg_send![obj,lengthOfBytesUsingEncoding:4usize];
        let raw = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
        std::str::from_utf8(raw)
            .map(|s| Some(s.to_owned()))
            .map_err(|_| "剪贴板内容不是有效 UTF-8".to_string())
    }
}

fn read_text_on(pb: *mut Object) -> Result<Option<String>, String> {
    let ty = pasteboard_type()?;
    let ty_ptr: *mut Object = *ty;
    let ns: *mut Object = unsafe { msg_send![pb, stringForType: ty_ptr] };
    ns_utf8_string(ns)
}

fn copy_if_current_on(pb: *mut Object, text: &str, expected: i64) -> Result<Option<i64>, String> {
    if change_count_of(pb) != expected {
        return Ok(None);
    }
    let ns = ns_string(text)?;
    let ty = pasteboard_type()?;
    if change_count_of(pb) != expected {
        return Ok(None);
    }
    let ns_ptr: *mut Object = *ns;
    let ty_ptr: *mut Object = *ty;
    let after_clear: i64 = unsafe { msg_send![pb, clearContents] };
    if after_clear <= expected {
        return Err("清空 NSPasteboard 失败".into());
    }
    if change_count_of(pb) != after_clear {
        return Ok(None);
    }
    let ok: bool = unsafe { msg_send![pb, setString: ns_ptr forType: ty_ptr] };
    if !ok {
        return Err("写入 NSPasteboard 失败".into());
    }
    let written = change_count_of(pb);
    // clearContents 建立本次所有权，随后仅设置数据；若另一方重新声明所有权，不能授予延迟清理。
    if written != after_clear {
        return Ok(None);
    }
    Ok(Some(written))
}

fn clear_if_current_on(pb: *mut Object, text: &str, expected: i64) -> Result<bool, String> {
    if change_count_of(pb) != expected {
        return Ok(false);
    }
    let current = read_text_on(pb)?;
    if current.is_none() && change_count_of(pb) == expected {
        return Err("无法读取待清理的剪贴板文本".into());
    }
    if current.as_deref() != Some(text) {
        return Ok(false);
    }
    if change_count_of(pb) != expected {
        return Ok(false);
    }
    let after_clear: i64 = unsafe { msg_send![pb, clearContents] };
    if after_clear <= expected {
        return Err("清空 NSPasteboard 失败".into());
    }
    Ok(true)
}

fn is_file_url_type(ty: &str) -> bool {
    ty == PASTEBOARD_TYPE_FILE_URL
        || ty == PASTEBOARD_TYPE_PROMISED_FILE_URL
        || ty == PASTEBOARD_TYPE_FILENAMES
        || ty == PASTEBOARD_TYPE_FILES_PROMISE
}

fn is_url_type(ty: &str) -> bool {
    ty == PASTEBOARD_TYPE_URL || ty == PASTEBOARD_TYPE_LEGACY_URL
}

fn select_image_type(types: &[String]) -> Result<Option<&'static str>, String> {
    if types.iter().any(|ty| is_file_url_type(ty)) {
        return Err("剪贴板内容是文件或文件列表，不支持作为截图上传".into());
    }
    for candidate in [
        PASTEBOARD_TYPE_PNG,
        PASTEBOARD_TYPE_TIFF,
        PASTEBOARD_TYPE_JPEG,
    ] {
        if types.iter().any(|ty| ty.as_str() == candidate) {
            return Ok(Some(candidate));
        }
    }
    Ok(None)
}

fn validate_image_len(length: usize) -> Result<(), String> {
    if length == 0 {
        return Err("剪贴板图片数据为空".into());
    }
    if length > MAX_IMAGE_BYTES {
        return Err("剪贴板图片超过 64 MiB 上限".into());
    }
    Ok(())
}

fn nsarray_to_strings(array: *mut Object) -> Result<Vec<String>, String> {
    if array.is_null() {
        return Err("没有可读取的剪贴板类型，请检查内容与访问权限".into());
    }
    unsafe {
        let count: usize = msg_send![array, count];
        let mut values = Vec::with_capacity(count);
        for index in 0..count {
            let value: *mut Object = msg_send![array, objectAtIndex: index];
            values.push(ns_utf8_string(value)?.ok_or("剪贴板类型缺失")?);
        }
        Ok(values)
    }
}

fn read_single_image_on(pb: *mut Object) -> Result<(i64, Vec<u8>), String> {
    let before = change_count_of(pb);
    let pasteboard_types = unsafe {
        let types: *mut Object = msg_send![pb, types];
        nsarray_to_strings(types)?
    };
    if pasteboard_types.iter().any(|ty| is_file_url_type(ty)) {
        return Err("剪贴板内容是文件或文件列表，不支持作为截图上传".into());
    }
    let items: *mut Object = unsafe { msg_send![pb, pasteboardItems] };
    if items.is_null() {
        return Err("无法读取剪贴板内容（可能没有访问权限或剪贴板不可用）".into());
    }
    let item_count: usize = unsafe { msg_send![items, count] };
    if item_count == 0 {
        return Err("剪贴板中没有图片数据".into());
    }
    if item_count > 1 {
        return Err(format!(
            "剪贴板包含 {item_count} 项内容，本次只支持一张图片"
        ));
    }
    let item: *mut Object = unsafe { msg_send![items, objectAtIndex: 0usize] };
    if item.is_null() {
        return Err("无法读取剪贴板项目".into());
    }
    let item_types = unsafe {
        let types: *mut Object = msg_send![item, types];
        nsarray_to_strings(types)?
    };
    let selected_type = match select_image_type(&item_types)? {
        Some(ty) => ty,
        None => {
            if item_types
                .iter()
                .chain(pasteboard_types.iter())
                .any(|ty| is_url_type(ty))
            {
                return Err("剪贴板内容是链接，不是图片".into());
            }
            // 只读类型就可拒绝网址文本，避免要求其他应用提供完整文本。
            if item_types
                .iter()
                .any(|ty| PASTEBOARD_TEXT_TYPES.contains(&ty.as_str()))
            {
                return Err("剪贴板内容是文本或网址，不是图片".into());
            }
            return Err("剪贴板内容不是支持的图片格式".into());
        }
    };
    let type_ns = ns_string(selected_type)?;
    let type_ptr: *mut Object = *type_ns;
    let data: *mut Object = unsafe { msg_send![item, dataForType: type_ptr] };
    if data.is_null() {
        return Err("无法读取剪贴板图片数据（可能没有访问权限）".into());
    }
    let length: usize = unsafe { msg_send![data, length] };
    validate_image_len(length)?;
    let bytes: *const u8 = unsafe { msg_send![data, bytes] };
    if bytes.is_null() {
        return Err("读取剪贴板图片数据失败".into());
    }
    // SAFETY: 已检查非空和长度，NSData 在当前自动释放池结束前有效，立即复制到独立缓冲。
    let raw = unsafe { std::slice::from_raw_parts(bytes, length) };
    let mut bytes_copy = Vec::new();
    bytes_copy
        .try_reserve_exact(length)
        .map_err(|_| "没有足够内存读取图片，请缩小后重试")?;
    bytes_copy.extend_from_slice(raw);
    if change_count_of(pb) != before {
        return Err("读取期间剪贴板内容已变化，请重新粘贴".into());
    }
    Ok((before, bytes_copy))
}

/// 把纯文本写入系统剪贴板（先 `clearContents`）。
pub fn copy_text(text: &str) -> Result<(), String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        copy_if_current_on(pb, text, change_count_of(pb))?.ok_or("剪贴板已变化，未完成复制")?;
        Ok(())
    })
}

/// 读取当前纯文本剪贴板。空或非文本返回 `None`。
pub fn read_text() -> Result<Option<String>, String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        read_text_on(pb)
    })
}

/// 读取当前系统剪贴板的变更代次。
pub fn change_count() -> Result<i64, String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        Ok(change_count_of(pb))
    })
}

/// 仅当剪贴板变更代次仍等于 `expected` 时写入纯文本，返回写入后的代次。
///
/// 代次已变化时返回 `Ok(None)`，不触碰剪贴板。
pub fn copy_if_current(text: &str, expected: i64) -> Result<Option<i64>, String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        copy_if_current_on(pb, text, expected)
    })
}

/// 若剪贴板仍等于 `text`（签名 URL 尚未被用户覆盖），则清空。
pub fn clear_if_equals(text: &str) -> Result<(), String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        let expected = change_count_of(pb);
        clear_if_current_on(pb, text, expected)?;
        Ok(())
    })
}

/// 仅当剪贴板变更代次仍等于 `expected` 且内容仍等于 `text` 时清空。
///
/// 返回 `Ok(true)` 表示已清空；代次或内容已变化时返回 `Ok(false)` 且不清理。
/// 无法读取、被系统拒绝或清空失败返回 `Err`。
pub fn clear_if_current(text: &str, expected: i64) -> Result<bool, String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        clear_if_current_on(pb, text, expected)
    })
}

/// 读取剪贴板中恰好一张图片的 PNG/TIFF/JPEG 原始数据，返回读取时的变更代次。
///
/// 只接受单个 pasteboardItem，优先 PNG，其次 TIFF、JPEG；不执行解码。
/// 拒绝文件 URL、多文件、多张图片、纯 URL 文本、无权限、空数据或超过 64 MiB 的数据，
/// 读取前后变更代次不一致时同样拒绝。
pub fn read_single_image() -> Result<(i64, Vec<u8>), String> {
    autoreleasepool(|| {
        let pb = general_pasteboard()?;
        read_single_image_on(pb)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc::{class, msg_send, sel, sel_impl};

    struct IsolatedPasteboard(*mut Object);

    impl IsolatedPasteboard {
        fn new() -> Self {
            autoreleasepool(|| unsafe {
                let pb: *mut Object = msg_send![class!(NSPasteboard), pasteboardWithUniqueName];
                assert!(!pb.is_null(), "创建隔离 pasteboard 失败");
                let retained: *mut Object = msg_send![pb, retain];
                assert!(!retained.is_null(), "保留隔离 pasteboard 失败");
                Self(retained)
            })
        }

        fn as_ptr(&self) -> *mut Object {
            self.0
        }
    }

    impl Drop for IsolatedPasteboard {
        fn drop(&mut self) {
            autoreleasepool(|| unsafe {
                let _: () = msg_send![self.0, releaseGlobally];
                let _: () = msg_send![self.0, release];
            });
        }
    }

    fn write_items_on(pb: *mut Object, items: &[&[(&str, &[u8])]]) {
        unsafe {
            let array: *mut Object = msg_send![class!(NSMutableArray), array];
            assert!(!array.is_null(), "创建 pasteboard item 数组失败");
            for entries in items {
                let item: *mut Object = msg_send![class!(NSPasteboardItem), alloc];
                let item: *mut Object = msg_send![item, init];
                assert!(!item.is_null(), "创建 pasteboard item 失败");
                for (ty, data) in *entries {
                    let ty_ns = ns_string(ty).expect("创建 pasteboard 类型字符串");
                    let ty_ptr: *mut Object = *ty_ns;
                    let ns_data: *mut Object = msg_send![
                        class!(NSData),
                        dataWithBytes: data.as_ptr()
                        length: data.len()
                    ];
                    assert!(!ns_data.is_null(), "创建 pasteboard 数据失败");
                    let ok: bool = msg_send![item, setData: ns_data forType: ty_ptr];
                    assert!(ok, "设置 pasteboard item 数据失败");
                }
                let _: () = msg_send![array, addObject: item];
                let _: () = msg_send![item, release];
            }
            let _: i64 = msg_send![pb, clearContents];
            let ok: bool = msg_send![pb, writeObjects: array];
            assert!(ok, "写入隔离 pasteboard 失败");
        }
    }

    #[test]
    fn isolated_pasteboard_copy_if_current_and_clear_if_current() {
        let pb = IsolatedPasteboard::new();
        let pb_ptr = pb.as_ptr();
        autoreleasepool(|| {
            let marker = "cloudstorage-clipboard-test-do-not-use";
            let initial = change_count_of(pb_ptr);
            let written = copy_if_current_on(pb_ptr, marker, initial)
                .expect("按当前代次写入")
                .expect("代次一致应写入");
            assert!(written > initial);
            assert_eq!(read_text_on(pb_ptr).unwrap().as_deref(), Some(marker));

            assert_eq!(
                copy_if_current_on(pb_ptr, "stale-write", initial).unwrap(),
                None
            );
            assert_eq!(read_text_on(pb_ptr).unwrap().as_deref(), Some(marker));

            assert!(copy_if_current_on(pb_ptr, "bad\0text", written).is_err());

            assert!(!clear_if_current_on(pb_ptr, marker, initial).unwrap());
            assert_eq!(read_text_on(pb_ptr).unwrap().as_deref(), Some(marker));

            let repeated = copy_if_current_on(pb_ptr, marker, written)
                .unwrap()
                .unwrap();
            assert!(repeated > written);
            assert!(!clear_if_current_on(pb_ptr, marker, written).unwrap());
            assert!(clear_if_current_on(pb_ptr, marker, repeated).unwrap());
            assert_eq!(read_text_on(pb_ptr).unwrap(), None);

            let other_count = copy_if_current_on(pb_ptr, "other", change_count_of(pb_ptr))
                .unwrap()
                .unwrap();
            assert!(!clear_if_current_on(pb_ptr, marker, other_count).unwrap());
            assert_eq!(read_text_on(pb_ptr).unwrap().as_deref(), Some("other"));
        });
    }

    #[test]
    fn isolated_pasteboard_does_not_clear_a_text_prefix() {
        let pb = IsolatedPasteboard::new();
        let ptr = pb.as_ptr();
        autoreleasepool(|| {
            let text = "复制⚠️\0更多内容";
            write_items_on(ptr, &[&[(PASTEBOARD_TYPE_UTF8, text.as_bytes())]]);
            let count = change_count_of(ptr);
            assert_eq!(read_text_on(ptr).unwrap().as_deref(), Some(text));
            assert!(!clear_if_current_on(ptr, "复制⚠️", count).unwrap());
            assert_eq!(change_count_of(ptr), count);
        });
    }

    #[test]
    fn isolated_pasteboard_reads_single_image_preferring_png() {
        let pb = IsolatedPasteboard::new();
        let pb_ptr = pb.as_ptr();
        autoreleasepool(|| {
            let tiff: &[u8] = b"tiff-data";
            let png: &[u8] = b"png-data";
            let entries: &[(&str, &[u8])] = &[("public.tiff", tiff), ("public.png", png)];
            write_items_on(pb_ptr, &[entries]);
            let expected_count = change_count_of(pb_ptr);
            let (count, data) = read_single_image_on(pb_ptr).expect("读取单张图片");
            assert_eq!(count, expected_count);
            assert_eq!(data, png);
        });
    }

    #[test]
    fn isolated_pasteboard_rejects_multiple_items_files_and_empty_image() {
        let pb = IsolatedPasteboard::new();
        let pb_ptr = pb.as_ptr();
        autoreleasepool(|| {
            let png: &[u8] = b"png-data";
            let first: &[(&str, &[u8])] = &[("public.png", png)];
            write_items_on(pb_ptr, &[first, first]);
            assert!(read_single_image_on(pb_ptr).is_err(), "多项内容必须拒绝");

            let file_url: &[(&str, &[u8])] = &[("public.file-url", b"file:///tmp/a.png")];
            write_items_on(pb_ptr, &[file_url]);
            assert!(read_single_image_on(pb_ptr).is_err(), "文件 URL 必须拒绝");

            let empty_png: &[(&str, &[u8])] = &[("public.png", b"")];
            write_items_on(pb_ptr, &[empty_png]);
            assert!(read_single_image_on(pb_ptr).is_err(), "零长度必须拒绝");

            let url_text: &[(&str, &[u8])] =
                &[("public.utf8-plain-text", b"https://example.com/a.png")];
            write_items_on(pb_ptr, &[url_text]);
            assert!(read_single_image_on(pb_ptr).is_err(), "纯 URL 文本必须拒绝");
        });
    }

    #[test]
    fn image_type_selection_prefers_png_and_rejects_file_urls() {
        let all = vec![
            PASTEBOARD_TYPE_TIFF.to_string(),
            PASTEBOARD_TYPE_JPEG.to_string(),
            PASTEBOARD_TYPE_PNG.to_string(),
        ];
        assert_eq!(select_image_type(&all).unwrap(), Some(PASTEBOARD_TYPE_PNG));

        let tiff_and_jpeg = vec![
            PASTEBOARD_TYPE_TIFF.to_string(),
            PASTEBOARD_TYPE_JPEG.to_string(),
        ];
        assert_eq!(
            select_image_type(&tiff_and_jpeg).unwrap(),
            Some(PASTEBOARD_TYPE_TIFF)
        );

        let jpeg = vec![PASTEBOARD_TYPE_JPEG.to_string()];
        assert_eq!(
            select_image_type(&jpeg).unwrap(),
            Some(PASTEBOARD_TYPE_JPEG)
        );

        let file_with_image = vec![
            PASTEBOARD_TYPE_FILE_URL.to_string(),
            PASTEBOARD_TYPE_PNG.to_string(),
        ];
        assert!(select_image_type(&file_with_image).is_err());

        let file_names = vec![PASTEBOARD_TYPE_FILENAMES.to_string()];
        assert!(select_image_type(&file_names).is_err());

        let text = vec![PASTEBOARD_TYPE_UTF8.to_string()];
        assert_eq!(select_image_type(&text).unwrap(), None);
    }

    #[test]
    fn image_length_validation() {
        assert!(validate_image_len(0).is_err());
        assert!(validate_image_len(1).is_ok());
        assert!(validate_image_len(MAX_IMAGE_BYTES).is_ok());
        assert!(validate_image_len(MAX_IMAGE_BYTES + 1).is_err());
    }
}
