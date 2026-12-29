//! Aliyun OSS Provider
//!
//! 签名：OSS Signature V1（Header `Authorization: OSS AK:sig`）。
//! 列举空间走 `GET /`（GetService）；对象操作走 virtual-hosted
//! `https://{bucket}.{location}.aliyuncs.com/{key}`。
//! 测试可用 [`AliyunProvider::with_endpoint`] 指向本地 mock（path-style）。

mod sign;

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use object_storage_core::{ByteProgress, StorageError, StorageProvider};
use object_storage_domain::{
    Bucket, CloudObject, ListObjectsRequest, ListingEntry, ObjectPage, ProviderKind,
};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, DATE, HeaderName};

pub use sign::AliyunCredential;

/// 列举空间用地域入口（GetService 在各 region 均可列出账号下全部 Bucket）
const DEFAULT_SERVICE_ENDPOINT: &str = "https://oss-cn-hangzhou.aliyuncs.com";
const DEFAULT_LOCATION: &str = "oss-cn-hangzhou";

pub struct AliyunProvider {
    http: reqwest::Client,
    download_http: reqwest::Client,
    upload_http: reqwest::Client,
    cred: AliyunCredential,
    service_base: reqwest::Url,
    /// 测试：所有请求打到 service_base（path-style），跳过 GetBucketLocation
    test_mode: bool,
}

impl AliyunProvider {
    pub fn new(cred: AliyunCredential) -> Self {
        Self::with_endpoint(cred, DEFAULT_SERVICE_ENDPOINT).expect("内置端点 URL 必然合法")
    }

    pub fn with_endpoint(cred: AliyunCredential, service_base: &str) -> Result<Self, StorageError> {
        let service_base = reqwest::Url::parse(service_base)
            .map_err(|e| StorageError::InvalidInput(format!("OSS 端点不合法: {e}")))?;
        let test_mode = service_base.host_str() == Some("127.0.0.1")
            || service_base.host_str() == Some("localhost");
        let http = reqwest::Client::builder()
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .http1_only()
            .use_rustls_tls()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        // 下载不设总超时（大文件耗时不可预估），但响应体必须有读停滞超时；
        // 上传的停滞由进展看门狗（with_stall_timeout）负责——不能给上传客户端
        // 设 read_timeout，否则超过 60 秒的大文件上传会被误杀。
        let download_http = reqwest::Client::builder()
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .http1_only()
            .use_rustls_tls()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        let upload_http = reqwest::Client::builder()
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .http1_only()
            .use_rustls_tls()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        Ok(Self {
            http,
            download_http,
            upload_http,
            cred,
            service_base,
            test_mode,
        })
    }

    /// 同时发送 `Date` 与 `x-oss-date`（同一 GMT 字符串）。
    /// 实测 OSS 服务端 StringToSign 的 Date 行仍填该时间，并且把 `x-oss-date`
    /// 列入 CanonicalizedOSSHeaders；Date 留空会 SignatureDoesNotMatch。
    fn signed_headers(
        &self,
        method: &str,
        content_type: &str,
        resource: &str,
    ) -> Result<(String, String), StorageError> {
        self.signed_headers_for(method, content_type, resource, false)
    }

    fn signed_headers_for(
        &self,
        method: &str,
        content_type: &str,
        resource: &str,
        create_only: bool,
    ) -> Result<(String, String), StorageError> {
        let date = sign::http_gmt(SystemTime::now())?;
        let mut oss_headers = format!("x-oss-date:{date}\n");
        if create_only {
            oss_headers.push_str("x-oss-forbid-overwrite:true\n")
        }
        let sts = sign::string_to_sign(method, "", content_type, &date, &oss_headers, resource);
        let auth = sign::authorization(&self.cred, &sts);
        Ok((date, auth))
    }

    async fn bucket_location(&self, bucket: &str) -> Result<String, StorageError> {
        validate_bucket_name(bucket)?;
        if self.test_mode {
            return Ok(DEFAULT_LOCATION.to_string());
        }
        // 三级域名 + 地域标准 Host：`{bucket}.oss-cn-xxx.aliyuncs.com/?location`
        // path-style 会被拒（must use OSS third level domain）；
        // `{bucket}.oss.aliyuncs.com` 也会被拒（Your host is invalid）。
        let mut url = self.service_base.clone();
        let Some(svc_host) = url.host_str().map(str::to_string) else {
            return Err(StorageError::InvalidInput("OSS 端点缺少 host".into()));
        };
        url.set_host(Some(&format!("{bucket}.{svc_host}")))
            .map_err(|e| StorageError::InvalidInput(format!("location host 不合法: {e}")))?;
        url.set_path("/");
        url.set_query(Some("location"));
        let resource = sign::canonicalized_resource(bucket, None, &[("location", "")]);
        let (date, auth) = self.signed_headers("GET", "", &resource)?;
        let resp = self
            .http
            .get(url)
            .header(DATE, date.clone())
            .header(HeaderName::from_static("x-oss-date"), date.clone())
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("bucket_location: {e}")))?;
        let resp = self.check_status(resp, "bucket_location").await?;
        let text = text_or_invalid(resp, "bucket_location").await?;
        let loc = xml_first(&text, "LocationConstraint").unwrap_or_default();
        let location = if loc.is_empty() {
            DEFAULT_LOCATION.to_string()
        } else if loc.starts_with("oss-") {
            loc
        } else {
            format!("oss-{loc}")
        };
        validate_region_name(&location)?;
        Ok(location)
    }

    fn object_url(
        &self,
        bucket: &str,
        location: &str,
        key: &str,
    ) -> Result<reqwest::Url, StorageError> {
        let location = if location.is_empty() {
            DEFAULT_LOCATION
        } else {
            location
        };
        validate_bucket_name(bucket)?;
        validate_region_name(location)?;
        if self.test_mode {
            let mut url = self.service_base.clone();
            let path = if key.is_empty() {
                format!("/{bucket}")
            } else {
                format!("/{bucket}/{}", sign::percent_encode_path(key))
            };
            url.set_path(&path);
            url.set_query(None);
            return Ok(url);
        }
        let host = format!("{bucket}.{location}.aliyuncs.com");
        let mut url = reqwest::Url::parse(&format!("https://{host}"))
            .map_err(|e| StorageError::InvalidInput(format!("对象 URL 不合法: {e}")))?;
        url.set_path(&format!("/{}", sign::percent_encode_path(key)));
        Ok(url)
    }

    async fn check_status(
        &self,
        resp: reqwest::Response,
        context: &str,
    ) -> Result<reqwest::Response, StorageError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let code = status.as_u16();
        let body = resp.text().await.unwrap_or_default();
        eprintln!(
            "[aliyun] {context} HTTP {code} body={}",
            truncate(&body, 800)
        );
        let oss_code = xml_first(&body, "Code").unwrap_or_default();
        let message = xml_first(&body, "Message")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                if code == 403 && body.contains("403 Forbidden") {
                    return "OSS 拒绝访问，通常是 Bucket 权限、Endpoint 区域或账号授权不匹配"
                        .into();
                }
                if oss_code.is_empty() {
                    truncate(&body, 300)
                } else {
                    oss_code.clone()
                }
            });
        if oss_code == "SignatureDoesNotMatch" || oss_code == "InvalidAccessKeyId" {
            let mut detail = format!("{context}: [{oss_code}] {message}");
            if let Some(sts) = xml_first(&body, "StringToSign") {
                detail.push_str(&format!("；服务端 StringToSign=[{sts}]"));
            }
            return Err(StorageError::Auth(detail));
        }
        if oss_code == "AccessDenied" || code == 403 {
            if message.contains("ListBuckets")
                || xml_first(&body, "AuthAction").as_deref() == Some("oss:ListBuckets")
            {
                return Err(StorageError::InvalidInput(
                    "无法自动列举空间（当前账号缺少 oss:ListBuckets 权限）。请为 RAM 子账号补上该权限后重试"
                        .into(),
                ));
            }
            return Err(StorageError::Api {
                status: code,
                message: format!("{context}: {message}"),
            });
        }
        if code == 401 {
            return Err(StorageError::Auth(format!("{context}: {message}")));
        }
        if code == 503 || code == 429 {
            return Err(StorageError::RateLimited(format!("{context}: {message}")));
        }
        Err(StorageError::Api {
            status: code,
            message: format!("{context}: {message}"),
        })
    }
}

impl std::fmt::Debug for AliyunProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AliyunProvider")
            .field("cred", &self.cred)
            .field("service_base", &self.service_base.as_str())
            .field("test_mode", &self.test_mode)
            .finish()
    }
}

impl StorageProvider for AliyunProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Aliyun
    }

    async fn list_buckets(&self) -> Result<Vec<Bucket>, StorageError> {
        let resource = sign::canonicalized_resource("", None, &[]);
        let mut buckets = Vec::new();
        let mut marker: Option<String> = None;
        // GetService 每页最多 100 个 Bucket，超出时 IsTruncated=true + NextMarker；
        // 不翻页的话第 101 个起的空间永远不会出现在侧栏。页数上限防服务端异常死循环。
        for _ in 0..1000 {
            let (date, auth) = self.signed_headers("GET", "", &resource)?;
            let mut url = self.service_base.clone();
            url.set_path("/");
            url.set_query(None);
            if let Some(marker) = &marker {
                url.query_pairs_mut().append_pair("marker", marker);
            }
            let resp = self
                .http
                .get(url)
                .header(DATE, date.clone())
                .header(HeaderName::from_static("x-oss-date"), date.clone())
                .header(AUTHORIZATION, auth)
                .send()
                .await
                .map_err(|e| StorageError::Network(format!("list_buckets: {e}")))?;
            let resp = self.check_status(resp, "list_buckets").await?;
            let text = text_or_invalid(resp, "list_buckets").await?;
            for block in xml_blocks(&text, "Bucket") {
                let Some(name) = xml_first(&block, "Name") else {
                    continue;
                };
                let region = xml_first(&block, "Location");
                buckets.push(Bucket {
                    name,
                    kind: ProviderKind::Aliyun,
                    region,
                });
            }
            let truncated = xml_first(&text, "IsTruncated").is_some_and(|v| v == "true");
            let next = xml_first(&text, "NextMarker").filter(|m| !m.is_empty());
            match (truncated, next) {
                (true, Some(next)) if marker.as_deref() != Some(next.as_str()) => {
                    marker = Some(next);
                }
                _ => return Ok(buckets),
            }
        }
        Err(StorageError::InvalidResponse(
            "list_buckets: 翻页超过上限，疑似服务端返回异常".into(),
        ))
    }

    async fn list_objects(&self, request: ListObjectsRequest) -> Result<ObjectPage, StorageError> {
        if request.bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if request.limit == 0 {
            return Err(StorageError::InvalidInput("limit 必须大于 0".into()));
        }
        let location = match request.region.as_deref().filter(|s| !s.is_empty()) {
            Some(region) => {
                if region.starts_with("oss-") {
                    region.to_string()
                } else {
                    format!("oss-{region}")
                }
            }
            None => self.bucket_location(&request.bucket).await?,
        };
        let mut url = self.object_url(&request.bucket, &location, "")?;
        let mut sub: Vec<(String, String)> = Vec::new();
        if let Some(prefix) = &request.prefix {
            sub.push(("prefix".into(), prefix.clone()));
        }
        if let Some(delimiter) = &request.delimiter {
            sub.push(("delimiter".into(), delimiter.clone()));
        }
        if let Some(marker) = &request.marker {
            sub.push(("marker".into(), marker.clone()));
        }
        sub.push(("max-keys".into(), request.limit.to_string()));
        // 让服务端 return 编码后的 Key/Prefix/NextMarker：XML 1.0 非法控制字符
        // 不再让整页列举失败；解析侧统一 percent-decode（见 parse_list_bucket）。
        sub.push(("encoding-type".into(), "url".into()));
        // ListObjects 的 prefix/delimiter/marker/max-keys 是普通查询参数，不属于 OSS V1
        // CanonicalizedResource 的 subresource；服务端 StringToSign 只使用 `/{bucket}/`。
        let resource = sign::canonicalized_resource(&request.bucket, None, &[]);
        let mut pairs: Vec<(&str, String)> = sub
            .iter()
            .map(|(k, v)| (k.as_str(), sign::percent_encode_path(v)))
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0));
        let qs = pairs
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("&");
        url.set_query(Some(&qs));
        let (date, auth) = self.signed_headers("GET", "", &resource)?;
        let resp = self
            .http
            .get(url)
            .header(DATE, date.clone())
            .header(HeaderName::from_static("x-oss-date"), date.clone())
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("list_objects: {e}")))?;
        let resp = self.check_status(resp, "list_objects").await?;
        let text = text_or_invalid(resp, "list_objects").await?;
        parse_list_bucket(&text)
    }

    async fn stage_download(
        &self,
        bucket: &str,
        key: &str,
        dest: &Path,
        plan: &object_storage_core::DownloadPlan,
        progress: Option<ByteProgress>,
    ) -> Result<object_storage_core::StagedDownload, StorageError> {
        if bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if key.is_empty() {
            return Err(StorageError::InvalidInput("key 不能为空".into()));
        }
        if let Some(message) = object_storage_core::dot_segment_error(key) {
            return Err(StorageError::InvalidInput(message));
        }
        let location = self.bucket_location(bucket).await?;
        let url = self.object_url(bucket, &location, key)?;
        let resource = sign::canonicalized_resource(bucket, Some(key), &[]);
        let (date, auth) = self.signed_headers("GET", "", &resource)?;
        let resp = self
            .download_http
            .get(url)
            .header(DATE, date.clone())
            .header(HeaderName::from_static("x-oss-date"), date.clone())
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("download_object: {e}")))?;
        let resp = self.check_status(resp, "download_object").await?;
        object_storage_core::StagedDownload::receive(resp, dest, plan, progress).await
    }

    async fn upload_open_file(
        &self,
        bucket: &str,
        key: &str,
        file: tokio::fs::File,
        create_only: bool,
        progress: Option<ByteProgress>,
        commit: object_storage_core::UploadCommit,
    ) -> Result<u64, StorageError> {
        if bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if key.is_empty() {
            return Err(StorageError::InvalidInput("key 不能为空".into()));
        }
        if let Some(message) = object_storage_core::dot_segment_error(key) {
            return Err(StorageError::InvalidInput(message));
        }
        let upload = object_storage_core::UploadBody::new(file, progress, commit).await?;
        let file_len = upload.size();
        let location = self.bucket_location(bucket).await?;
        let url = self.object_url(bucket, &location, key)?;
        let resource = sign::canonicalized_resource(bucket, Some(key), &[]);
        let content_type = "application/octet-stream";
        let (date, auth) = self.signed_headers_for("PUT", content_type, &resource, create_only)?;
        let resp = upload
            .send(|body| {
                let mut request = self
                    .upload_http
                    .put(url)
                    .header(DATE, date.clone())
                    .header("x-oss-date", date)
                    .header(CONTENT_TYPE, content_type)
                    .header(AUTHORIZATION, auth)
                    .header(reqwest::header::CONTENT_LENGTH, file_len);
                if create_only {
                    request = request.header("x-oss-forbid-overwrite", "true")
                }
                Ok(request.body(body))
            })
            .await?;
        let context = if create_only && resp.status().as_u16() == 409 {
            "云端目标已存在或发生写入冲突，请刷新后重新选择名称"
        } else {
            "upload_object"
        };
        self.check_status(resp, context).await?;
        Ok(file_len)
    }

    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), StorageError> {
        if bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if key.is_empty() {
            return Err(StorageError::InvalidInput("key 不能为空".into()));
        }
        if let Some(message) = object_storage_core::dot_segment_error(key) {
            return Err(StorageError::InvalidInput(message));
        }
        let location = self.bucket_location(bucket).await?;
        let url = self.object_url(bucket, &location, key)?;
        let resource = sign::canonicalized_resource(bucket, Some(key), &[]);
        let (date, auth) = self.signed_headers("DELETE", "", &resource)?;
        let resp = self
            .http
            .delete(url)
            .header(DATE, date.clone())
            .header(HeaderName::from_static("x-oss-date"), date.clone())
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("delete_object: {e}")))?;
        let _resp = self.check_status(resp, "delete_object").await?;
        Ok(())
    }

    async fn signed_get_url(
        &self,
        bucket: &str,
        key: &str,
        ttl_secs: u64,
    ) -> Result<String, StorageError> {
        if bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if key.is_empty() {
            return Err(StorageError::InvalidInput("key 不能为空".into()));
        }
        if let Some(message) = object_storage_core::dot_segment_error(key) {
            return Err(StorageError::InvalidInput(message));
        }
        if ttl_secs == 0 {
            return Err(StorageError::InvalidInput("ttl_secs 必须大于 0".into()));
        }
        let location = self.bucket_location(bucket).await?;
        let mut url = self.object_url(bucket, &location, key)?;
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| StorageError::InvalidInput(format!("signed_get_url: 系统时间异常: {e}")))?
            .as_secs()
            + ttl_secs;
        let resource = sign::canonicalized_resource(bucket, Some(key), &[]);
        let sts = sign::string_to_sign("GET", "", "", &expires.to_string(), "", &resource);
        let sig = sign::signature_only(&self.cred, &sts);
        let query = format!(
            "OSSAccessKeyId={}&Expires={expires}&Signature={}",
            sign::percent_encode_query(self.cred.access_key()),
            sign::percent_encode_query(&sig)
        );
        url.set_query(Some(&query));
        Ok(url.to_string())
    }
}

async fn text_or_invalid(resp: reqwest::Response, context: &str) -> Result<String, StorageError> {
    resp.text()
        .await
        .map_err(|e| StorageError::InvalidResponse(format!("{context}: 读取响应失败: {e}")))
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// OSS Bucket 名（主机标签）白名单：只允许 `[a-z0-9-]+`，拒绝点/斜杠/大写等
/// 可改变主机名的字符；短于标准 3 字符也放行（测试与历史 mock 使用 b1）。
fn validate_bucket_name(bucket: &str) -> Result<(), StorageError> {
    if !bucket.is_empty()
        && bucket
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(())
    } else {
        Err(StorageError::InvalidInput(format!(
            "OSS Bucket 名 `{bucket}` 不合法：只允许小写字母、数字与中划线（[a-z0-9-]+）"
        )))
    }
}

/// 地域（Location/oss-xxx）同样是主机名的一部分：相同白名单挡住注入。
fn validate_region_name(region: &str) -> Result<(), StorageError> {
    if !region.is_empty()
        && region
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(())
    } else {
        Err(StorageError::InvalidInput(format!(
            "OSS 地域 `{region}` 不合法：只允许小写字母、数字与中划线（[a-z0-9-]+）"
        )))
    }
}

/// 单遍 XML 实体解码：扫到 `&` 后**一次**匹配一个命名实体，`&amp;` 与其它
/// 实体同轮竞争——`&amp;lt;` 解成字面 `&lt;`，不会先解 `&amp;` 再把结果
/// 又当实体解一次（双重解码会让 UI 拿到错误的 key，后续操作打到别的对象上）。
fn xml_unescape(s: &str) -> String {
    const ENTITIES: [(&str, &str); 5] = [
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&apos;", "'"),
        ("&amp;", "&"),
    ];
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        match ENTITIES.iter().find(|(name, _)| rest.starts_with(name)) {
            Some((name, value)) => {
                out.push_str(value);
                rest = &rest[name.len()..];
            }
            None => {
                if let Some(ch) = numeric_entity_at(rest) {
                    out.push(ch);
                    // `&#...;` 全是 ASCII，按字节推进即可
                    let semi = rest.find(';').expect("numeric_entity_at 已确认 ;");
                    rest = &rest[semi + 1..];
                } else {
                    // 不认识的实体（或孤立 `&`）按字面保留，不做猜测
                    out.push('&');
                    rest = &rest[1..];
                }
            }
        }
    }
    out.push_str(rest);
    out
}

/// 解析当前位置的 `&#NN;` / `&#xNN;` 数字字符引用（只解一次，不递归）。
fn numeric_entity_at(s: &str) -> Option<char> {
    let body = s.strip_prefix("&#")?;
    let semi = body.find(';')?;
    if semi == 0 || semi > 9 {
        return None;
    }
    let digits = &body[..semi];
    let code = if let Some(hex) = digits
        .strip_prefix('x')
        .or_else(|| digits.strip_prefix('X'))
    {
        u32::from_str_radix(hex, 16).ok()?
    } else {
        digits.parse::<u32>().ok()?
    };
    char::from_u32(code)
}

/// `encoding-type=url` 响应字段的 percent-decode（不把 `+` 当空格；`+` 在
/// URL 路径/查询编码语义下是字面加号，只有表单编码才是空格）。
fn decode_list_field(value: String) -> String {
    percent_encoding::percent_decode_str(&value)
        .decode_utf8_lossy()
        .into_owned()
}

fn xml_first(hay: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = hay.find(&open)? + open.len();
    let end = hay[start..].find(&close)? + start;
    Some(xml_unescape(&hay[start..end]))
}

fn xml_blocks(hay: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut rest = hay;
    while let Some(i) = rest.find(&open) {
        let start = i + open.len();
        let Some(rel_end) = rest[start..].find(&close) else {
            break;
        };
        out.push(rest[start..start + rel_end].to_string());
        rest = &rest[start + rel_end + close.len()..];
    }
    out
}

fn parse_rfc3339_millis(value: &str) -> i64 {
    // 2024-06-04T16:29:00.000Z / 2024-06-04T16:29:00Z
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() < 19 || !trimmed.is_ascii() {
        return 0; // 非 ASCII 时按字节切片会落在字符边界中间而 panic
    }
    let parse_u = |s: &str| s.parse::<i64>().unwrap_or(0);
    let year = parse_u(&trimmed[0..4]);
    let month = parse_u(&trimmed[5..7]);
    let day = parse_u(&trimmed[8..10]);
    let hour = parse_u(&trimmed[11..13]);
    let min = parse_u(&trimmed[14..16]);
    let sec = parse_u(&trimmed[17..19]);
    days_from_civil(year, month, day) * 86_400_000 + (hour * 3600 + min * 60 + sec) * 1000
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_list_bucket(text: &str) -> Result<ObjectPage, StorageError> {
    let truncated = match xml_first(text, "IsTruncated").as_deref() {
        Some(value) if value.eq_ignore_ascii_case("true") => true,
        Some(value) if value.eq_ignore_ascii_case("false") => false,
        _ => {
            return Err(StorageError::InvalidResponse(
                "列举结果缺少有效的分页状态".into(),
            ));
        }
    };
    if !text.contains("</ListBucketResult>")
        || text.matches("<Contents>").count() != text.matches("</Contents>").count()
    {
        return Err(StorageError::InvalidResponse("对象列表响应不完整".into()));
    }
    let mut entries = Vec::new();
    for block in xml_blocks(text, "Contents") {
        let key = xml_first(&block, "Key")
            .map(decode_list_field)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| StorageError::InvalidResponse("列表项缺少对象名称".into()))?;
        let size = xml_first(&block, "Size")
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| StorageError::InvalidResponse("列表项缺少有效大小".into()))?;
        let etag = xml_first(&block, "ETag").map(|s| s.trim_matches('"').to_string());
        let put_time_millis = xml_first(&block, "LastModified")
            .map(|s| parse_rfc3339_millis(&s))
            .unwrap_or(0);
        entries.push(ListingEntry::Object(CloudObject {
            key,
            size,
            mime_type: xml_first(&block, "Type"),
            etag,
            put_time_millis,
        }));
    }
    for prefix in xml_blocks(text, "CommonPrefixes") {
        if let Some(p) = xml_first(&prefix, "Prefix").map(decode_list_field) {
            entries.push(ListingEntry::CommonPrefix(p));
        }
    }
    let next_marker = if truncated {
        Some(
            xml_first(text, "NextMarker")
                .filter(|s| !s.is_empty())
                .map(decode_list_field)
                .ok_or_else(|| {
                    StorageError::InvalidResponse(
                        "列表未结束但缺少下一页标记，无法确认列举完整".into(),
                    )
                })?,
        )
    } else {
        None
    };
    Ok(ObjectPage {
        entries,
        next_marker,
    })
}

#[cfg(test)]
mod tests {
    /// XML 实体只解一次：字面 `&amp;lt;` 解完应是 `&lt;`，不是被二次解码成 `<`——
    /// 否则 UI 拿到错误 key，后续下载/删除打到别的对象上。
    #[test]
    fn xml_unescape_decodes_entities_exactly_once() {
        assert_eq!(xml_unescape("&amp;lt;"), "&lt;");
        assert_eq!(xml_unescape("a &lt; b &amp;&amp; c"), "a < b && c");
        assert_eq!(
            xml_unescape("stray &unknown; & tail"),
            "stray &unknown; & tail"
        );
        assert_eq!(xml_unescape("a&#13;b&#x0A;c"), "a\rb\nc");
        assert_eq!(xml_unescape("&amp;#13;"), "&#13;");
    }

    #[test]
    fn bucket_and_region_whitelist_blocks_host_injection() {
        assert!(validate_bucket_name("assets-prod").is_ok());
        assert!(validate_bucket_name("bad.bucket").is_err());
        assert!(validate_bucket_name("Bad_Bucket").is_err());
        assert!(validate_region_name("oss-cn-shanghai").is_ok());
        assert!(validate_region_name("oss-cn-shanghai.evil.com").is_err());
        assert!(validate_region_name("OSS-CN-SHANGHAI").is_err());

        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let mut request = ListObjectsRequest {
            bucket: "bad.bucket".into(),
            prefix: None,
            delimiter: None,
            marker: None,
            limit: 100,
            region: None,
        };
        assert!(matches!(
            tokio().block_on(provider.list_objects(request.clone())),
            Err(StorageError::InvalidInput(_))
        ));
        request.bucket = "b1".into();
        request.region = Some("cn-shanghai.evil.com".into());
        assert!(matches!(
            tokio().block_on(provider.list_objects(request)),
            Err(StorageError::InvalidInput(_))
        ));
    }

    #[test]
    fn list_objects_requests_url_encoding_and_decodes_fields() {
        let body = r#"<ListBucketResult>
            <IsTruncated>true</IsTruncated>
            <NextMarker>dir%2F%E4%B8%AD%20x%0D.txt</NextMarker>
            <Contents><Key>dir%2F%E4%B8%AD%20x%0D.txt</Key><Size>1</Size></Contents>
            <CommonPrefixes><Prefix>dir%2Fsub%2F</Prefix></CommonPrefixes>
        </ListBucketResult>"#;
        let (addr, captured) = spawn_mock(200, body);
        let provider = test_provider(addr);
        let page = tokio()
            .block_on(provider.list_objects(ListObjectsRequest {
                bucket: "b1".into(),
                prefix: None,
                delimiter: Some("/".into()),
                marker: None,
                limit: 100,
                region: None,
            }))
            .unwrap();
        match &page.entries[0] {
            ListingEntry::Object(object) => assert_eq!(object.key, "dir/中 x\r.txt"),
            other => panic!("期望对象，实际 {other:?}"),
        }
        assert!(matches!(
            &page.entries[1],
            ListingEntry::CommonPrefix(prefix) if prefix == "dir/sub/"
        ));
        assert_eq!(page.next_marker.as_deref(), Some("dir/中 x\r.txt"));
        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.contains("encoding-type=url"),
            "request_line={}",
            req.request_line
        );
    }

    #[test]
    fn rfc3339_parser_survives_non_ascii_input() {
        assert_eq!(parse_rfc3339_millis("２０２４-06-04T16:29:00Z现在"), 0);
        assert!(parse_rfc3339_millis("2024-06-04T16:29:00Z") > 0);
    }

    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::{Arc, Mutex};
    use std::thread;

    struct CapturedRequest {
        request_line: String,
        headers: Vec<(String, String)>,
    }

    impl CapturedRequest {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    fn spawn_mock(
        status: u16,
        body: &'static str,
    ) -> (SocketAddr, Arc<Mutex<Option<CapturedRequest>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock");
        let addr = listener.local_addr().expect("mock addr");
        let captured: Arc<Mutex<Option<CapturedRequest>>> = Arc::new(Mutex::new(None));
        let captured_clone = captured.clone();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let n = stream.read(&mut chunk).expect("read request");
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&buf);
            let mut lines = text.split("\r\n");
            let request_line = lines.next().unwrap_or_default().to_string();
            let headers: Vec<(String, String)> = lines
                .by_ref()
                .take_while(|l| !l.is_empty())
                .filter_map(|l| {
                    let (k, v) = l.split_once(": ")?;
                    Some((k.to_string(), v.to_string()))
                })
                .collect();
            if let Some(len) = headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("Content-Length"))
                .and_then(|(_, v)| v.parse::<usize>().ok())
            {
                let header_end = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(0) + 4;
                while buf.len().saturating_sub(header_end) < len {
                    let n = stream.read(&mut chunk).expect("read body");
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
            }
            *captured_clone.lock().unwrap() = Some(CapturedRequest {
                request_line,
                headers,
            });
            let resp = format!(
                "HTTP/1.1 {status} MOCK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).expect("write response");
            stream.flush().expect("flush");
        });
        (addr, captured)
    }

    fn test_provider(addr: SocketAddr) -> AliyunProvider {
        let cred = AliyunCredential::new("test-ak", "test-sk").unwrap();
        let base = format!("http://{addr}");
        AliyunProvider::with_endpoint(cred, &base).unwrap()
    }

    #[test]
    fn create_only_upload_binds_policy_to_request_and_rejects_conflict() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let path =
            std::env::temp_dir().join(format!("stratum-aliyun-commit-{}", std::process::id()));
        std::fs::write(&path, b"upload payload").unwrap();
        for (create_only, status) in [(true, 200), (false, 200), (true, 409)] {
            let (addr, captured) = spawn_mock(status, "{}");
            let provider = test_provider(addr);
            let committed = Arc::new(AtomicUsize::new(0));
            let calls = committed.clone();
            let file = tokio::fs::File::from_std(std::fs::File::open(&path).unwrap());
            let result = tokio().block_on(provider.upload_open_file(
                "b1",
                "a/b.bin",
                file,
                create_only,
                None,
                Arc::new(move |meta| {
                    assert_eq!(meta.len(), 14);
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }),
            ));
            if status == 200 {
                assert_eq!(result.unwrap(), 14)
            } else {
                assert!(
                    matches!(result, Err(StorageError::Api { status: 409, .. })),
                    "{result:?}"
                )
            }
            assert_eq!(committed.load(Ordering::SeqCst), 1);
            let req = captured.lock().unwrap().take().unwrap();
            assert_eq!(
                req.header("x-oss-forbid-overwrite"),
                create_only.then_some("true")
            );
            let date = req.header("x-oss-date").unwrap();
            let extra = if create_only {
                "x-oss-forbid-overwrite:true\n"
            } else {
                ""
            };
            let sts = format!(
                "PUT\n\napplication/octet-stream\n{date}\nx-oss-date:{date}\n{extra}/b1/a/b.bin"
            );
            assert_eq!(
                req.header("Authorization").unwrap(),
                sign::authorization(&provider.cred, &sts)
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn download_folder_lists_flat_pages_with_encoded_cursor() {
        let mut request = ListObjectsRequest::new("b1");
        request.prefix = Some("images/".into());
        request.limit = 1000;
        let (addr, _) = spawn_mock(
            200,
            r#"<ListBucketResult><IsTruncated>true</IsTruncated><NextMarker>page%202</NextMarker><Contents><Key>images%2Fa%2F1.png</Key><Size>4</Size></Contents></ListBucketResult>"#,
        );
        let page = tokio()
            .block_on(test_provider(addr).list_objects(request.clone()))
            .unwrap();
        assert!(
            matches!(&page.entries[..],[ListingEntry::Object(obj)] if obj.key=="images/a/1.png" && obj.size==4)
        );
        assert_eq!(page.next_marker.as_deref(), Some("page 2"));
        request.marker = page.next_marker;
        let (addr, captured) = spawn_mock(
            200,
            r#"<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>images%2Fb%2F1.png</Key><Size>0</Size></Contents></ListBucketResult>"#,
        );
        let page = tokio()
            .block_on(test_provider(addr).list_objects(request))
            .unwrap();
        assert!(!page.has_more());
        assert!(
            matches!(&page.entries[..],[ListingEntry::Object(obj)] if obj.key=="images/b/1.png" && obj.size==0)
        );
        let line = captured.lock().unwrap().take().unwrap().request_line;
        assert!(
            line.contains("prefix=images/")
                && line.contains("marker=page%202")
                && !line.contains("delimiter="),
            "{line}"
        );
    }

    #[test]
    fn download_folder_rejects_incomplete_page() {
        for response in [
            "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>",
            "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>x</Key>",
            "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Size>0</Size></Contents></ListBucketResult>",
        ] {
            assert!(matches!(
                parse_list_bucket(response),
                Err(StorageError::InvalidResponse(_))
            ));
        }
    }

    fn tokio() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn list_buckets_parses_xml_and_signs_v1() {
        let body = r#"<ListAllMyBucketsResult><Buckets><Bucket><Name>assets-prod</Name><Location>oss-cn-shanghai</Location></Bucket></Buckets></ListAllMyBucketsResult>"#;
        let (addr, captured) = spawn_mock(200, body);
        let provider = test_provider(addr);
        let buckets = tokio().block_on(provider.list_buckets()).unwrap();
        assert_eq!(buckets.len(), 1);
        assert_eq!(buckets[0].name, "assets-prod");
        assert_eq!(buckets[0].kind, ProviderKind::Aliyun);
        assert_eq!(buckets[0].region.as_deref(), Some("oss-cn-shanghai"));
        let req = captured.lock().unwrap().take().unwrap();
        assert!(req.request_line.starts_with("GET / "));
        let auth = req.header("Authorization").expect("必须带 OSS 签名");
        assert!(auth.starts_with("OSS test-ak:"));
        let date = req.header("x-oss-date").expect("必须带 x-oss-date");
        let expected = sign::authorization(
            &AliyunCredential::new("test-ak", "test-sk").unwrap(),
            &sign::string_to_sign("GET", "", "", date, &format!("x-oss-date:{date}\n"), "/"),
        );
        assert_eq!(auth, expected);
    }

    #[test]
    fn list_objects_parses_contents_and_prefixes() {
        let body = r#"<ListBucketResult>
            <IsTruncated>false</IsTruncated>
            <Contents><Key>a.txt</Key><Size>12</Size><ETag>"abc"</ETag><LastModified>2024-06-04T16:29:00.000Z</LastModified></Contents>
            <CommonPrefixes><Prefix>dir/</Prefix></CommonPrefixes>
        </ListBucketResult>"#;
        let (addr, captured) = spawn_mock(200, body);
        let provider = test_provider(addr);
        let page = tokio()
            .block_on(provider.list_objects(ListObjectsRequest {
                bucket: "b1".into(),
                prefix: None,
                delimiter: Some("/".into()),
                marker: None,
                limit: 100,
                region: None,
            }))
            .unwrap();
        assert_eq!(page.entries.len(), 2);
        match &page.entries[0] {
            ListingEntry::Object(o) => {
                assert_eq!(o.key, "a.txt");
                assert_eq!(o.size, 12);
                assert_eq!(o.etag.as_deref(), Some("abc"));
                assert!(o.put_time_millis > 0);
            }
            other => panic!("期望对象，实际 {other:?}"),
        }
        assert!(matches!(&page.entries[1], ListingEntry::CommonPrefix(p) if p == "dir/"));
        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.contains("GET /b1?"),
            "request_line={}",
            req.request_line
        );
        assert!(req.request_line.contains("delimiter=/"));
        assert!(req.request_line.contains("max-keys=100"));
        let auth = req.header("Authorization").unwrap();
        let date = req.header("x-oss-date").unwrap();
        let resource = sign::canonicalized_resource("b1", None, &[]);
        let expected = sign::authorization(
            &AliyunCredential::new("test-ak", "test-sk").unwrap(),
            &sign::string_to_sign(
                "GET",
                "",
                "",
                date,
                &format!("x-oss-date:{date}\n"),
                &resource,
            ),
        );
        assert_eq!(auth, expected);
    }

    #[test]
    fn delete_object_sends_signed_delete() {
        let (addr, captured) = spawn_mock(204, "");
        let provider = test_provider(addr);
        tokio()
            .block_on(provider.delete_object("b1", "a/b"))
            .unwrap();
        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.starts_with("DELETE /b1/a/b "),
            "request_line={}",
            req.request_line
        );
        let auth = req.header("Authorization").unwrap();
        let date = req.header("x-oss-date").unwrap();
        let resource = sign::canonicalized_resource("b1", Some("a/b"), &[]);
        let expected = sign::authorization(
            &AliyunCredential::new("test-ak", "test-sk").unwrap(),
            &sign::string_to_sign(
                "DELETE",
                "",
                "",
                date,
                &format!("x-oss-date:{date}\n"),
                &resource,
            ),
        );
        assert_eq!(auth, expected);
    }

    #[test]
    fn signed_get_url_embeds_expires_and_signature() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let url = tokio()
            .block_on(provider.signed_get_url("b1", "a b/中文.png", 3600))
            .unwrap();
        assert!(
            url.contains("/b1/a%20b/%E4%B8%AD%E6%96%87.png?"),
            "url={url}"
        );
        assert!(url.contains("OSSAccessKeyId=test-ak"));
        assert!(url.contains("Expires="));
        assert!(url.contains("Signature="));
        assert!(!url.contains(' '), "url={url}");
        assert!(!url.contains("中文"), "url={url}");
    }

    #[test]
    fn signed_get_url_rejects_zero_ttl() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let err = tokio()
            .block_on(provider.signed_get_url("b1", "a", 0))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)), "实际 {err:?}");
    }

    #[test]
    fn download_forbidden_html_reports_actionable_message() {
        let body =
            "<html><head><title>403 Forbidden</title></head><body>403 Forbidden</body></html>";
        let (addr, _captured) = spawn_mock(403, body);
        let provider = test_provider(addr);
        let dest = std::env::temp_dir().join(format!(
            "cloudstorage-aliyun-forbidden-{}",
            std::process::id()
        ));

        let err = tokio()
            .block_on(provider.download_object_to_file("b1", "k", &dest, None))
            .unwrap_err();
        match err {
            StorageError::Api { status, message } => {
                assert_eq!(status, 403);
                assert!(message.contains("OSS 拒绝访问"), "实际: {message}");
                assert!(!message.contains("<html>"), "不应把 HTML 原样展示给用户");
            }
            other => panic!("应报 Api 错误，实际 {other:?}"),
        }
    }

    #[test]
    fn delete_rejects_empty_key() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let err = tokio()
            .block_on(provider.delete_object("b1", ""))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)));
    }

    #[test]
    fn parse_rfc3339_known_instant() {
        // 2024-06-04T16:29:00Z
        let millis = parse_rfc3339_millis("2024-06-04T16:29:00.000Z");
        assert_eq!(millis, 1_717_518_540_000);
    }
}
