//! 使用独立的本地 HTTP 连接、临时文件与真实时钟复验方向总额和公平性。
use object_storage_core::{Bandwidth, ByteProgress, DownloadPlan, StagedDownload, UploadBody};
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct Sandbox(PathBuf);

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("删除验收文件");
    }
}

const MIB: u64 = 1024 * 1024;

async fn transfer(dir: PathBuf, counter: Arc<AtomicU64>, upload: bool) {
    let socket = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", socket.local_addr().unwrap());
    let size = if upload { 24 * MIB } else { 48 * MIB };
    let server = tokio::task::spawn_blocking(move || {
        let (mut stream, _) = socket.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
        }
        if upload {
            assert_eq!(
                io::copy(&mut reader.take(size), &mut io::sink()).unwrap(),
                size
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        } else {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            assert_eq!(
                io::copy(&mut io::repeat(0x5a).take(size), &mut stream).unwrap(),
                size
            );
        }
    });
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(75))
        .build()
        .unwrap();
    let path = dir.join(uuid::Uuid::new_v4().to_string());
    let cb: ByteProgress = Arc::new(move |done, total| {
        assert_eq!(total, Some(size));
        counter.store(done, Ordering::Release);
    });
    if upload {
        fs::File::create(&path).unwrap().set_len(size).unwrap();
        let body = UploadBody::new(
            tokio::fs::File::open(path).await.unwrap(),
            Some(cb),
            Arc::new(|_| Ok(())),
        )
        .await
        .unwrap()
        .with_read_ahead();
        let response = body
            .send(|bytes| Ok(client.put(url).header("Content-Length", size).body(bytes)))
            .await
            .unwrap();
        assert!(response.status().is_success());
    } else {
        let response = client.get(url).send().await.unwrap();
        StagedDownload::receive(response, &path, &DownloadPlan::default(), Some(cb))
            .await
            .unwrap()
            .commit("local")
            .unwrap();
        assert_eq!(path.metadata().unwrap().len(), size);
    }
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "使用本机回环网络与真实时钟，需要约 50 秒"]
async fn simultaneous_uploads_and_downloads() {
    let dir = Sandbox(
        std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(uuid::Uuid::new_v4().to_string()),
    );
    fs::create_dir(&dir.0).unwrap();
    let up = Bandwidth::default();
    let down = Bandwidth::default();
    up.set_kib_per_second(1024);
    down.set_kib_per_second(2048);
    let counters: [Arc<AtomicU64>; 4] = Default::default();
    let mut jobs = Vec::new();
    for (i, budget) in [up.clone(), up, down.clone(), down].into_iter().enumerate() {
        let task = transfer(dir.0.clone(), counters[i].clone(), i < 2);
        jobs.push(tokio::spawn(async move {
            budget.scope(Default::default(), task).await;
        }));
    }
    let snapshot = || counters.each_ref().map(|c| c.load(Ordering::Acquire));
    tokio::time::sleep(Duration::from_secs(5)).await;
    let before = snapshot();
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(30)).await;
    let after = snapshot();
    let duration = start.elapsed().as_secs_f64();
    for task in jobs {
        task.await.unwrap()
    }
    for (i, limit) in [(0, 1.), (2, 2.)] {
        let a = after[i] - before[i];
        let b = after[i + 1] - before[i + 1];
        let rate = (a + b) as f64 / MIB as f64 / duration;
        eprintln!(
            "limit_mib_s={limit} actual_mib_s={rate:.4} seconds={duration:.3} bytes=[{a},{b}]"
        );
        assert!(a > 0 && b > 0);
        assert!((0.90..=1.05).contains(&(rate / limit)));
    }
}
