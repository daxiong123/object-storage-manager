//! 阿里云 CDN OpenAPI（RPC，ACS3-HMAC-SHA256）
//!
//! 请求：`POST https://cdn.aliyuncs.com/`，空 body，业务参数只放在 query，
//! `x-acs-action`/`x-acs-version` 等公共头参与签名。规范化 query 与实际发送的
//! query 使用同一份严格 RFC 3986 编码并排序的结果，避免签名与请求不一致。

use std::sync::OnceLock;
use std::time::Duration;

use hmac::{Hmac, Mac};
use object_storage_core::StorageError;
use reqwest::header::{AUTHORIZATION, HOST};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

const CDN_ENDPOINT: &str = "https://cdn.aliyuncs.com/";
const CDN_API_VERSION: &str = "2018-05-10";
const CDN_TIMEOUT_SECS: u64 = 15;
const CDN_CONNECT_TIMEOUT_SECS: u64 = 10;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;
const ALLOWED_ACTIONS: [&str; 4] = [
    "DescribeUserDomains",
    "DescribeCdnDomainConfigs",
    "DescribeRefreshTaskById",
    "RefreshObjectCaches",
];
const SIGNED_HEADERS: &str =
    "host;x-acs-action;x-acs-content-sha256;x-acs-date;x-acs-signature-nonce;x-acs-version";

/// CDN 专用连接池，与 OSS Client 分开：禁重定向、总超时 15 秒、无自动重试。
static CDN_CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();

fn cdn_client() -> Result<reqwest::Client, StorageError> {
    match CDN_CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .retry(reqwest::retry::never())
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(CDN_CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(CDN_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .http1_only()
            .use_rustls_tls()
            .build()
            .map_err(|_| "构建 CDN HTTP Client 失败".to_string())
    }) {
        Ok(client) => Ok(client.clone()),
        Err(message) => Err(StorageError::Network(message.clone())),
    }
}

fn endpoint_host(url: &reqwest::Url) -> Result<String, StorageError> {
    let host = url
        .host_str()
        .ok_or_else(|| StorageError::InvalidInput("CDN 端点缺少 host".into()))?;
    Ok(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

impl crate::AliyunProvider {
    fn cdn_endpoint(&self, query: &str) -> Result<(reqwest::Url, String), StorageError> {
        let mut url = if self.test_mode {
            if !matches!(
                self.service_base.host_str(),
                Some("127.0.0.1") | Some("localhost")
            ) {
                return Err(StorageError::InvalidInput(
                    "测试模式下 CDN 请求仅允许本地回环地址".into(),
                ));
            }
            let mut url = self.service_base.clone();
            url.set_path("/");
            url.set_query(None);
            url.set_fragment(None);
            url
        } else {
            reqwest::Url::parse(CDN_ENDPOINT)
                .map_err(|_| StorageError::InvalidInput("内置 CDN 端点不合法".into()))?
        };
        if !query.is_empty() {
            url.set_query(Some(query));
        }
        let host = endpoint_host(&url)?;
        Ok((url, host))
    }

    /// 调用允许的阿里云 CDN OpenAPI。
    ///
    /// 测试模式只允许本地回环端点，避免指向本地 mock 的 Provider 意外访问公网 CDN。
    pub async fn cdn_api(
        &self,
        action: &str,
        params: &[(&str, String)],
    ) -> Result<serde_json::Value, StorageError> {
        if !ALLOWED_ACTIONS.contains(&action) {
            return Err(StorageError::InvalidInput("CDN 操作不在允许范围内".into()));
        }
        let query = canonical_query(params)?;
        let (url, host) = self.cdn_endpoint(&query)?;
        let payload_hash = sha256_hex(b"");
        let date = format_acs_date(chrono::Utc::now());
        let nonce = uuid::Uuid::new_v4().to_string();
        let canonical = canonical_request(&host, action, &query, &date, &nonce, &payload_hash);
        let authorization = authorization_header(
            self.cred.access_key(),
            self.cred.secret_key.as_str(),
            &canonical,
        );
        let client = cdn_client()?;

        let resp = client
            .post(url)
            .header(HOST, host.as_str())
            .header("x-acs-action", action)
            .header("x-acs-content-sha256", payload_hash.as_str())
            .header("x-acs-date", date.as_str())
            .header("x-acs-signature-nonce", nonce.as_str())
            .header("x-acs-version", CDN_API_VERSION)
            .header(AUTHORIZATION, authorization.as_str())
            .body(String::new())
            .send()
            .await
            .map_err(|e| network_error("CDN 请求", e))?;
        let status = resp.status().as_u16();
        let body = read_limited_body(resp, "CDN 响应").await?;
        parse_response(status, &body)
    }
}

fn network_error(context: &str, err: reqwest::Error) -> StorageError {
    let detail = if err.is_timeout() {
        "超时"
    } else if err.is_connect() {
        "无法连接"
    } else {
        "失败"
    };
    StorageError::Network(format!("{context}{detail}"))
}

async fn read_limited_body(
    mut resp: reqwest::Response,
    context: &str,
) -> Result<Vec<u8>, StorageError> {
    if let Some(len) = resp.content_length()
        && len > MAX_RESPONSE_BYTES as u64
    {
        return Err(StorageError::InvalidResponse(format!(
            "{context}超过 8 MiB 上限"
        )));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| network_error(&format!("{context}读取"), e))?
    {
        append_limited_body(&mut body, &chunk, context)?;
    }
    Ok(body)
}

fn append_limited_body(
    body: &mut Vec<u8>,
    chunk: &[u8],
    context: &str,
) -> Result<(), StorageError> {
    if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
        return Err(StorageError::InvalidResponse(format!(
            "{context}超过 8 MiB 上限"
        )));
    }
    body.extend_from_slice(chunk);
    Ok(())
}

/// 解析完整响应 JSON。
///
/// 5xx 原样保留状态并按服务端错误处理；明确的 `Code` 拒绝只输出安全分类和脱敏
/// RequestId；无 `Code` 的非 2xx 响应、非 JSON 响应均属于模糊失败，返回
/// `InvalidResponse`，不冒充服务端拒绝。
fn parse_response(status: u16, body: &[u8]) -> Result<serde_json::Value, StorageError> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(StorageError::InvalidResponse(
            "CDN 响应超过 8 MiB 上限".into(),
        ));
    }
    let parsed = serde_json::from_slice::<serde_json::Value>(body).ok();
    let request_id = parsed.as_ref().and_then(redacted_request_id);

    if status >= 500 {
        let mut message = format!("CDN 服务端错误（HTTP {status}）");
        if let Some(id) = request_id.as_deref() {
            message.push_str(id);
        }
        return Err(StorageError::Api { status, message });
    }

    match parsed {
        Some(value) => {
            if let Some(code) = value
                .get("Code")
                .and_then(|value| value.as_str())
                .filter(|code| !code.is_empty())
            {
                let mut message = format!("CDN 服务端拒绝请求（{}）", classify_code(code));
                if let Some(id) = request_id.as_deref() {
                    message.push_str(id);
                }
                return Err(StorageError::Api { status, message });
            }
            if (200..300).contains(&status) {
                Ok(value)
            } else {
                Err(StorageError::InvalidResponse(format!(
                    "CDN 响应异常（HTTP {status}）"
                )))
            }
        }
        None if (200..300).contains(&status) => Err(StorageError::InvalidResponse(
            "CDN 响应不是有效 JSON".into(),
        )),
        None => Err(StorageError::InvalidResponse(format!(
            "CDN 响应异常（HTTP {status}）"
        ))),
    }
}

/// 只映射到安全分类，原始错误码与 Message 均不对外展示。
fn classify_code(code: &str) -> &'static str {
    let lower = code.to_ascii_lowercase();
    let matches = |names: &[&str]| {
        names.iter().any(|name| {
            lower == *name
                || lower
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
    };
    if matches(&[
        "invalidaccesskeyid",
        "signaturedoesnotmatch",
        "accessdenied",
        "forbidden",
        "unauthorized",
        "missingaccesskeyid",
        "invalidsecuritytoken",
        "missingsecuritytoken",
        "securitytokenexpired",
    ]) {
        "鉴权"
    } else if matches(&[
        "throttling",
        "toomanyrequests",
        "requestlimitexceeded",
        "flowcontrol",
    ]) {
        "限流"
    } else if matches(&[
        "invalidparameter",
        "missingparameter",
        "missingrequiredparameter",
        "invalidaction",
        "invalidversion",
        "invaliddomainname",
        "invalidobjectpath",
        "invalidurl",
        "invalidtime",
        "invalidtaskid",
        "invalidparam",
    ]) {
        "参数"
    } else {
        "其他"
    }
}

/// 仅接受短且字符集安全的 RequestId，并只展示末 6 位。
fn redacted_request_id(value: &serde_json::Value) -> Option<String> {
    let rid = value.get("RequestId")?.as_str()?;
    if rid.is_empty() || rid.len() > MAX_REQUEST_ID_LEN {
        return None;
    }
    if !rid
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let tail = &rid[rid.len().saturating_sub(6)..];
    Some(format!(" RequestId=…{tail}"))
}

fn canonical_query(params: &[(&str, String)]) -> Result<String, StorageError> {
    let mut pairs: Vec<(String, String)> = Vec::with_capacity(params.len());
    for (name, value) in params {
        if name.is_empty() {
            return Err(StorageError::InvalidInput("CDN 参数名不能为空".into()));
        }
        pairs.push((
            crate::sign::percent_encode_query(name),
            crate::sign::percent_encode_query(value),
        ));
    }
    pairs.sort();
    if pairs.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(StorageError::InvalidInput("CDN 参数名不能重复".into()));
    }
    Ok(pairs
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&"))
}

fn format_acs_date(now: chrono::DateTime<chrono::Utc>) -> String {
    now.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn canonical_request(
    host: &str,
    action: &str,
    canonical_query: &str,
    date: &str,
    nonce: &str,
    payload_hash: &str,
) -> String {
    let mut out = String::new();
    out.push_str("POST\n");
    out.push_str("/\n");
    out.push_str(canonical_query);
    out.push('\n');
    out.push_str(&format!("host:{host}\n"));
    out.push_str(&format!("x-acs-action:{action}\n"));
    out.push_str(&format!("x-acs-content-sha256:{payload_hash}\n"));
    out.push_str(&format!("x-acs-date:{date}\n"));
    out.push_str(&format!("x-acs-signature-nonce:{nonce}\n"));
    out.push_str(&format!("x-acs-version:{CDN_API_VERSION}\n"));
    out.push('\n');
    out.push_str(SIGNED_HEADERS);
    out.push('\n');
    out.push_str(payload_hash);
    out
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn hmac_sha256_hex(key: &[u8], data: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 接受任意长度 key");
    mac.update(data);
    hex::encode(mac.finalize().into_bytes())
}

fn string_to_sign(canonical_request: &str) -> String {
    format!(
        "ACS3-HMAC-SHA256\n{}",
        sha256_hex(canonical_request.as_bytes())
    )
}

fn authorization_header(access_key: &str, secret_key: &str, canonical_request: &str) -> String {
    let sts = string_to_sign(canonical_request);
    let signature = hmac_sha256_hex(secret_key.as_bytes(), sts.as_bytes());
    format!(
        "ACS3-HMAC-SHA256 Credential={access_key},SignedHeaders={SIGNED_HEADERS},Signature={signature}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;
    use std::time::{Duration, Instant};

    struct CapturedRequest {
        head: String,
        body: Vec<u8>,
    }

    fn provider_for(endpoint: &str) -> crate::AliyunProvider {
        let cred = crate::AliyunCredential::new("test-ak", "test-sk").expect("测试凭据");
        crate::AliyunProvider::with_endpoint(cred, endpoint).expect("测试 provider")
    }

    fn tokio() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().skip(1).find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    fn spawn_mock(
        status_line: &'static str,
        response_body: &'static str,
    ) -> (String, thread::JoinHandle<CapturedRequest>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地 mock");
        let addr = listener.local_addr().expect("mock 地址");
        listener.set_nonblocking(true).expect("非阻塞监听");
        let handle = thread::spawn(move || {
            let start = Instant::now();
            let (mut stream, _) = loop {
                match listener.accept() {
                    Ok(pair) => break pair,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(start.elapsed() < Duration::from_secs(5), "等待请求超时");
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("accept 失败: {error}"),
                }
            };
            stream.set_nonblocking(false).expect("切回阻塞");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("读超时");
            let mut raw = Vec::new();
            let mut buffer = [0u8; 2048];
            let header_end = loop {
                let count = stream.read(&mut buffer).expect("读取请求头");
                assert!(count > 0, "连接在请求头完成前关闭");
                raw.extend_from_slice(&buffer[..count]);
                if let Some(position) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                    break position;
                }
            };
            let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
            let content_length = header_value(&head, "content-length")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let body_start = header_end + 4;
            while raw.len() < body_start + content_length {
                let count = stream.read(&mut buffer).expect("读取请求正文");
                assert!(count > 0, "请求正文不完整");
                raw.extend_from_slice(&buffer[..count]);
            }
            let body = raw[body_start..body_start + content_length].to_vec();
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            CapturedRequest { head, body }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn canonical_query_percent_encodes_and_sorts() {
        let params = vec![
            (
                "ObjectPath",
                "https://example.com/a b+c?x=1&y=中文".to_string(),
            ),
            ("ObjectType", "File".to_string()),
            ("DomainName", "cdn.example.com".to_string()),
        ];
        assert_eq!(
            canonical_query(&params).unwrap(),
            "DomainName=cdn.example.com&ObjectPath=https%3A%2F%2Fexample.com%2Fa%20b%2Bc%3Fx%3D1%26y%3D%E4%B8%AD%E6%96%87&ObjectType=File"
        );
    }

    #[test]
    fn canonical_query_encodes_names_and_orders_encoded_names() {
        let params = [("b key", "2".to_string()), ("a key", "1".to_string())];
        assert_eq!(canonical_query(&params).unwrap(), "a%20key=1&b%20key=2");
    }

    #[test]
    fn canonical_query_rejects_empty_or_duplicate_names() {
        assert!(matches!(
            canonical_query(&[("", "x".to_string())]),
            Err(StorageError::InvalidInput(_))
        ));
        assert!(matches!(
            canonical_query(&[
                ("DomainName", "a".to_string()),
                ("DomainName", "b".to_string())
            ]),
            Err(StorageError::InvalidInput(_))
        ));
    }

    #[test]
    fn canonical_request_matches_acs3_wire_format() {
        let payload_hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let canonical = canonical_request(
            "cdn.aliyuncs.com",
            "DescribeUserDomains",
            "DomainName=cdn.example.com&PageSize=20",
            "2020-08-24T10:24:21Z",
            "00000000-0000-4000-8000-000000000000",
            payload_hash,
        );
        let expected = concat!(
            "POST\n",
            "/\n",
            "DomainName=cdn.example.com&PageSize=20\n",
            "host:cdn.aliyuncs.com\n",
            "x-acs-action:DescribeUserDomains\n",
            "x-acs-content-sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n",
            "x-acs-date:2020-08-24T10:24:21Z\n",
            "x-acs-signature-nonce:00000000-0000-4000-8000-000000000000\n",
            "x-acs-version:2018-05-10\n",
            "\n",
            "host;x-acs-action;x-acs-content-sha256;x-acs-date;x-acs-signature-nonce;x-acs-version\n",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        );
        assert_eq!(canonical, expected);
    }

    #[test]
    fn hash_primitives_match_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hmac_sha256_hex(b"key", b"The quick brown fox jumps over the lazy dog"),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn string_to_sign_uses_hashed_canonical_request() {
        assert_eq!(
            string_to_sign("abc"),
            "ACS3-HMAC-SHA256\nba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn authorization_header_has_acs3_shape_and_no_secret() {
        let auth = authorization_header("test-ak", "test-secret-value", "abc");
        let prefix = "ACS3-HMAC-SHA256 Credential=test-ak,SignedHeaders=host;x-acs-action;x-acs-content-sha256;x-acs-date;x-acs-signature-nonce;x-acs-version,Signature=";
        assert!(auth.starts_with(prefix), "Authorization 结构不符");
        assert!(
            !auth.contains("test-secret-value"),
            "Authorization 不得包含 SecretKey"
        );
        let Some((_, signature)) = auth.rsplit_once("Signature=") else {
            panic!("缺少 Signature");
        };
        assert_eq!(signature.len(), 64);
        assert!(signature.bytes().all(|b| b.is_ascii_hexdigit()));

        let same = authorization_header("test-ak", "test-secret-value", "abc");
        assert!(auth == same, "同一输入应得到确定性签名");
        let different = authorization_header("test-ak", "other-secret-value", "abc");
        assert!(auth != different, "不同 SecretKey 应得到不同签名");
    }

    #[test]
    fn acs_date_is_utc_seconds() {
        let time = chrono::DateTime::parse_from_rfc3339("2020-08-24T10:24:21Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(format_acs_date(time), "2020-08-24T10:24:21Z");
    }

    #[test]
    fn success_returns_entire_json() {
        let body =
            br#"{"RequestId":"req-1","Domains":{"PageData":[{"DomainName":"cdn.example.com"}]}}"#;
        let value = parse_response(200, body).unwrap();
        assert_eq!(value["RequestId"].as_str(), Some("req-1"));
        assert_eq!(
            value["Domains"]["PageData"][0]["DomainName"].as_str(),
            Some("cdn.example.com")
        );
    }

    #[test]
    fn explicit_rejection_classifies_code_and_redacts_request_id() {
        let body = br#"{"Code":"InvalidParameter","Message":"raw message with https://secret.example.com","RequestId":"abcd1234-ef56-7890-abcd-ef1234567890"}"#;
        let err = parse_response(400, body).unwrap_err();
        match err {
            StorageError::Api { status, message } => {
                assert_eq!(status, 400);
                assert!(message.contains("参数"), "缺少安全分类: {message}");
                assert!(
                    message.ends_with("RequestId=…567890"),
                    "编号脱敏不符: {message}"
                );
                assert!(!message.contains("InvalidParameter"), "不应回显错误码");
                assert!(!message.contains("raw message"), "不应回显原始消息");
                assert!(!message.contains("https://"), "不应回显 URL");
                assert!(!message.contains("abcd1234"), "不应回显完整编号");
            }
            other => panic!("应返回服务端拒绝错误，实际 {other:?}"),
        }
    }

    #[test]
    fn error_categories_are_whitelisted_and_never_echo_vendor_text() {
        for (code, status, expected) in [
            ("SignatureDoesNotMatch", 403u16, "鉴权"),
            ("InvalidAccessKeyId.NotFound", 404, "鉴权"),
            ("Throttling.User", 429, "限流"),
            ("InvalidParameter.DomainName", 400, "参数"),
            ("WeirdVendorCode", 418, "其他"),
        ] {
            let body = serde_json::json!({
                "Code": code,
                "Message": "vendor raw text token=secret https://example.com/path",
                "RequestId": "req-1234567890"
            })
            .to_string();
            match parse_response(status, body.as_bytes()).unwrap_err() {
                StorageError::Api {
                    status: got,
                    message,
                } => {
                    assert_eq!(got, status);
                    assert!(message.contains(expected), "分类不符: {message}");
                    assert!(!message.contains(code), "不应回显错误码");
                    assert!(!message.contains("vendor raw text"), "不应回显原始消息");
                    assert!(!message.contains("req-1234567890"), "不应回显完整编号");
                    assert!(message.ends_with("RequestId=…567890"));
                }
                other => panic!("应返回服务端拒绝错误，实际 {other:?}"),
            }
        }
    }

    #[test]
    fn unsafe_or_missing_request_id_is_omitted() {
        let long = "x".repeat(MAX_REQUEST_ID_LEN + 1);
        let cases = [
            "abc def".to_string(),
            "<script>alert(1)</script>".to_string(),
            "req-with-newline\nAuthorization: secret".to_string(),
            long,
            "".to_string(),
        ];
        for rid in cases {
            let body = serde_json::json!({
                "Code": "InvalidParameter",
                "Message": "raw",
                "RequestId": rid,
            })
            .to_string();
            match parse_response(400, body.as_bytes()).unwrap_err() {
                StorageError::Api { status, message } => {
                    assert_eq!(status, 400);
                    assert!(message.contains("参数"));
                    assert!(
                        !message.contains("RequestId"),
                        "不安全编号不得展示: {message}"
                    );
                    assert!(!message.contains("Authorization"));
                }
                other => panic!("应返回服务端拒绝错误，实际 {other:?}"),
            }
        }
    }

    #[test]
    fn server_error_keeps_original_status_and_is_not_rejection() {
        let body =
            br#"{"Code":"InternalError","Message":"sensitive","RequestId":"req-1234567890"}"#;
        match parse_response(503, body).unwrap_err() {
            StorageError::Api { status, message } => {
                assert_eq!(status, 503);
                assert!(message.contains("服务端错误"));
                assert!(message.contains("HTTP 503"));
                assert!(message.ends_with("RequestId=…567890"));
                assert!(!message.contains("拒绝"));
                assert!(!message.contains("sensitive"));
                assert!(!message.contains("InternalError"));
            }
            other => panic!("应保留 5xx 状态并返回 Api，实际 {other:?}"),
        }

        match parse_response(500, b"<html>gateway error secret</html>").unwrap_err() {
            StorageError::Api { status, message } => {
                assert_eq!(status, 500);
                assert!(message.contains("服务端错误"));
                assert!(!message.contains("gateway"));
                assert!(!message.contains("secret"));
            }
            other => panic!("5xx 非 JSON 也应保留原始状态，实际 {other:?}"),
        }
    }

    #[test]
    fn ambiguous_failures_are_not_treated_as_server_rejection() {
        let cases: &[(u16, &[u8])] = &[
            (400, &b"<html>gateway error secret</html>"[..]),
            (403, &br#"{"Message":"no code in body"}"#[..]),
            (400, &b"not json secret-token"[..]),
            (403, &br#"{"Code":7}"#[..]),
            (403, &br#"{"Code":""}"#[..]),
            (302, &b""[..]),
        ];
        for &(status, body) in cases {
            match parse_response(status, body).unwrap_err() {
                StorageError::InvalidResponse(message) => {
                    assert!(!message.contains("secret"), "不应回显原始响应");
                    assert!(!message.contains("gateway"), "不应回显原始响应");
                    assert!(!message.contains("not json"), "不应回显原始响应");
                }
                other => panic!("模糊失败不应判为服务端拒绝: {other:?}"),
            }
        }
        assert!(matches!(
            parse_response(200, b"not json secret").unwrap_err(),
            StorageError::InvalidResponse(_)
        ));
    }

    #[test]
    fn response_size_limit_is_enforced() {
        let mut body = Vec::new();
        let chunk = [b'x'; 1024];
        for _ in 0..(MAX_RESPONSE_BYTES / chunk.len()) {
            append_limited_body(&mut body, &chunk, "CDN 响应").unwrap();
        }
        assert_eq!(body.len(), MAX_RESPONSE_BYTES);
        let err = append_limited_body(&mut body, b"x", "CDN 响应").unwrap_err();
        assert!(matches!(
            err,
            StorageError::InvalidResponse(ref message) if message.contains("8 MiB")
        ));
        let err = parse_response(200, &body).unwrap_err();
        assert!(matches!(
            err,
            StorageError::InvalidResponse(ref message) if message.contains("JSON")
        ));
    }

    #[test]
    fn production_endpoint_is_fixed_cdn_host() {
        let provider = provider_for("https://oss-cn-hangzhou.aliyuncs.com");
        let (url, host) = provider.cdn_endpoint("A=1").unwrap();
        assert_eq!(url.as_str(), "https://cdn.aliyuncs.com/?A=1");
        assert_eq!(host, "cdn.aliyuncs.com");
    }

    #[test]
    fn test_mode_endpoint_stays_on_loopback() {
        let provider = provider_for("http://127.0.0.1:9");
        let (url, host) = provider.cdn_endpoint("A=1").unwrap();
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
        assert_eq!(url.path(), "/");
        assert_eq!(url.query(), Some("A=1"));
        assert_ne!(host, "cdn.aliyuncs.com");
        assert!(host.starts_with("127.0.0.1:"));
    }

    #[test]
    fn cdn_api_rejects_actions_outside_allowlist_before_network() {
        let provider = provider_for("http://127.0.0.1:1");
        for action in [
            "DeleteDomain",
            "",
            "DescribeUserDomains ",
            "RefreshObjectCaches\n",
        ] {
            let err = tokio().block_on(provider.cdn_api(action, &[])).unwrap_err();
            assert!(
                matches!(err, StorageError::InvalidInput(_)),
                "不允许的 Action 必须被拒绝: {action:?}"
            );
        }
    }

    #[test]
    fn cdn_api_rejects_duplicate_params_before_network() {
        let provider = provider_for("http://127.0.0.1:1");
        let params = [
            ("DomainName", "a".to_string()),
            ("DomainName", "b".to_string()),
        ];
        let err = tokio()
            .block_on(provider.cdn_api("DescribeUserDomains", &params))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)));
    }

    #[test]
    fn cdn_api_sends_signed_query_and_headers() {
        let response =
            r#"{"RequestId":"req-123","Domains":{"PageData":[{"DomainName":"cdn.example.com"}]}}"#;
        let (endpoint, handle) = spawn_mock("200 OK", response);
        let provider = provider_for(&endpoint);
        let params = [
            ("PageSize", "20".to_string()),
            ("DomainName", "cdn.example.com".to_string()),
        ];
        let value = tokio()
            .block_on(provider.cdn_api("DescribeUserDomains", &params))
            .expect("cdn_api 成功");
        assert_eq!(value["RequestId"].as_str(), Some("req-123"));
        assert_eq!(
            value["Domains"]["PageData"][0]["DomainName"].as_str(),
            Some("cdn.example.com")
        );

        let captured = handle.join().expect("mock 线程");
        let expected_query = "DomainName=cdn.example.com&PageSize=20";
        let request_line = captured.head.lines().next().unwrap_or_default();
        assert_eq!(request_line, format!("POST /?{expected_query} HTTP/1.1"));
        assert!(captured.body.is_empty(), "CDN 请求体必须为空");

        let host = header_value(&captured.head, "host")
            .expect("Host 头")
            .to_string();
        assert!(
            host.starts_with("127.0.0.1:"),
            "测试模式必须走本地端点: {host}"
        );
        assert_eq!(
            header_value(&captured.head, "x-acs-action"),
            Some("DescribeUserDomains")
        );
        assert_eq!(
            header_value(&captured.head, "x-acs-version"),
            Some(CDN_API_VERSION)
        );
        let payload_hash = sha256_hex(b"");
        assert_eq!(
            header_value(&captured.head, "x-acs-content-sha256"),
            Some(payload_hash.as_str())
        );
        let date = header_value(&captured.head, "x-acs-date")
            .expect("x-acs-date 头")
            .to_string();
        let nonce = header_value(&captured.head, "x-acs-signature-nonce")
            .expect("x-acs-signature-nonce 头")
            .to_string();
        assert!(!date.is_empty() && !nonce.is_empty());

        let canonical = canonical_request(
            &host,
            "DescribeUserDomains",
            expected_query,
            &date,
            &nonce,
            &payload_hash,
        );
        let expected_auth = authorization_header("test-ak", "test-sk", &canonical);
        assert!(
            header_value(&captured.head, "authorization") == Some(expected_auth.as_str()),
            "Authorization 必须与已发请求的 host/query/头一致"
        );
        assert!(!expected_auth.contains("test-sk"));
    }

    #[test]
    fn cdn_api_maps_rejection_without_echoing_vendor_text() {
        let response = r#"{"Code":"InvalidParameter","Message":"raw detail https://example.invalid/x","RequestId":"req-1234567890"}"#;
        let (endpoint, handle) = spawn_mock("400 Bad Request", response);
        let provider = provider_for(&endpoint);
        let params = [("ObjectPath", "https://cdn.example.com/a b".to_string())];
        let error = tokio()
            .block_on(provider.cdn_api("RefreshObjectCaches", &params))
            .unwrap_err();
        let _ = handle.join();
        match error {
            StorageError::Api { status, message } => {
                assert_eq!(status, 400);
                assert!(message.contains("参数"));
                assert!(message.ends_with("RequestId=…567890"));
                assert!(!message.contains("raw detail"));
                assert!(!message.contains("https://"));
                assert!(!message.contains("InvalidParameter"));
                assert!(!message.contains("req-1234567890"));
            }
            other => panic!("应返回服务端拒绝错误，实际 {other:?}"),
        }
    }
}
