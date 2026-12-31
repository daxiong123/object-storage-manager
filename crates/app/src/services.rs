//! 应用服务组装：AccountService（SQLite + Keychain）与 tokio 运行时的组装层。
//!
//! GPUI 的执行器不提供 Tokio reactor，
//! 而 reqwest/hyper 的异步 I/O 需要 Tokio 上下文。因此 provider
//! 的异步调用统一由 [`AppServices`] 在**同步阻塞方法内部**用 `runtime.block_on`
//! 驱动，UI 只需把整个调用丢进 gpui 后台线程（`background_executor().spawn`），
//! 永不接触 provider、凭证与运行时细节。
//!
//! 红线：本层方法全部阻塞（含网络 IO），**只能在后台线程调用**，不得在 gpui
//! 主线程/UI 渲染路径上直接调用。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

mod object_write;
mod sharing;
mod transfers;
mod upload_listing;
use crate::provider::BuiltProvider;
use crate::updater::{
    self, PreparedUpdate, UPDATE_FEED_URL, UpdateCheck, UpdateError, UpdateManifest,
};
use object_storage_core::StorageError;
use object_storage_domain::{Account, Bucket, ListObjectsRequest, ObjectPage, ProviderKind};
use object_storage_persistence::{PersistedTransfer, default_db_path};
use object_storage_tencent::BucketRegions;
use tokio::runtime::Runtime;
pub use upload_listing::UploadListing;

use crate::account_service::{AccountError, AccountService, AccountUpdate};

/// AppServices 的错误：账号编排错误（SQLite/Keychain/输入校验）、provider API
/// 错误、运行时创建失败，统一中文化展示给 UI。
#[derive(Debug, thiserror::Error)]
pub enum AppServicesError {
    #[error(transparent)]
    Account(#[from] AccountError),
    #[error(transparent)]
    Provider(#[from] StorageError),
    #[error("创建异步运行时失败：{0}")]
    Runtime(String),
    #[error("初始化更新客户端失败：{0}")]
    UpdateClient(String),
    /// rename 的复合失败（新对象已建成但旧对象未删等中间态）
    #[error("{0}")]
    Rename(String),
    #[error("{0}")]
    SourceRetained(String),
    #[error("{0}")]
    DestinationUnknown(String),
    #[error("{0}")]
    SourceUnknown(String),
    #[error("{0}")]
    MoveUnknown(String),
    #[error("{0}")]
    WriteRejected(String),
}

/// 一次确认后的批次保持原会话。密码、密钥和请求头始终留在 provider 内部。
pub struct ObjectWriteSession {
    account: Account,
    provider: BuiltProvider,
}

/// 组装好的应用服务。UI 以 `Arc<AppServices>` 共享，每个后台任务克隆一份 Arc。
///
/// 线程模型：`AccountService` 内含 rusqlite `Connection`（内部 RefCell，非 Sync），
/// 而 gpui 后台任务要求 `Send + Sync` 的捕获值，故连接统一收进 `Mutex`——
/// 同一时刻至多一个后台线程使用数据库/钥匙串，锁毒化（持锁线程 panic）时
/// 直接 panic 响报，绝不静默吞掉（Fail Fast）。
///
/// 账号元数据验证、客户端复用与凭据失效由同一把账号锁串行处理。
/// 获取客户端后释放锁，传输可并行；地域缓存锁与账号锁独立获取。
pub struct AppServices {
    pub(crate) screenshot_dir: std::path::PathBuf,
    accounts: Mutex<AccountService>,
    runtime: Runtime,
    /// 自动更新下载客户端（GitHub Releases 清单与更新包）。
    update_client: reqwest::Client,
}

impl AppServices {
    /// 在独立内存库中预装回环会话，避免读取系统凭据。
    #[cfg(feature = "test-support")]
    pub fn loopback_fixture(
        address: std::net::SocketAddr,
        provider: ProviderKind,
    ) -> (Self, Account) {
        assert_eq!(address.ip(), std::net::Ipv4Addr::LOCALHOST);
        let endpoint = format!("http://{address}");
        let services = Self::open_at(":memory:").unwrap();
        let accounts = services.lock_accounts();
        accounts
            .repo
            .insert(&Account {
                id: "local".into(),
                name: "样例".into(),
                provider,
                access_key: "test-ak".into(),
                created_at_millis: 1,
            })
            .unwrap();
        let (account, _) = accounts
            .session_provider_with("local", |a, _| {
                use object_storage_aliyun::{AliyunCredential, AliyunProvider};
                use object_storage_qiniu::{QiniuCredential, QiniuProvider};
                Ok(match provider {
                    ProviderKind::Aliyun => BuiltProvider::Aliyun(std::sync::Arc::new(
                        AliyunProvider::with_endpoint(
                            AliyunCredential::new(&a.access_key, "test-sk").unwrap(),
                            &endpoint,
                        )
                        .unwrap(),
                    )),
                    ProviderKind::Qiniu => BuiltProvider::Qiniu(std::sync::Arc::new(
                        QiniuProvider::with_all_endpoints(
                            QiniuCredential::new(&a.access_key, "test-sk").unwrap(),
                            &endpoint,
                            &endpoint,
                            &endpoint,
                            &endpoint,
                        )
                        .unwrap()
                        .with_loopback_domain_info(),
                    )),
                    ProviderKind::Tencent => panic!("未提供回环服务"),
                })
            })
            .unwrap();
        drop(accounts);
        (services, account)
    }

    /// 打开默认位置（`~/Library/Application Support/Stratum/database.sqlite`）
    /// 的数据库并创建 tokio 运行时。失败即报错（Fail Fast），由调用方决定退出。
    pub fn open() -> Result<Self, AppServicesError> {
        Self::open_at(default_db_path().map_err(AccountError::from)?)
    }

    /// 指定数据库路径打开（测试与自定义数据目录用）。
    pub fn open_at(db_path: impl AsRef<Path>) -> Result<Self, AppServicesError> {
        let update_client = reqwest::Client::builder()
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| AppServicesError::UpdateClient(e.to_string()))?;
        // 每个库只回收其自己的上传来源。内存库不能接触登录用户的应用目录。
        let db = db_path.as_ref();
        let screenshot_dir = if db == Path::new(":memory:") {
            std::env::temp_dir().join(format!("{}.ScreenshotSources", uuid::Uuid::new_v4()))
        } else {
            let mut name = db.as_os_str().to_os_string();
            name.push(".ScreenshotSources");
            std::path::PathBuf::from(name)
        };
        Ok(Self {
            screenshot_dir,
            accounts: Mutex::new(AccountService::open(db)?),
            runtime: Runtime::new().map_err(|e| AppServicesError::Runtime(e.to_string()))?,
            update_client,
        })
    }

    /// 锁定账号服务。毒化即 panic：说明有线程在持锁期间 panic，状态不可信。
    fn lock_accounts(&self) -> MutexGuard<'_, AccountService> {
        self.accounts
            .lock()
            .expect("AccountService 锁已毒化：持锁线程曾 panic，数据库状态不可信")
    }

    /// 记录腾讯云 bucket 的地域（覆盖写）。公开给 UI：恢复持久化传输队列时
    /// 把落盘的地域回填进缓存，重启后的第一个任务也能直接解析地域。
    pub fn remember_bucket_region(&self, account_id: &str, bucket: &str, region: &str) {
        let regions = self.lock_accounts().bucket_regions(account_id);
        regions.insert(bucket, region);
    }

    /// 读取某账号某 bucket 已缓存的地域（公开给 UI：⌘Q 落盘传输队列时随行
    /// 持久化，见 `PersistedTransfer::region`）。
    pub fn bucket_region(&self, account_id: &str, bucket: &str) -> Option<String> {
        let regions = self.lock_accounts().bucket_regions(account_id);
        regions.get(bucket)
    }

    /// 核对账号后取得共享客户端。首个请求读取钥匙串；同账号后续请求复用连接池和区域缓存。
    pub fn build_provider(
        &self,
        account_id: &str,
    ) -> Result<(Account, BuiltProvider), AppServicesError> {
        Ok(self.lock_accounts().session_provider(account_id)?)
    }

    fn provider_and_regions(
        &self,
        account_id: &str,
    ) -> Result<(BuiltProvider, BucketRegions), AppServicesError> {
        let accounts = self.lock_accounts();
        let (_, provider) = accounts.session_provider(account_id)?;
        Ok((provider, accounts.bucket_regions(account_id)))
    }

    pub fn list_favorites(
        &self,
    ) -> Result<Vec<object_storage_persistence::Favorite>, AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .list_favorites()
            .map_err(AccountError::from)?)
    }

    pub fn add_favorite(
        &self,
        account: &Account,
        bucket: &Bucket,
        prefix: &str,
        title: &str,
    ) -> Result<bool, AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .add_favorite(account, bucket, prefix, title)
            .map_err(AccountError::from)?)
    }

    pub fn rename_favorite(&self, id: i64, title: &str) -> Result<(), AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .rename_favorite(id, title)
            .map_err(AccountError::from)?)
    }

    pub fn remove_favorite(&self, id: i64) -> Result<(), AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .remove_favorite(id)
            .map_err(AccountError::from)?)
    }

    /// 全部账号元数据（不含 Secret）。
    pub fn list_accounts(&self) -> Result<Vec<Account>, AppServicesError> {
        Ok(self.lock_accounts().list()?)
    }

    /// 添加七牛账号。Secret 只入 Keychain，元数据只入 SQLite。
    pub fn add_qiniu_account(
        &self,
        name: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Account, AppServicesError> {
        Ok(self
            .lock_accounts()
            .add(name, ProviderKind::Qiniu, access_key, secret_key)?)
    }

    /// 添加阿里云 OSS 账号。Secret 只入 Keychain，元数据只入 SQLite。
    pub fn add_aliyun_account(
        &self,
        name: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Account, AppServicesError> {
        Ok(self
            .lock_accounts()
            .add(name, ProviderKind::Aliyun, access_key, secret_key)?)
    }

    /// 添加腾讯云 COS 账号（access_key 即 COS 侧的 SecretId）。
    /// Secret 只入 Keychain，元数据只入 SQLite。
    pub fn add_tencent_account(
        &self,
        name: &str,
        access_key: &str,
        secret_key: &str,
    ) -> Result<Account, AppServicesError> {
        Ok(self
            .lock_accounts()
            .add(name, ProviderKind::Tencent, access_key, secret_key)?)
    }

    /// 修改账号信息；Secret 传 `None` 表示不改。凭证变化会清掉该账号的
    /// 会话缓存（Secret 缓存与腾讯云地域缓存）。
    pub fn update_account(
        &self,
        id: &str,
        name: &str,
        provider: ProviderKind,
        access_key: &str,
        secret_key: Option<&str>,
    ) -> Result<AccountUpdate, AppServicesError> {
        Ok(self
            .lock_accounts()
            .update(id, name, provider, access_key, secret_key)?)
    }

    /// 删除账号（SQLite 元数据 + Keychain Secret），并清掉该账号的会话缓存。
    pub fn delete_account(&self, id: &str) -> Result<(), AppServicesError> {
        Ok(self.lock_accounts().delete(id)?)
    }

    /// 列举某账号的全部 Bucket（首次触碰钥匙串可能弹授权；之后走会话缓存）。
    /// 成功后把每个 bucket 的地域写进会话缓存（COS 的对象操作要用）。
    pub fn list_buckets(&self, account_id: &str) -> Result<Vec<Bucket>, AppServicesError> {
        let (provider, regions) = self.provider_and_regions(account_id)?;
        let buckets = self.runtime.block_on(provider.list_buckets())?;
        for bucket in &buckets {
            if let Some(region) = &bucket.region {
                regions.insert(&bucket.name, region);
            }
        }
        Ok(buckets)
    }

    /// 列举 Bucket 内对象（单页；翻页由调用方以 `ObjectPage::next_marker` 驱动）。
    /// 请求自带地域时一并写进会话缓存（覆盖「不带列表、直接请求某桶」那条路径）。
    pub fn list_objects(
        &self,
        account_id: &str,
        request: ListObjectsRequest,
    ) -> Result<ObjectPage, AppServicesError> {
        let (provider, regions) = self.provider_and_regions(account_id)?;
        if let Some(region) = request.region.as_deref().filter(|s| !s.is_empty()) {
            regions.insert(&request.bucket, region);
        }
        Ok(self.runtime.block_on(provider.list_objects(request))?)
    }

    /// 按导航或搜索发起时的账号身份列举。显示名修改不影响凭证。
    pub fn list_objects_for_account(
        &self,
        account: &Account,
        request: ListObjectsRequest,
    ) -> Result<ObjectPage, AppServicesError> {
        let (provider, regions) = {
            let accounts = self.lock_accounts();
            let (live, provider) = accounts.session_provider(&account.id)?;
            if live.provider != account.provider || live.access_key != account.access_key {
                return Err(AccountError::NotFound(account.id.clone()).into());
            }
            (provider, accounts.bucket_regions(&account.id))
        };
        if let Some(region) = request.region.as_deref().filter(|s| !s.is_empty()) {
            regions.insert(&request.bucket, region);
        }
        Ok(self.runtime.block_on(provider.list_objects(request))?)
    }

    /// 下载对象到本地文件，返回写入的字节数。
    ///
    /// 注意：先 `build_provider`（拿完 provider 即释放数据库锁），再阻塞在
    /// 下载上——长下载绝不持有 `Mutex<AccountService>`，否则会卡住所有
    /// 其它后台任务（翻页/账号管理）。
    pub fn download_object(
        &self,
        account_id: &str,
        bucket: &str,
        key: &str,
        dest: &Path,
    ) -> Result<u64, AppServicesError> {
        let (_, provider) = self.build_provider(account_id)?;
        Ok(self
            .runtime
            .block_on(provider.download_object_to_file(bucket, key, dest, None))?)
    }

    /// 新建目录。即使界面正在搜索或尚未翻到目标页，也要检查完整目录前缀。
    pub fn create_folder(
        &self,
        account_id: &str,
        bucket: &str,
        key: &str,
    ) -> Result<(), AppServicesError> {
        Self::validate_folder_target(bucket, key)?;
        let (account, provider) = self.build_provider(account_id)?;
        self.create_folder_with_provider(&provider, bucket, key, || {
            self.confirm_session(&account, &provider)
                .map_err(AppServicesError::Rename)
        })
    }

    pub fn create_folder_in_session(
        &self,
        session: &ObjectWriteSession,
        bucket: &str,
        key: &str,
    ) -> Result<(), AppServicesError> {
        Self::validate_folder_target(bucket, key)?;
        self.create_folder_with_provider(&session.provider, bucket, key, || {
            self.confirm_session(&session.account, &session.provider)
                .map_err(AppServicesError::Rename)
        })
    }

    fn validate_folder_target(bucket: &str, key: &str) -> Result<(), AppServicesError> {
        let name = key
            .strip_suffix('/')
            .and_then(|path| path.rsplit('/').next());
        if bucket.trim().is_empty() || name.is_none_or(|name| name.trim().is_empty()) {
            return Err(StorageError::InvalidInput("请指定空间和以 / 结尾的目录名".into()).into());
        }
        if let Some(error) = object_storage_core::dot_segment_error(key) {
            return Err(StorageError::InvalidInput(error).into());
        }
        Ok(())
    }

    fn create_folder_with_provider(
        &self,
        provider: &BuiltProvider,
        bucket: &str,
        key: &str,
        confirm: impl FnOnce() -> Result<(), AppServicesError>,
    ) -> Result<(), AppServicesError> {
        use std::os::unix::fs::OpenOptionsExt;

        let page = self
            .runtime
            .block_on(provider.list_objects(ListObjectsRequest {
                prefix: Some(key.to_owned()),
                limit: 1,
                ..ListObjectsRequest::new(bucket)
            }))?;
        if !page.entries.is_empty() {
            return Err(StorageError::InvalidInput(format!("目录已存在：{key}")).into());
        }
        if page.has_more() {
            return Err(StorageError::InvalidResponse(
                "无法确认目录是否已存在，请刷新后重试".into(),
            )
            .into());
        }
        // 排他创建并立即移除临时路径，让上传始终读取原句柄，结束后自动释放文件。
        let tmp = std::env::temp_dir().join(format!("stratum-folder-{}", uuid::Uuid::new_v4()));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| StorageError::Io(format!("创建临时空文件失败：{e}")))?;
        std::fs::remove_file(&tmp).map_err(|e| {
            StorageError::Io(format!(
                "清理临时空文件失败：{e}（残留：{}）",
                tmp.display()
            ))
        })?;
        // 列举和提交之间可能出现同名对象，必须由云端在写入时再次保证键不存在。
        confirm()?;
        self.runtime.block_on(provider.upload_open_file(
            bucket,
            key,
            tokio::fs::File::from_std(file),
            true,
            None,
            std::sync::Arc::new(|_| Ok(())),
        ))?;
        Ok(())
    }

    /// 删除远端对象。对象不存在由 provider 报错，不静默当成功。
    pub fn delete_object(
        &self,
        account_id: &str,
        bucket: &str,
        key: &str,
    ) -> Result<(), AppServicesError> {
        let (_, provider) = self.build_provider(account_id)?;
        Ok(self.runtime.block_on(provider.delete_object(bucket, key))?)
    }

    /// 固定一次已授权操作的账号会话，每项云端修改前再次核对。
    pub fn begin_object_write(
        &self,
        account: &Account,
    ) -> Result<ObjectWriteSession, AppServicesError> {
        Ok(ObjectWriteSession {
            account: account.clone(),
            provider: self
                .cloud_provider(account)
                .map_err(AppServicesError::Rename)?,
        })
    }

    pub fn delete_object_in_session(
        &self,
        session: &ObjectWriteSession,
        bucket: &str,
        key: &str,
    ) -> Result<(), AppServicesError> {
        self.confirm_session(&session.account, &session.provider)
            .map_err(AppServicesError::Rename)?;
        Ok(self
            .runtime
            .block_on(session.provider.delete_object(bucket, key))?)
    }

    /// 生成对象签名 GET URL。返回值含 token，不得写入日志。
    pub fn signed_get_url(
        &self,
        account_id: &str,
        bucket: &str,
        key: &str,
        ttl_secs: u64,
    ) -> Result<String, AppServicesError> {
        let (_, provider) = self.build_provider(account_id)?;
        Ok(self
            .runtime
            .block_on(provider.signed_get_url(bucket, key, ttl_secs))?)
    }

    /// tokio 运行时句柄（Transfer Engine 用它 spawn 任务 future）。
    pub fn runtime_handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    pub fn clear_transfer_batches(&self, ids: &[String]) -> Result<(), AppServicesError> {
        Ok(self
            .lock_accounts()
            .repo
            .clear_transfer_batches(ids)
            .map_err(AccountError::from)?)
    }

    /// 整表替换传输队列（⌘Q「暂停并退出」落盘）。空切片清空。
    pub fn replace_transfers(&self, items: &[PersistedTransfer]) -> Result<(), AppServicesError> {
        Ok(self.lock_accounts().replace_transfers(items)?)
    }

    /// 原子取出并清空传输队列（启动时恢复；取出后表空，避免下次重复入队）。
    pub fn take_transfers(&self) -> Result<Vec<PersistedTransfer>, AppServicesError> {
        Ok(self.lock_accounts().take_transfers()?)
    }

    /// 丢弃已保存队列（⌘Q「立即退出」，下次启动不要复活）。
    pub fn clear_transfers(&self) -> Result<(), AppServicesError> {
        Ok(self.lock_accounts().clear_transfers()?)
    }

    // ---- 自动更新（GitHub Releases；阻塞方法，只能在后台线程调用）----

    /// 检查最新版本，不下载资产。
    pub fn check_for_update(&self) -> Result<UpdateCheck, UpdateError> {
        self.runtime.block_on(updater::check_for_update(
            &self.update_client,
            UPDATE_FEED_URL,
            crate::APP_VERSION,
        ))
    }

    /// 流式下载更新包、校验并解压到缓存目录，返回可安装的 `PreparedUpdate`。
    pub fn download_and_prepare_update(
        &self,
        manifest: &UpdateManifest,
    ) -> Result<PreparedUpdate, UpdateError> {
        self.runtime.block_on(updater::download_and_prepare(
            &self.update_client,
            UPDATE_FEED_URL,
            manifest,
            crate::APP_VERSION,
        ))
    }

    /// 启动外部 helper，在当前进程退出后替换 `.app` 并重启。
    pub fn install_prepared_update(&self, prepared: &PreparedUpdate) -> Result<(), UpdateError> {
        updater::install_prepared_update(prepared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_macos::KeychainCredentialStore;
    use std::fs;
    use std::path::PathBuf;

    fn temp_db(tag: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-services-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        (dir.join("database.sqlite"), dir)
    }

    fn insert_session_fixture(services: &AppServices, id: &str, provider: ProviderKind) {
        services
            .lock_accounts()
            .repo
            .insert(&Account {
                id: id.into(),
                name: "测试".into(),
                provider,
                access_key: "test-ak".into(),
                created_at_millis: 1,
            })
            .unwrap();
    }

    #[test]
    fn batch_sharing_pins_the_original_region_and_never_persists_one_off_choices() {
        use crate::cloud::{ShareMode, signature_expiry};
        use object_storage_tencent::{TencentCredential, TencentProvider};
        let services = AppServices::open_at(":memory:").unwrap();
        insert_session_fixture(&services, "test", ProviderKind::Tencent);
        let (account, _) = services
            .lock_accounts()
            .session_provider_with("test", |a, regions| {
                let cred = TencentCredential::new(&a.access_key, "test-sk").unwrap();
                Ok(BuiltProvider::Tencent(std::sync::Arc::new(
                    TencentProvider::new(cred).with_bucket_regions(regions),
                )))
            })
            .unwrap();
        let bucket = Bucket {
            name: "media-1250000000".into(),
            kind: account.provider,
            region: Some("ap-shanghai".into()),
        };
        let preferred = ShareMode::Manual("assets.example.com".into());
        services
            .share_preference(&account, &bucket.name, Some(&preferred))
            .unwrap();
        services.remember_bucket_region(&account.id, &bucket.name, "ap-beijing");
        let mut keys = (0..500)
            .map(|i| format!("dir/{i} #.png"))
            .collect::<Vec<_>>();
        keys[222] = "dir/../blocked".into();
        for n in [1, 500] {
            let mut progress = vec![];
            let started = chrono::Utc::now().timestamp();
            let links = services
                .share_links(
                    &account,
                    &bucket,
                    &keys[..n],
                    &ShareMode::Storage,
                    900,
                    |i| {
                        progress.push(i);
                        true
                    },
                )
                .unwrap();
            assert_eq!(progress, (0..=n).collect::<Vec<_>>());
            assert_eq!(links.len(), n);
            for (i, link) in links.iter().enumerate() {
                if i == 222 {
                    assert!(link.is_err());
                    continue;
                }
                let link = link.as_ref().unwrap();
                assert!(link.starts_with(&format!(
                    "https://media-1250000000.cos.ap-shanghai.myqcloud.com/dir/{i}%20%23.png?"
                )));
                assert!(signature_expiry(account.provider, link).unwrap() >= started + 900);
            }
        }
        assert!(
            services
                .share_links(&account, &bucket, &keys, &ShareMode::Storage, 900, |i| i
                    < 2)
                .is_err()
        );
        assert_eq!(
            services
                .share_preference(&account, &bucket.name, None)
                .unwrap(),
            Some(preferred)
        );
        assert_eq!(
            services.bucket_region(&account.id, &bucket.name).as_deref(),
            Some("ap-beijing")
        );
    }

    #[test]
    fn provider_session_serializes_builds_and_detaches_old_credentials_and_regions() {
        use object_storage_tencent::{TencentCredential, TencentProvider};
        use std::sync::{
            Arc, Barrier,
            atomic::{AtomicUsize, Ordering},
        };

        let services = AppServices::open_at(":memory:").unwrap();
        insert_session_fixture(&services, "test", ProviderKind::Tencent);
        let count = AtomicUsize::new(0);
        let build = |account: &Account, regions| {
            count.fetch_add(1, Ordering::Relaxed);
            let cred = TencentCredential::new(&account.access_key, "test-sk").unwrap();
            Ok(BuiltProvider::Tencent(Arc::new(
                TencentProvider::new(cred).with_bucket_regions(regions),
            )))
        };

        let barrier = Barrier::new(8);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        services
                            .lock_accounts()
                            .session_provider_with("test", build)
                            .unwrap()
                    })
                })
                .collect();
            for worker in workers {
                worker.join().unwrap();
            }
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
        services
            .update_account("test", "新名称", ProviderKind::Tencent, "test-ak", None)
            .unwrap();
        let (renamed, BuiltProvider::Tencent(old)) = services.build_provider("test").unwrap()
        else {
            panic!("服务商错误")
        };
        assert_eq!(renamed.name, "新名称");
        services.remember_bucket_region("test", "bucket", "ap-beijing");
        assert_eq!(old.region_of("bucket").as_deref(), Some("ap-beijing"));
        let (_, old_regions) = services.provider_and_regions("test").unwrap();

        services
            .update_account("test", "新名称", ProviderKind::Tencent, "new-ak", None)
            .unwrap();
        let (_, BuiltProvider::Tencent(new)) = services
            .lock_accounts()
            .session_provider_with("test", build)
            .unwrap()
        else {
            panic!("服务商错误")
        };
        assert!(!Arc::ptr_eq(&old, &new));
        old_regions.insert("bucket", "ap-old");
        assert_eq!(old.region_of("bucket").as_deref(), Some("ap-old"));
        assert_eq!(services.bucket_region("test", "bucket"), None);
        assert_eq!(new.region_of("bucket"), None);
        services.lock_accounts().repo.delete("test").unwrap();
        assert!(matches!(
            services.build_provider("test"),
            Err(AppServicesError::Account(AccountError::NotFound(_)))
        ));
    }

    #[test]
    fn provider_session_reuses_one_connection_for_successive_uploads() {
        use object_storage_aliyun::{AliyunCredential, AliyunProvider};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::time::Duration;

        const REQUESTS: usize = 24;
        let services = AppServices::open_at(":memory:").unwrap();
        insert_session_fixture(&services, "test", ProviderKind::Aliyun);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        services
            .lock_accounts()
            .session_provider_with("test", |account, _| {
                let cred = AliyunCredential::new(&account.access_key, "test-sk").unwrap();
                Ok(BuiltProvider::Aliyun(Arc::new(
                    AliyunProvider::with_endpoint(cred, &url).unwrap(),
                )))
            })
            .unwrap();

        let contents = vec![0x5a; 128 * 1024];
        let (_, dir) = temp_db("pool");
        let file = dir.join("fixture");
        fs::write(&file, &contents).unwrap();
        let server = std::thread::spawn(move || {
            // 仅接收一次 TCP 建连；全部 PUT 必须在这条连接上完整到达。
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = BufReader::new(socket);
            for n in 0..REQUESTS {
                let mut request = String::new();
                socket.read_line(&mut request).unwrap();
                assert_eq!(request, format!("PUT /bucket/key-{n} HTTP/1.1\r\n"));
                let headers: Vec<_> = (&mut socket)
                    .lines()
                    .map(Result::unwrap)
                    .take_while(|s| !s.is_empty())
                    .collect();
                assert!(
                    headers
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case("content-length: 131072"))
                );
                let mut body = vec![0; contents.len()];
                socket.read_exact(&mut body).unwrap();
                assert_eq!(body, contents);
                socket
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
        });
        for n in 0..REQUESTS {
            let (_, provider) = services.build_provider("test").unwrap();
            let sent = services
                .runtime
                .block_on(provider.upload_object_from_file(
                    "bucket",
                    &format!("key-{n}"),
                    &file,
                    None,
                ))
                .unwrap();
            assert_eq!(sent, 128 * 1024);
        }
        server.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn open_at_lists_empty_and_rejects_unknown_account() {
        let (db, dir) = temp_db("openat");
        let services = AppServices::open_at(&db).unwrap();

        assert!(services.list_accounts().unwrap().is_empty());

        // 未知账号：NotFound 必须显式报错，而不是返回空数据
        let err = services.list_buckets("no-such-account").unwrap_err();
        assert!(
            matches!(err, AppServicesError::Account(AccountError::NotFound(_))),
            "未知账号应报 NotFound，实际 {err:?}"
        );

        // 下载同样：未知账号在碰网络前就报 NotFound
        let err = services
            .download_object("no-such-account", "b", "k", &dir.join("out.bin"))
            .unwrap_err();
        assert!(
            matches!(err, AppServicesError::Account(AccountError::NotFound(_))),
            "下载未知账号应报 NotFound，实际 {err:?}"
        );
        assert!(!dir.join("out.bin").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn add_qiniu_account_visible_in_list() {
        let (db, dir) = temp_db("add");
        let services = AppServices::open_at(&db).unwrap();

        let account = services
            .add_qiniu_account("测试账号", "ak-services", "sk-services")
            .unwrap();
        let listed = services.list_accounts().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, account.id);
        assert_eq!(listed[0].provider, ProviderKind::Qiniu);

        // 测试写入了真实 Keychain，自清理（失败时残留由 account_service 测试注释说明）
        services.lock_accounts().delete(&account.id).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    /// 会话缓存：同一账号第二次构建 provider 不再触碰钥匙串——
    /// 直接删掉钥匙串条目后仍能构建成功；切换账号后缓存被置换（旧账号回落
    /// 到钥匙串，条目已删则显式报 MissingSecret，不静默）。
    #[test]
    fn provider_build_reuses_cached_secret_and_evicts_on_switch() {
        let (db, dir) = temp_db("cachefn");
        let services = AppServices::open_at(&db).unwrap();
        let account = services
            .add_qiniu_account("缓存测试", "ak-cache", "sk-cache-123")
            .unwrap();

        // 第一次构建：现取钥匙串并写缓存
        let (_, p1) = services.build_provider(&account.id).unwrap();
        assert_eq!(p1.kind(), ProviderKind::Qiniu);

        // 模拟“钥匙串不再可用”：绕过 service 直接删条目
        KeychainCredentialStore::new().delete(&account.id).unwrap();

        // 第二次构建：命中缓存，仍成功（没碰钥匙串）
        let (_, p2) = services.build_provider(&account.id).unwrap();
        assert_eq!(p2.kind(), ProviderKind::Qiniu);

        // 切到另一个账号：缓存置换。旧账号此后必须重新读钥匙串——
        // 而它的条目已被删，构建应显式报 MissingSecret
        let account2 = services
            .add_qiniu_account("另一个", "ak-cache-2", "sk-cache-456")
            .unwrap();
        let (_, p3) = services.build_provider(&account2.id).unwrap();
        assert_eq!(p3.kind(), ProviderKind::Qiniu);
        let err = services.build_provider(&account.id).unwrap_err();
        assert!(
            matches!(
                err,
                AppServicesError::Account(AccountError::MissingSecret(_))
            ),
            "缓存置换后旧账号应回落到钥匙串并报 MissingSecret，实际 {err:?}"
        );

        services.lock_accounts().delete(&account2.id).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn update_and_delete_account_wrappers_evict_caches() {
        let (db, dir) = temp_db("accountwrapper");
        let services = AppServices::open_at(&db).unwrap();
        let account = services
            .add_qiniu_account("缓存账号", "ak-wrap", "sk-wrap")
            .unwrap();
        // 预热 Secret 缓存与地域缓存
        services.build_provider(&account.id).unwrap();
        services.remember_bucket_region(&account.id, "bucket", "ap-beijing");

        // 仅改名：缓存保留
        let renamed = services
            .update_account(
                &account.id,
                "改名后",
                ProviderKind::Qiniu,
                &account.access_key,
                None,
            )
            .unwrap();
        assert!(!renamed.credentials_changed);
        assert_eq!(
            services.bucket_region(&account.id, "bucket").as_deref(),
            Some("ap-beijing")
        );

        // 换凭据：Secret 缓存与地域缓存都清掉
        let changed = services
            .update_account(
                &account.id,
                "改名后",
                ProviderKind::Qiniu,
                "ak-wrap-new",
                Some("sk-wrap-new"),
            )
            .unwrap();
        assert!(changed.credentials_changed);
        assert_eq!(services.bucket_region(&account.id, "bucket"), None);

        // 缓存已清：删掉 Keychain 条目后构建必须回落到 Keychain 并报 MissingSecret
        KeychainCredentialStore::new().delete(&account.id).unwrap();
        let err = services.build_provider(&account.id).unwrap_err();
        assert!(
            matches!(
                err,
                AppServicesError::Account(AccountError::MissingSecret(_))
            ),
            "换凭据后必须清掉旧 Secret 缓存，实际 {err:?}"
        );

        services.delete_account(&account.id).unwrap();
        assert!(services.list_accounts().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn transfer_queue_replace_take_clear() {
        let (db, dir) = temp_db("xfer");
        let services = AppServices::open_at(&db).unwrap();
        let item = PersistedTransfer {
            kind: "download".into(),
            account_id: "acc".into(),
            bucket: "b".into(),
            object_key: "k.bin".into(),
            dest: "/tmp/k.bin".into(),
            display_name: "k.bin".into(),
            state: "paused".into(),
            region: None,
            enqueued_at_millis: 1,
            checkpoint: None,
        };
        services
            .replace_transfers(std::slice::from_ref(&item))
            .unwrap();
        let taken = services.take_transfers().unwrap();
        assert_eq!(taken, vec![item]);
        assert!(services.take_transfers().unwrap().is_empty());
        services
            .replace_transfers(&[PersistedTransfer {
                kind: "download".into(),
                account_id: "acc".into(),
                bucket: "b".into(),
                object_key: "k.bin".into(),
                dest: "/tmp/k.bin".into(),
                display_name: "k.bin".into(),
                state: "queued".into(),
                region: None,
                enqueued_at_millis: 1,
                checkpoint: None,
            }])
            .unwrap();
        services.clear_transfers().unwrap();
        assert!(services.take_transfers().unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    /// rename 快速失败路径：同名直接拒绝，不建 provider（不碰钥匙串/网络）。
    #[test]
    fn rename_rejects_same_key_without_side_effects() {
        let (db, dir) = temp_db("rename-same");
        let services = AppServices::open_at(&db).unwrap();
        let err = services
            .rename_object("no-such-account", "b", "a.txt", "a.txt")
            .unwrap_err();
        assert!(err.to_string().contains("新名称与原名称相同"), "实际 {err}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_validates_leaf_and_parent_before_provider_access() {
        let (db, dir) = temp_db("rename-directory");
        let services = AppServices::open_at(&db).unwrap();
        for invalid in ["a/", "a/ ", "a/.", "a/..", "a/sub/new", "b/file", "root"] {
            let err = services
                .rename_object("absent", "b", "a/file", invalid)
                .unwrap_err();
            assert!(err.to_string().contains("原目录"), "{invalid}: {err}");
        }
        drop(services);
        fs::remove_dir_all(dir).unwrap();
    }

    // 走真实 OSS 客户端和本机监听器，不访问云端。操作返回后才结束监听，
    // 让错误路径中多发的 PUT 或 DELETE 也会进入请求记录。
    fn exercise_oss_write(
        respond: impl Fn(&str, &[String], &mut dyn std::io::Read) -> (u16, &'static str)
        + Send
        + 'static,
        operation: impl FnOnce(&BuiltProvider) -> Result<(), AppServicesError>,
    ) -> (Result<(), AppServicesError>, Vec<String>) {
        use object_storage_aliyun::{AliyunCredential, AliyunProvider};
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let provider = BuiltProvider::Aliyun(std::sync::Arc::new(
            AliyunProvider::with_endpoint(
                AliyunCredential::new("test-ak", "test-sk").unwrap(),
                &format!("http://{addr}"),
            )
            .unwrap(),
        ));
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut input = BufReader::new(&socket);
                let mut lines = input.by_ref().lines();
                let Some(line) = lines.next() else {
                    break;
                };
                let request = line.unwrap();
                let headers: Vec<_> = lines
                    .map(Result::unwrap)
                    .take_while(|line| !line.is_empty())
                    .map(|line| line.to_ascii_lowercase())
                    .collect();
                let (status, body) = respond(&request, &headers, &mut input);
                requests.push(request);
                write!(
                    socket,
                    "HTTP/1.1 {status} MOCK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ).unwrap();
            }
            requests
        });
        let result = operation(&provider);
        drop(TcpStream::connect(addr).unwrap());
        (result, server.join().unwrap())
    }

    #[test]
    fn create_folder_rejects_invalid_names_before_loading_credentials() {
        let app = AppServices::open_at(":memory:").unwrap();
        for key in ["", "/", "file", "docs//", "docs/../", "docs/./sub/"] {
            assert!(matches!(
                app.create_folder("absent", "bucket", key),
                Err(AppServicesError::Provider(StorageError::InvalidInput(_)))
            ));
        }
    }

    #[test]
    fn create_folder_checks_the_entire_prefix_and_never_overwrites() {
        const LIST: &str =
            "GET /bucket?encoding-type=url&max-keys=1&prefix=docs%2Farchive%2F HTTP/1.1";
        const PUT: &str = "PUT /bucket/docs/archive/ HTTP/1.1";
        const EMPTY: &str = "<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>";
        const CHILD: &str = "<ListBucketResult><Contents><Key>docs/archive/sub/a</Key><Size>1</Size></Contents><IsTruncated>false</IsTruncated></ListBucketResult>";
        const MARKER: &str = "<ListBucketResult><Contents><Key>docs/archive/</Key><Size>0</Size></Contents><IsTruncated>false</IsTruncated></ListBucketResult>";
        const EXISTING: &str = "<ListBucketResult><Contents><Key>docs/archive/</Key><Size>12</Size></Contents><IsTruncated>false</IsTruncated></ListBucketResult>";
        const INCOMPLETE: &str = "<ListBucketResult><IsTruncated>true</IsTruncated><NextMarker>next</NextMarker></ListBucketResult>";
        let app = AppServices::open_at(":memory:").unwrap();
        for (listing, put_status, error) in [
            (CHILD, None, Some("目录已存在")),
            (MARKER, None, Some("目录已存在")),
            (EXISTING, None, Some("目录已存在")),
            (INCOMPLETE, None, Some("无法确认目录")),
            ("malformed", None, Some("响应解析失败")),
            (EMPTY, Some(409), Some("409")),
            (EMPTY, Some(200), None),
        ] {
            let (result, requests) = exercise_oss_write(
                move |request, headers, _| match request {
                    LIST => (200, listing),
                    PUT => {
                        assert!(headers.iter().any(|v| v == "x-oss-forbid-overwrite: true"));
                        assert!(headers.iter().any(|v| v == "content-length: 0"));
                        (put_status.expect("预检失败后禁止上传"), "")
                    }
                    _ => panic!("意外的 OSS 请求：{request}"),
                },
                |provider| {
                    app.create_folder_with_provider(provider, "bucket", "docs/archive/", || Ok(()))
                },
            );
            let expected = if put_status.is_some() {
                vec![LIST, PUT]
            } else {
                vec![LIST]
            };
            assert_eq!(requests, expected);
            if let Some(message) = error {
                let detail = result.unwrap_err().to_string();
                assert!(detail.contains(message), "{detail}");
            } else {
                result.unwrap();
            }
        }
    }

    #[test]
    fn create_folder_rechecks_account_after_listing_before_upload() {
        const LIST: &str = "GET /bucket?encoding-type=url&max-keys=1&prefix=docs%2F HTTP/1.1";
        let app = AppServices::open_at(":memory:").unwrap();
        let (result, requests) = exercise_oss_write(
            |request, _, _| {
                assert_eq!(request, LIST);
                (
                    200,
                    "<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>",
                )
            },
            |provider| {
                app.create_folder_with_provider(provider, "bucket", "docs/", || {
                    Err(AppServicesError::Rename("账号身份已变更".into()))
                })
            },
        );
        assert_eq!(requests, [LIST]);
        assert!(result.unwrap_err().to_string().contains("账号身份已变更"));
    }

    /// 腾讯云地域会话缓存：列表阶段记下的地域要在**后续每次新建的 provider
    /// 实例**里可用（否则每次下载/上传都要再查 service 端点），且不跨账号串号。
    #[test]
    fn tencent_bucket_regions_survive_provider_rebuild() {
        let (db, dir) = temp_db("regions");
        let services = AppServices::open_at(&db).unwrap();
        let account = services
            .add_tencent_account("cos", "AKID-region", "sk-region")
            .unwrap();
        let bucket = "b1-1250000000";

        // 模拟 list_buckets / list_objects 的写入点
        services.remember_bucket_region(&account.id, bucket, "ap-beijing");

        let (_, provider) = services.build_provider(&account.id).unwrap();
        match &provider {
            crate::provider::BuiltProvider::Tencent(p) => {
                assert_eq!(p.region_of(bucket).as_deref(), Some("ap-beijing"));
            }
            other => panic!("应构建 Tencent provider，实际 {:?}", other.kind()),
        }

        // 另一个账号的地域缓存不得串号
        let account2 = services
            .add_tencent_account("cos-2", "AKID-region-2", "sk-region-2")
            .unwrap();
        let (_, provider2) = services.build_provider(&account2.id).unwrap();
        if let crate::provider::BuiltProvider::Tencent(p) = &provider2 {
            assert_eq!(p.region_of(bucket), None, "地域缓存跨账号串号");
        }

        services.lock_accounts().delete(&account.id).unwrap();
        services.lock_accounts().delete(&account2.id).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
