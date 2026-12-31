//! 应用设置（settings.json，`~/Library/Application Support/Stratum/`）。
//!
//! 这里只持久化界面偏好与数值配置，禁止保存 Secret。
//! 读写是整体快照（serde_json pretty），设置项较少，无并发写
//! 竞争面：UI 单点（SettingsModal 保存按钮）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{PersistenceError, default_data_dir};

/// 签名链接的默认有效期（秒）。
pub const SIGNED_URL_TTL_DEFAULT: u64 = 3600;
/// 签名链接写入剪贴板后自动清除（秒）。0 = 不自动清除。
pub const CLIPBOARD_CLEAR_DEFAULT: u64 = 60;
pub const TRANSFER_CONCURRENCY_DEFAULT: u32 = 2;
pub const UI_FONT_SCALE_DEFAULT: f32 = 1.0;
pub const CODE_FONT_SIZE_DEFAULT: u32 = 13;
/// 上传文件大小上限（MB）。0 = 不限制。
pub const MAX_UPLOAD_SIZE_MB_DEFAULT: u64 = 0;
/// 上传大小上限**可设置的最大值**（MB）：严格小于 5 GB。
///
/// 5 GB = 5120 MiB，所以能设到 5119 MiB，5 GB 本身不可设——它是腾讯云 COS
/// 简单上传（`PUT Object`）的硬顶，属于协议限制而非用户可调项。
pub const MAX_UPLOAD_SIZE_MB_CEILING: u64 = 5119;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppearanceMode {
    #[default]
    System,
    Light,
    Dark,
}

/// 传输通知偏好：默认关闭（新装与升级都缺省关闭，只有明确开启才申请系统授权）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransferNotifications {
    #[default]
    Off,
    Problems,
    All,
}

/// 可精确定位的设置校验错误。字段标识和提示文案分别传递。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsField {
    SignedUrlTtl,
    ClipboardClear,
    UiFontScale,
    CodeFontSize,
    TransferConcurrency,
    MaxUploadSize,
    UploadLimit,
    DownloadLimit,
    DefaultDownloadDir,
}

fn default_transfer_concurrency() -> u32 {
    TRANSFER_CONCURRENCY_DEFAULT
}

fn default_ui_font_scale() -> f32 {
    UI_FONT_SCALE_DEFAULT
}

fn default_code_font_size() -> u32 {
    CODE_FONT_SIZE_DEFAULT
}

fn default_max_upload_size_mb() -> u64 {
    MAX_UPLOAD_SIZE_MB_DEFAULT
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// 签名 GET 链接有效期（秒）
    pub signed_url_ttl_secs: u64,
    /// 复制签名链接后自动清剪贴板（秒；0 = 关闭）
    pub clipboard_clear_secs: u64,
    /// 外观模式：默认跟随系统，可手动固定浅色/深色。
    #[serde(default)]
    pub appearance_mode: AppearanceMode,
    /// 界面字体族。None = 系统 UI 字体。
    #[serde(default)]
    pub ui_font_family: Option<String>,
    /// 界面字号缩放系数。
    #[serde(default = "default_ui_font_scale")]
    pub ui_font_scale: f32,
    /// 代码/技术字段字体族。None = macOS 默认等宽字体。
    #[serde(default)]
    pub code_font_family: Option<String>,
    /// 代码/技术字段字号。
    #[serde(default = "default_code_font_size")]
    pub code_font_size: u32,
    /// 传输并发上限。
    #[serde(default = "default_transfer_concurrency")]
    pub transfer_concurrency: u32,
    /// 默认下载目录。None = 使用 HOME 作为保存面板初始目录。
    #[serde(default)]
    pub default_download_dir: Option<PathBuf>,
    /// 上传文件大小上限（MB）。0 = 不限制；上限见 `MAX_UPLOAD_SIZE_MB_CEILING`。
    #[serde(default = "default_max_upload_size_mb")]
    pub max_upload_size_mb: u64,
    /// 是否在菜单栏显示传输状态。默认关闭。
    #[serde(default)]
    pub show_transfer_status: bool,
    /// 上传总限速（KiB/s）。0 = 不限速；上限见 `Settings::TRANSFER_LIMIT_KIB_MAX`。
    #[serde(default)]
    pub upload_limit_kib: u32,
    /// 下载总限速（KiB/s）。0 = 不限速；上限见 `Settings::TRANSFER_LIMIT_KIB_MAX`。
    #[serde(default)]
    pub download_limit_kib: u32,
    /// 传输通知偏好：关闭 / 仅异常 / 完成和异常。默认关闭。
    #[serde(default)]
    pub transfer_notifications: TransferNotifications,
    /// 传输面板内一次性「离开窗口后提醒我」引导是否已处理/忽略。
    #[serde(default)]
    pub notification_offer_dismissed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            signed_url_ttl_secs: SIGNED_URL_TTL_DEFAULT,
            clipboard_clear_secs: CLIPBOARD_CLEAR_DEFAULT,
            appearance_mode: AppearanceMode::System,
            ui_font_family: None,
            ui_font_scale: UI_FONT_SCALE_DEFAULT,
            code_font_family: None,
            code_font_size: CODE_FONT_SIZE_DEFAULT,
            transfer_concurrency: TRANSFER_CONCURRENCY_DEFAULT,
            default_download_dir: None,
            max_upload_size_mb: MAX_UPLOAD_SIZE_MB_DEFAULT,
            show_transfer_status: false,
            upload_limit_kib: 0,
            download_limit_kib: 0,
            transfer_notifications: TransferNotifications::Off,
            notification_offer_dismissed: false,
        }
    }
}

impl Settings {
    /// 每个方向的总限速上限，单位为 KiB/s。0 表示不限速。
    pub const TRANSFER_LIMIT_KIB_MAX: u32 = 1024 * 1024;

    /// 从 `~/Library/Application Support/Stratum/settings.json` 读取；
    /// 文件不存在 = 默认值（首次启动），损坏 = 显式报错（Fail Fast，不静默重置）。
    pub fn load() -> Result<Self, PersistenceError> {
        Self::load_at(settings_path()?)
    }

    /// 指定路径读取（测试用）。
    pub fn load_at(path: PathBuf) -> Result<Self, PersistenceError> {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(source) => {
                return Err(PersistenceError::SettingsIo { path, source });
            }
        };
        let settings: Self =
            serde_json::from_str(&text).map_err(|e| PersistenceError::SettingsParse {
                path: path.clone(),
                message: e.to_string(),
            })?;
        // 手工编辑/损坏出的越界值（字号缩放 0、并发 9999……）不能原样进入运行时：
        // validate() 以前只在保存时由 UI 调用。目录存在性不在启动路径上检查
        // （默认下载目录被删不应让应用起不来，使用处自会报错）。
        settings
            .validate_ranges()
            .map_err(|(_, message)| PersistenceError::SettingsParse { path, message })?;
        Ok(settings)
    }

    /// 写入默认位置。
    pub fn save(&self) -> Result<(), PersistenceError> {
        self.save_at(settings_path()?)
    }

    /// 指定路径写入（测试用）。
    pub fn save_at(&self, path: PathBuf) -> Result<(), PersistenceError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| PersistenceError::SettingsIo {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let text =
            serde_json::to_string_pretty(self).map_err(|e| PersistenceError::SettingsParse {
                path: path.clone(),
                message: e.to_string(),
            })?;
        // 先写同目录临时文件再 rename：写到一半崩溃/断电只会留下 .tmp，
        // 不会把 settings.json 截断成下次启动必然解析失败的残片。
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .map_err(|source| PersistenceError::SettingsIo { path, source })
    }

    /// 校验：TTL 必须 > 0；清除秒数 >= 0（0 = 关闭）。
    pub fn validate(&self) -> Result<(), String> {
        self.validate_fields().map_err(|(_, message)| message)
    }

    /// 提交时返回失败字段以及对应错误，最后才检查下载目录是否存在。
    pub fn validate_fields(&self) -> Result<(), (SettingsField, String)> {
        self.validate_ranges()?;
        self.validate_download_dir()
            .map_err(|message| (SettingsField::DefaultDownloadDir, message))
    }

    /// 只含纯数值范围（读盘时也用，不碰文件系统）。
    fn validate_ranges(&self) -> Result<(), (SettingsField, String)> {
        if self.signed_url_ttl_secs == 0 {
            return Err((
                SettingsField::SignedUrlTtl,
                "签名链接有效期必须大于 0 秒".into(),
            ));
        }
        if self.signed_url_ttl_secs > 7 * 24 * 3600 {
            return Err((
                SettingsField::SignedUrlTtl,
                "签名链接有效期不能超过 7 天".into(),
            ));
        }
        if self.clipboard_clear_secs > 24 * 3600 {
            return Err((
                SettingsField::ClipboardClear,
                "剪贴板自动清除不能超过 24 小时".into(),
            ));
        }
        if !(0.85..=1.40).contains(&self.ui_font_scale) {
            return Err((
                SettingsField::UiFontScale,
                "界面字号缩放必须在 0.85 到 1.40 之间".into(),
            ));
        }
        if !(10..=24).contains(&self.code_font_size) {
            return Err((
                SettingsField::CodeFontSize,
                "代码字体字号必须在 10 到 24 之间".into(),
            ));
        }
        if !(1..=8).contains(&self.transfer_concurrency) {
            return Err((
                SettingsField::TransferConcurrency,
                "传输并发数必须在 1 到 8 之间".into(),
            ));
        }
        // 0 = 不限制，天然通过；上界严格小于 5 GB（见常量注释）
        if self.max_upload_size_mb > MAX_UPLOAD_SIZE_MB_CEILING {
            return Err((
                SettingsField::MaxUploadSize,
                format!("上传大小上限不能超过 {MAX_UPLOAD_SIZE_MB_CEILING} MB（必须小于 5 GB）"),
            ));
        }
        if self.upload_limit_kib > Settings::TRANSFER_LIMIT_KIB_MAX {
            return Err((
                SettingsField::UploadLimit,
                format!(
                    "上传总限速不能超过 1024 MiB/s（{} KiB/s）",
                    Self::TRANSFER_LIMIT_KIB_MAX
                ),
            ));
        }
        if self.download_limit_kib > Settings::TRANSFER_LIMIT_KIB_MAX {
            return Err((
                SettingsField::DownloadLimit,
                format!(
                    "下载总限速不能超过 1024 MiB/s（{} KiB/s）",
                    Self::TRANSFER_LIMIT_KIB_MAX
                ),
            ));
        }
        Ok(())
    }

    /// 默认下载目录必须真实存在（保存设置时检查）。
    fn validate_download_dir(&self) -> Result<(), String> {
        if let Some(path) = &self.default_download_dir
            && !path.is_dir()
        {
            return Err(format!("默认下载目录不存在或不是目录：{}", path.display()));
        }
        Ok(())
    }
}

/// settings.json 路径（`~/Library/Application Support/Stratum/settings.json`）。
pub fn settings_path() -> Result<PathBuf, PersistenceError> {
    Ok(default_data_dir()?.join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_missing_file_returns_default() {
        let path = std::env::temp_dir().join(format!(
            "cloudstorage-settings-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let settings = Settings::load_at(path).unwrap();
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-settings-rt-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("settings.json");
        let settings = Settings {
            signed_url_ttl_secs: 600,
            clipboard_clear_secs: 0,
            appearance_mode: AppearanceMode::Dark,
            ui_font_family: Some("PingFang SC".into()),
            ui_font_scale: 1.15,
            code_font_family: Some("SF Mono".into()),
            code_font_size: 15,
            transfer_concurrency: 4,
            default_download_dir: Some(dir.clone()),
            max_upload_size_mb: 2048,
            show_transfer_status: true,
            upload_limit_kib: 4096,
            download_limit_kib: 512,
            transfer_notifications: TransferNotifications::Problems,
            notification_offer_dismissed: true,
        };
        settings.save_at(path.clone()).unwrap();
        let loaded = Settings::load_at(path).unwrap();
        assert_eq!(loaded.signed_url_ttl_secs, 600);
        assert_eq!(loaded.clipboard_clear_secs, 0);
        assert_eq!(loaded.appearance_mode, AppearanceMode::Dark);
        assert_eq!(loaded.ui_font_family.as_deref(), Some("PingFang SC"));
        assert_eq!(loaded.ui_font_scale, 1.15);
        assert_eq!(loaded.code_font_family.as_deref(), Some("SF Mono"));
        assert_eq!(loaded.code_font_size, 15);
        assert_eq!(loaded.transfer_concurrency, 4);
        assert_eq!(loaded.default_download_dir.as_deref(), Some(dir.as_path()));
        assert_eq!(loaded.max_upload_size_mb, 2048);
        assert!(loaded.show_transfer_status);
        assert_eq!(loaded.upload_limit_kib, 4096);
        assert_eq!(loaded.download_limit_kib, 512);
        assert_eq!(
            loaded.transfer_notifications,
            TransferNotifications::Problems
        );
        assert!(loaded.notification_offer_dismissed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn transfer_notifications_default_is_off() {
        assert_eq!(TransferNotifications::default(), TransferNotifications::Off);
        assert_eq!(
            Settings::default().transfer_notifications,
            TransferNotifications::Off
        );
        assert!(!Settings::default().notification_offer_dismissed);
    }

    #[test]
    fn transfer_notification_modes_and_dismissed_offer_persist() {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-settings-notify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        for (mode, serialized) in [
            (TransferNotifications::Off, "off"),
            (TransferNotifications::Problems, "problems"),
            (TransferNotifications::All, "all"),
        ] {
            let settings = Settings {
                transfer_notifications: mode,
                notification_offer_dismissed: true,
                ..Settings::default()
            };
            settings.save_at(path.clone()).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                text.contains(&format!("\"transfer_notifications\": \"{serialized}\"")),
                "三态必须按 snake_case 落盘，实际：{text}"
            );
            let loaded = Settings::load_at(path.clone()).unwrap();
            assert_eq!(loaded.transfer_notifications, mode);
            assert!(loaded.notification_offer_dismissed);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_old_settings_file_fills_new_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-settings-old-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            // `theme_style` 是已删除的字段（视觉风格切换）。留在这里不是笔误：
            // serde 默认忽略未知字段，所以删字段不会让老用户的 settings.json 解析失败，
            // 这条断言把该兜底变成可证伪的——真加了 `deny_unknown_fields` 就会红。
            r#"{
  "signed_url_ttl_secs": 900,
  "clipboard_clear_secs": 0,
  "theme_style": "Waku"
}"#,
        )
        .unwrap();

        let loaded = Settings::load_at(path).unwrap();
        assert_eq!(loaded.signed_url_ttl_secs, 900);
        assert_eq!(loaded.clipboard_clear_secs, 0);
        assert_eq!(loaded.appearance_mode, AppearanceMode::System);
        assert_eq!(loaded.ui_font_family, None);
        assert_eq!(loaded.ui_font_scale, UI_FONT_SCALE_DEFAULT);
        assert_eq!(loaded.code_font_family, None);
        assert_eq!(loaded.code_font_size, CODE_FONT_SIZE_DEFAULT);
        assert_eq!(loaded.transfer_concurrency, TRANSFER_CONCURRENCY_DEFAULT);
        assert_eq!(loaded.default_download_dir, None);
        assert_eq!(loaded.max_upload_size_mb, MAX_UPLOAD_SIZE_MB_DEFAULT);
        assert!(!loaded.show_transfer_status);
        assert_eq!(loaded.upload_limit_kib, 0);
        assert_eq!(loaded.download_limit_kib, 0);
        assert_eq!(loaded.transfer_notifications, TransferNotifications::Off);
        assert!(!loaded.notification_offer_dismissed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_corrupt_file_is_error_not_silent_reset() {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-settings-bad-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, "{not json").unwrap();
        let err = Settings::load_at(path).unwrap_err();
        assert!(
            matches!(err, PersistenceError::SettingsParse { .. }),
            "损坏文件必须显式报错，实际 {err:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_rejects_out_of_range_values_and_save_is_atomic() {
        let dir = std::env::temp_dir().join(format!("osm-settings-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.save_at(path.clone()).unwrap();
        assert!(
            !path.with_extension("json.tmp").exists(),
            "rename 后不应残留临时文件"
        );
        assert!(Settings::load_at(path.clone()).is_ok());
        s.ui_font_scale = 0.0;
        s.save_at(path.clone()).unwrap();
        assert!(
            matches!(
                Settings::load_at(path.clone()),
                Err(PersistenceError::SettingsParse { .. })
            ),
            "越界值读盘时必须报错而不是进入运行时"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_bounds() {
        let mut s = Settings::default();
        assert!(s.validate().is_ok());
        s.signed_url_ttl_secs = 0;
        assert!(s.validate().is_err());
        s.signed_url_ttl_secs = 8 * 24 * 3600;
        assert!(s.validate().is_err());
        s.signed_url_ttl_secs = 3600;
        s.clipboard_clear_secs = 25 * 3600;
        assert!(s.validate().is_err());
        // 0 = 关闭自动清除，合法
        s.clipboard_clear_secs = 0;
        assert!(s.validate().is_ok());
        s.ui_font_scale = 0.84;
        assert!(s.validate().is_err());
        s.ui_font_scale = 1.41;
        assert!(s.validate().is_err());
        s.ui_font_scale = 1.0;
        s.code_font_size = 9;
        assert!(s.validate().is_err());
        s.code_font_size = 25;
        assert!(s.validate().is_err());
        s.code_font_size = CODE_FONT_SIZE_DEFAULT;
        s.transfer_concurrency = 0;
        assert!(s.validate().is_err());
        s.transfer_concurrency = 9;
        assert!(s.validate().is_err());
        s.transfer_concurrency = TRANSFER_CONCURRENCY_DEFAULT;
        s.default_download_dir = Some(std::env::temp_dir().join("missing-cloudstorage-dir"));
        assert!(s.validate().is_err());
        s.default_download_dir = None;
        // 上传大小上限：0 = 不限制，合法
        s.max_upload_size_mb = MAX_UPLOAD_SIZE_MB_DEFAULT;
        assert!(s.validate().is_ok());
        // 可设的最大值 = 5119 MB（严格小于 5 GB），合法
        s.max_upload_size_mb = MAX_UPLOAD_SIZE_MB_CEILING;
        assert!(s.validate().is_ok());
        // 5 GB 本身（5120 MB）不可设
        s.max_upload_size_mb = 5120;
        assert!(s.validate().is_err(), "5 GB 本身必须被拒绝");
        s.max_upload_size_mb = u64::MAX;
        assert!(s.validate().is_err());
        // 传输总限速：0 = 不限速，1024 MiB/s（1048576 KiB/s）为上限，越界必须报错。
        s.max_upload_size_mb = MAX_UPLOAD_SIZE_MB_DEFAULT;
        s.upload_limit_kib = 0;
        s.download_limit_kib = 0;
        assert!(s.validate_fields().is_ok());
        s.upload_limit_kib = Settings::TRANSFER_LIMIT_KIB_MAX;
        s.download_limit_kib = Settings::TRANSFER_LIMIT_KIB_MAX;
        assert!(s.validate_fields().is_ok());
        s.upload_limit_kib = Settings::TRANSFER_LIMIT_KIB_MAX + 1;
        assert_eq!(
            s.validate_fields().unwrap_err().0,
            SettingsField::UploadLimit
        );
        s.upload_limit_kib = u32::MAX;
        assert_eq!(
            s.validate_fields().unwrap_err().0,
            SettingsField::UploadLimit
        );
        s.upload_limit_kib = 0;
        s.download_limit_kib = Settings::TRANSFER_LIMIT_KIB_MAX + 1;
        assert_eq!(
            s.validate_fields().unwrap_err().0,
            SettingsField::DownloadLimit
        );
        s.download_limit_kib = u32::MAX;
        assert_eq!(
            s.validate_fields().unwrap_err().0,
            SettingsField::DownloadLimit
        );
        s.download_limit_kib = 0;
    }

    #[test]
    fn transfer_status_and_limits_default_to_off_and_zero() {
        let settings = Settings::default();
        assert!(!settings.show_transfer_status);
        assert_eq!(settings.upload_limit_kib, 0);
        assert_eq!(settings.download_limit_kib, 0);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["show_transfer_status"], false);
        assert_eq!(json["upload_limit_kib"], 0);
        assert_eq!(json["download_limit_kib"], 0);
        assert!(settings.validate_fields().is_ok());
    }

    #[test]
    fn transfer_limits_round_trip_and_reject_out_of_range_on_load() {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-settings-limits-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        for (upload, download) in [
            (0, 0),
            (1, 1),
            (1536, 1024),
            (
                Settings::TRANSFER_LIMIT_KIB_MAX,
                Settings::TRANSFER_LIMIT_KIB_MAX,
            ),
        ] {
            let settings = Settings {
                show_transfer_status: true,
                upload_limit_kib: upload,
                download_limit_kib: download,
                ..Settings::default()
            };
            settings.save_at(path.clone()).unwrap();
            let loaded = Settings::load_at(path.clone()).unwrap();
            assert!(loaded.show_transfer_status);
            assert_eq!(loaded.upload_limit_kib, upload);
            assert_eq!(loaded.download_limit_kib, download);
        }
        let mut settings = Settings {
            upload_limit_kib: Settings::TRANSFER_LIMIT_KIB_MAX + 1,
            ..Settings::default()
        };
        settings.save_at(path.clone()).unwrap();
        assert!(
            matches!(
                Settings::load_at(path.clone()),
                Err(PersistenceError::SettingsParse { .. })
            ),
            "超限上传限速读盘时必须显式报错"
        );
        settings.upload_limit_kib = 0;
        settings.download_limit_kib = Settings::TRANSFER_LIMIT_KIB_MAX + 1;
        settings.save_at(path.clone()).unwrap();
        assert!(
            matches!(
                Settings::load_at(path.clone()),
                Err(PersistenceError::SettingsParse { .. })
            ),
            "超限下载限速读盘时必须显式报错"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 「最大设置不超过 5 GB 且不含 5 GB」这条边界要可证伪：
    /// 上界常量必须**严格小于** 5120 MiB，而不是等于。
    /// 「最大设置不超过 5 GB 且不含 5 GB」——这条在**编译期**挡住：
    /// 有人把上限常量改到 5 GB 及以上时直接编译失败，而不是等运行时测试来发现。
    const _: () = assert!(MAX_UPLOAD_SIZE_MB_CEILING < 5 * 1024);

    /// 同一条约束的**行为**验证：5 GB 本身必须被 `validate()` 拒绝，
    /// 可设的最大值必须被接受。改常量或改校验条件都会让这条变红。
    #[test]
    fn upload_size_ceiling_is_strictly_below_five_gib() {
        let five_gib_mb = 5 * 1024;
        let mut s = Settings {
            max_upload_size_mb: five_gib_mb,
            ..Settings::default()
        };
        assert!(s.validate().is_err(), "5 GB 本身不可设");
        s.max_upload_size_mb = MAX_UPLOAD_SIZE_MB_CEILING;
        assert!(s.validate().is_ok(), "可设的最大值应当合法");
        // 默认不限制，升级不改变任何现有用户的行为
        assert_eq!(Settings::default().max_upload_size_mb, 0);
        assert!(Settings::default().validate().is_ok());
    }
}
