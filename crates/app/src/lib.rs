//! Application Services：账号/任务编排等领域服务
//!
//! 组合 persistence（SQLite 元数据）与 macos（Keychain Secret），
//! 对上层 UI 提供领域操作，并协调两处存储的一致性。

mod account_service;
pub mod cloud;
mod provider;
pub mod release_notes;
pub mod screenshots;
mod services;
pub mod updater;

pub use account_service::{AccountError, AccountService, AccountUpdate};
pub use object_storage_persistence::PersistedTransfer;
pub use provider::BuiltProvider;
pub use services::{AppServices, AppServicesError, ObjectWriteSession, UploadListing};
pub use updater::{
    PreparedUpdate, UpdateCheck, UpdateError, UpdateManifest, update_unavailable_reason,
};

/// 应用版本（单一来源：`Cargo.toml` 的 `[workspace.package] version`）。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
