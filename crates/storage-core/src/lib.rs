//! Provider abstraction：对象存储 Provider trait 与公共错误类型
//!
//! 七牛 Kodo、阿里云 OSS 和腾讯云 COS 通过同一接口处理对象操作和错误。
//! - `StorageProvider` trait（async，按服务商枚举分发，不需要 dyn）
//! - `StorageError` 统一错误
//!
//! trait 方法返回 `impl Future + Send`：调用方可以把 Future 交给 tokio 或
//! gpui 后台执行器 spawn（这正是 clippy `async_fn_in_trait` 警告的真实关切；
//! 不用裸 `async fn` 是为了让 Send 义务显式化，避免将来破坏 API）。

use object_storage_domain::{Bucket, ListObjectsRequest, ObjectPage, ProviderKind};
use thiserror::Error;

use std::future::Future;
use std::sync::Arc;

/// 字节进度回调：`(已完成, 总大小)`。总大小在上传时已知；下载可能没有 Content-Length。
/// 调用方（传输引擎）负责节流通知 UI，本层每块都可回调。
pub type ByteProgress = Arc<dyn Fn(u64, Option<u64>) + Send + Sync>;

mod bandwidth;
pub use bandwidth::Bandwidth;
mod download;
mod upload;
pub use download::{
    DownloadIdentity, DownloadPlan, StagedDownload, download_name_key, numbered_path,
};
pub use upload::{UploadBody, UploadCommit, UploadIdentity};

/// 含独立 `.` / `..` 路径段的 key 无法被 HTTP 客户端按字面寻址：URL 点段归一化会把
/// `a/../b` 改写成 `/b`，请求（以及签名）打到别的对象上。联网前拒绝，三家共用。
pub fn dot_segment_error(key: &str) -> Option<String> {
    key.split('/')
        .any(|segment| segment == "." || segment == "..")
        .then(|| {
            format!(
                "对象 key `{key}` 含独立的 `.` / `..` 路径段。HTTP 客户端无法按字面寻址这类对象\
                 （URL 点段归一化会改变请求路径），本应用拒绝操作以免误伤其它对象；\
                 如需处理请在云厂商控制台操作"
            )
        })
}

/// 存储层统一错误
///
/// Provider 实现负责把自己的传输层错误（reqwest 等）映射到这里的语义分类，
/// 上层 UI/Transfer 只依赖本枚举。
#[derive(Debug, Error)]
pub enum StorageError {
    #[error("网络错误: {0}")]
    Network(String),

    #[error("认证失败（AccessKey/SecretKey 错误或无权限）: {0}")]
    Auth(String),

    #[error("请求被限流: {0}")]
    RateLimited(String),

    #[error("API 错误 (HTTP {status}): {message}")]
    Api { status: u16, message: String },

    #[error("响应解析失败: {0}")]
    InvalidResponse(String),

    #[error("无效输入: {0}")]
    InvalidInput(String),

    /// 本地文件系统 IO 错误（下载落盘/上传读盘；非远端 API 错误）
    #[error("本地 IO 错误: {0}")]
    Io(String),
}

/// 对象存储 Provider 统一接口
///
/// 实现要求：
/// - 可跨线程共享（`Send + Sync`），内部不可变，用 `reqwest::Client` 复用连接
/// - 所有 IO 走 async；分页由调用方通过 `ObjectPage::next_marker` 驱动
pub trait StorageProvider: Send + Sync {
    /// 服务商类型
    fn kind(&self) -> ProviderKind;

    /// 列举账号下所有 Bucket
    fn list_buckets(&self) -> impl Future<Output = Result<Vec<Bucket>, StorageError>> + Send;

    /// 列举 Bucket 内对象（单页）
    ///
    /// 翻页：把返回页的 `next_marker` 填进下一次请求的 `marker`，
    /// 直到 `has_more()` 为 false。
    fn list_objects(
        &self,
        request: ListObjectsRequest,
    ) -> impl Future<Output = Result<ObjectPage, StorageError>> + Send;

    /// 流式下载对象到本地文件，返回写入的字节数。
    ///
    /// 大对象必须分块写盘，禁止整个读入内存。
    /// 预览和云上搬运使用独占的临时路径，遇已有文件报错，禁止读到旧内容。
    fn download_object_to_file(
        &self,
        bucket: &str,
        key: &str,
        dest: &std::path::Path,
        progress: Option<ByteProgress>,
    ) -> impl Future<Output = Result<u64, StorageError>> + Send {
        async move {
            let parent = dest
                .parent()
                .ok_or_else(|| StorageError::InvalidInput("下载目标缺少目录".into()))?;
            let name = dest
                .file_name()
                .ok_or_else(|| StorageError::InvalidInput("下载目标缺少文件名".into()))?;
            let absolute = std::fs::canonicalize(parent)
                .map_err(|e| StorageError::Io(format!("下载目录不可用：{e}")))?
                .join(name);
            self.stage_download(bucket, key, &absolute, &DownloadPlan::default(), progress)
                .await?
                .commit_exact()
        }
    }

    /// 用户下载只完成暂存，交由传输引擎核对尝试代号后同步提交。
    fn stage_download(
        &self,
        bucket: &str,
        key: &str,
        dest: &std::path::Path,
        plan: &DownloadPlan,
        progress: Option<ByteProgress>,
    ) -> impl Future<Output = Result<StagedDownload, StorageError>> + Send;

    /// 流式上传本地文件到对象，返回上传的字节数。
    ///
    /// 内存红线：分块读盘，**绝不把整个文件读进 `Vec<u8>`**。
    fn upload_object_from_file(
        &self,
        bucket: &str,
        key: &str,
        source: &std::path::Path,
        progress: Option<ByteProgress>,
    ) -> impl Future<Output = Result<u64, StorageError>> + Send {
        async move {
            if bucket.is_empty() || key.is_empty() {
                return Err(StorageError::InvalidInput("空间或对象名称为空".into()));
            }
            let file = tokio::fs::File::open(source)
                .await
                .map_err(|e| StorageError::Io(format!("打开上传源失败：{e}")))?;
            self.upload_open_file(bucket, key, file, false, progress, Arc::new(|_| Ok(())))
                .await
        }
    }

    /// 普通上传、改名和云端搬运使用 create_only，只有明确确认的覆盖才允许替换。
    fn upload_open_file(
        &self,
        bucket: &str,
        key: &str,
        file: tokio::fs::File,
        create_only: bool,
        progress: Option<ByteProgress>,
        commit: UploadCommit,
    ) -> impl Future<Output = Result<u64, StorageError>> + Send;

    /// 删除远端对象。成功即对象已不存在；对象本就不存在时由实现方报错（不静默）。
    fn delete_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// 生成带签名的 GET URL（私有空间必须签名；公有空间同样签名，行为与官方 SDK 一致）。
    /// `ttl_secs` 是链接有效期。返回值含 token，调用方不得写入日志。
    fn signed_get_url(
        &self,
        bucket: &str,
        key: &str,
        ttl_secs: u64,
    ) -> impl Future<Output = Result<String, StorageError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_error_displays_chinese() {
        let e = StorageError::Api {
            status: 631,
            message: "no such bucket".into(),
        };
        assert_eq!(e.to_string(), "API 错误 (HTTP 631): no such bucket");
    }
}

#[cfg(test)]
mod guard_tests {

    #[test]
    fn dot_segments_are_rejected_only_as_whole_segments() {
        assert!(super::dot_segment_error("a/../b").is_some());
        assert!(super::dot_segment_error("./x").is_some());
        assert!(super::dot_segment_error("a/b/..").is_some());
        assert!(super::dot_segment_error("a/..b/c.d/.hidden").is_none());
    }
}

/// 单次读写停滞超时（不是总时长）：半开连接/服务器不读不写超过该时长即失败。
pub const IO_STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// 上传等长请求的进展时间戳：请求体每产出一块就 `touch`，看门狗只检查
/// 「距上次进展多久」，不会把持续数小时的大文件上传误判为超时。
#[derive(Debug, Clone)]
pub struct StallTracker {
    last: std::sync::Arc<std::sync::Mutex<Option<tokio::time::Instant>>>,
}

struct QuotaWait<'a>(&'a StallTracker);

impl Drop for QuotaWait<'_> {
    fn drop(&mut self) {
        self.0.touch();
    }
}

impl Default for StallTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl StallTracker {
    pub fn new() -> Self {
        Self {
            last: std::sync::Arc::new(std::sync::Mutex::new(Some(tokio::time::Instant::now()))),
        }
    }

    pub fn touch(&self) {
        let mut last = self
            .last
            .lock()
            .expect("StallTracker 锁毒化：持锁线程曾 panic");
        *last = Some(tokio::time::Instant::now());
    }

    fn pause_for_quota(&self) -> QuotaWait<'_> {
        *self.last.lock().expect("停滞检测锁中毒") = None;
        QuotaWait(self)
    }

    pub fn stalled_for(&self, timeout: std::time::Duration) -> bool {
        self.last
            .lock()
            .expect("StallTracker 锁毒化：持锁线程曾 panic")
            .is_some_and(|t| t.elapsed() >= timeout)
    }
}

/// 等待一个请求 future；同时按 `timeout` 检查 `StallTracker` 是否有进展。
/// 停滞超时即 drop 请求 future（断开连接）并返回 `StorageError::Network`。
pub async fn with_stall_timeout<F, T>(
    future: F,
    tracker: &StallTracker,
    timeout: std::time::Duration,
) -> Result<T, StorageError>
where
    F: std::future::Future<Output = Result<T, StorageError>>,
{
    tokio::pin!(future);
    let tick = (timeout / 4).clamp(
        std::time::Duration::from_millis(10),
        std::time::Duration::from_secs(1),
    );
    let mut ticker = tokio::time::interval(tick);
    ticker.tick().await;
    loop {
        tokio::select! {
            result = &mut future => return result,
            _ = ticker.tick() => {
                if tracker.stalled_for(timeout) {
                    return Err(StorageError::Network(format!(
                        "连接停滞超过 {} 秒未有进展，已中止请求",
                        timeout.as_secs()
                    )));
                }
            }
        }
    }
}

#[cfg(test)]
mod stall_tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn quota_wait_is_not_network_stall_and_releasing_it_starts_the_clock() {
        let tracker = StallTracker::new();
        let wait = tracker.pause_for_quota();
        let delay = std::time::Duration::from_secs(65);
        let result = with_stall_timeout(
            async {
                tokio::time::sleep(delay).await;
                drop(wait);
                Ok(())
            },
            &tracker,
            IO_STALL_TIMEOUT,
        )
        .await;
        assert!(result.is_ok());
        let before = tokio::time::Instant::now();
        let timeout = with_stall_timeout(
            std::future::pending::<Result<(), StorageError>>(),
            &tracker,
            IO_STALL_TIMEOUT,
        )
        .await;
        assert!(matches!(timeout, Err(StorageError::Network(_))));
        assert!(
            before.elapsed() >= IO_STALL_TIMEOUT
                && before.elapsed() <= IO_STALL_TIMEOUT + std::time::Duration::from_secs(1)
        );
    }

    #[test]
    fn stalled_future_times_out_and_active_tracker_resets() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(async {
            let tracker = StallTracker::new();
            with_stall_timeout(
                std::future::pending::<Result<(), StorageError>>(),
                &tracker,
                std::time::Duration::from_millis(40),
            )
            .await
        });
        assert!(matches!(result, Err(StorageError::Network(_))));
        let tracker = StallTracker::new();
        tracker.touch();
        assert!(!tracker.stalled_for(std::time::Duration::from_secs(60)));
    }
}
