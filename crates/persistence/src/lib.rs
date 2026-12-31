//! SQLite 持久化（`~/Library/Application Support/Stratum/`），永不存 Secret
//!
//! 数据存储边界
//! - Secret 只进 macOS Keychain，本 crate 的任何表**不建 Secret 列**，
//!   并有 schema 回归测试把守（`schema_has_no_secret_column`）
//! - 默认路径符合 macOS 规范（`dirs::data_dir()`），不乱写 `~/.app/`

mod accounts;
mod favorites;
mod settings;
mod sharing;
mod transfers;

pub use accounts::{AccountRepository, PersistenceError, default_data_dir, default_db_path};
pub use favorites::Favorite;
pub use settings::{
    AppearanceMode, CLIPBOARD_CLEAR_DEFAULT, CODE_FONT_SIZE_DEFAULT, MAX_UPLOAD_SIZE_MB_CEILING,
    MAX_UPLOAD_SIZE_MB_DEFAULT, SIGNED_URL_TTL_DEFAULT, Settings, SettingsField,
    TRANSFER_CONCURRENCY_DEFAULT, TransferNotifications, UI_FONT_SCALE_DEFAULT, settings_path,
};
pub use transfers::{PersistedSummary, PersistedTransfer};
