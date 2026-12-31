use super::*;
use object_storage_domain::ProviderKind::{self, *};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;

const VERSION: &str = "GET /bucket?versioning HTTP/1.1";
const NONE: &str = r#"<VersioningConfiguration xmlns="http://doc.oss-cn-hangzhou.aliyuncs.com"/>"#;
const HEAD: &str = "HEAD /bucket/docs/old.txt HTTP/1.1";
const HEAD_TO: &str = "HEAD /bucket/docs/new.txt HTTP/1.1";
const COPY: &str = "PUT /bucket/docs/new.txt HTTP/1.1";
const DELETE: &str = "DELETE /bucket/docs/old.txt HTTP/1.1";
const CREATED: &str = "<CopyObjectResult><LastModified>2024-06-04T16:29:00Z</LastModified><ETag>&quot;hash&quot;</ETag></CopyObjectResult>";

fn snapshot() -> CloudObject {
    CloudObject {
        key: "docs/old.txt".into(),
        size: 6,
        mime_type: None,
        etag: Some("hash".into()),
        put_time_millis: 1_717_518_540_000,
    }
}

fn exercise(
    kind: ProviderKind,
    op: Operation,
    expected: CloudObject,
    mut respond: impl FnMut(&str, &[String]) -> (u16, &'static str) + Send + 'static,
) -> (Result<(), Error>, Vec<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let provider = match kind {
        Aliyun => BuiltProvider::Aliyun(Arc::new(
            object_storage_aliyun::AliyunProvider::with_endpoint(
                object_storage_aliyun::AliyunCredential::new("ak", "sk").unwrap(),
                &base,
            )
            .unwrap(),
        )),
        Tencent => BuiltProvider::Tencent(Arc::new(
            object_storage_tencent::TencentProvider::with_endpoint(
                object_storage_tencent::TencentCredential::new("ak", "sk").unwrap(),
                &base,
            )
            .unwrap(),
        )),
        Qiniu => BuiltProvider::Qiniu(Arc::new(
            object_storage_qiniu::QiniuProvider::with_all_endpoints(
                object_storage_qiniu::QiniuCredential::new("ak", "sk").unwrap(),
                &base,
                &base,
                &base,
                &base,
            )
            .unwrap(),
        )),
    };
    let server = std::thread::spawn(move || {
        let mut requests = Vec::new();
        for connection in listener.incoming() {
            let mut socket = connection.unwrap();
            let mut lines = BufReader::new(&socket).lines();
            let Some(line) = lines.next() else { break };
            let line = line.unwrap();
            let headers = lines
                .map(Result::unwrap)
                .take_while(|v| !v.is_empty())
                .map(|v| v.to_ascii_lowercase())
                .collect::<Vec<_>>();
            let (status, body) = respond(&line, &headers);
            let head = line.starts_with("HEAD");
            requests.push(line);
            if status == 0 {
                continue;
            }
            let headers = if head {
                format!(
                    "ETag: \"hash\"\r\nLast-Modified: Tue, 04 Jun 2024 16:29:00 GMT\r\nx-oss-meta-title: {body}\r\n"
                )
            } else {
                String::new()
            };
            let size = if head { 6 } else { body.len() };
            let body = if head { "" } else { body };
            write!(socket,"HTTP/1.1 {status} MOCK\r\n{headers}Content-Length: {size}\r\nConnection: close\r\n\r\n{body}").unwrap();
        }
        requests
    });
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let to = if op == Operation::Rename {
        "docs/new.txt"
    } else {
        "other/new.txt"
    };
    let result = runtime.block_on(write_new_key_with_provider(
        &provider,
        "bucket",
        "docs/old.txt",
        to,
        op,
        Some(&expected),
        || Ok(()),
    ));
    drop(TcpStream::connect(addr).unwrap());
    (result, server.join().unwrap())
}

#[test]
fn versioned_and_unreadable_buckets_never_issue_put_or_delete() {
    for kind in [Aliyun, Tencent] {
        for reply in [
            (
                200,
                "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>",
            ),
            (
                200,
                "<VersioningConfiguration><Status>Suspended</Status></VersioningConfiguration>",
            ),
            (200, "<VersioningConfiguration>"),
            (200, "<Error/>"),
            (403, "Access denied"),
        ] {
            let (result, requests) =
                exercise(
                    kind,
                    Operation::Move,
                    snapshot(),
                    move |line, _| match line {
                        HEAD => (200, "a"),
                        VERSION => reply,
                        _ => panic!("意外请求 {line}"),
                    },
                );
            assert!(matches!(result, Err(Error::Rename(_))), "{result:?}");
            assert_eq!(requests, [HEAD, VERSION]);
        }
    }
}

#[test]
fn copy_requires_matching_source_and_forbids_overwrite() {
    for kind in [Aliyun, Tencent] {
        for reply in [
            (409, ""),
            (412, ""),
            (0, ""),
            (200, "<Error/>"),
            (200, CREATED),
        ] {
            let (result, requests) = exercise(
                kind,
                Operation::Move,
                snapshot(),
                move |line, headers| match line {
                    HEAD => (200, "a"),
                    VERSION => (200, NONE),
                    "PUT /bucket/other/new.txt HTTP/1.1" => {
                        let prefix = if kind == Aliyun { "x-oss" } else { "x-cos" };
                        for h in [
                            "forbid-overwrite: true",
                            "copy-source-if-match: \"hash\"",
                            "copy-source-if-unmodified-since: tue, 04 jun 2024 16:29:00 gmt",
                        ] {
                            assert!(headers.contains(&format!("{prefix}-{h}")));
                        }
                        assert!(
                            headers
                                .iter()
                                .any(|v| v.starts_with(&format!("{prefix}-copy-source: "))
                                    && v.ends_with("/docs/old.txt"))
                        );
                        reply
                    }
                    _ => panic!("意外请求 {line}"),
                },
            );
            assert_eq!(requests.len(), 3);
            assert!(
                match reply {
                    (409 | 412, _) => matches!(result, Err(Error::WriteRejected(_))),
                    (200, CREATED) => matches!(result, Err(Error::SourceRetained(_))),
                    _ => matches!(result, Err(Error::DestinationUnknown(_))),
                },
                "{result:?}"
            );
        }
    }
}

#[test]
fn stale_or_different_source_never_copies() {
    let mut wrong = snapshot();
    wrong.key = "different/old.txt".into();
    let mut changed = snapshot();
    changed.etag = Some("different".into());
    let mut modified = snapshot();
    modified.put_time_millis += 1000;
    for object in [wrong, changed, modified] {
        let (result, requests) = exercise(Aliyun, Operation::Move, object, |_, _| (200, "a"));
        assert!(matches!(result, Err(Error::Rename(_))));
        assert_eq!(requests, [HEAD]);
    }
}

#[test]
fn rename_only_deletes_after_exclusive_copy_and_matching_fresh_metadata() {
    for (changed, delete) in [(true, 0), (false, 0), (false, 403), (false, 204)] {
        let mut checked = false;
        let (result, requests) =
            exercise(
                Aliyun,
                Operation::Rename,
                snapshot(),
                move |line, _| match line {
                    HEAD => {
                        let value = if changed && checked { "b" } else { "a" };
                        checked = true;
                        (200, value)
                    }
                    VERSION => (200, NONE),
                    COPY => (200, CREATED),
                    HEAD_TO => (200, "a"),
                    DELETE => (delete, ""),
                    _ => panic!("意外请求 {line}"),
                },
            );
        let mut expected = vec![HEAD, VERSION, COPY, VERSION, HEAD_TO, HEAD];
        if !changed {
            expected.push(DELETE)
        }
        assert_eq!(requests, expected);
        if changed || delete == 403 {
            assert!(matches!(result, Err(Error::SourceRetained(_))))
        } else if delete == 0 {
            assert!(matches!(result, Err(Error::SourceUnknown(_))))
        } else {
            result.unwrap()
        }
    }
}

#[test]
fn qiniu_stat_then_single_server_move_never_replays_a_lost_response() {
    for status in [0, 614, 200] {
        let (result, requests) = exercise(Qiniu, Operation::Move, snapshot(), move |line, _| {
            if line.starts_with("GET /stat/") {
                (
                    200,
                    r#"{"fsize":6,"hash":"hash","lastModify":17175185400000000}"#,
                )
            } else {
                assert!(line.starts_with("POST /move/") && line.ends_with("/force/false HTTP/1.1"));
                (status, "")
            }
        });
        assert_eq!(requests.len(), 2);
        assert!(
            match status {
                0 => matches!(result, Err(Error::MoveUnknown(_))),
                614 => matches!(result, Err(Error::WriteRejected(_))),
                _ => result.is_ok(),
            },
            "{result:?}"
        );
    }
}

#[test]
fn rewritten_destination_prevents_same_directory_source_deletion() {
    let (result, requests) = exercise(
        Tencent,
        Operation::Rename,
        snapshot(),
        |line, _| match line {
            HEAD => (200, "original"),
            VERSION => (200, NONE),
            COPY => (200, CREATED),
            HEAD_TO => (200, "changed"),
            _ => panic!("意外请求 {line}"),
        },
    );
    assert!(matches!(result, Err(Error::SourceRetained(_))));
    assert_eq!(requests, [HEAD, VERSION, COPY, VERSION, HEAD_TO]);
}
