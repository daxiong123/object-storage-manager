//! Application Services：账号/任务编排等领域服务
//!
//! 职责（agents.md §4）：组合 persistence（SQLite 元数据）与 macos（Keychain
//! Secret），对上层 UI 暴露领域操作；保证两边数据的一致性由本层编排。

mod account_service;
mod provider;
mod services;
pub mod updater;

pub use account_service::{AccountError, AccountService, AccountUpdate};
pub use object_storage_persistence::PersistedTransfer;
pub use provider::BuiltProvider;
pub use services::{AppServices, AppServicesError};
pub use updater::{
    PreparedUpdate, UpdateCheck, UpdateError, UpdateManifest, update_unavailable_reason,
};

/// 应用版本（单一来源：`Cargo.toml` 的 `[workspace.package] version`）。
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
