use super::*;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;

fn request(reader: &mut BufReader<TcpStream>) -> Option<String> {
    let mut first = String::new();
    if reader.read_line(&mut first).unwrap() == 0 {
        return None;
    }
    let length = reader
        .lines()
        .map(Result::unwrap)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| {
            line.split_once(':')
                .filter(|(key, _)| key.eq_ignore_ascii_case("Content-Length"))
                .map(|(_, n)| n.trim().parse::<u64>().unwrap())
        })
        .sum::<u64>();
    assert_eq!(
        std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap(),
        length
    );
    Some(first)
}

#[test]
fn concurrent_uploads_share_one_region_lookup_per_bucket() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut calls = 0;
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(stream);
            let Some(line) = request(&mut reader) else {
                break;
            };
            assert!(line.starts_with("GET /v4/query?"));
            calls += 1;
            let host = if line.contains("bucket=one") {
                "one.example.com"
            } else {
                "two.example.com"
            };
            let body = format!(r#"{{"hosts":[{{"up":{{"domains":["{host}"]}},"ttl":3600}}]}}"#);
            write!(
                reader.get_mut(),
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
        calls
    });
    let client = test_provider(addr);
    tokio().block_on(async {
        let (a, b, c, d) = tokio::join!(
            client.bucket_up_host("one"),
            client.bucket_up_host("one"),
            client.bucket_up_host("two"),
            client.bucket_up_host("two")
        );
        assert_eq!(a, "one.example.com");
        assert_eq!(b, a);
        assert_eq!(c, "two.example.com");
        assert_eq!(d, c);
        assert_eq!(client.bucket_up_host("one").await, a);
    });
    drop(TcpStream::connect(addr).unwrap());
    assert_eq!(server.join().unwrap(), 2);
}

#[test]
fn successive_posts_reuse_connection_when_receipt_arrives_after_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = test_provider(listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut connections = 0;
        let mut received = 0;
        while received < 3 {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream.set_nodelay(true).unwrap();
            connections += 1;
            let mut reader = BufReader::new(stream);
            while received < 3
                && let Some(line) = request(&mut reader)
            {
                assert!(line.starts_with("POST / "));
                let body = format!(r#"{{"hash":"mock","key":"file-{received}"}}"#);
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .unwrap();
                received += 1;
                thread::sleep(Duration::from_millis(15));
                if let Err(e) = reader.get_mut().write_all(body.as_bytes()) {
                    assert!(matches!(
                        e.kind(),
                        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                    ));
                    break;
                }
            }
        }
        connections
    });
    let path = std::env::temp_dir().join(format!("stratum-kodo-pool-{}", std::process::id()));
    std::fs::write(&path, [1; 4096]).unwrap();
    tokio().block_on(async {
        for n in 0..3 {
            let sent = tokio::time::timeout(
                Duration::from_secs(5),
                client.upload_object_from_file("bucket", &format!("file-{n}"), &path, None),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(sent, 4096);
        }
    });
    std::fs::remove_file(path).unwrap();
    assert_eq!(server.join().unwrap(), 1);
}

#[test]
fn expired_or_failed_lookups_do_not_pin_the_old_route() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = test_provider(listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for (status, body) in [
            (
                200,
                r#"{"hosts":[{"up":{"domains":["first.example.com"]},"ttl":0}]}"#,
            ),
            (503, r#"{"error":"temporarily unavailable"}"#),
            (
                200,
                r#"{"hosts":[{"up":{"domains":["next.example.com"]},"ttl":600}]}"#,
            ),
        ] {
            let mut reader = BufReader::new(listener.accept().unwrap().0);
            assert!(request(&mut reader).unwrap().contains("bucket=test"));
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    tokio().block_on(async {
        assert_eq!(client.bucket_up_host("test").await, "first.example.com");
        assert_eq!(
            client.bucket_up_host("test").await,
            DEFAULT_UP_ENDPOINT_HOST
        );
        assert_eq!(client.bucket_up_host("test").await, "next.example.com");
        assert_eq!(client.bucket_up_host("test").await, "next.example.com");
    });
    server.join().unwrap();
}

#[test]
fn cancelling_the_first_region_request_does_not_strand_waiters() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = Arc::new(test_provider(listener.local_addr().unwrap()));
    let (started, ready) = tokio::sync::oneshot::channel();
    let server = thread::spawn(move || {
        let mut held = BufReader::new(listener.accept().unwrap().0);
        assert!(request(&mut held).unwrap().contains("bucket=test"));
        started.send(()).unwrap();
        let mut next = BufReader::new(listener.accept().unwrap().0);
        assert!(request(&mut next).unwrap().contains("bucket=test"));
        let body = r#"{"hosts":[{"up":{"domains":["new.example.com"]},"ttl":600}]}"#;
        write!(
            next.get_mut(),
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    tokio().block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let original = client.clone();
            let first = tokio::spawn(async move { original.bucket_up_host("test").await });
            ready.await.unwrap();
            let next = tokio::spawn(async move { client.bucket_up_host("test").await });
            tokio::task::yield_now().await;
            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());
            assert_eq!(next.await.unwrap(), "new.example.com");
        })
        .await
        .unwrap();
    });
    server.join().unwrap();
}

#[test]
fn incomplete_success_receipt_is_reported_after_commit_without_reposting() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = test_provider(listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        let mut reader = BufReader::new(listener.accept().unwrap().0);
        assert!(request(&mut reader).unwrap().starts_with("POST / "));
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 30\r\nConnection: close\r\n\r\n{")
            .unwrap();
    });
    let path = std::env::temp_dir().join(format!("stratum-kodo-receipt-{}", std::process::id()));
    std::fs::write(&path, b"upload").unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let entered = calls.clone();
    let result = tokio().block_on(async {
        let file = tokio::fs::File::open(&path).await.unwrap();
        client
            .upload_open_file(
                "space",
                "target",
                file,
                true,
                None,
                Arc::new(move |_| {
                    entered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                }),
            )
            .await
    });
    server.join().unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(matches!(result, Err(StorageError::Network(reason)) if reason.contains("回执")));
}

#[test]
fn invalid_receipts_and_damaged_errors_retain_their_outcome() {
    let path = std::env::temp_dir().join(format!("stratum-kodo-invalid-{}", std::process::id()));
    std::fs::write(&path, b"upload").unwrap();
    let rt = tokio();
    for body in [
        "",
        "{",
        r#"{"key":"target"}"#,
        r#"{"key":"target","hash":""}"#,
        r#"{"key":"other","hash":"ok"}"#,
    ] {
        let (addr, _) = spawn_mock(200, body);
        let result = rt
            .block_on(test_provider(addr).upload_object_from_file("space", "target", &path, None));
        assert!(
            matches!(result, Err(StorageError::InvalidResponse(_))),
            "{result:?}"
        );
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = test_provider(listener.local_addr().unwrap());
    let server = thread::spawn(move || {
        for status in [200, 401, 429, 614] {
            let mut reader = BufReader::new(listener.accept().unwrap().0);
            assert!(request(&mut reader).unwrap().starts_with("POST / "));
            let body = if status == 200 {
                " ".repeat(65537)
            } else {
                "{".to_owned()
            };
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status} Mock\r\nContent-Length: 65537\r\nConnection: close\r\n\r\n{body}"
            )
            .unwrap();
        }
    });
    let upload = || {
        rt.block_on(client.upload_object_from_file("space", "target", &path, None))
            .unwrap_err()
    };
    assert!(matches!(upload(), StorageError::InvalidResponse(m) if m.contains("过大")));
    assert!(matches!(upload(), StorageError::Auth(m) if m.contains("读取失败")));
    assert!(matches!(upload(), StorageError::RateLimited(m) if m.contains("读取失败")));
    assert!(matches!(upload(), StorageError::Api { status: 614, .. }));
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
}
