//! 三家 Provider 共用同一个只读句柄，最后一块提交之前验证源身份并向调用者申请提交。
//! 任何失败必须通过结果传回，不能让 reqwest 将源文件错误统一折叠成可重试的网络错误。
use super::{ByteProgress, IO_STALL_TIMEOUT, StallTracker, StorageError, with_stall_timeout};
use std::{
    fs::Metadata,
    io,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex},
};
use tokio::{fs::File, io::AsyncReadExt};

pub type UploadCommit = Arc<dyn Fn(&Metadata) -> Result<(), String> + Send + Sync>;

#[derive(Default)]
struct Outcome {
    committed: bool,
    error: Option<String>,
}

pub struct UploadBody {
    file: File,
    before: Metadata,
    progress: Option<ByteProgress>,
    commit: UploadCommit,
    done: u64,
    tracker: StallTracker,
    outcome: Arc<Mutex<Outcome>>,
}

impl UploadBody {
    pub async fn new(
        file: File,
        progress: Option<ByteProgress>,
        commit: UploadCommit,
    ) -> Result<Self, StorageError> {
        let before = file
            .metadata()
            .await
            .map_err(|e| StorageError::Io(format!("读取上传源失败：{e}")))?;
        if !before.is_file() {
            return Err(StorageError::InvalidInput("上传源必须为普通文件".into()));
        }
        Ok(Self {
            file,
            before,
            progress,
            commit,
            done: 0,
            tracker: StallTracker::new(),
            outcome: Default::default(),
        })
    }

    pub fn size(&self) -> u64 {
        self.before.len()
    }

    async fn finish(&self) -> io::Result<()> {
        let after = self.file.metadata().await?;
        let identity = |m: &Metadata| {
            (
                m.dev(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
            )
        };
        if identity(&after) != identity(&self.before) {
            return Err(io::Error::other("上传期间源文件发生变化，请核对后重新提交"));
        }
        (self.commit)(&after).map_err(io::Error::other)?;
        self.outcome.lock().expect("上传提交状态锁中毒").committed = true;
        Ok(())
    }

    async fn chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        let remaining = self.size() - self.done;
        if remaining == 0 {
            return Ok(None);
        }
        let mut bytes = vec![0; remaining.min(64 * 1024) as usize];
        self.file
            .read_exact(&mut bytes)
            .await
            .map_err(|err| io::Error::other(format!("上传源读取失败，文件可能被截断：{err}")))?;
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
