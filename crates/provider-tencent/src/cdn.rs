//! 腾讯云 CDN API（TC3-HMAC-SHA256）独立客户端
//!
//! 仅封装四个白名单操作（`DescribeDomainsConfig`、`DescribeDomains`、
//! `DescribePurgeTasks`、`PurgeUrlsCache`）的 POST 请求。请求体与签名使用
//! 同一份字节，避免 JSON 重新序列化导致摘要不一致。
//!
//! 内存与失败语义：
//! - 响应按流读取，累计超过 8 MiB 立即中止，不把任意大响应读入内存；
//! - 网络失败与无法识别的响应分别映射为 `Network` / `InvalidResponse`；
//! - 只有 `Response.Error.Code` 非空字符串才视为服务端明确拒绝，错误文本只
//!   包含固定分类标签和脱敏 RequestId，不输出原始响应、错误 Message、
//!   Error.Code、请求 URL 或签名材料；其余失败均按模糊失败处理。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use object_storage_core::StorageError;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::TencentProvider;

type HmacSha256 = Hmac<Sha256>;

const CDN_ENDPOINT: &str = "https://cdn.tencentcloudapi.com/";
const CDN_HOST: &str = "cdn.tencentcloudapi.com";
const CDN_SERVICE: &str = "cdn";
const CDN_API_VERSION: &str = "2018-06-06";
const CDN_CONTENT_TYPE: &str = "application/json; charset=utf-8";
const SIGNED_HEADERS: &str = "content-type;host;x-tc-action";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;

const ALLOWED_ACTIONS: &[&str] = &[
    "DescribeDomainsConfig",
    "DescribeDomains",
    "DescribePurgeTasks",
    "PurgeUrlsCache",
];

fn build_cdn_client() -> Result<reqwest::Client, StorageError> {
    // 独立 Client：禁自动重定向，总超时 15 秒，不启用自动重试。
    reqwest::Client::builder()
        .retry(reqwest::retry::never())
        .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .http1_only()
        .use_rustls_tls()
        .build()
        .map_err(|_| StorageError::Network("CDN HTTP Client 构建失败".into()))
}

fn network_error(context: &str, error: reqwest::Error) -> StorageError {
    let detail = if error.is_timeout() {
        "超时"
    } else if error.is_connect() {
        "无法连接"
    } else {
        "失败"
    };
    StorageError::Network(format!("{context}{detail}"))
}

fn validate_action(action: &str) -> Result<String, StorageError> {
    if ALLOWED_ACTIONS.contains(&action) {
        Ok(action.to_ascii_lowercase())
    } else {
        Err(StorageError::InvalidInput(
            "不支持的腾讯云 CDN 操作；仅允许 DescribeDomainsConfig、DescribeDomains、\
             DescribePurgeTasks、PurgeUrlsCache"
                .into(),
        ))
    }
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 接受任意长度 key");
    mac.update(message);
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

fn current_timestamp() -> Result<u64, StorageError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .map_err(|_| StorageError::InvalidInput("系统时间异常".into()))
}

fn utc_date(timestamp: u64) -> Result<String, StorageError> {
    let seconds = i64::try_from(timestamp)
        .map_err(|_| StorageError::InvalidInput("系统时间超出支持范围".into()))?;
    let datetime = DateTime::<Utc>::from_timestamp(seconds, 0)
        .ok_or_else(|| StorageError::InvalidInput("系统时间超出支持范围".into()))?;
    Ok(datetime.format("%Y-%m-%d").to_string())
}

/// TC3 规范请求：POST、根路径、无 query，仅签 `content-type`、`host` 与
/// 小写的 `x-tc-action`。
fn canonical_request(host: &str, action_lower: &str, payload_hash: &str) -> String {
    format!(
        "POST\n/\n\ncontent-type:{}\nhost:{}\nx-tc-action:{}\n\n{}\n{}",
        CDN_CONTENT_TYPE, host, action_lower, SIGNED_HEADERS, payload_hash
    )
}

fn string_to_sign(timestamp: u64, date: &str, canonical_request: &str) -> String {
    let scope = format!("{date}/{CDN_SERVICE}/tc3_request");
    format!(
        "TC3-HMAC-SHA256\n{timestamp}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    )
}

fn signing_key(secret_key: &str, date: &str) -> [u8; 32] {
    let secret_date = hmac_sha256(format!("TC3{secret_key}").as_bytes(), date.as_bytes());
    let secret_service = hmac_sha256(&secret_date, CDN_SERVICE.as_bytes());
    hmac_sha256(&secret_service, b"tc3_request")
}

fn authorization_header(
    secret_id: &str,
    secret_key: &str,
    timestamp: u64,
    date: &str,
    canonical_request: &str,
) -> String {
    let scope = format!("{date}/{CDN_SERVICE}/tc3_request");
    let signature = hex::encode(hmac_sha256(
        &signing_key(secret_key, date),
        string_to_sign(timestamp, date, canonical_request).as_bytes(),
    ));
    format!(
        "TC3-HMAC-SHA256 Credential={secret_id}/{scope}, SignedHeaders={SIGNED_HEADERS}, Signature={signature}"
    )
}

struct PreparedCdnRequest {
    body: Vec<u8>,
    authorization: String,
}

fn prepare_signed_request(
    action_lower: &str,
    body: Vec<u8>,
    secret_id: &str,
    secret_key: &str,
    timestamp: u64,
) -> Result<PreparedCdnRequest, StorageError> {
    let date = utc_date(timestamp)?;
    let canonical = canonical_request(CDN_HOST, action_lower, &sha256_hex(&body));
    let authorization = authorization_header(secret_id, secret_key, timestamp, &date, &canonical);
    Ok(PreparedCdnRequest {
        body,
        authorization,
    })
}

fn response_length_allowed(current: usize, incoming: usize) -> bool {
    current
        .checked_add(incoming)
        .is_some_and(|total| total <= MAX_RESPONSE_BYTES)
}

async fn read_limited_body(mut resp: reqwest::Response) -> Result<Vec<u8>, StorageError> {
    if let Some(length) = resp.content_length()
        && length > MAX_RESPONSE_BYTES as u64
    {
        return Err(StorageError::InvalidResponse(
            "CDN 响应超过 8 MiB 上限".into(),
        ));
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|error| network_error("CDN 响应读取", error))?
    {
        if !response_length_allowed(body.len(), chunk.len()) {
            return Err(StorageError::InvalidResponse(
                "CDN 响应超过 8 MiB 上限".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 仅接受短且字符集安全的 RequestId，并且只展示末 6 位。
fn redacted_request_id(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.len() > MAX_REQUEST_ID_LEN {
        return None;
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    let tail = &raw[raw.len().saturating_sub(6)..];
    Some(format!("…{tail}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CdnErrorCategory {
    Auth,
    RateLimited,
    Parameter,
    Other,
}

impl CdnErrorCategory {
    fn label(self) -> &'static str {
        match self {
            Self::Auth => "鉴权",
            Self::RateLimited => "限流",
            Self::Parameter => "参数",
            Self::Other => "其他",
        }
    }
}

fn classify_error_code(code: &str) -> CdnErrorCategory {
    let lower = code.trim().to_ascii_lowercase();
    let matches = |names: &[&str]| {
        names.iter().any(|name| {
            lower == *name
                || lower
                    .strip_prefix(name)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
    };
    if matches(&[
        "authfailure",
        "unauthorized",
        "unauthorizedoperation",
        "invalidcredential",
        "invalidaccesskeyid",
        "accessdenied",
        "signaturedoesnotmatch",
        "invalidsecretid",
    ]) {
        CdnErrorCategory::Auth
    } else if matches(&[
        "requestlimitexceeded",
        "limitexceeded",
        "toomanyrequests",
        "throttling",
    ]) {
        CdnErrorCategory::RateLimited
    } else if matches(&[
        "invalidparameter",
        "invalidparametervalue",
        "missingparameter",
        "invalidaction",
        "invalidrequest",
        "invalidurl",
        "invaliddomain",
        "invalidtime",
        "invalidtaskid",
    ]) {
        CdnErrorCategory::Parameter
    } else {
        CdnErrorCategory::Other
    }
}

fn rejection_error(
    status: u16,
    category: CdnErrorCategory,
    redacted_request_id: Option<&str>,
) -> StorageError {
    let mut message = format!("腾讯云 CDN 拒绝请求（{}）", category.label());
    if let Some(request_id) = redacted_request_id {
        message.push_str(&format!(" RequestId={request_id}"));
    }
    StorageError::Api { status, message }
}

/// 解析完整响应。
///
/// 只有 `Response.Error.Code` 非空字符串才视为服务端明确拒绝，此时只输出安全
/// 分类和脱敏 RequestId，并原样保留 HTTP 状态（含 5xx）。无 `Error.Code` 的
/// 非 2xx 响应、非 JSON 响应等模糊失败均返回 `InvalidResponse`，不冒充拒绝。
fn parse_cdn_response(status: u16, body: &[u8]) -> Result<Value, StorageError> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(StorageError::InvalidResponse(
            "CDN 响应超过 8 MiB 上限".into(),
        ));
    }
    let success = (200..300).contains(&status);
    let mut parsed: Option<Value> = serde_json::from_slice(body).ok();
    if let Some(value) = parsed.as_ref()
        && let Some(response) = value.get("Response")
    {
        let request_id = response
            .get("RequestId")
            .and_then(Value::as_str)
            .and_then(redacted_request_id);
        if let Some(code) = response
            .get("Error")
            .filter(|error| !error.is_null())
            .and_then(|error| error.get("Code"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|code| !code.is_empty())
        {
            return Err(rejection_error(
                status,
                classify_error_code(code),
                request_id.as_deref(),
            ));
        }
        if success && response.get("Error").is_some_and(|error| !error.is_null()) {
            return Err(StorageError::InvalidResponse(
                "腾讯云 CDN 返回了无法识别的错误响应".into(),
            ));
        }
    }
    if !success {
        return Err(StorageError::InvalidResponse(format!(
            "腾讯云 CDN 响应异常（HTTP {status}）"
        )));
    }
    let Some(value) = parsed.as_mut() else {
        return Err(StorageError::InvalidResponse(
            "CDN 响应不是有效 JSON".into(),
        ));
    };
    let response = value
        .as_object_mut()
        .and_then(|object| object.remove("Response"))
        .ok_or_else(|| StorageError::InvalidResponse("CDN 响应缺少 Response 字段".into()))?;
    if !response.is_object() {
        return Err(StorageError::InvalidResponse(
            "CDN 的 Response 字段格式不正确".into(),
        ));
    }
    Ok(response)
}

impl TencentProvider {
    /// 调用允许的腾讯云 CDN API。
    ///
    /// 测试模式直接拒绝，避免指向本地 mock 的 Provider 访问 CDN 公网接口。
    pub async fn cdn_api(
        &self,
        action: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, StorageError> {
        let action_lower = validate_action(action)?;
        if self.test_mode {
            return Err(StorageError::InvalidInput(
                "测试模式禁止访问外网 CDN 接口".into(),
            ));
        }

        let body = serde_json::to_vec(&params)
            .map_err(|_| StorageError::InvalidInput("CDN 请求参数无法序列化".into()))?;
        let timestamp = current_timestamp()?;
        let prepared = prepare_signed_request(
            &action_lower,
            body,
            self.cred.secret_id(),
            self.cred.secret_key.as_str(),
            timestamp,
        )?;
        let authorization_value = HeaderValue::from_str(&prepared.authorization)
            .map_err(|_| StorageError::InvalidInput("CDN 授权头格式不合法".into()))?;
        let url = reqwest::Url::parse(CDN_ENDPOINT)
            .map_err(|_| StorageError::InvalidInput("CDN 端点配置异常".into()))?;

        let client = build_cdn_client()?;
        let resp = client
            .post(url)
            .header(CONTENT_TYPE, CDN_CONTENT_TYPE)
            .header("x-tc-action", action)
            .header("x-tc-timestamp", timestamp.to_string())
            .header("x-tc-version", CDN_API_VERSION)
            .header(AUTHORIZATION, authorization_value)
            .body(prepared.body)
            .send()
            .await
            .map_err(|error| network_error("CDN 请求", error))?;
        let status = resp.status().as_u16();
        let body = read_limited_body(resp).await?;
        parse_cdn_response(status, &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn provider_for(endpoint: &str) -> TencentProvider {
        let cred =
            crate::TencentCredential::new("AKIDunitTestId", "unitTestSecretKey").expect("测试凭据");
        TencentProvider::with_endpoint(cred, endpoint).expect("测试 provider")
    }

    #[test]
    fn only_whitelisted_actions_are_allowed() {
        assert_eq!(
            validate_action("DescribeDomainsConfig").unwrap(),
            "describedomainsconfig"
        );
        assert_eq!(
            validate_action("DescribeDomains").unwrap(),
            "describedomains"
        );
        assert_eq!(
            validate_action("DescribePurgeTasks").unwrap(),
            "describepurgetasks"
        );
        assert_eq!(validate_action("PurgeUrlsCache").unwrap(), "purgeurlscache");
        for bad in [
            "",
            "describedomains",
            "AddCdnDomain",
            "DeleteCdnDomain",
            "PurgeUrlsCache ",
            "PurgeUrlsCache\n",
        ] {
            let error = validate_action(bad).unwrap_err();
            assert!(matches!(error, StorageError::InvalidInput(_)));
        }
    }

    #[test]
    fn sha256_and_hmac_match_standard_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex::encode(hmac_sha256(
                b"key",
                b"The quick brown fox jumps over the lazy dog"
            )),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
    }

    #[test]
    fn utc_date_uses_utc_calendar_day() {
        assert_eq!(utc_date(0).unwrap(), "1970-01-01");
        assert_eq!(utc_date(1_551_113_065).unwrap(), "2019-02-25");
        assert_eq!(utc_date(1_700_006_399).unwrap(), "2023-11-14");
        assert_eq!(utc_date(1_700_006_400).unwrap(), "2023-11-15");
    }

    #[test]
    fn canonical_request_has_tc3_layout_and_signed_headers() {
        let payload_hash = sha256_hex(b"abc");
        let canonical = canonical_request(CDN_HOST, "describedomains", &payload_hash);
        let expected = format!(
            "POST\n/\n\ncontent-type:application/json; charset=utf-8\nhost:cdn.tencentcloudapi.com\nx-tc-action:describedomains\n\ncontent-type;host;x-tc-action\n{payload_hash}"
        );
        assert_eq!(canonical, expected);
    }

    #[test]
    fn string_to_sign_and_authorization_follow_tc3_chain() {
        let canonical = canonical_request(CDN_HOST, "describedomains", &sha256_hex(b"abc"));
        let timestamp = 1_551_113_065;
        let date = "2019-02-25";
        let string_to_sign_value = string_to_sign(timestamp, date, &canonical);
        assert_eq!(
            string_to_sign_value,
            format!(
                "TC3-HMAC-SHA256\n1551113065\n2019-02-25/cdn/tc3_request\n{}",
                sha256_hex(canonical.as_bytes())
            )
        );

        let secret_id = "AKIDunitTestId";
        let secret_key = "unitTestSecretKey";
        let secret_date = hmac_sha256(format!("TC3{secret_key}").as_bytes(), date.as_bytes());
        let secret_service = hmac_sha256(&secret_date, b"cdn");
        let secret_signing = hmac_sha256(&secret_service, b"tc3_request");
        let expected_signature = hex::encode(hmac_sha256(
            &secret_signing,
            string_to_sign_value.as_bytes(),
        ));
        let authorization =
            authorization_header(secret_id, secret_key, timestamp, date, &canonical);
        assert_eq!(
            authorization,
            format!(
                "TC3-HMAC-SHA256 Credential={secret_id}/{date}/cdn/tc3_request, SignedHeaders=content-type;host;x-tc-action, Signature={expected_signature}"
            )
        );
        assert!(!authorization.contains(secret_key));
    }

    #[test]
    fn prepared_request_signs_exact_serialized_body() {
        let action_lower = validate_action("DescribeDomains").unwrap();
        let body = serde_json::to_vec(&json!({"Domain": "example.com"})).unwrap();
        let timestamp = 1_551_113_065;
        let prepared = prepare_signed_request(
            &action_lower,
            body,
            "AKIDunitTestId",
            "unitTestSecretKey",
            timestamp,
        )
        .unwrap();
        assert_eq!(prepared.body, br#"{"Domain":"example.com"}"#.to_vec());

        let canonical = canonical_request(CDN_HOST, "describedomains", &sha256_hex(&prepared.body));
        let expected_authorization = authorization_header(
            "AKIDunitTestId",
            "unitTestSecretKey",
            timestamp,
            "2019-02-25",
            &canonical,
        );
        assert_eq!(prepared.authorization, expected_authorization);
        assert!(!prepared.authorization.contains("unitTestSecretKey"));
    }

    #[test]
    fn response_limit_is_eight_mebibytes() {
        assert!(response_length_allowed(0, MAX_RESPONSE_BYTES));
        assert!(!response_length_allowed(0, MAX_RESPONSE_BYTES + 1));
        assert!(response_length_allowed(MAX_RESPONSE_BYTES - 1, 1));
        assert!(!response_length_allowed(MAX_RESPONSE_BYTES, 1));
        assert!(!response_length_allowed(usize::MAX, 1));
        let oversized = vec![b' '; MAX_RESPONSE_BYTES + 1];
        let error = parse_cdn_response(200, &oversized).unwrap_err();
        assert!(
            matches!(error, StorageError::InvalidResponse(ref message) if message.contains("8 MiB"))
        );
    }

    #[test]
    fn request_id_is_validated_and_redacted_to_tail() {
        assert_eq!(
            redacted_request_id("req-1234567890"),
            Some("…567890".to_string())
        );
        assert_eq!(
            redacted_request_id("abcd1234-ef56-7890-abcd-ef1234567890"),
            Some("…567890".to_string())
        );
        assert_eq!(redacted_request_id(""), None);
        assert_eq!(redacted_request_id("bad id"), None);
        assert_eq!(redacted_request_id("bad<script>"), None);
        assert_eq!(redacted_request_id("bad\nline"), None);
        assert_eq!(
            redacted_request_id(&"x".repeat(MAX_REQUEST_ID_LEN)),
            Some(format!("…{}", "x".repeat(6)))
        );
        assert_eq!(
            redacted_request_id(&"x".repeat(MAX_REQUEST_ID_LEN + 1)),
            None
        );
    }

    #[test]
    fn error_categories_cover_auth_rate_limit_parameter_other() {
        assert_eq!(
            classify_error_code("AuthFailure.SecretIdNotFound"),
            CdnErrorCategory::Auth
        );
        assert_eq!(
            classify_error_code("UnauthorizedOperation"),
            CdnErrorCategory::Auth
        );
        assert_eq!(
            classify_error_code("SignatureDoesNotMatch"),
            CdnErrorCategory::Auth
        );
        assert_eq!(
            classify_error_code("RequestLimitExceeded"),
            CdnErrorCategory::RateLimited
        );
        assert_eq!(
            classify_error_code("LimitExceeded"),
            CdnErrorCategory::RateLimited
        );
        assert_eq!(
            classify_error_code("InvalidParameterValue.Domain"),
            CdnErrorCategory::Parameter
        );
        assert_eq!(
            classify_error_code("MissingParameter"),
            CdnErrorCategory::Parameter
        );
        assert_eq!(
            classify_error_code("InternalError"),
            CdnErrorCategory::Other
        );
        assert_eq!(
            classify_error_code("SomethingArbitrary"),
            CdnErrorCategory::Other
        );
        assert_eq!(CdnErrorCategory::Auth.label(), "鉴权");
        assert_eq!(CdnErrorCategory::RateLimited.label(), "限流");
        assert_eq!(CdnErrorCategory::Parameter.label(), "参数");
        assert_eq!(CdnErrorCategory::Other.label(), "其他");
    }

    #[test]
    fn rejection_reports_only_safe_category_and_redacted_request_id() {
        let serialized = json!({
            "Response": {
                "Error": {
                    "Code": "InvalidParameter.Domain",
                    "Message": "raw-detail https://cdn.tencentcloudapi.com/?token=secret"
                },
                "RequestId": "req-1234567890"
            }
        })
        .to_string();
        match parse_cdn_response(400, serialized.as_bytes()).unwrap_err() {
            StorageError::Api { status, message } => {
                assert_eq!(status, 400);
                assert!(message.contains("参数"));
                assert!(message.ends_with("RequestId=…567890"));
                assert!(!message.contains("raw-detail"));
                assert!(!message.contains("https://"));
                assert!(!message.contains("InvalidParameter"));
                assert!(!message.contains("req-1234567890"));
                assert!(!message.contains("secret"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn explicit_error_code_preserves_http_status_including_5xx() {
        let serialized = json!({
            "Response": {
                "Error": { "Code": "AuthFailure.SignatureFailure", "Message": "bad sign" },
                "RequestId": "req-1234567890"
            }
        })
        .to_string();
        match parse_cdn_response(200, serialized.as_bytes()).unwrap_err() {
            StorageError::Api { status, message } => {
                assert_eq!(status, 200);
                assert!(message.contains("鉴权"));
                assert!(message.ends_with("RequestId=…567890"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        let serialized = json!({
            "Response": {
                "Error": { "Code": "InternalError", "Message": "sensitive" },
                "RequestId": "req-1234567890"
            }
        })
        .to_string();
        match parse_cdn_response(503, serialized.as_bytes()).unwrap_err() {
            StorageError::Api { status, message } => {
                assert_eq!(status, 503);
                assert!(message.contains("其他"));
                assert!(message.ends_with("RequestId=…567890"));
                assert!(!message.contains("sensitive"));
                assert!(!message.contains("InternalError"));
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn unsafe_or_missing_request_id_is_omitted() {
        let long = "x".repeat(MAX_REQUEST_ID_LEN + 1);
        for rid in [
            "abc def".to_string(),
            "<script>alert(1)</script>".to_string(),
            "req-with-newline\nAuthorization: secret".to_string(),
            long,
            "".to_string(),
        ] {
            let serialized = json!({
                "Response": {
                    "Error": { "Code": "InternalError", "Message": "raw" },
                    "RequestId": rid
                }
            })
            .to_string();
            match parse_cdn_response(500, serialized.as_bytes()).unwrap_err() {
                StorageError::Api { status, message } => {
                    assert_eq!(status, 500);
                    assert!(message.contains("其他"));
                    assert!(!message.contains("RequestId"));
                    assert!(!message.contains("Authorization"));
                }
                other => panic!("unexpected error: {other:?}"),
            }
        }
    }

    #[test]
    fn ambiguous_failures_are_not_reported_as_rejections() {
        let cases: &[(u16, &[u8])] = &[
            (500, &b"<html>gateway error secret</html>"[..]),
            (502, &br#"{"Response":{"Message":"no error code"}}"#[..]),
            (400, &b"not json secret-token"[..]),
            (
                403,
                &br#"{"Response":{"Error":{"Code":7},"RequestId":"req-1"}}"#[..],
            ),
            (
                403,
                &br#"{"Response":{"Error":{"Code":""},"RequestId":"req-1"}}"#[..],
            ),
            (
                200,
                &br#"{"Response":{"Error":{"Message":"no code"},"RequestId":"req-1"}}"#[..],
            ),
            (200, &b"not json secret"[..]),
            (302, &b""[..]),
        ];
        for &(status, body) in cases {
            match parse_cdn_response(status, body).unwrap_err() {
                StorageError::InvalidResponse(message) => {
                    assert!(!message.contains("secret"), "不应回显原始响应");
                    assert!(!message.contains("gateway"), "不应回显原始响应");
                    assert!(!message.contains("not json"), "不应回显原始响应");
                }
                other => panic!("模糊失败不应判为服务端拒绝: {other:?}"),
            }
        }
    }

    #[test]
    fn success_returns_response_object_only() {
        let body = br#"{"Response":{"Domains":[{"Domain":"example.com"}],"RequestId":"req-1"},"Extra":"ignored"}"#;
        let value = parse_cdn_response(200, body).unwrap();
        assert_eq!(
            value,
            json!({"Domains": [{"Domain": "example.com"}], "RequestId": "req-1"})
        );

        assert!(parse_cdn_response(200, br#"{"Response":[]}"#).is_err());
        assert!(parse_cdn_response(200, br#"{"Other":{}}"#).is_err());
        assert!(parse_cdn_response(200, br#"{"Response":null}"#).is_err());
    }

    #[tokio::test]
    async fn cdn_api_blocks_network_in_test_mode() {
        let provider = provider_for("http://127.0.0.1:9");
        let error = provider
            .cdn_api("DescribeDomains", json!({}))
            .await
            .unwrap_err();
        match error {
            StorageError::InvalidInput(message) => {
                assert!(message.contains("测试模式"), "实际提示: {message}");
            }
            other => panic!("测试模式必须拒绝 CDN 请求，实际 {other:?}"),
        }
    }

    #[tokio::test]
    async fn cdn_api_rejects_actions_outside_allowlist_before_network() {
        let provider = provider_for("http://127.0.0.1:9");
        for action in [
            "DeleteCdnDomain",
            "",
            "DescribeDomains ",
            "PurgeUrlsCache\n",
        ] {
            let error = provider.cdn_api(action, json!({})).await.unwrap_err();
            assert!(
                matches!(error, StorageError::InvalidInput(_)),
                "不允许的 Action 必须被拒绝: {action:?}"
            );
        }
    }
}
