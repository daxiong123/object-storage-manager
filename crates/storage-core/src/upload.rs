//! 三家 Provider 共用同一个只读句柄，最后一块提交之前验证源身份并向调用者申请提交。
//! 任何失败必须通过结果传回，不能让 reqwest 将源文件错误统一折叠成可重试的网络错误。
use super::{ByteProgress, IO_STALL_TIMEOUT, StallTracker, StorageError, with_stall_timeout};
use bytes::Bytes;
use std::{
    fs::Metadata,
    io,
    num::NonZeroU32,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex},
};
use tokio::{fs::File, io::AsyncReadExt};

/// 保留旧队列中的身份字段。只有从同一打开句柄取得的内容代数才能替代 ctime 判据。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<NonZeroU32>,
    // 新建云端目录时上传的是已 unlink 的空文件句柄，必须区分打开前匿名和中途丢失路径。
    #[serde(skip)]
    unlinked: bool,
}

impl From<&Metadata> for UploadIdentity {
    fn from(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            generation: None,
            unlinked: meta.nlink() == 0,
        }
    }
}

impl UploadIdentity {
    pub fn len(&self) -> u64 {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    pub async fn read(file: &File) -> io::Result<Self> {
        // 用两次读取包住 stat，不能把旧的 ctime 和写入后的内容代数拼成基线。
        let generation = content_generation(file)?;
        let meta = file.metadata().await?;
        if !meta.is_file() {
            return Err(io::Error::other("上传源不是普通文件，请核对后重新提交"));
        }
        if generation != content_generation(file)? {
            return Err(io::Error::other("核对期间源文件内容版本变化，请重新提交"));
        }
        let mut result = Self::from(&meta);
        result.generation = generation;
        Ok(result)
    }

    fn verify_identity(&self, now: &Self) -> Result<(), &'static str> {
        if (self.device, self.inode, self.unlinked) != (now.device, now.inode, now.unlinked) {
            Err("文件身份变化")
        } else if self.size != now.size {
            Err("文件大小变化")
        } else if self.modified != now.modified {
            Err("文件修改时间变化")
        } else {
            Ok(())
        }
    }

    /// 排队或恢复时的路径预检不提供内容代数；其后必须核对已打开的句柄。
    pub fn preflight(&self, now: &Metadata) -> Result<(), &'static str> {
        let current = Self::from(now);
        self.verify_identity(&current)?;
        if self.generation.is_none() && self.changed != current.changed {
            return Err("文件状态时间变化，无法确认内容一致");
        }
        Ok(())
    }

    pub fn verify_handle(&self, now: &Self) -> Result<(), &'static str> {
        self.verify_identity(now)?;
        match self.generation {
            Some(old) if Some(old) != now.generation => Err("文件内容版本变化或已不可用"),
            None if self.changed != now.changed => Err("文件状态时间变化，无法确认内容一致"),
            _ => Ok(()),
        }
    }

    /// 同名替换始终拒绝。末次句柄快照后属性发生变化时，核对当前路径的内容版本。
    /// 另开的只读句柄只用于验证，上传数据始终来自原句柄。
    pub fn verify_path(&self, path: &std::path::Path) -> io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let now = std::fs::symlink_metadata(path)?;
        if !now.is_file() {
            return Err(io::Error::other("源路径已不是普通文件"));
        }
        self.preflight(&now).map_err(io::Error::other)?;
        if self.changed == (now.ctime(), now.ctime_nsec()) {
            return Ok(());
        }
        // preflight 已拒绝无法取得内容版本且 ctime 变化的旧记录。
        let handle = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)?;
        let mut current = Self::from(&handle.metadata()?);
        current.generation = content_generation(&handle)?;
        self.verify_handle(&current).map_err(io::Error::other)
    }
}

// 只请求返回位图与一个 u32，二者均按 4 字节对齐，无变长区。
fn content_generation(file: &impl std::os::fd::AsRawFd) -> io::Result<Option<NonZeroU32>> {
    let mut list = libc::attrlist {
        bitmapcount: libc::ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: libc::ATTR_CMN_RETURNED_ATTRS | libc::ATTR_CMN_GEN_COUNT,
        volattr: 0,
        dirattr: 0,
        fileattr: 0,
        forkattr: 0,
    };
    const WORDS: usize = 1 + size_of::<libc::attribute_set_t>() / size_of::<u32>() + 1;
    let mut reply = [0u32; WORDS];
    // SAFETY: 借用的句柄、请求和定长响应缓冲在同步系统调用返回前均有效。
    let ret = unsafe {
        libc::fgetattrlist(
            file.as_raw_fd(),
            (&raw mut list).cast(),
            reply.as_mut_ptr().cast(),
            size_of_val(&reply),
            libc::FSOPT_ATTR_CMN_EXTENDED,
        )
    };
    if ret != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ENOTSUP) {
            // 不支持扩展属性查询的卷仍执行严格的 ctime 检查。
            return Ok(None);
        }
        return Err(error);
    }
    let length = reply[0] as usize;
    if length == size_of_val(&reply) && reply[1] & libc::ATTR_CMN_GEN_COUNT != 0 {
        // APFS 在共享可写映射存续时返回 0，未同步的改写连 mtime、ctime 也可能尚未改变。
        let generation = NonZeroU32::new(reply[WORDS - 1]).ok_or_else(|| {
            io::Error::other("源文件内容版本暂不可用，请关闭可能正在写入该文件的程序后重新提交")
        })?;
        Ok(Some(generation))
    } else if length == size_of_val(&reply) - size_of::<u32>()
        && reply[1] & libc::ATTR_CMN_GEN_COUNT == 0
    {
        Ok(None)
    } else {
        Err(io::Error::other("无法解析上传源的内容版本"))
    }
}

pub type UploadCommit = Arc<dyn Fn(&UploadIdentity) -> Result<(), String> + Send + Sync>;

#[derive(Default)]
struct Outcome {
    committed: bool,
    error: Option<String>,
}

// 与本机预读量分离。请求体每次交付上限决定进度、停滞检测和提交检查的粒度。
const UPLOAD_FRAME_SIZE: usize = 64 * 1024;

pub struct UploadBody {
    file: File,
    before: UploadIdentity,
    progress: Option<ByteProgress>,
    commit: UploadCommit,
    done: u64,
    read_size: usize,
    pending: Bytes,
    traffic: Option<super::bandwidth::Traffic>,
    tracker: StallTracker,
    outcome: Arc<Mutex<Outcome>>,
}

impl UploadBody {
    pub async fn new(
        file: File,
        progress: Option<ByteProgress>,
        commit: UploadCommit,
    ) -> Result<Self, StorageError> {
        let before = UploadIdentity::read(&file)
            .await
            .map_err(|e| StorageError::Io(format!("读取上传源失败：{e}")))?;
        Ok(Self {
            file,
            before,
            progress,
            commit,
            done: 0,
            read_size: UPLOAD_FRAME_SIZE,
            pending: Bytes::new(),
            traffic: super::bandwidth::Traffic::current(),
            tracker: StallTracker::new(),
            outcome: Default::default(),
        })
    }

    /// 大文件按 256 KiB 预读，仍按原大小向 HTTP 层交付，避免拖慢弱网下的进度反馈。
    pub fn with_read_ahead(mut self) -> Self {
        if self.size() >= 1024 * 1024 {
            self.read_size = 256 * 1024;
        }
        self
    }

    pub fn size(&self) -> u64 {
        self.before.len()
    }

    async fn finish(&self) -> io::Result<()> {
        let after = UploadIdentity::read(&self.file).await?;
        self.before
            .verify_handle(&after)
            .inspect_err(|reason| {
                eprintln!("[upload] event=source_rejected phase=last_chunk reason={reason}")
            })
            .map_err(|reason| io::Error::other(format!("上传期间{reason}，请核对后重新提交")))?;
        (self.commit)(&after).map_err(io::Error::other)?;
        self.outcome.lock().expect("上传提交状态锁中毒").committed = true;
        Ok(())
    }

    async fn chunk(&mut self) -> io::Result<Option<Bytes>> {
        let remaining = self.size() - self.done;
        if remaining == 0 {
            return Ok(None);
        }
        if self.pending.is_empty() {
            let mut bytes = vec![0; remaining.min(self.read_size as u64) as usize];
            self.file.read_exact(&mut bytes).await.map_err(|err| {
                io::Error::other(format!("上传源读取失败，文件可能被截断：{err}"))
            })?;
            self.pending = bytes.into();
        }
        let mut amount = self.pending.len().min(UPLOAD_FRAME_SIZE);
        if let Some(traffic) = &mut self.traffic {
            let _wait = self.tracker.pause_for_quota();
            amount = traffic.acquire(amount).await?;
        }
        let bytes = self.pending.split_to(amount);
        self.done += bytes.len() as u64;
        if self.done == self.size() {
            self.finish().await?
        }
        self.tracker.touch();
        if let Some(cb) = &self.progress {
            cb(self.done, Some(self.size()))
        }
        Ok(Some(bytes))
    }

    pub async fn send(
        self,
        build: impl FnOnce(reqwest::Body) -> Result<reqwest::RequestBuilder, StorageError>,
    ) -> Result<reqwest::Response, StorageError> {
        if let Some(cb) = &self.progress {
            cb(0, Some(self.size()))
        }
        // HTTP 库可能完全不轮询长度为零的流；发送请求之前就必须进入提交阶段。
        if self.size() == 0 {
            self.finish()
                .await
                .map_err(|e| StorageError::Io(e.to_string()))?
        }
        self.tracker.touch();
        let tracker = self.tracker.clone();
        let outcome = self.outcome.clone();
        let stream = futures_util::stream::try_unfold(self, |mut state| async move {
            match state.chunk().await {
                Ok(chunk) => Ok(chunk.map(|bytes| (bytes, state))),
                Err(err) => {
                    state.outcome.lock().expect("上传提交状态锁中毒").error = Some(err.to_string());
                    Err(err)
                }
            }
        });
        let request = build(reqwest::Body::wrap_stream(stream))?;
        let response = with_stall_timeout(
            async move {
                request.send().await.map_err(|e| {
                    StorageError::Network(format!("上传请求失败：{}", e.without_url()))
                })
            },
            &tracker,
            IO_STALL_TIMEOUT,
        )
        .await;
        let state = outcome.lock().expect("上传提交状态锁中毒");
        if let Some(reason) = &state.error {
            return Err(StorageError::Io(reason.clone()));
        }
        let response = response?;
        if response.status().is_success() && !state.committed {
            return Err(StorageError::InvalidResponse(
                "服务商提前返回成功，上传源尚未完整发送".into(),
            ));
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::{Read, Write},
        path::PathBuf,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct Source(PathBuf);
    impl Source {
        fn new(size: usize) -> Self {
            let path =
                std::env::temp_dir().join(format!("stratum-source-{}", uuid::Uuid::new_v4()));
            fs::write(&path, vec![0x3a; size]).unwrap();
            Self(path)
        }
        async fn upload(&self, commit: UploadCommit) -> UploadBody {
            UploadBody::new(File::open(&self.0).await.unwrap(), None, commit)
                .await
                .unwrap()
        }
    }
    impl Drop for Source {
        fn drop(&mut self) {
            fs::remove_file(&self.0).unwrap()
        }
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn set_test_attribute(path: &std::path::Path) {
        use std::os::fd::AsRawFd;
        let file = fs::File::open(path).unwrap();
        // SAFETY: 文件和属性名在调用期间有效，值只读一个字节。
        let rc = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"com.stratum.test".as_ptr(),
                b"x".as_ptr().cast(),
                1,
                0,
                0,
            )
        };
        assert_eq!(rc, 0, "{}", io::Error::last_os_error());
    }

    #[test]
    fn read_ahead_preserves_frame_size_progress_and_last_chunk_guard() {
        runtime().block_on(async {
            // 最后一次读操作取回 65 KiB，最后 1 KiB 交付前仍可取消。
            let size = 1024 * 1024 + 65 * 1024;
            let src = Source::new(size);
            let progress = Arc::new(AtomicUsize::new(0));
            let value = progress.clone();
            let mut body = src.upload(Arc::new(|_| Ok(()))).await.with_read_ahead();
            body.progress = Some(Arc::new(move |done, total| {
                assert_eq!(total, Some(size as u64));
                value.store(done as usize, Ordering::SeqCst);
            }));
            for n in 1..=17 {
                assert_eq!(body.chunk().await.unwrap().unwrap().len(), 64 * 1024);
                if n == 1 {
                    assert_eq!(body.pending.len(), 192 * 1024);
                }
                assert_eq!(progress.load(Ordering::SeqCst), n * 64 * 1024);
                assert!(!body.outcome.lock().unwrap().committed);
            }
            assert_eq!(body.pending.len(), 1024);
            assert_eq!(body.chunk().await.unwrap().unwrap().len(), 1024);
            assert_eq!(progress.load(Ordering::SeqCst), size);
            assert!(body.outcome.lock().unwrap().committed);
            assert!(body.chunk().await.unwrap().is_none());
        });
    }

    #[test]
    fn read_ahead_rechecks_an_already_buffered_tail_before_commit() {
        runtime().block_on(async {
            let src = Source::new(2 * 1024 * 1024);
            let mut body = src
                .upload(Arc::new(|_| panic!("不能提交变化的文件")))
                .await
                .with_read_ahead();
            while body.size() - body.done > 64 * 1024 {
                body.chunk().await.unwrap().unwrap();
            }
            assert_eq!(body.pending.len(), 64 * 1024);
            fs::OpenOptions::new()
                .append(true)
                .open(&src.0)
                .unwrap()
                .write_all(b"!")
                .unwrap();
            assert!(
                body.chunk()
                    .await
                    .unwrap_err()
                    .to_string()
                    .contains("文件大小变化")
            );
            assert!(!body.outcome.lock().unwrap().committed);
        });
    }

    #[test]
    fn upload_never_downgrades_a_bound_content_generation() {
        let src = Source::new(8);
        let meta = src.0.metadata().unwrap();
        let legacy = UploadIdentity::from(&meta);
        let mut bound = legacy.clone();
        bound.generation = NonZeroU32::new(7);
        assert!(legacy.verify_handle(&bound).is_ok());
        assert!(bound.verify_handle(&legacy).is_err());
        bound.changed.0 += 1;
        assert!(legacy.verify_handle(&bound).is_err());
        bound.generation = None;
        assert!(legacy.verify_handle(&bound).is_err());
    }

    #[test]
    fn upload_rejects_ambiguous_generation_of_a_shared_writable_mapping_on_apfs() {
        use std::os::fd::AsRawFd;
        let src = Source::new(8);
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&src.0)
            .unwrap();
        let file = File::from_std(file);
        assert!(content_generation(&file).unwrap().is_some());
        // SAFETY: 映射仅在本测试持有的临时文件范围内，未解引用，随后按原长度释放。
        let mapping = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                8,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        assert_ne!(mapping, libc::MAP_FAILED, "{}", io::Error::last_os_error());
        let result = content_generation(&file);
        // SAFETY: 这是刚刚创建且尚未释放的映射。
        assert_eq!(unsafe { libc::munmap(mapping, 8) }, 0);
        assert!(result.unwrap_err().to_string().contains("内容版本暂不可用"));
    }

    #[test]
    fn final_path_check_allows_attributes_but_rejects_content_and_replacement() {
        runtime().block_on(async {
            use std::os::unix::fs::FileExt;
            let src = Source::new(16);
            let file = File::open(&src.0).await.unwrap();
            let identity = UploadIdentity::read(&file).await.unwrap();
            let strict = UploadIdentity::from(&src.0.metadata().unwrap());
            set_test_attribute(&src.0);
            assert!(strict.verify_path(&src.0).is_err());
            identity.verify_path(&src.0).unwrap();
            let writer = fs::OpenOptions::new().write(true).open(&src.0).unwrap();
            let time = writer.metadata().unwrap().modified().unwrap();
            writer.write_all_at(b"diff", 0).unwrap();
            writer.set_modified(time).unwrap();
            assert!(identity.verify_path(&src.0).is_err());
            let identity = UploadIdentity::read(&file).await.unwrap();
            let replacement = src.0.with_extension("replacement");
            fs::write(&replacement, [0u8; 16]).unwrap();
            fs::rename(&replacement, &src.0).unwrap();
            assert!(identity.verify_path(&src.0).is_err());
        });
    }

    #[test]
    fn upload_allows_attribute_only_change_on_apfs() {
        runtime().block_on(async {
            let src = Source::new(64 * 1024 + 4);
            let mut body = src.upload(Arc::new(|_| Ok(()))).await;
            let first = body.chunk().await.unwrap().unwrap();
            let before = src.0.metadata().unwrap();
            set_test_attribute(&src.0);
            let after = src.0.metadata().unwrap();
            assert_ne!(
                (before.ctime(), before.ctime_nsec()),
                (after.ctime(), after.ctime_nsec())
            );
            assert_eq!(before.modified().unwrap(), after.modified().unwrap());
            let tail = body.chunk().await.unwrap().unwrap();
            assert_eq!([first, tail].concat(), fs::read(&src.0).unwrap());
        });
    }

    #[test]
    fn upload_rejects_same_size_rewrite_with_restored_mtime() {
        runtime().block_on(async {
            use std::os::unix::fs::FileExt;
            let src = Source::new(64 * 1024 + 4);
            let mut body = src
                .upload(Arc::new(|_| panic!("不应提交被覆盖的文件")))
                .await;
            body.chunk().await.unwrap().unwrap();
            let file = fs::OpenOptions::new().write(true).open(&src.0).unwrap();
            let time = file.metadata().unwrap().modified().unwrap();
            file.write_all_at(b"new!", 0).unwrap();
            file.set_modified(time).unwrap();
            assert_eq!(time, file.metadata().unwrap().modified().unwrap());
            assert!(body.chunk().await.is_err());
        });
    }

    #[test]
    fn upload_rechecks_source_before_releasing_last_chunk() {
        runtime().block_on(async {
            for change in ["append", "truncate", "replace", "rewrite"] {
                let src = Source::new(64 * 1024 + 4);
                let mut body = src
                    .upload(Arc::new(|_| panic!("变更的文件不得进入提交阶段")))
                    .await;
                assert_eq!(body.chunk().await.unwrap().unwrap().len(), 64 * 1024);
                match change {
                    "append" => fs::OpenOptions::new()
                        .append(true)
                        .open(&src.0)
                        .unwrap()
                        .write_all(b"extra")
                        .unwrap(),
                    "truncate" => fs::write(&src.0, b"short").unwrap(),
                    "replace" => {
                        let temp = src.0.with_extension("new");
                        fs::write(&temp, vec![0x44; 64 * 1024 + 4]).unwrap();
                        fs::rename(temp, &src.0).unwrap();
                    }
                    "rewrite" => fs::write(&src.0, vec![0x42; 64 * 1024 + 4]).unwrap(),
                    _ => unreachable!(),
                }
                assert!(body.chunk().await.is_err(), "{change}");
            }
        });
    }

    #[test]
    fn upload_commit_gate_precedes_last_bytes_and_prevents_cancelled_send() {
        runtime().block_on(async {
            let src = Source::new(64 * 1024 + 1);
            let calls = Arc::new(AtomicUsize::new(0));
            let seen = calls.clone();
            let mut body = src
                .upload(Arc::new(move |_| {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Err("任务已取消".into())
                }))
                .await;
            assert_eq!(body.chunk().await.unwrap().unwrap().len(), 64 * 1024);
            assert_eq!(calls.load(Ordering::SeqCst), 0);
            assert_eq!(body.chunk().await.unwrap_err().to_string(), "任务已取消");
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        });
    }

    #[test]
    fn zero_byte_upload_locks_commit_once_before_sending_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            assert!(stream.read(&mut request).unwrap() > 0);
            assert_eq!(seen.load(Ordering::SeqCst), 1);
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        runtime().block_on(async {
            let src = Source::new(0);
            let committed = calls.clone();
            let upload = src
                .upload(Arc::new(move |_| {
                    committed.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }))
                .await;
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let result = upload
                .send(|body| {
                    Ok(client
                        .put(format!("http://{address}"))
                        .header("Content-Length", 0)
                        .body(body))
                })
                .await
                .unwrap();
            assert!(result.status().is_success());
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let cancelled = src.upload(Arc::new(|_| Err("任务已取消".into()))).await;
            let result = cancelled.send(|_| panic!("不得发起零字节请求")).await;
            assert!(matches!(result,Err(StorageError::Io(ref message)) if message=="任务已取消"));
        });
        server.join().unwrap();
    }
}
