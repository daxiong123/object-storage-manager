//! 图片、文本和异常状态共用相同的预览骨架，切换内容时视口保持稳定。
//!
//! - 图片预览：格式微标 + 宽×高·体积·MIME，−/100%/+ / 适应（50%–200%），透明棋盘格开关
//!   （透明 PNG 默认开启）；Footer 左 Key、右「复制链接」+「下载」。
//! - 文本预览与代码格式化编辑器：语言微标 + 行数·体积·UTF-8，格式化 ⇧⌥F（`align-left`，
//!   禁用星星）/ 压缩 / 自动换行 / 复制全文；解析失败在内联诊断条展示行列与原因，
//!   不弹窗、不丢编辑内容；固定视口高度 0px 跳动。
//! - 超大或不支持的内容提供 Quick Look 入口。

use super::*;

mod picture;
pub(super) use picture::PictureTransform;
mod snapshot;
pub(super) use snapshot::{cleanup_text_save_snapshots, verify_text_save_source};
mod text;
pub(super) use text::{ExitDrafts, TextComparison, TextPreview};

/// 应用内编辑器的文本上限：超过就不把整个文件读进内存，浮层改给「系统预览」入口。
const TEXT_PREVIEW_MAX_BYTES: u64 = 2 * 1024 * 1024;

/// 图片与文本预览共用的弹层宽度。
const PREVIEW_CARD_WIDTH: f32 = 820.;
/// 本地副本的归属标记（账号 + 空间 + key）。
pub(crate) fn preview_owner(account_id: &str, bucket: &str, key: &str) -> String {
    format!("{account_id}\0{bucket}\0{key}")
}

/// 判断本地缓存文件是否对应当前选中的对象（缓存复用判据）。
pub(crate) fn cached_copy_matches(path: Option<&std::path::Path>, object_key: &str) -> bool {
    let Some(path) = path else {
        return false;
    };
    if object_key.is_empty() {
        return false;
    }
    let name = display_name(object_key);
    if name.is_empty() {
        return false;
    }
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(name) && n.len() > name.len())
}

/// 目录占位对象（key 以 `/` 结尾、size=0 的「假文件」）。
pub(super) fn is_directory_object(key: &str) -> bool {
    key.ends_with('/')
}

pub(super) fn preview_kind(key: &str) -> PreviewKind {
    if is_text_object(key) {
        PreviewKind::Text
    } else if is_image_object(key) {
        PreviewKind::Image
    } else {
        PreviewKind::System
    }
}

pub(super) fn is_image_object(key: &str) -> bool {
    let Some(ext) = key.rsplit('.').next() else {
        return false;
    };
    let ext = ext.to_ascii_lowercase();
    Img::extensions().iter().any(|candidate| *candidate == ext)
}

/// 应用内文本预览的白名单：扩展名 → 语法高亮用的语言名。
const TEXT_EXTENSIONS: &[(&str, &str)] = &[
    ("rs", "rust"),
    ("py", "python"),
    ("go", "go"),
    ("java", "java"),
    ("kt", "kotlin"),
    ("swift", "swift"),
    ("c", "c"),
    ("h", "c"),
    ("cpp", "cpp"),
    ("hpp", "cpp"),
    ("cs", "csharp"),
    ("rb", "ruby"),
    ("php", "php"),
    ("lua", "lua"),
    ("scala", "scala"),
    ("zig", "zig"),
    ("proto", "proto"),
    ("graphql", "graphql"),
    ("json", "json"),
    ("js", "javascript"),
    ("jsx", "javascript"),
    ("ts", "typescript"),
    ("tsx", "tsx"),
    ("html", "html"),
    ("htm", "html"),
    ("svg", "xml"),
    ("css", "css"),
    ("md", "markdown"),
    ("yaml", "yaml"),
    ("yml", "yaml"),
    ("toml", "toml"),
    ("sh", "bash"),
    ("bash", "bash"),
    ("zsh", "bash"),
    ("sql", "sql"),
    ("svelte", "svelte"),
    ("astro", "astro"),
    ("txt", "text"),
    ("csv", "text"),
    ("tsv", "text"),
    ("log", "text"),
    ("ini", "text"),
    ("conf", "text"),
    ("cfg", "text"),
    ("env", "text"),
    ("properties", "text"),
    ("xml", "xml"),
];

const TEXT_FILE_NAMES: &[(&str, &str)] = &[
    ("makefile", "make"),
    ("gnumakefile", "make"),
    ("readme", "markdown"),
    ("dockerfile", "text"),
    ("license", "text"),
    ("licence", "text"),
    (".gitignore", "text"),
    (".env", "text"),
];

fn basename(key: &str) -> &str {
    key.rsplit('/').next().unwrap_or(key)
}

fn file_extension(key: &str) -> Option<String> {
    match basename(key).rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => Some(ext.to_ascii_lowercase()),
        _ => None,
    }
}

fn text_language(key: &str) -> Option<&'static str> {
    let name = basename(key).to_ascii_lowercase();
    if let Some((_, language)) = TEXT_FILE_NAMES.iter().find(|(file, _)| *file == name) {
        return Some(language);
    }
    let extension = file_extension(key)?;
    TEXT_EXTENSIONS
        .iter()
        .find(|(ext, _)| extension == *ext)
        .map(|(_, language)| *language)
}

pub(super) fn syntax_language(key: &str) -> &'static str {
    text_language(key).unwrap_or("text")
}

pub(super) fn is_text_object(key: &str) -> bool {
    text_language(key).is_some()
}

/// 预览控制条语言微标（JSON / XML / HTML / SVG / YAML / TOML / CSS / SQL / TEXT …）。
pub(crate) fn lang_badge_label(language: &str) -> String {
    match language {
        "text" => "TEXT".into(),
        "markdown" => "MD".into(),
        "yaml" => "YAML".into(),
        "toml" => "TOML".into(),
        "json" => "JSON".into(),
        "xml" => "XML".into(),
        "html" => "HTML".into(),
        "svg" => "SVG".into(),
        "css" => "CSS".into(),
        "sql" => "SQL".into(),
        other => other.to_ascii_uppercase(),
    }
}

/// 图片格式微标（PNG / JPG / WEBP / GIF …）。
pub(crate) fn image_badge_label(key: &str) -> String {
    match file_extension(key).as_deref() {
        Some("jpeg") => "JPG".into(),
        Some(ext) => ext.to_ascii_uppercase(),
        None => "IMG".into(),
    }
}

/// 从图片文件头读取解码宽高（PNG / GIF / JPEG / WEBP）。未知格式返回 None。
pub(crate) fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8 字节签名 + IHDR（宽高大端在 16..24）
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) && bytes.len() >= 24 {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (w > 0 && h > 0).then_some((w, h));
    }
    // GIF: "GIF87a"/"GIF89a" + 宽高小端在 6..10
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 10 {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return (w > 0 && h > 0).then_some((w, h));
    }
    // JPEG：扫描 SOFn 标记（0xFFC0–0xFFCF 除 C4/C8/CC）
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2usize;
        while i + 3 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
                i += 2;
                continue;
            }
            if i + 3 >= bytes.len() {
                return None;
            }
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
                if i + 8 < bytes.len() {
                    let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                    let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
                    return (w > 0 && h > 0).then_some((w, h));
                }
                return None;
            }
            if len < 2 {
                return None;
            }
            i += 2 + len;
        }
        return None;
    }
    // WEBP (RIFF....WEBP + VP8/VP8L/VP8X)
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8 " => {
                if bytes.len() >= 30 && &bytes[23..26] == b"\x9d\x01\x2a" {
                    let w = u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3FFF;
                    let h = u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3FFF;
                    return (w > 0 && h > 0).then_some((w, h));
                }
            }
            b"VP8L" => {
                if bytes.len() >= 25 && bytes[20] == 0x2f {
                    let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                    let w = (bits & 0x3FFF) + 1;
                    let h = ((bits >> 14) & 0x3FFF) + 1;
                    return Some((w, h));
                }
            }
            b"VP8X" if bytes.len() >= 30 => {
                let w = 1 + (bytes[24] as u32 | (bytes[25] as u32) << 8 | (bytes[26] as u32) << 16);
                let h = 1 + (bytes[27] as u32 | (bytes[28] as u32) << 8 | (bytes[29] as u32) << 16);
                return Some((w, h));
            }
            _ => {}
        }
    }
    None
}

/// PNG 的透明通道可由 IHDR 颜色类型或 IDAT 前的 tRNS 元数据判断。
fn png_exposes_alpha(bytes: &[u8]) -> bool {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.len() < 33
        || &bytes[8..16] != b"\0\0\0\rIHDR"
    {
        return false;
    }
    if matches!(bytes[25], 4 | 6) {
        return true;
    }
    let mut remaining = &bytes[8..];
    while let Some(header) = remaining.get(..8) {
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        match &header[4..8] {
            b"tRNS" => return true,
            b"IDAT" | b"IEND" => return false,
            _ => {}
        }
        let Some(next) = remaining.get(len.saturating_add(12)..) else {
            return false;
        };
        remaining = next;
    }
    false
}

pub(super) fn preview_download_error_message(bucket: &str, key: &str, error: &str) -> String {
    let sanitized = sanitize_remote_error(error);
    format!(
        "无法预览：{}\n\n请检查：\n1. 当前账号能否读取 `{}`；\n2. 七牛：Bucket `{bucket}` 的下载域名是否可用；\n3. 阿里云 OSS：Endpoint/区域和 RAM 权限是否正确；\n4. 腾讯云 COS：Bucket `{bucket}` 的地域与存储桶权限是否正确。",
        sanitized,
        display_name(key)
    )
}

pub(super) fn sanitize_remote_error(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("<html") || lower.contains("<!doctype") || lower.contains("403 forbidden") {
        if lower.contains("403") || lower.contains("forbidden") {
            return "远端拒绝访问，通常是权限或下载域名配置问题".into();
        }
        return "远端返回错误页面，无法下载对象内容".into();
    }
    if error.chars().count() > 300 {
        let cut: String = error.chars().take(300).collect();
        format!("{cut}…")
    } else {
        error.to_string()
    }
}

impl WorkspaceView {
    pub(super) fn start_object_preview(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self
            .selected_cloud_object()
            .map(|object| object.key.clone())
        else {
            return;
        };
        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        self.preview_gen += 1;
        let generation = self.preview_gen;
        let name = display_name(&key).to_string();
        let mut path = std::env::temp_dir();
        path.push("Stratum");
        path.push("preview");
        path.push(format!(
            "{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("系统时间早于 Unix epoch")
                .as_nanos(),
            name
        ));
        let owner = preview_owner(&account_id, &bucket, &key);
        self.previewing = true;
        self.preview_edit.reset_editor();
        self.preview_path = None;
        self.preview_path_owner = None;
        self.preview_text = None;
        // 文件加载报错时仍可打开本次会话的草稿。
        let has_draft = self.preview_edit.knows_draft(&owner);
        self.preview_oversized = false;
        self.text_editor = None;
        self.preview_picture = PictureTransform::default();
        self.preview_checker = false;
        self.preview_wrap = true;
        self.preview_copied = false;
        self.preview_diagnostic = None;
        self.preview_formatted = false;
        self.preview_image_dims = None;
        self.download_message = None;
        cx.notify();
        let services = Arc::clone(&self.services);
        let key_for_result = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(path.parent().expect("预览路径必须有父目录"))
                        .map_err(|e| format!("创建预览缓存目录失败：{e}"))?;
                    services
                        .download_object(&account_id, &bucket, &key, &path)
                        .map_err(|e| {
                            preview_download_error_message(&bucket, &key, &e.to_string())
                        })?;
                    let (text, oversized, dims, checker) = if is_text_object(&key) {
                        let metadata = std::fs::metadata(&path)
                            .map_err(|e| format!("读取预览文件信息失败：{e}"))?;
                        if metadata.len() > TEXT_PREVIEW_MAX_BYTES {
                            (None, true, None, false)
                        } else {
                            (
                                Some(
                                    std::fs::read_to_string(&path)
                                        .map_err(|e| format!("文本对象不是有效 UTF-8：{e}"))?,
                                ),
                                false,
                                None,
                                false,
                            )
                        }
                    } else if is_image_object(&key) {
                        use std::io::Read as _;
                        let mut bytes = Vec::new();
                        std::fs::File::open(&path)
                            .and_then(|file| file.take(256 * 1024).read_to_end(&mut bytes))
                            .map_err(|e| format!("读取图片预览失败：{e}"))?;
                        (
                            None,
                            false,
                            image_dimensions(&bytes),
                            png_exposes_alpha(&bytes),
                        )
                    } else {
                        (None, false, None, false)
                    };
                    Ok::<_, String>((path, text, oversized, dims, checker))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.preview_gen != generation || !this.preview_overlay_open {
                    return;
                }
                this.previewing = false;
                match result {
                    Ok((path, text, oversized, dims, checker)) => {
                        if this.preview_text != text {
                            this.preview_formatted = false;
                        }
                        this.preview_path = Some(path);
                        this.preview_path_owner = Some(owner);
                        this.preview_text = text;
                        this.preview_oversized = oversized;
                        this.preview_image_dims = dims;
                        this.preview_checker = checker;
                        let _ = key_for_result;
                    }
                    Err(error) if has_draft => {
                        this.preview_path_owner = Some(owner);
                        this.preview_edit.error =
                            Some(format!("已打开本地草稿，暂时无法读取云端内容。{error}"));
                    }
                    Err(error) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: error,
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn ensure_local_copy(
        &mut self,
        then: impl FnOnce(&mut Self, PathBuf, String, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self
            .selected_cloud_object()
            .map(|object| object.key.clone())
        else {
            return;
        };
        let current = self.selected_object_key.clone().unwrap_or_default();
        let owner = match (&self.selected_account_id, &self.selected_bucket) {
            (Some(account_id), Some(bucket)) => Some(preview_owner(account_id, bucket, &current)),
            _ => None,
        };
        if owner.is_some()
            && self.preview_path_owner == owner
            && cached_copy_matches(self.preview_path.as_deref(), &current)
        {
            let path = self.preview_path.clone().expect("刚检查过");
            then(self, path, key, cx);
            return;
        }
        if self.previewing {
            return;
        }
        let Some(account_id) = self.selected_account_id.clone() else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let name = display_name(&key).to_string();
        let mut path = std::env::temp_dir();
        path.push("Stratum");
        path.push("preview");
        path.push(format!(
            "{}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("系统时间早于 Unix epoch")
                .as_nanos(),
            name
        ));
        let owner = preview_owner(&account_id, &bucket, &key);
        self.previewing = true;
        self.download_message = None;
        cx.notify();
        let services = Arc::clone(&self.services);
        let key_for_result = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    std::fs::create_dir_all(path.parent().expect("预览路径必须有父目录"))
                        .map_err(|e| format!("创建缓存目录失败：{e}"))?;
                    services
                        .download_object(&account_id, &bucket, &key, &path)
                        .map_err(|e| {
                            preview_download_error_message(&bucket, &key, &e.to_string())
                        })?;
                    Ok::<_, String>(path)
                })
                .await;
            this.update(cx, |this, cx| {
                this.previewing = false;
                match result {
                    Ok(path) => {
                        this.preview_path = Some(path.clone());
                        this.preview_path_owner = Some(owner);
                        then(this, path, key_for_result, cx);
                    }
                    Err(error) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: error,
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn handle_open_object(
        &mut self,
        _: &OpenObject,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() || self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        self.ensure_local_copy(
            |this, path, _key, cx| {
                if let Err(error) = object_storage_macos::open_with_default_app(&path) {
                    this.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: format!("打开失败：{error}"),
                    });
                    cx.notify();
                } else {
                    this.download_message = Some(DownloadMessage {
                        is_error: false,
                        text: format!(
                            "已用默认应用打开：{}",
                            display_name(&path.display().to_string())
                        ),
                    });
                    cx.notify();
                }
            },
            cx,
        );
    }

    pub(super) fn handle_reveal_in_finder(
        &mut self,
        _: &RevealInFinder,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() || self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        self.ensure_local_copy(
            |this, path, _key, cx| {
                cx.reveal_path(&path);
                this.download_message = Some(DownloadMessage {
                    is_error: false,
                    text: format!(
                        "已在 Finder 中显示：{}",
                        display_name(&path.display().to_string())
                    ),
                });
                cx.notify();
            },
            cx,
        );
    }

    fn build_text_editor(
        &self,
        text: String,
        language: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        let wrap = self.preview_wrap;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .soft_wrap(wrap)
                .scroll_beyond_last_line(Some(0))
                .default_value(text)
        });
        cx.subscribe_in(
            &editor,
            window,
            |this: &mut WorkspaceView, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    // 继续编辑后旧的格式化诊断不再适用（错误可能已被修好）。
                    this.preview_diagnostic = None;
                    cx.notify();
                }
            },
        )
        .detach();
        editor
    }

    pub(super) fn ensure_preview_text_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.text_editor.is_some() {
            return;
        }
        if !self.preview_overlay_open {
            return;
        }
        if self.previewing {
            return;
        }
        let Some(object) = self.selected_cloud_object() else {
            return;
        };
        let language = syntax_language(&object.key);
        let buffer = self.preview_path_owner.as_deref().and_then(|owner| {
            self.preview_edit
                .restore_buffer(owner, self.preview_text.as_deref())
        });
        if let Some((baseline, body)) = buffer {
            self.preview_text = baseline;
            self.text_editor = Some(self.build_text_editor(body, language, window, cx));
        } else if let Some(text) = self.preview_text.clone() {
            self.text_editor = Some(self.build_text_editor(text, language, window, cx));
        }
    }

    /// ⇧⌥F：格式化当前文本（不直接写云端；仅改本地缓冲并标记未保存）。
    pub(super) fn handle_format_code(
        &mut self,
        _: &FormatCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_format(false, window, cx);
    }

    /// 格式化 / 压缩（`minify = true`）：解析失败只展示内联诊断，不丢内容。
    pub(super) fn preview_format(
        &mut self,
        minify: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editor) = self.text_editor.clone() else {
            return;
        };
        let Some(key) = self.selected_cloud_object().map(|o| o.key.clone()) else {
            return;
        };
        let language = syntax_language(&key);
        let Some(format) = CodeFormat::from_language(language) else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        let result = if minify {
            format.minify(&text)
        } else {
            format.format(&text)
        };
        match result {
            Ok(next) => {
                editor.update(cx, |state, cx| state.set_value(next, window, cx));
                self.preview_diagnostic = None;
                self.preview_formatted = true;
            }
            Err(diag) => {
                self.preview_diagnostic = Some(diag);
                self.preview_formatted = false;
            }
        }
        cx.notify();
    }

    /// 自动换行开关。
    pub(super) fn preview_toggle_wrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_wrap = !self.preview_wrap;
        let wrap = self.preview_wrap;
        if let Some(editor) = self.text_editor.clone() {
            editor.update(cx, |state, cx| state.set_soft_wrap(wrap, window, cx));
        }
        cx.notify();
    }

    /// 复制全文（1.3s 内按钮变绿勾）。
    pub(super) fn preview_copy_all(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.text_editor.clone() else {
            return;
        };
        let text = editor.read(cx).value().to_string();
        self.cancel_pending_copy();
        match object_storage_macos::copy_to_clipboard(&text) {
            Ok(()) => {
                self.preview_copied = true;
                self.preview_copy_gen = self.preview_copy_gen.wrapping_add(1);
                let generation = self.preview_copy_gen;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1300))
                        .await;
                    this.update(cx, |this, cx| {
                        if this.preview_copy_gen == generation {
                            this.preview_copied = false;
                            cx.notify();
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(error) => {
                self.download_message = Some(DownloadMessage {
                    is_error: true,
                    text: format!("写入剪贴板失败：{error}"),
                });
                cx.notify();
            }
        }
    }

    pub(super) fn handle_copy_object_url(
        &mut self,
        _: &CopyObjectUrl,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.share_selected(ShareAction::Copy, window, cx)
    }

    pub(super) fn handle_save_text_object(
        &mut self,
        _: &SaveTextObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_and_save_text_edit(window, cx);
    }

    pub(super) fn open_system_preview(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.preview_path.clone() else {
            return;
        };
        if let Err(error) = object_storage_macos::quick_look(&path) {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: format!("打开 Quick Look 失败：{error}"),
            });
            cx.notify();
        }
    }

    pub(super) fn open_preview_overlay(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self
            .selected_cloud_object()
            .map(|object| object.key.clone())
        else {
            return;
        };
        self.select_object_for_row_action(&key);
        self.preview_overlay_open = true;
        self.preview_needs_focus = true;
        self.object_menu_open = None;
        self.details_overlay_open = false;
        self.start_object_preview(cx);
    }

    pub(super) fn close_preview_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_preview_leave(None, window, cx);
    }

    pub(super) fn handle_preview_object(
        &mut self,
        _: &PreviewObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.preview_overlay_open {
            self.close_preview_overlay(window, cx);
            return;
        }
        self.open_preview_overlay(window, cx);
    }

    /// 图片仅在当前展示顺序的图片间切换，其他预览沿用列表中的相邻对象。
    fn preview_keys(&self, current: &str) -> Vec<String> {
        let mut keys = visible_object_keys(&self.entries, &self.display_order);
        if preview_kind(current) == PreviewKind::Image {
            keys.retain(|key| preview_kind(key) == PreviewKind::Image);
        }
        keys
    }

    fn preview_step(
        &mut self,
        direction: ObjectNavDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.selected_object_key.as_deref() else {
            return;
        };
        let keys = self.preview_keys(current);
        let Some(index) = keys.iter().position(|key| key == current) else {
            return;
        };
        let next = match direction {
            ObjectNavDirection::Prev => index.checked_sub(1),
            ObjectNavDirection::Next => index.checked_add(1),
        };
        if let Some(key) = next.and_then(|index| keys.get(index)) {
            self.request_preview_leave(Some(key.clone()), window, cx);
        }
    }

    fn preview_position(&self, key: &str) -> (usize, usize) {
        let keys = self.preview_keys(key);
        match keys.iter().position(|candidate| candidate == key) {
            Some(ix) => (ix + 1, keys.len()),
            None => (1, 1),
        }
    }

    /// 预览、加载、失败及系统预览入口复用同一张卡片。
    pub(super) fn render_preview_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(object) = self.selected_cloud_object() else {
            return div().into_any_element();
        };
        let c = crate::theme::app_colors(theme.mode);
        let name = display_name(&object.key).to_string();
        let kind = preview_kind(&object.key);
        let error = self
            .download_message
            .as_ref()
            .filter(|message| message.is_error)
            .map(|message| message.text.clone());
        let text_dirty = self.preview_text_dirty(cx);
        let can_open_system =
            (kind == PreviewKind::System || self.preview_oversized) && self.preview_path.is_some();
        let (position, total) = self.preview_position(&object.key);
        let language = syntax_language(&object.key);
        let format_supported = CodeFormat::from_language(language).is_some();
        let can_minify =
            format_supported && CodeFormat::from_language(language).is_some_and(|f| f.can_minify());

        // ---- 公共 Header：文件图标 + 文件名 + 序号/未保存状态点 + ← → + 关闭 ----
        let status_label = if let Some(status) = self.preview_text_status(text_dirty) {
            let color = if self.preview_edit.error.is_some() {
                c.danger
            } else if self.preview_edit.changed_remotely {
                c.warning
            } else if self.preview_save_in_progress() {
                c.accent
            } else {
                c.success
            };
            Some((color, status))
        } else if self.preview_diagnostic.is_some() {
            Some((c.danger, "语法错误 · 未保存"))
        } else if self.preview_formatted && text_dirty {
            Some((c.warning, "已格式化 · 未保存"))
        } else if text_dirty {
            Some((c.warning, "有未保存的更改"))
        } else {
            self.text_editor
                .as_ref()
                .map(|_| (c.muted_foreground, "与云端一致"))
        };
        let header = h_flex()
            .w_full()
            .items_center()
            .gap(tokens::gap_item())
            .px(tokens::pad_sheet())
            .pt(tokens::pad_card())
            .pb(tokens::pad_ctrl())
            .child(
                crate::file_type::file_type_icon(&object.key, theme.mode)
                    .flex_shrink_0()
                    .size(tokens::text(16.)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(tokens::title())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(name),
            )
            .when_some(status_label, |row, (dot_color, text)| {
                row.child(ui::status_dot_label(theme, dot_color, text))
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(tokens::label())
                    .text_color(c.faint_foreground)
                    .child(format!("{position} / {total}")),
            )
            .child(
                ui::icon_button_sm(
                    "preview-prev",
                    Icon::new(IconName::ChevronLeft),
                    "上一个对象 ←",
                )
                .disabled(position <= 1)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.preview_step(ObjectNavDirection::Prev, window, cx)
                })),
            )
            .child(
                ui::icon_button_sm(
                    "preview-next",
                    Icon::new(IconName::ChevronRight),
                    "下一个对象 →",
                )
                .disabled(position >= total)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.preview_step(ObjectNavDirection::Next, window, cx)
                })),
            )
            .child(ui::divider_v(theme, 14.))
            .child(
                ui::icon_button_sm("close-preview-overlay", Icon::new(IconName::Close), "关闭")
                    .disabled(self.preview_save_in_progress())
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_preview_overlay(window, cx)),
                    ),
            );

        // ---- 316px 固定视口内容 ----
        let load_failed = self.text_editor.is_none() && self.preview_path.is_none();
        let viewport = if self.previewing {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .bg(c.code_bg)
                .child(Spinner::new())
                .child(
                    div()
                        .text_size(tokens::label())
                        .text_color(c.muted_foreground)
                        .child("正在准备预览…"),
                )
                .into_any_element()
        } else if let Some(error) = error.filter(|_| load_failed) {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .p(px(24.))
                .bg(c.code_bg)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(tokens::icon_sm())
                        .text_color(c.danger),
                )
                .child(
                    div()
                        .text_size(tokens::heading())
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c.foreground)
                        .child("预览加载失败"),
                )
                .child(
                    div()
                        .max_w(px(460.))
                        .text_size(tokens::text(12.))
                        .text_color(c.muted_foreground)
                        .child(error),
                )
                .child(
                    ui::btn_secondary_sm(cx, "preview-overlay-retry", "重试")
                        .on_click(cx.listener(|this, _, _, cx| this.start_object_preview(cx))),
                )
                .into_any_element()
        } else if let Some(editor) = self.text_editor.clone() {
            // 文本 / 代码格式化编辑器：38px 控制条 + 编辑器 + 可选内联诊断条（总高 316 不变）
            let text_value = editor.read(cx).value().to_string();
            let line_count = if text_value.is_empty() {
                1
            } else {
                text_value.matches('\n').count() + 1
            };
            let mut bar_right = h_flex().items_center().gap(px(4.)).flex_shrink_0();
            if format_supported {
                bar_right = bar_right.child(
                    ui::btn_secondary_sm(cx, "preview-format", "格式化")
                        .icon(ui::align_left_icon())
                        .tooltip("格式化 ⇧⌥F")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.preview_format(false, window, cx)
                        })),
                );
            }
            if can_minify {
                bar_right =
                    bar_right.child(
                        ui::btn_ghost_sm(cx, "preview-minify", "压缩")
                            .icon(ui::minimize_icon())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.preview_format(true, window, cx)
                            })),
                    );
            }
            bar_right = bar_right
                .child(ui::divider_v(theme, 14.))
                .child(
                    ui::icon_button_sm(
                        "preview-toggle-wrap",
                        ui::wrap_text_icon(),
                        if self.preview_wrap {
                            "关闭自动换行"
                        } else {
                            "开启自动换行"
                        },
                    )
                    .when(self.preview_wrap, |b| b.bg(c.sidebar_selection))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.preview_toggle_wrap(window, cx)),
                    ),
                )
                .child(
                    ui::icon_button_sm(
                        "preview-copy-all",
                        Icon::new(if self.preview_copied {
                            IconName::Check
                        } else {
                            IconName::Copy
                        }),
                        if self.preview_copied {
                            "已复制全文"
                        } else {
                            "复制全文"
                        },
                    )
                    .when(self.preview_copied, |b| b.text_color(c.success))
                    .on_click(cx.listener(|this, _, _, cx| this.preview_copy_all(cx))),
                );
            let bar = h_flex()
                .w_full()
                .h(px(tokens::PREVIEW_BAR_HEIGHT))
                .flex_shrink_0()
                .items_center()
                .justify_between()
                .gap(tokens::gap_group())
                .px(tokens::pad_ctrl())
                .bg(c.surface_subtle)
                .border_b_1()
                .border_color(c.border)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .child(ui::lang_tag(theme, lang_badge_label(language)))
                        .child(
                            div()
                                .truncate()
                                .text_size(tokens::label())
                                .text_color(c.muted_foreground)
                                .child(format!(
                                    "{line_count} 行 · {} · UTF-8",
                                    format_size(object.size),
                                )),
                        ),
                )
                .child(bar_right);

            let mut body = v_flex().flex_1().min_h_0().w_full().child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(Editor::new(&editor).h_full().w_full()),
            );
            if let Some(diag) = &self.preview_diagnostic {
                body = body.child(
                    h_flex()
                        .w_full()
                        .flex_shrink_0()
                        .items_center()
                        .gap(tokens::gap_item())
                        .px(tokens::pad_ctrl())
                        .py(tokens::pad_ctrl_sm())
                        .border_t_1()
                        .border_color(c.danger_border)
                        .bg(c.danger_soft)
                        .text_size(tokens::label())
                        .text_color(c.danger)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .flex_shrink_0()
                                .size(tokens::text(14.)),
                        )
                        .child(div().flex_1().min_w_0().child(format!(
                            "第 {} 行第 {} 列：{}",
                            diag.line, diag.column, diag.message
                        ))),
                );
            }
            if let Some(error) = &self.preview_edit.error {
                body = body.child(
                    div()
                        .w_full()
                        .max_h(px(80.))
                        .id("preview-save-feedback")
                        .overflow_y_scroll()
                        .flex_shrink_0()
                        .px(px(12.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(c.warning_border)
                        .bg(c.warning_soft)
                        .text_size(tokens::label())
                        .text_color(c.warning)
                        .child(error.clone()),
                );
            }
            v_flex()
                .size_full()
                .bg(c.code_bg)
                .child(bar)
                .child(body)
                .into_any_element()
        } else if self.preview_oversized {
            // 超大文本 / 不支持预览兜底：在 316 固定视口内居中 + Quick Look 主按钮
            let (title, desc) = if self.preview_oversized {
                (
                    format!(
                        "文本对象超过 {} MiB",
                        TEXT_PREVIEW_MAX_BYTES / (1024 * 1024)
                    ),
                    "超大文本不读进应用内编辑器，以免占满内存。可用「使用系统预览」查看，或先下载到本机。",
                )
            } else {
                (
                    "暂不支持应用内直接预览".to_string(),
                    "此文件可下载到本机后使用系统应用打开；PDF、Office、视频等格式建议使用系统 Quick Look。",
                )
            };
            Self::preview_fallback(theme, &title, desc, can_open_system, cx)
        } else if kind == PreviewKind::Image {
            match self.preview_path.clone() {
                Some(path) => {
                    let dims = self
                        .preview_image_dims
                        .map(|(w, h)| format!("{w} × {h}"))
                        .unwrap_or_else(|| "—".into());
                    let mime = object.mime_type.clone().unwrap_or_else(|| {
                        format!(
                            "image/{}",
                            file_extension(&object.key).unwrap_or_else(|| "png".into())
                        )
                    });
                    self.render_image_viewport(theme, &object.key, &path, &dims, &mime, cx)
                }
                None => Self::preview_fallback(
                    theme,
                    "图片尚未就绪",
                    "正在下载图片到本地缓存，稍候即可预览。",
                    false,
                    cx,
                ),
            }
        } else {
            let (title, desc) = if self.preview_oversized {
                (
                    format!(
                        "文本对象超过 {} MiB",
                        TEXT_PREVIEW_MAX_BYTES / (1024 * 1024)
                    ),
                    "超大文本不读进应用内编辑器，以免占满内存。可用「使用系统预览」查看，或先下载到本机。",
                )
            } else {
                (
                    "暂不支持应用内直接预览".to_string(),
                    "此文件可下载到本机后使用系统应用打开；PDF、Office、视频等格式建议使用系统 Quick Look。",
                )
            };
            Self::preview_fallback(theme, &title, desc, can_open_system, cx)
        };

        // ---- Footer：左 Key，右动作（文本：下载 + 复制链接 + 复制其他链接… + 保存并上传；
        //      图片 / 兜底：复制链接 + 复制其他链接… + 下载） ----
        let mut footer = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(c.border)
            .debug_selector(|| "preview-footer".into())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(tokens::label())
                    .text_color(c.muted_foreground)
                    .child(object.key.clone()),
            );
        let other_link = ui::btn_ghost_sm(cx, "preview-overlay-other-url", "复制其他链接…")
            .debug_selector(|| "preview-overlay-other-url".into())
            .disabled(self.sharing.open())
            .on_click(cx.listener(|this, _, w, cx| this.share_selected(ShareAction::Other, w, cx)));
        if self.text_editor.is_some() {
            footer = footer
                .child(
                    ui::btn_ghost_sm(cx, "preview-overlay-download", "下载")
                        .debug_selector(|| "preview-overlay-download".into())
                        .disabled(self.downloading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_object_download(window, cx)
                        })),
                )
                .child(
                    ui::btn_ghost_sm(cx, "preview-overlay-copy-url", "复制链接")
                        .debug_selector(|| "preview-overlay-copy-url".into())
                        .disabled(self.sharing.open())
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.share_selected(ShareAction::Copy, w, cx)
                        })),
                )
                .child(other_link)
                .child(
                    ui::btn_primary(cx, "preview-overlay-save-text", "保存并上传")
                        .debug_selector(|| "preview-overlay-save-text".into())
                        .disabled(
                            !text_dirty || self.preview_save_in_progress() || self.save_prompt_open,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirm_and_save_text_edit(window, cx)
                        })),
                );
        } else {
            footer = footer
                .child(
                    ui::btn_ghost_sm(cx, "preview-overlay-copy-url", "复制链接")
                        .debug_selector(|| "preview-overlay-copy-url".into())
                        .disabled(self.sharing.open())
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.share_selected(ShareAction::Copy, w, cx)
                        })),
                )
                .child(other_link)
                .child(
                    ui::btn_secondary_sm(cx, "preview-overlay-download", "下载")
                        .debug_selector(|| "preview-overlay-download".into())
                        .disabled(self.downloading)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.start_object_download(window, cx)
                        })),
                );
        }

        let inner = v_flex()
            .size_full()
            .min_h_0()
            .child(header)
            .child(
                div().w_full().px(px(16.)).child(
                    div()
                        .w_full()
                        // 固定视口：min-height === max-height === 316（0px 跳动）
                        .h(px(tokens::PREVIEW_VIEWPORT_HEIGHT))
                        .min_h(px(tokens::PREVIEW_VIEWPORT_HEIGHT))
                        .max_h(px(tokens::PREVIEW_VIEWPORT_HEIGHT))
                        .overflow_hidden()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.code_bg)
                        .child(viewport),
                ),
            )
            .child(footer);

        let mask = overlay::mask(theme)
            .occlude()
            .key_context(if kind == PreviewKind::Image {
                "Overlay ObjectPreview ImagePreview"
            } else {
                "Overlay ObjectPreview"
            })
            .tab_group()
            .focus_trap("object-preview", &self.overlay_focus)
            .on_action(cx.listener(|this, _: &UnifiedDismiss, window, cx| {
                this.close_preview_overlay(window, cx)
            }))
            // 预览是模态浮层。保留编辑器自己的快捷键，阻止落到对象列表的导航与删除动作。
            .on_action(|_: &DeleteObject, _, cx| cx.stop_propagation())
            .on_action(|_: &FocusPath, _, cx| cx.stop_propagation())
            .on_action(|_: &FocusObjectSearch, _, cx| cx.stop_propagation())
            .on_action(|_: &SelectBucketByName, _, cx| cx.stop_propagation())
            .on_action(|_: &AddAccount, _, cx| cx.stop_propagation())
            .on_action(|_: &EditAccount, _, cx| cx.stop_propagation())
            .on_action(|_: &OpenTransferDrawer, _, cx| cx.stop_propagation())
            .on_action(
                cx.listener(|this, _: &crate::actions::FormatCode, window, cx| {
                    this.preview_format(false, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &gpui_component::input::SelectAll, window, cx| {
                    if let Some(editor) = &this.text_editor {
                        editor.update(cx, |editor, cx| {
                            editor.focus(window, cx);
                            editor.select_all(window, cx);
                        });
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &SelectObjectPrev, window, cx| {
                this.preview_step(ObjectNavDirection::Prev, window, cx)
            }))
            .on_action(cx.listener(|this, _: &SelectObjectNext, window, cx| {
                this.preview_step(ObjectNavDirection::Next, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &crate::actions::PreviewZoomIn, _, cx| {
                    this.preview_step_zoom(25, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::PreviewZoomOut, _, cx| {
                    this.preview_step_zoom(-25, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::PreviewZoomFit, _, cx| this.preview_fit(cx)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_preview_overlay(window, cx)
                }),
            )
            .child(
                // 外层弹层卡片沿用 `overlay::surface` 默认外圆角 `radius_lg()`(10)；
                // 8px 只属于内层 316px 视口盒（`.code-box` / `.img-pv-box`）。
                overlay::surface(theme)
                    .debug_selector(|| "preview-card".into())
                    .w_full()
                    .max_w(px(PREVIEW_CARD_WIDTH))
                    .overflow_hidden()
                    .child(inner),
            );
        overlay::fade_in("preview-overlay", mask).into_any_element()
    }

    /// 316px 兜底视图：`eye` 图标 + 标题 + 说明 +（可选）Primary「使用系统预览（Quick Look）」。
    fn preview_fallback(
        theme: &Theme,
        title: &str,
        desc: &str,
        can_open_system: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        v_flex()
            .size_full()
            .bg(c.code_bg)
            .items_center()
            .justify_center()
            .gap(px(8.))
            .p(px(24.))
            .child(
                Icon::new(IconName::Eye)
                    .size(tokens::icon_sm())
                    .text_color(c.muted_foreground),
            )
            .child(
                div()
                    .text_size(tokens::heading())
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(c.foreground)
                    .child(title.to_string()),
            )
            .child(
                div()
                    .max_w(px(380.))
                    .text_size(tokens::text(12.))
                    .line_height(gpui::DefiniteLength::Fraction(1.6))
                    .text_color(c.muted_foreground)
                    .child(desc.to_string()),
            )
            .when(can_open_system, |col| {
                col.child(
                    ui::btn_primary(
                        cx,
                        "preview-overlay-quicklook",
                        "使用系统预览（Quick Look）",
                    )
                    .icon(Icon::new(IconName::Eye))
                    .on_click(cx.listener(|this, _, _, cx| this.open_system_preview(cx))),
                )
            })
            .into_any_element()
    }

    /// 图片视口：38px 控制条（格式微标 + 尺寸/体积/MIME；− 100% + 适应 | 棋盘格）
    /// + 可缩放舞台（50%–200%）。无冗余「系统预览」按钮。
    fn render_image_viewport(
        &self,
        theme: &Theme,
        key: &str,
        path: &std::path::Path,
        dims: &str,
        mime: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let size = self
            .selected_cloud_object()
            .map(|o| format_size(o.size))
            .unwrap_or_default();
        let bar = h_flex()
            .w_full()
            .h(px(tokens::PREVIEW_BAR_HEIGHT))
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .gap(tokens::gap_group())
            .px(tokens::pad_ctrl())
            .bg(c.surface_subtle)
            .border_b_1()
            .border_color(c.border)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(ui::lang_tag(theme, image_badge_label(key)))
                    .child(
                        div()
                            .truncate()
                            .text_size(tokens::label())
                            .text_color(c.muted_foreground)
                            .child(format!("{dims} · {size} · {mime}")),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(
                        ui::icon_button_sm(
                            "preview-zoom-out",
                            Icon::new(IconName::Minus),
                            "缩小（−）",
                        )
                        .disabled(self.picture_zoom() <= 0.5)
                        .on_click(cx.listener(|this, _, _, cx| this.preview_step_zoom(-25, cx))),
                    )
                    .child(
                        div()
                            .min_w(px(40.))
                            .text_center()
                            .text_size(tokens::label())
                            .text_color(c.muted_foreground)
                            .child(format!("{}%", (self.picture_zoom() * 100.).round() as i32)),
                    )
                    .child(
                        ui::icon_button_sm(
                            "preview-zoom-in",
                            Icon::new(IconName::Plus),
                            "放大（+）",
                        )
                        .disabled(self.picture_zoom() >= 2.)
                        .on_click(cx.listener(|this, _, _, cx| this.preview_step_zoom(25, cx))),
                    )
                    .child(
                        ui::btn_ghost_sm(cx, "preview-zoom-fit", "适应")
                            .on_click(cx.listener(|this, _, _, cx| this.preview_fit(cx))),
                    )
                    .child(ui::divider_v(theme, 14.))
                    .child(
                        // 只给开启态加中性底；不再叠加按钮自带的描边（无多余外框）。
                        ui::icon_button_plain(
                            cx,
                            "preview-toggle-checker",
                            ui::checkerboard_icon(),
                            if self.preview_checker {
                                "关闭透明棋盘格"
                            } else {
                                "开启透明棋盘格"
                            },
                        )
                        .when(self.preview_checker, |b| b.bg(c.sidebar_selection))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preview_checker = !this.preview_checker;
                            cx.notify();
                        })),
                    ),
            );

        v_flex()
            .size_full()
            .child(bar)
            .child(self.render_picture_stage(theme, path, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_dimensions_reads_png_gif_and_jpeg_headers() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
        png.extend_from_slice(&800u32.to_be_bytes());
        png.extend_from_slice(&600u32.to_be_bytes());
        assert_eq!(image_dimensions(&png), Some((800, 600)));

        let gif = [b'G', b'I', b'F', b'8', b'9', b'a', 0x40, 0x01, 0xF0, 0x00];
        assert_eq!(image_dimensions(&gif), Some((320, 240)));

        // SOI + SOF0 (0xFFC0, len 8, precision 8, h=300, w=400)
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x08, 0x08, 0x01, 0x2C, 0x01, 0x90,
        ];
        assert_eq!(image_dimensions(&jpeg), Some((400, 300)));
        assert_eq!(image_dimensions(b"not an image"), None);
    }

    #[test]
    fn checkerboard_defaults_to_png_with_alpha_channel_or_transparency_chunk() {
        let mut header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        header.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0, 0, 0, 0, 0]);
        assert!(!png_exposes_alpha(&header));
        header[25] = 6;
        assert!(png_exposes_alpha(&header));
        header[25] = 3;
        header.extend_from_slice(&[0, 0, 0, 1, b't', b'R', b'N', b'S', 0, 0, 0, 0, 0]);
        assert!(png_exposes_alpha(&header));
    }

    #[test]
    fn image_badge_and_language_badges() {
        assert_eq!(image_badge_label("a/b/photo.JPEG"), "JPG");
        assert_eq!(image_badge_label("x.png"), "PNG");
        assert_eq!(lang_badge_label("json"), "JSON");
        assert_eq!(lang_badge_label("xml"), "XML");
        assert_eq!(lang_badge_label("text"), "TEXT");
        assert_eq!(lang_badge_label("yaml"), "YAML");
    }

    #[test]
    fn svg_is_editable_xml_text() {
        assert!(is_text_object("logo.svg"));
        assert_eq!(syntax_language("logo.svg"), "xml");
        assert_eq!(CodeFormat::from_language("xml"), Some(CodeFormat::Xml));
    }
}

#[cfg(test)]
mod preview_interactions {
    use super::*;

    fn entry(key: &str) -> ListingEntry {
        ListingEntry::Object(CloudObject {
            key: key.into(),
            size: 100,
            mime_type: None,
            etag: None,
            put_time_millis: 0,
        })
    }

    #[gpui::test]
    fn preview_footer_orders_actions_by_preview_kind(cx: &mut gpui::TestAppContext) {
        use crate::workspace::test_ui as harness;

        let (view, cx) = harness::setup(cx, 1.0);
        let files = tempfile::tempdir().expect("创建本地预览文件目录");
        let text_path = files.path().join("notes.txt");
        std::fs::write(&text_path, "alpha\nbeta").expect("写入本地文本文件");
        let image_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app-icon-light.png");

        let assert_inside_footer =
            |footer: gpui::Bounds<gpui::Pixels>, buttons: &[(&str, gpui::Bounds<gpui::Pixels>)]| {
                for (name, button) in buttons {
                    assert!(
                        button.left() >= footer.left() && button.right() <= footer.right(),
                        "{name} 超出页脚 {footer:?}：{button:?}"
                    );
                }
            };

        for (width, height) in [(720.0_f32, 520.0_f32), (430.0, 520.0)] {
            cx.simulate_resize(gpui::size(px(width), px(height)));
            harness::draw(cx);

            // 文本：下载 → 复制链接 → 复制其他链接 → 保存。
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.selected_account_id = Some("preview-account".into());
                    view.selected_bucket = Some("preview-test".into());
                    view.entries =
                        vec![entry("notes.txt"), entry("frame.png"), entry("report.pdf")];
                    view.select_object_for_row_action("notes.txt");
                    view.preview_overlay_open = true;
                    view.preview_needs_focus = false;
                    view.previewing = false;
                    view.preview_oversized = false;
                    view.preview_text = Some("alpha\nbeta".into());
                    view.preview_path = Some(text_path.clone());
                    view.preview_image_dims = None;
                    let editor = view.build_text_editor("alpha\nbeta".into(), "text", window, cx);
                    view.text_editor = Some(editor);
                    cx.notify();
                });
            });
            harness::draw(cx);
            let download = harness::assert_visible(cx, "preview-overlay-download");
            let copy = harness::assert_visible(cx, "preview-overlay-copy-url");
            let other = harness::assert_visible(cx, "preview-overlay-other-url");
            let save = harness::assert_visible(cx, "preview-overlay-save-text");
            assert!(
                download.left() < copy.left(),
                "文本页脚应先下载再复制链接：{download:?} / {copy:?}"
            );
            assert!(
                copy.left() < other.left(),
                "复制链接应在复制其他链接之前：{copy:?} / {other:?}"
            );
            assert!(
                other.left() < save.left(),
                "保存应在最右：{other:?} / {save:?}"
            );
            let footer = harness::assert_visible(cx, "preview-footer");
            assert_inside_footer(
                footer,
                &[
                    ("download", download),
                    ("copy-url", copy),
                    ("other-url", other),
                    ("save", save),
                ],
            );

            // 图片：复制链接 → 复制其他链接 → 下载，无保存。
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.select_object_for_row_action("frame.png");
                    view.text_editor = None;
                    view.preview_text = None;
                    view.preview_path = Some(image_path.clone());
                    view.preview_image_dims = Some((1024, 1024));
                    view.preview_oversized = false;
                    view.previewing = false;
                    cx.notify();
                });
            });
            harness::draw(cx);
            let copy = harness::assert_visible(cx, "preview-overlay-copy-url");
            let other = harness::assert_visible(cx, "preview-overlay-other-url");
            let download = harness::assert_visible(cx, "preview-overlay-download");
            assert!(
                copy.left() < other.left(),
                "图片页脚应先复制链接再复制其他链接：{copy:?} / {other:?}"
            );
            assert!(
                other.left() < download.left(),
                "图片页脚下载应在最右：{other:?} / {download:?}"
            );
            assert!(
                cx.debug_bounds("preview-overlay-save-text").is_none(),
                "图片预览不应渲染保存动作"
            );
            assert_inside_footer(
                harness::assert_visible(cx, "preview-footer"),
                &[
                    ("copy-url", copy),
                    ("other-url", other),
                    ("download", download),
                ],
            );

            // 通用兜底：复制链接 → 复制其他链接 → 下载，无保存。
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.select_object_for_row_action("report.pdf");
                    view.text_editor = None;
                    view.preview_text = None;
                    view.preview_path = Some(image_path.clone());
                    view.preview_image_dims = None;
                    view.preview_oversized = false;
                    view.previewing = false;
                    cx.notify();
                });
            });
            harness::draw(cx);
            let copy = harness::assert_visible(cx, "preview-overlay-copy-url");
            let other = harness::assert_visible(cx, "preview-overlay-other-url");
            let download = harness::assert_visible(cx, "preview-overlay-download");
            assert!(
                copy.left() < other.left(),
                "兜底页脚应先复制链接再复制其他链接：{copy:?} / {other:?}"
            );
            assert!(
                other.left() < download.left(),
                "兜底页脚下载应在最右：{other:?} / {download:?}"
            );
            assert!(
                cx.debug_bounds("preview-overlay-save-text").is_none(),
                "通用兜底预览不应渲染保存动作"
            );
            assert_inside_footer(
                harness::assert_visible(cx, "preview-footer"),
                &[
                    ("copy-url", copy),
                    ("other-url", other),
                    ("download", download),
                ],
            );
        }
    }

    #[gpui::test]
    fn native_pinch_and_keyboard_only_zoom_the_picture(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").expect("open temporary database"));
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        let center = cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.entries = vec![entry("frame.png"), entry("notes.txt")];
                view.selected_bucket = Some("preview-test".into());
                view.select_object_for_row_action("frame.png");
                view.preview_path = Some(
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/app-icon-light.png"),
                );
                view.preview_image_dims = Some((1024, 1024));
                view.preview_overlay_open = true;
                view.preview_needs_focus = true;
                cx.notify();
            });
            _ = window.draw(cx);
            window.viewport_size().center()
        });
        cx.simulate_event(gpui::PinchEvent {
            position: center,
            delta: 0.32,
            phase: gpui::TouchPhase::Started,
            ..Default::default()
        });
        assert!((view.read_with(cx, |view, _| view.picture_zoom()) - 1.32).abs() < 0.001);

        cx.simulate_keystrokes("0");
        assert_eq!(view.read_with(cx, |view, _| view.picture_zoom()), 1.);
        cx.simulate_keystrokes("+");
        assert_eq!(view.read_with(cx, |view, _| view.picture_zoom()), 1.25);
        cx.simulate_keystrokes("-");
        assert_eq!(view.read_with(cx, |view, _| view.picture_zoom()), 1.);
        cx.simulate_keystrokes("right");
        assert_eq!(
            view.read_with(cx, |view, _| view.selected_object_key.clone()),
            Some("frame.png".into())
        );
        cx.simulate_keystrokes("space");
        assert!(!view.read_with(cx, |view, _| view.preview_overlay_open));
    }

    #[gpui::test]
    fn cancelling_quit_returns_to_the_dirty_editor_and_enter_never_discards_it(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        cx.run_until_parked();
        let editor_focus = cx.update(|w, cx| {
            view.update(cx, |view, cx| {
                view.selected_account_id = Some("preview-account".into());
                view.selected_bucket = Some("test".into());
                view.entries = vec![entry("local.txt")];
                view.select_object_for_row_action("local.txt");
                view.preview_overlay_open = true;
                view.preview_text = Some("original".into());
                let editor = view.build_text_editor("pending".into(), "text", w, cx);
                editor.update(cx, |editor, cx| editor.focus(w, cx));
                view.text_editor = Some(editor);
                cx.notify();
            });
            _ = w.draw(cx);
            w.focused(cx).unwrap()
        });
        cx.simulate_keystrokes("cmd-q");
        cx.update(|w, cx| {
            _ = w.draw(cx);
            let view = view.read(cx);
            assert!(view.quit_prompt_open);
            let prompt = view.pending_prompt.as_ref().unwrap();
            assert_eq!(prompt.id.as_ref(), "quit-draft-prompt");
            assert_eq!(prompt.buttons.len(), 3);
            assert_eq!(prompt.buttons[0].label, "放弃草稿并退出");
            assert_eq!(prompt.buttons[1].label, "取消");
            assert_eq!(prompt.buttons[2].label, "返回编辑器");
            assert!(view.prompt_focus.is_focused(w));
        });
        cx.simulate_keystrokes("enter");
        assert!(view.read_with(cx, |v, cx| v.quit_prompt_open
            && v.has_unsaved_preview_drafts(cx)));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|w, cx| {
            _ = w.draw(cx);
            let view = view.read(cx);
            assert!(!view.quit_prompt_open);
            assert!(view.preview_overlay_open && view.preview_text_dirty(cx));
            assert!(editor_focus.is_focused(w));
        });
    }

    #[gpui::test]
    fn unsaved_preview_close_supports_cancel_keep_and_discard(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").expect("open temporary database"));
        let (view, cx) = cx.add_window_view(|_, cx| WorkspaceView::for_test(services, cx));
        let configure =
            |view: &mut WorkspaceView, window: &mut Window, cx: &mut Context<WorkspaceView>| {
                view.accounts = vec![Account {
                    id: "preview-account".into(),
                    name: "Test".into(),
                    provider: ProviderKind::Aliyun,
                    access_key: "test".into(),
                    created_at_millis: 0,
                }];
                view.selected_account_id = Some("preview-account".into());
                view.selected_bucket = Some("preview-test".into());
                view.entries = vec![entry("notes.txt")];
                view.select_object_for_row_action("notes.txt");
                view.preview_overlay_open = true;
                view.preview_text = Some("base".into());
                view.text_editor =
                    Some(view.build_text_editor("local draft".into(), "text", window, cx));
                view.close_preview_overlay(window, cx);
            };
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                configure(view, window, cx);
                assert_eq!(view.pending_prompt.as_ref().unwrap().buttons.len(), 3);
                view.cancel_prompt(window, cx);
            });
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, cx| view.preview_text_dirty(cx)));
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.close_preview_overlay(window, cx);
                view.resolve_prompt(2, window, cx);
            });
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(!view.preview_overlay_open);
            assert!(view.has_preview_draft("notes.txt"));
        });
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.preview_overlay_open = true;
                view.preview_path_owner = Some(preview_owner(
                    "preview-account",
                    "preview-test",
                    "notes.txt",
                ));
                view.preview_text = Some("base".into());
                view.ensure_preview_text_editor(window, cx);
                assert_eq!(
                    view.text_editor.as_ref().unwrap().read(cx).value().as_ref(),
                    "local draft"
                );
                view.close_preview_overlay(window, cx);
                view.resolve_prompt(0, window, cx);
            });
        });
        cx.run_until_parked();
        assert!(!view.read_with(cx, |view, cx| view.has_unsaved_preview_drafts(cx)));
    }
}
