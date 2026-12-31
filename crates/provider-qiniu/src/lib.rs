//! Qiniu Kodo Provider
//!
//! API 核对自官方 SDK 生成代码（qiniu-apis 0.2.4）：
//! - 列举空间：UC 服务 `GET /buckets`，V2 签名，返回 bucket 名字符串数组
//! - 列举文件：RSF 服务 `GET /list?bucket=&marker=&limit=&prefix=&delimiter=`，
//!   V2 签名，返回 `{marker, items[key,hash,fsize,mimeType,lastModify,type,status],
//!   commonPrefixes}`；`lastModify` 单位为 100ns，这里统一换算为毫秒
//! - limit 合法范围 1–1000
//!
//! 默认端点（官方文档）：UC `https://uc.qiniuapi.com`、RSF `https://rsf.qbox.me`。
//! 测试可用 [`QiniuProvider::with_endpoints`] 指向本地 mock。

mod cdn;
mod sign;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::OnceCell;

use object_storage_core::{ByteProgress, StorageError, StorageProvider};
use object_storage_domain::{
    Bucket, CloudObject, ListObjectsRequest, ListingEntry, ObjectPage, ProviderKind,
};
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;

pub use sign::QiniuCredential;

/// 官方 UC 服务端点（空间管理）
const DEFAULT_UC_ENDPOINT: &str = "https://uc.qiniuapi.com";
/// 官方 RSF 服务端点（列举文件）
const DEFAULT_RSF_ENDPOINT: &str = "https://rsf.qbox.me";
/// 官方表单上传入口（华东/智能；区域专用域名按 UC /v4/query 解析并缓存，
/// 查询失败回退到本入口）
const DEFAULT_UP_ENDPOINT: &str = "https://upload.qiniup.com";
/// 默认上传入口的 host（回退时替换 up host 用）
const DEFAULT_UP_ENDPOINT_HOST: &str = "upload.qiniup.com";

/// UC /v4/query 响应体（官方 Rust SDK `structs.rs` 同构；
/// `hosts` 为新字段名，`regions` 为旧别名——serde alias 处理）。
#[derive(Debug, serde::Deserialize)]
struct RegionQueryBody {
    #[serde(default, alias = "regions")]
    hosts: Vec<RegionQueryHost>,
}

#[derive(Debug, serde::Deserialize)]
struct RegionQueryHost {
    /// 上传服务域名组（preferred 在前）
    up: RegionQueryDomains,
    /// 该 host 的缓存有效期（秒）；缺省 86400（官方 default_ttl）。
    /// ttl 在 host 级别而非响应顶层（官方 RegionResponseBody 同构）。
    #[serde(default = "default_region_ttl")]
    ttl: u64,
}

#[derive(Debug, Default, serde::Deserialize)]
struct RegionQueryDomains {
    #[serde(default)]
    domains: Vec<String>,
}

fn default_region_ttl() -> u64 {
    86_400
}
/// 官方 RS 服务端点（对象管理：删除/stat/move）
const DEFAULT_RS_ENDPOINT: &str = "https://rs.qbox.me";

pub struct QiniuProvider {
    http: reqwest::Client,
    /// 下载专用客户端：不带总超时（30s 总超时会据断大文件下载）；
    /// 连接超时仍在。挂死风险由后续传输引擎接管。
    download_http: reqwest::Client,
    /// 上传同样不设总超时（大文件可能数十分钟）
    upload_http: reqwest::Client,
    cred: QiniuCredential,
    uc_base: reqwest::Url,
    rsf_base: reqwest::Url,
    rs_base: reqwest::Url,
    up_base: reqwest::Url,
    #[cfg(test)]
    local_http_download: bool,
    #[cfg(feature = "test-support")]
    local_domain_info: bool,
    /// 按桶共享进行中的 UC 查询和有效期内的上传端点。
    /// 只缓存 up 域名（本 App 用到的区域能力只有上传；下载走空间绑定域名，
    /// 删除/列举走全局 RS/RSF，均可路由）。
    region_cache:
        std::sync::Mutex<std::collections::HashMap<String, Arc<OnceCell<CachedUpEndpoint>>>>,
}

/// 区域上传端点缓存条目。
struct CachedUpEndpoint {
    /// 上传域名（https 前缀在用时装上，避免缓存里混协议）
    host: String,
    queried_at: Instant,
    ttl: Duration,
}

impl QiniuProvider {
    /// 账号切换会淘汰客户端缓存，不能把实例地址当作凭据身份。
    pub fn same_credentials(&self, other: &Self) -> bool {
        self.cred == other.cred
    }

    pub fn new(cred: QiniuCredential) -> Self {
        Self::with_endpoints(cred, DEFAULT_UC_ENDPOINT, DEFAULT_RSF_ENDPOINT)
            .expect("内置端点 URL 必然合法")
    }

    /// 指定服务端点（测试用；生产走 [`QiniuProvider::new`]）
    pub fn with_endpoints(
        cred: QiniuCredential,
        uc_base: &str,
        rsf_base: &str,
    ) -> Result<Self, StorageError> {
        Self::with_all_endpoints(
            cred,
            uc_base,
            rsf_base,
            DEFAULT_UP_ENDPOINT,
            DEFAULT_RS_ENDPOINT,
        )
    }

    /// 指定 UC / RSF / 上传 / RS 端点（测试用）。
    pub fn with_all_endpoints(
        cred: QiniuCredential,
        uc_base: &str,
        rsf_base: &str,
        up_base: &str,
        rs_base: &str,
    ) -> Result<Self, StorageError> {
        let uc_base = reqwest::Url::parse(uc_base)
            .map_err(|e| StorageError::InvalidInput(format!("UC 端点不合法: {e}")))?;
        let rsf_base = reqwest::Url::parse(rsf_base)
            .map_err(|e| StorageError::InvalidInput(format!("RSF 端点不合法: {e}")))?;
        let up_base = reqwest::Url::parse(up_base)
            .map_err(|e| StorageError::InvalidInput(format!("上传端点不合法: {e}")))?;
        let rs_base = reqwest::Url::parse(rs_base)
            .map_err(|e| StorageError::InvalidInput(format!("RS 端点不合法: {e}")))?;
        let http = reqwest::Client::builder()
            .retry(reqwest::retry::never())
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .use_rustls_tls()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        let download_http = Self::download_client_builder()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        let upload_http = reqwest::Client::builder()
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            // 上传递增由 with_stall_timeout 的进展看门狗检测，不设总超时。
            .use_rustls_tls()
            .build()
            .map_err(|e| StorageError::Network(format!("HTTP Client 构建失败: {e}")))?;
        Ok(Self {
            http,
            download_http,
            upload_http,
            cred,
            uc_base,
            rsf_base,
            rs_base,
            up_base,
            #[cfg(test)]
            local_http_download: false,
            #[cfg(feature = "test-support")]
            local_domain_info: false,
            region_cache: std::sync::Mutex::new(std::collections::HashMap::new()),
        })
    }

    fn uc_url(&self, path: &str) -> Result<reqwest::Url, StorageError> {
        self.uc_base
            .join(path)
            .map_err(|e| StorageError::InvalidInput(format!("URL 拼接失败: {e}")))
    }

    fn rsf_url(&self, path: &str) -> Result<reqwest::Url, StorageError> {
        self.rsf_base
            .join(path)
            .map_err(|e| StorageError::InvalidInput(format!("URL 拼接失败: {e}")))
    }

    fn rs_url(&self, path: &str) -> Result<reqwest::Url, StorageError> {
        self.rs_base
            .join(path)
            .map_err(|e| StorageError::InvalidInput(format!("URL 拼接失败: {e}")))
    }

    fn download_client_builder() -> reqwest::ClientBuilder {
        // 签名在查询串中，禁止重定向降级或通过 Referer 转发签名。
        reqwest::Client::builder()
            .https_only(true)
            .referer(false)
            .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(60))
            .use_rustls_tls()
    }

    #[cfg(test)]
    fn use_local_download_server(&mut self) {
        self.local_http_download = true;
        self.download_http = Self::download_client_builder()
            .https_only(false)
            .no_proxy()
            .build()
            .unwrap();
    }

    fn download_scheme(&self) -> &'static str {
        #[cfg(test)]
        if self.local_http_download {
            return "http://";
        }
        "https://"
    }

    /// 一次云端请求完成复制或移动，禁止强制覆盖，避免先复制再按裸键删除。
    pub async fn copy_or_move_new(
        &self,
        bucket: &str,
        from: &str,
        to: &str,
        remove_source: bool,
    ) -> Result<(), StorageError> {
        if bucket.is_empty() || from.is_empty() || to.is_empty() || from == to {
            return Err(StorageError::InvalidInput(
                "请指定不同的源和目标对象".into(),
            ));
        }
        let action = if remove_source { "move" } else { "copy" };
        let source = sign::encoded_entry(bucket, from);
        let target = sign::encoded_entry(bucket, to);
        let url = self.rs_url(&format!("{action}/{source}/{target}/force/false"))?;
        let auth = sign::authorization_v2_for_url(&self.cred, "POST", &url);
        let response = self
            .http
            .post(url)
            .header(AUTHORIZATION, auth)
            .header("content-length", 0)
            .send()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?;
        let response = self.check_status(response, action).await?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(StorageError::InvalidResponse(
                "未收到七牛操作完成回执".into(),
            ));
        }
        Ok(())
    }

    /// 查询空间绑定的下载域名。UC `GET /v2/domains?tbl=<bucket>`，V2 签名，
    /// 响应为域名字符串数组（逐字节核对官方 qiniu-apis 0.2.4；旧版
    /// `v6/domain/list` 已废弃，勿用）。
    async fn bucket_domains(&self, bucket: &str) -> Result<Vec<String>, StorageError> {
        let mut url = self.uc_url("v2/domains")?;
        url.set_query(Some(&format!(
            "tbl={}",
            sign::percent_encode_query_value(bucket)
        )));
        let auth = sign::authorization_v2_for_url(&self.cred, "GET", &url);
        let resp = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("bucket_domains: {}", e.without_url())))?;
        let resp = self.check_status(resp, "bucket_domains").await?;
        let text = text_or_invalid(resp, "bucket_domains").await?;
        let domains: Vec<String> = serde_json::from_str(&text).map_err(|e| {
            StorageError::InvalidResponse(format!(
                "bucket_domains: JSON 响应无效 ({}:{})",
                e.line(),
                e.column()
            ))
        })?;
        Ok(domains)
    }

    /// 仅返回空间实际绑定的下载域名（UC `/v2/domains`）。
    ///
    /// 不把区域公共源站 `io.domains`（如 `iovip.qbox.me`）拼进下载域名列表：
    /// 公共源站无法仅凭 `/{key}` 路由到具体空间，直接请求必返 HTTP 404 `no such domain`，
    /// 还会屏蔽「空间未绑定可用下载域名」的明确提示，或让复制外链生成必 404 的死链。
    /// 当空间同时绑定自定义域名和七牛临时测试域名时，优先排自定义域名。
    async fn bucket_download_domains(&self, bucket: &str) -> Result<Vec<String>, StorageError> {
        let mut domains = Vec::new();
        let mut rejected = 0;
        for raw in self.bucket_domains(bucket).await? {
            let Some(host) = download_domain_host(&raw) else {
                rejected += 1;
                continue;
            };
            if !domains.contains(&host) {
                domains.push(host);
            }
        }
        if rejected > 0 {
            eprintln!("[qiniu] event=download_domain_rejected count={rejected}");
        }
        domains.sort_by_key(|domain| is_qiniu_test_domain(domain));
        Ok(domains)
    }

    /// 查询空间所在区域的上传域名。UC `GET /v4/query?ak=&bucket=`
    /// （公开接口，无需签名——官方 Rust SDK `BucketRegionsQueryer::do_sync_query`
    /// 同样不带 Authorization）。响应含 `hosts[]`（兼容旧字段名 `regions[]`），
    /// 每项 `up.domains[]` 是该区域上传域名（preferred 在前）。
    ///
    /// 结果按 bucket 缓存（TTL 取响应 `ttl` 秒，缺省 86400）；查询失败回退
    /// 默认智能上传入口 `upload.qiniup.com`（可路由任意区域，慢但可用）。
    async fn bucket_up_host(&self, bucket: &str) -> String {
        // 只在选取或换代查询时锁表，等待网络时同桶共享结果、不同桶独立。
        // 初始化任务被暂停或取消后，OnceCell 会让等待者接手，不会永久卡住该桶。
        let query = {
            let mut cache = self.region_cache.lock().expect("区域缓存锁毒化");
            let cell = cache.entry(bucket.to_owned()).or_default();
            if let Some(entry) = cell.get()
                && entry.queried_at.elapsed() >= entry.ttl
            {
                *cell = Arc::default();
            }
            Arc::clone(cell)
        };
        let result = query.get_or_init(|| self.resolve_up_endpoint(bucket)).await;
        result.host.clone()
    }

    async fn resolve_up_endpoint(&self, bucket: &str) -> CachedUpEndpoint {
        let started = Instant::now();
        let (host, ttl_secs) = match self.query_up_host(bucket).await {
            Ok(found) => {
                eprintln!(
                    "[qiniu] event=upload_region_resolved elapsed_ms={} ttl_secs={}",
                    started.elapsed().as_millis(),
                    found.1
                );
                found
            }
            Err(error) => {
                // 沿用默认入口，仅本轮等待者共享失败结果，下一轮重新查询。
                // 查询 URL 含 AK 和空间名，不打印原始网络错误或响应正文。
                let kind = match error {
                    StorageError::Network(_) => "network",
                    StorageError::Auth(_) => "auth",
                    StorageError::RateLimited(_) => "rate_limit",
                    StorageError::Api { .. } => "api",
                    StorageError::InvalidResponse(_) => "response",
                    StorageError::InvalidInput(_) => "input",
                    StorageError::Io(_) => "io",
                };
                eprintln!(
                    "[qiniu] event=upload_region_fallback reason={kind} elapsed_ms={} host={DEFAULT_UP_ENDPOINT_HOST}",
                    started.elapsed().as_millis()
                );
                (DEFAULT_UP_ENDPOINT_HOST.to_owned(), 0)
            }
        };
        CachedUpEndpoint {
            host,
            ttl: Duration::from_secs(ttl_secs),
            queried_at: Instant::now(),
        }
    }

    /// 本地 mock 测试模式：UC 端点指向 127.0.0.1/localhost 时，上传也直接
    /// 打到 `up_base`（测试用端点），不做真实区域解析。
    fn is_test_mode(&self) -> bool {
        matches!(
            self.uc_base.host_str(),
            Some("127.0.0.1") | Some("localhost")
        )
    }

    async fn query_up_host(&self, bucket: &str) -> Result<(String, u64), StorageError> {
        let body = self.query_region_body(bucket).await?;
        let Some(first) = body.hosts.first() else {
            return Err(StorageError::InvalidResponse(format!(
                "bucket_region: 空间 {bucket} 区域查询返回空 hosts"
            )));
        };
        if first.up.domains.is_empty() {
            return Err(StorageError::InvalidResponse(format!(
                "bucket_region: 空间 {bucket} 区域查询无 up 域名"
            )));
        }
        Ok((first.up.domains[0].clone(), first.ttl))
    }

    async fn query_region_body(&self, bucket: &str) -> Result<RegionQueryBody, StorageError> {
        let mut url = self.uc_url("v4/query")?;
        url.set_query(Some(&format!(
            "ak={}&bucket={}",
            sign::percent_encode_query_value(self.cred.access_key()),
            sign::percent_encode_query_value(bucket)
        )));
        let resp =
            self.http.get(url).send().await.map_err(|e| {
                StorageError::Network(format!("bucket_region: {}", e.without_url()))
            })?;
        let resp = self.check_status(resp, "bucket_region").await?;
        let text = text_or_invalid(resp, "bucket_region").await?;
        let body: RegionQueryBody = serde_json::from_str(&text).map_err(|e| {
            StorageError::InvalidResponse(format!(
                "bucket_region: JSON 响应无效 ({}:{})",
                e.line(),
                e.column()
            ))
        })?;
        Ok(body)
    }

    /// 生成带签名的下载 URL。token 含 SK 派生签名，调用方不得写入日志。
    async fn signed_download_url(
        &self,
        bucket: &str,
        key: &str,
        ttl_secs: u64,
    ) -> Result<reqwest::Url, StorageError> {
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
        let domains = self.bucket_download_domains(bucket).await?;
        let domain = domains.first().ok_or_else(no_download_domain)?;
        self.signed_download_url_for_domain(domain, key, ttl_secs)
    }

    fn signed_download_url_for_domain(
        &self,
        host: &str,
        key: &str,
        ttl_secs: u64,
    ) -> Result<reqwest::Url, StorageError> {
        let scheme = self.download_scheme();
        let deadline = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| StorageError::InvalidInput(format!("signed_get_url: 系统时间异常: {e}")))?
            .as_secs()
            + ttl_secs;
        let url: reqwest::Url = format!(
            "{scheme}{host}/{}?e={deadline}",
            sign::percent_encode_path_value(key)
        )
        .parse()
        .map_err(|e| StorageError::InvalidInput(format!("signed_get_url: 下载 URL 不合法: {e}")))?;
        let token = sign::sign_token(&self.cred, url.as_str().as_bytes());
        let mut signed_url = url;
        signed_url.set_query(Some(&format!("e={deadline}&token={token}")));
        Ok(signed_url)
    }

    fn should_try_next_download_domain(error: &StorageError) -> bool {
        match error {
            StorageError::Network(_) | StorageError::Auth(_) | StorageError::RateLimited(_) => true,
            StorageError::Api { status, .. } => matches!(*status, 401 | 403 | 429 | 573 | 579),
            StorageError::InvalidResponse(_)
            | StorageError::InvalidInput(_)
            | StorageError::Io(_) => false,
        }
    }

    /// 统一的非 2xx 错误映射（七牛错误响应体为 `{"error": "..."}`，
    /// 且会使用 631/612 等非标准 HTTP 状态码）
    async fn check_status(
        &self,
        resp: reqwest::Response,
        context: &str,
    ) -> Result<reqwest::Response, StorageError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        eprintln!("[qiniu] {context} HTTP {}", status.as_u16());
        // 错误正文损坏时保留已收到的状态分类，尤其是鉴权、限流和写入冲突。
        let message = match short_body(resp, "错误响应").await {
            Ok(bytes) => error_message(status.as_u16(), &String::from_utf8_lossy(&bytes)),
            Err(err) => err.to_string(),
        };
        match status.as_u16() {
            401 => Err(StorageError::Auth(format!("{context}: {message}"))),
            429 | 573 | 579 => Err(StorageError::RateLimited(format!(
                "{context} (HTTP {status}): {message}"
            ))),
            _ => Err(StorageError::Api {
                status: status.as_u16(),
                message: format!("{context}: {message}"),
            }),
        }
    }
}

/// 仅用于错误信息和表单上传回执。超时从收到响应头开始，不限制发送文件的总用时。
async fn short_body(mut response: reqwest::Response, label: &str) -> Result<Vec<u8>, StorageError> {
    tokio::time::timeout(object_storage_core::IO_STALL_TIMEOUT, async {
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| {
            StorageError::Network(format!("七牛{label}读取失败：{}", error.without_url()))
        })? {
            if chunk.len() > 64 * 1024 - bytes.len() {
                return Err(StorageError::InvalidResponse(format!("七牛{label}过大")));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    })
    .await
    .map_err(|_| StorageError::Network(format!("七牛{label}读取超时")))?
}

fn error_message(status: u16, body: &str) -> String {
    #[derive(Deserialize)]
    struct ErrorBody {
        error: String,
    }
    match serde_json::from_str::<ErrorBody>(body) {
        Ok(response)
            if matches!(
                response.error.as_str(),
                "bad token"
                    | "no such bucket"
                    | "no such file or directory"
                    | "no such file"
                    | "file exists"
                    | "invalid token"
            ) =>
        {
            response.error
        }
        Err(_) if status == 403 && body.contains("403 Forbidden") => {
            "下载域名拒绝访问，通常是私有空间签名下载或域名配置不匹配".into()
        }
        _ => format!("七牛请求失败（HTTP {status}）"),
    }
}

async fn verify_upload_receipt(response: reqwest::Response, key: &str) -> Result<(), StorageError> {
    // 上传策略未指定 returnBody，默认回执应同时包含对象键和服务端内容哈希。
    #[derive(Deserialize)]
    struct Receipt {
        key: String,
        hash: String,
    }
    let body = short_body(response, "上传回执").await?;
    let receipt = serde_json::from_slice::<Receipt>(&body)
        .map_err(|_| StorageError::InvalidResponse("七牛上传回执缺失或格式异常".into()))?;
    if receipt.key != key || receipt.hash.trim().is_empty() {
        return Err(StorageError::InvalidResponse(
            "七牛上传回执的对象键不符或哈希为空".into(),
        ));
    }
    Ok(())
}

async fn text_or_invalid(resp: reqwest::Response, context: &str) -> Result<String, StorageError> {
    resp.text().await.map_err(|e| {
        StorageError::Network(format!("{context}: 读取响应体失败: {}", e.without_url()))
    })
}

fn with_attempted_download_hosts(error: StorageError, hosts: &[String]) -> StorageError {
    if hosts.is_empty() {
        return error;
    }
    let suffix = format!("；已尝试下载域名：{}", hosts.join(", "));
    match error {
        StorageError::Network(message) => StorageError::Network(format!("{message}{suffix}")),
        StorageError::Auth(message) => StorageError::Auth(format!("{message}{suffix}")),
        StorageError::RateLimited(message) => {
            StorageError::RateLimited(format!("{message}{suffix}"))
        }
        StorageError::Api { status, message } => StorageError::Api {
            status,
            message: format!("{message}{suffix}"),
        },
        StorageError::InvalidResponse(message) => {
            StorageError::InvalidResponse(format!("{message}{suffix}"))
        }
        StorageError::InvalidInput(message) => {
            StorageError::InvalidInput(format!("{message}{suffix}"))
        }
        StorageError::Io(message) => StorageError::Io(format!("{message}{suffix}")),
    }
}

fn no_download_domain() -> StorageError {
    StorageError::InvalidResponse(
        "空间未绑定可用下载域名，请在七牛控制台配置支持 HTTPS 的域名".into(),
    )
}

/// UC 只应返回下载主机或 HTTPS 源地址。拒绝包含路径、用户信息或其他协议的条目。
fn download_domain_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let host = match raw.split_once("://") {
        Some((scheme, host)) if scheme.eq_ignore_ascii_case("https") => host,
        Some(_) => return None,
        None => raw,
    };
    let host = host.strip_suffix('/').unwrap_or(host);
    if host.contains(['/', '\\', '@', '?', '#']) || host.chars().any(char::is_whitespace) {
        return None;
    }
    let url = reqwest::Url::parse(&format!("https://{host}")).ok()?;
    download_url_host(&url)
}

fn is_qiniu_test_domain(host_port: &str) -> bool {
    let host = host_port
        .split(':')
        .next()
        .unwrap_or(host_port)
        .to_ascii_lowercase();
    host.ends_with(".bkt.clouddn.com") || host.ends_with("-bkt.clouddn.com")
}

fn download_url_host(url: &reqwest::Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

impl std::fmt::Debug for QiniuProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QiniuProvider")
            .field("cred", &self.cred)
            .field("uc_base", &self.uc_base.as_str())
            .field("rsf_base", &self.rsf_base.as_str())
            .field("rs_base", &self.rs_base.as_str())
            .field("up_base", &self.up_base.as_str())
            .finish()
    }
}

#[derive(Deserialize)]
struct ListResponse {
    #[serde(default)]
    marker: Option<String>,
    #[serde(default)]
    items: Vec<ListItem>,
    #[serde(default, rename = "commonPrefixes")]
    common_prefixes: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ListItem {
    key: String,
    #[serde(default)]
    hash: Option<String>,
    fsize: u64,
    #[serde(rename = "mimeType", default)]
    mime_type: Option<String>,
    /// 上传时间不是修改时间，缺失修改时间时保留未知。
    #[serde(default, rename = "lastModify")]
    modified_100ns: Option<u64>,
}

impl StorageProvider for QiniuProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Qiniu
    }

    async fn list_buckets(&self) -> Result<Vec<Bucket>, StorageError> {
        let url = self.uc_url("buckets")?;
        let auth = sign::authorization_v2_for_url(&self.cred, "GET", &url);
        let resp = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("list_buckets: {}", e.without_url())))?;
        let resp = self.check_status(resp, "list_buckets").await?;
        let text = text_or_invalid(resp, "list_buckets").await?;
        let names: Vec<String> = serde_json::from_str(&text).map_err(|e| {
            StorageError::InvalidResponse(format!(
                "list_buckets: JSON 响应无效 ({}:{})",
                e.line(),
                e.column()
            ))
        })?;
        Ok(names
            .into_iter()
            .map(|name| Bucket {
                name,
                kind: ProviderKind::Qiniu,
                region: None,
            })
            .collect())
    }

    async fn list_objects(&self, request: ListObjectsRequest) -> Result<ObjectPage, StorageError> {
        if request.bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if !(1..=1000).contains(&request.limit) {
            return Err(StorageError::InvalidInput(format!(
                "limit 必须在 1–1000，实际 {}",
                request.limit
            )));
        }

        // 组装 query（值做 RFC 3986 编码；顺序固定，保证可复现）
        let mut pairs: Vec<(String, String)> = vec![("bucket".into(), request.bucket)];
        if let Some(p) = request.prefix.as_ref().filter(|p| !p.is_empty()) {
            pairs.push(("prefix".into(), p.clone()));
        }
        if let Some(d) = request.delimiter.as_ref().filter(|d| !d.is_empty()) {
            pairs.push(("delimiter".into(), d.clone()));
        }
        if let Some(m) = request.marker.as_ref().filter(|m| !m.is_empty()) {
            pairs.push(("marker".into(), m.clone()));
        }
        pairs.push(("limit".into(), request.limit.to_string()));
        let query = pairs
            .iter()
            .map(|(k, v)| format!("{k}={}", sign::percent_encode_query_value(v)))
            .collect::<Vec<_>>()
            .join("&");

        let mut url = self.rsf_url("list")?;
        url.set_query(Some(&query));
        // 关键：query 最终确定后再签名，保证签名串 == 实际发送串
        let auth = sign::authorization_v2_for_url(&self.cred, "GET", &url);

        let resp = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("list_objects: {}", e.without_url())))?;
        let resp = self.check_status(resp, "list_objects").await?;
        let text = text_or_invalid(resp, "list_objects").await?;
        let parsed: ListResponse = serde_json::from_str(&text).map_err(|e| {
            StorageError::InvalidResponse(format!(
                "list_objects: JSON 响应无效 ({}:{})",
                e.line(),
                e.column()
            ))
        })?;

        let mut entries: Vec<ListingEntry> = parsed
            .items
            .into_iter()
            .map(|item| {
                ListingEntry::Object(CloudObject {
                    key: item.key,
                    size: item.fsize,
                    mime_type: item.mime_type,
                    etag: item.hash,
                    // 100ns → 毫秒
                    put_time_millis: (item.modified_100ns.unwrap_or_default() / 10_000) as i64,
                })
            })
            .collect();
        if let Some(prefixes) = parsed.common_prefixes {
            entries.extend(prefixes.into_iter().map(ListingEntry::CommonPrefix));
        }

        Ok(ObjectPage {
            next_marker: parsed.marker.filter(|m| !m.is_empty()),
            entries,
        })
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

        let domains = self.bucket_download_domains(bucket).await?;
        let mut attempted_hosts = Vec::new();
        for (index, domain) in domains.iter().enumerate() {
            let signed_url = self.signed_download_url_for_domain(domain, key, 3600)?;
            let target = format!("{}{domain}", self.download_scheme());
            attempted_hosts.push(target.clone());
            let result = match self.download_http.get(signed_url).send().await {
                Ok(resp) => {
                    self.check_status(resp, &format!("download_object[{target}]"))
                        .await
                }
                Err(e) => Err(StorageError::Network(format!(
                    "无法建立安全下载连接，请检查网络及域名的 HTTPS 配置（{}）",
                    e.without_url()
                ))),
            };
            match result {
                Ok(resp) => {
                    return object_storage_core::StagedDownload::receive(
                        resp, dest, plan, progress,
                    )
                    .await;
                }
                Err(error)
                    if index + 1 < domains.len()
                        && Self::should_try_next_download_domain(&error) =>
                {
                    eprintln!("[qiniu] event=download_next_domain attempt={}", index + 1);
                }
                Err(error) => return Err(with_attempted_download_hosts(error, &attempted_hosts)),
            }
        }
        Err(no_download_domain())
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
        let upload = object_storage_core::UploadBody::new(file, progress, commit)
            .await?
            .with_read_ahead();
        let file_len = upload.size();
        let deadline = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| StorageError::InvalidInput(format!("upload_object: 系统时间异常: {e}")))?
            .as_secs()
            + 3600;
        let token = sign::upload_token(&self.cred, bucket, key, deadline, create_only);
        // 区域上传域名：UC /v4/query 解析（带缓存）；非华东 bucket 上传到
        // 华东域名会被慢路由甚至拒绝，因此必须按 bucket 解析。
        // 测试模式（本地 mock）直接用注入的 up_base。
        let up_url = if self.is_test_mode() {
            self.up_base.clone()
        } else {
            let up_host = self.bucket_up_host(bucket).await;
            format!("https://{up_host}/")
                .parse()
                .map_err(|e| StorageError::InvalidInput(format!("上传端点不合法: {e}")))?
        };
        let file_name = key
            .rsplit('/')
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("file")
            .to_owned();
        let sending = Instant::now();
        let resp = upload
            .send(|body| {
                let part = reqwest::multipart::Part::stream_with_length(body, file_len)
                    .file_name(file_name)
                    .mime_str("application/octet-stream")
                    .map_err(|e| StorageError::InvalidInput(format!("上传 MIME 设置失败：{e}")))?;
                let form = reqwest::multipart::Form::new()
                    .text("token", token)
                    .text("key", key.to_string())
                    .part("file", part);
                Ok(self.upload_http.post(up_url).multipart(form))
            })
            .await?;
        let context = if create_only && resp.status().as_u16() == 614 {
            "云端目标已存在或发生写入冲突，请刷新后重新选择名称"
        } else {
            "upload_object"
        };
        let headers = Instant::now();
        let status = resp.status().as_u16();
        // 消费完整回执才能复用 HTTP/1.1 连接。提交后回执异常交给队列提示核对云端。
        let result = match self.check_status(resp, context).await {
            Ok(receipt) => verify_upload_receipt(receipt, key).await,
            Err(error) => Err(error),
        };
        if result.is_err() || sending.elapsed() >= Duration::from_secs(1) {
            eprintln!(
                "[qiniu] event=upload_response status={status} to_headers_ms={} receipt_ms={} confirmed={}",
                headers.duration_since(sending).as_millis(),
                headers.elapsed().as_millis(),
                result.is_ok()
            );
        }
        result.map(|_| file_len)
    }

    async fn delete_object(&self, bucket: &str, key: &str) -> Result<(), StorageError> {
        if bucket.is_empty() {
            return Err(StorageError::InvalidInput("bucket 不能为空".into()));
        }
        if key.is_empty() {
            return Err(StorageError::InvalidInput("key 不能为空".into()));
        }
        // RS `POST /delete/<urlsafe_base64(bucket:key)>`，V2 签名，无 body
        // （官方 qiniu-apis delete_object PathParams::set_entry_as_str）
        let entry = sign::encoded_entry(bucket, key);
        let url = self.rs_url(&format!("delete/{entry}"))?;
        let auth = sign::authorization_v2_for_url(&self.cred, "POST", &url);
        let resp = self
            .http
            .post(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("delete_object: {}", e.without_url())))?;
        let _resp = self.check_status(resp, "delete_object").await?;
        Ok(())
    }

    async fn signed_get_url(
        &self,
        bucket: &str,
        key: &str,
        ttl_secs: u64,
    ) -> Result<String, StorageError> {
        Ok(self
            .signed_download_url(bucket, key, ttl_secs)
            .await?
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    mod upload;
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};
    use std::sync::{Arc, Mutex};
    use std::thread;

    struct CapturedRequest {
        body: Vec<u8>,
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

    /// 启动一次性本地 mock：读入请求并捕获，然后返回固定响应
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
            // POST multipart 会在头之后继续推 body；不读完客户端可能还在写。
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
            let header_end = buf
                .windows(4)
                .position(|chunk| chunk == b"\r\n\r\n")
                .unwrap()
                + 4;
            *captured_clone.lock().unwrap() = Some(CapturedRequest {
                body: buf[header_end..].to_vec(),
                request_line,
                headers,
            });
            let resp = format!(
                "HTTP/1.1 {status} MOCK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).expect("write response");
            stream.flush().expect("flush");
        });
        (addr, captured)
    }

    fn test_provider(addr: SocketAddr) -> QiniuProvider {
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let base = format!("http://{addr}");
        QiniuProvider::with_all_endpoints(cred, &base, &base, &base, &base).unwrap()
    }

    #[test]
    fn private_download_uses_exact_path_and_bound_host() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let link = provider
            .private_url("cdn.example.org", "/猫 +%2F//a?#", 900)
            .unwrap();
        assert!(link.starts_with("https://cdn.example.org//%E7%8C%AB%20%2B%252F//a%3F%23?e="));
        let (signed, token) = link.split_once("&token=").unwrap();
        assert_eq!(token, sign::sign_token(&provider.cred, signed.as_bytes()));
        for host in [
            "http://cdn.example.org",
            "cdn.example.org/a",
            "cdn.example.org:8080",
            "x.clouddn.com",
        ] {
            assert!(provider.private_url(host, "x", 900).is_err(), "{host}");
        }
        assert!(
            !error_message(403, r#"{"error":"https://cdn.example.org?k=hidden"}"#)
                .contains("hidden")
        );
    }

    #[test]
    fn metadata_request_signs_stat_without_downloading_content() {
        let (addr, captured) = spawn_mock(200, r#"{"fsize":23,"putTime":1000000}"#);
        let data = tokio()
            .block_on(test_provider(addr).stat_object("b1", "docs/a +?#"))
            .unwrap();
        assert_eq!(data["fsize"], 23);
        let request = captured.lock().unwrap().take().unwrap();
        assert_eq!(
            request.request_line,
            format!(
                "GET /stat/{} HTTP/1.1",
                sign::encoded_entry("b1", "docs/a +?#")
            )
        );
        assert!(
            request
                .header("Authorization")
                .unwrap()
                .starts_with("Qiniu ")
        );
        assert!(request.body.is_empty());
    }

    #[test]
    fn create_only_upload_binds_policy_to_request_and_rejects_conflict() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let path =
            std::env::temp_dir().join(format!("stratum-qiniu-commit-{}", std::process::id()));
        std::fs::write(&path, b"upload payload").unwrap();
        for (create_only, status) in [(true, 200), (false, 200), (true, 614)] {
            let (addr, captured) = spawn_mock(
                status,
                if status == 200 {
                    r#"{"hash":"etag","key":"a/b.bin"}"#
                } else {
                    r#"{"error":"file exists"}"#
                },
            );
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
                    matches!(result, Err(StorageError::Api { status: 614, .. })),
                    "{result:?}"
                )
            }
            assert_eq!(committed.load(Ordering::SeqCst), 1);
            use base64::{Engine, engine::general_purpose::URL_SAFE};
            let request = captured.lock().unwrap().take().unwrap();
            let form = std::str::from_utf8(&request.body).unwrap();
            let token = form
                .split_once("name=\"token\"\r\n\r\n")
                .unwrap()
                .1
                .lines()
                .next()
                .unwrap();
            let policy = URL_SAFE.decode(token.rsplit(':').next().unwrap()).unwrap();
            assert_eq!(sign::sign_with_data(&provider.cred, &policy), token);
            let policy: serde_json::Value = serde_json::from_slice(&policy).unwrap();
            assert_eq!(policy["scope"], "b1:a/b.bin");
            if create_only {
                assert_eq!(policy["insertOnly"], 1);
                assert_eq!(policy["forceInsertOnly"], true);
            } else {
                assert!(policy.get("insertOnly").is_none());
                assert!(policy.get("forceInsertOnly").is_none());
            }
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
            r#"{"marker":"page/2","items":[{"key":"images/a/1.png","fsize":4,"putTime":0}]}"#,
        );
        let page = tokio()
            .block_on(test_provider(addr).list_objects(request.clone()))
            .unwrap();
        assert!(
            matches!(&page.entries[..],[ListingEntry::Object(obj)] if obj.key=="images/a/1.png" && obj.size==4)
        );
        assert_eq!(page.next_marker.as_deref(), Some("page/2"));
        request.marker = page.next_marker;
        let (addr, captured) = spawn_mock(
            200,
            r#"{"marker":"","items":[{"key":"images/b/1.png","fsize":0,"putTime":0}]}"#,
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
            line.contains("prefix=images%2F")
                && line.contains("marker=page%2F2")
                && !line.contains("delimiter="),
            "{line}"
        );
    }

    fn tokio() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    #[test]
    fn list_buckets_request_and_parsing() {
        let (addr, captured) = spawn_mock(200, r#"["bucket-a","bucket-b"]"#);
        let provider = test_provider(addr);
        let buckets = tokio().block_on(provider.list_buckets()).unwrap();

        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.starts_with("GET /buckets HTTP/1.1"),
            "request_line={}",
            req.request_line
        );
        assert_eq!(req.header("Host"), Some(addr.to_string().as_str()));

        // 签名数据构造必须与实际请求逐字节一致（HMAC 原语正确性由官方向量测试保证）
        let expected_sign_data = sign::build_v2_sign_data(
            "GET",
            "/buckets",
            None,
            "127.0.0.1",
            Some(addr.port()),
            None,
            &[],
        );
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        assert_eq!(
            req.header("Authorization"),
            Some(sign::authorization_v2(&cred, &expected_sign_data).as_str())
        );

        assert_eq!(buckets.len(), 2);
        assert_eq!(buckets[0].name, "bucket-a");
        assert_eq!(buckets[0].kind, ProviderKind::Qiniu);
    }

    #[test]
    fn list_objects_request_encoding_signing_and_parsing() {
        let (addr, captured) = spawn_mock(
            200,
            r#"{"marker":"m2","items":[{"key":"photos/a.jpg","hash":"FrUEPCjaNnQ2fBlHnHuoBQfMgJZf","fsize":123,"mimeType":"image/jpeg","putTime":15900000000000000,"lastModify":15910878169036950,"type":0,"status":0}],"commonPrefixes":["photos/2024/"]}"#,
        );
        let provider = test_provider(addr);
        let request = ListObjectsRequest {
            bucket: "demo".into(),
            prefix: Some("photos/".into()),
            delimiter: None,
            marker: None,
            limit: 100,
            region: None,
        };
        let page = tokio().block_on(provider.list_objects(request)).unwrap();

        let req = captured.lock().unwrap().take().unwrap();
        // query 值必须被编码（"/" → %2F），且签名使用同一原始串
        let expected_query = "bucket=demo&prefix=photos%2F&limit=100";
        assert!(
            req.request_line
                .starts_with(&format!("GET /list?{expected_query} HTTP/1.1")),
            "request_line={}",
            req.request_line
        );
        let expected_sign_data = sign::build_v2_sign_data(
            "GET",
            "/list",
            Some(expected_query),
            "127.0.0.1",
            Some(addr.port()),
            None,
            &[],
        );
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        assert_eq!(
            req.header("Authorization"),
            Some(sign::authorization_v2(&cred, &expected_sign_data).as_str())
        );

        // 响应解析：对象 + 公共前缀 + lastModify 换算（100ns → ms）
        assert_eq!(page.entries.len(), 2);
        match &page.entries[0] {
            ListingEntry::Object(o) => {
                assert_eq!(o.key, "photos/a.jpg");
                assert_eq!(o.size, 123);
                assert_eq!(o.mime_type.as_deref(), Some("image/jpeg"));
                assert_eq!(o.etag.as_deref(), Some("FrUEPCjaNnQ2fBlHnHuoBQfMgJZf"));
                assert_eq!(o.put_time_millis, 1_591_087_816_903);
            }
            other => panic!("第一项应为对象，实际 {other:?}"),
        }
        assert_eq!(
            page.entries[1],
            ListingEntry::CommonPrefix("photos/2024/".into())
        );
        assert_eq!(page.next_marker.as_deref(), Some("m2"));
        assert!(page.has_more());
    }

    #[test]
    fn list_objects_validates_input() {
        let (addr, _captured) = spawn_mock(200, "[]");
        let provider = test_provider(addr);
        let rt = tokio();

        let empty_bucket = rt.block_on(provider.list_objects(ListObjectsRequest::new("")));
        assert!(matches!(empty_bucket, Err(StorageError::InvalidInput(_))));

        let bad_limit = rt.block_on(provider.list_objects(ListObjectsRequest {
            bucket: "demo".into(),
            limit: 1001,
            ..ListObjectsRequest::new("demo")
        }));
        assert!(matches!(bad_limit, Err(StorageError::InvalidInput(_))));
    }

    #[test]
    fn error_mapping_401_and_631() {
        // 401 → Auth
        let (addr, _c) = spawn_mock(401, r#"{"error":"bad token"}"#);
        let provider = test_provider(addr);
        let err = tokio().block_on(provider.list_buckets()).unwrap_err();
        assert!(
            matches!(err, StorageError::Auth(ref m) if m.contains("bad token")),
            "err={err}"
        );

        // 631（七牛非标准状态码）→ Api
        let (addr, _c) = spawn_mock(631, r#"{"error":"no such bucket"}"#);
        let provider = test_provider(addr);
        let err = tokio().block_on(provider.list_buckets()).unwrap_err();
        assert!(
            matches!(err, StorageError::Api { status: 631, ref message } if message.contains("no such bucket")),
            "err={err}"
        );
    }

    /// 真实凭证冒烟测试：
    /// `QINIU_ACCESS_KEY=xxx QINIU_SECRET_KEY=yyy cargo test -p object-storage-qiniu -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "需要真实凭证：环境变量 QINIU_ACCESS_KEY / QINIU_SECRET_KEY"]
    async fn live_list_buckets_and_objects() {
        let access_key = std::env::var("QINIU_ACCESS_KEY").expect("未设置 QINIU_ACCESS_KEY");
        let secret_key = std::env::var("QINIU_SECRET_KEY").expect("未设置 QINIU_SECRET_KEY");
        let cred = QiniuCredential::new(access_key, secret_key).unwrap();
        let provider = QiniuProvider::new(cred);

        let buckets = provider.list_buckets().await.expect("list_buckets");
        println!(
            "buckets: {:?}",
            buckets.iter().map(|b| &b.name).collect::<Vec<_>>()
        );

        if let Some(first) = buckets.first() {
            let page = provider
                .list_objects(ListObjectsRequest::new(first.name.clone()))
                .await
                .expect("list_objects");
            println!(
                "entries: {}, next_marker: {:?}",
                page.entries.len(),
                page.next_marker
            );
            for entry in page.entries.iter().take(5) {
                println!("  {entry:?}");
            }
        }
    }

    /// 下载全链路（mock）：域名接口返回下载服务器地址 → 下载 URL path 转义、
    /// e/token 参数齐全且无 Authorization 头 → 分块落盘字节数与内容一致。
    #[test]
    fn download_to_file_streams_and_signs_url() {
        let body: &str = "hello 下载内容 body";
        // 先绑下载源服务器，才能把它写进域名接口的响应体（'static 约束用 Box::leak）
        let (addr_b, captured_b) = spawn_mock(200, body);
        let domains_body: &str =
            Box::leak(format!("[\"127.0.0.1:{}\"]", addr_b.port()).into_boxed_str());
        let (addr_a, captured_a) = spawn_mock(200, domains_body);

        let uc = format!("http://{addr_a}");
        let rsf = format!("http://{addr_b}");
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let mut provider = QiniuProvider::with_endpoints(cred, &uc, &rsf).unwrap();
        provider.use_local_download_server();

        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-dl-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("b c.txt");

        let (total, dl_req) = tokio().block_on(async {
            let total = provider
                .download_object_to_file("b1", "a/b c.txt", &dest, None)
                .await
                .unwrap();
            (total, captured_b.lock().unwrap().take().unwrap())
        });

        assert_eq!(total, body.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), body.as_bytes());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let e_value: u64 = dl_req
            .request_line
            .split("?e=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .and_then(|v| v.parse().ok())
            .expect("e 参数必须存在且为数字");
        assert!(
            e_value > now && e_value <= now + 7200,
            "e 应在 [now, now+3600] 附近，实际 {e_value} vs {now}"
        );

        assert!(
            dl_req.request_line.starts_with("GET /a/b%20c.txt?e="),
            "path 必须按 path 规则转义且保留 /，实际: {}",
            dl_req.request_line
        );
        assert!(
            dl_req.request_line.contains("&token=test-ak:"),
            "token 必须在 URL 上（下载签名不走 Authorization 头），实际: {}",
            dl_req.request_line
        );
        assert!(
            dl_req.header("Authorization").is_none(),
            "下载请求不应携带 Authorization 头"
        );

        // 域名请求：UC V2 签名走 Authorization 头
        let req_a = captured_a.lock().unwrap().take().unwrap();
        assert!(req_a.request_line.starts_with("GET /v2/domains?tbl=b1"));
        assert!(
            req_a
                .header("Authorization")
                .expect("域名请求必须 V2 签名")
                .starts_with("Qiniu test-ak:")
        );

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 对象不存在（612）：先于落盘报错，不产生半成品文件
    #[test]
    fn download_missing_object_fails_without_partial_file() {
        let (addr_b, _captured_b) = spawn_mock(612, r#"{"error":"no such file"}"#);
        let domains_body: &str =
            Box::leak(format!("[\"127.0.0.1:{}\"]", addr_b.port()).into_boxed_str());
        let (addr_a, _captured_a) = spawn_mock(200, domains_body);

        let uc = format!("http://{addr_a}");
        let rsf = format!("http://{addr_b}");
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let mut provider = QiniuProvider::with_endpoints(cred, &uc, &rsf).unwrap();
        provider.use_local_download_server();

        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-dl404-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out.bin");

        let err = tokio()
            .block_on(provider.download_object_to_file("b1", "k", &dest, None))
            .unwrap_err();
        match &err {
            StorageError::Api { status, message } => {
                assert_eq!(*status, 612);
                assert!(message.contains("no such file"), "实际: {message}");
            }
            other => panic!("应报 Api 错误，实际 {other:?}"),
        }
        assert!(!dest.exists(), "612 时不应创建本地文件");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_retries_next_domain_after_forbidden() {
        let forbidden =
            "<html><head><title>403 Forbidden</title></head><body>403 Forbidden</body></html>";
        let (bad_addr, bad_captured) = spawn_mock(403, forbidden);
        let (good_addr, good_captured) = spawn_mock(200, "ok");
        let domains_body: &str = Box::leak(
            format!(
                "[\"127.0.0.1:{}\",\"127.0.0.1:{}\"]",
                bad_addr.port(),
                good_addr.port()
            )
            .into_boxed_str(),
        );
        let (uc_addr, _captured_uc) = spawn_mock(200, domains_body);

        let uc = format!("http://{uc_addr}");
        let rsf = format!("http://{good_addr}");
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let mut provider = QiniuProvider::with_endpoints(cred, &uc, &rsf).unwrap();
        provider.use_local_download_server();

        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-dl-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("out.txt");

        let total = tokio()
            .block_on(provider.download_object_to_file("b1", "a.txt", &dest, None))
            .unwrap();
        assert_eq!(total, 2);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "ok");
        assert!(bad_captured.lock().unwrap().is_some(), "第一个域名应被尝试");
        assert!(
            good_captured.lock().unwrap().is_some(),
            "第二个域名应被尝试"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_forbidden_html_reports_actionable_message() {
        let forbidden =
            "<html><head><title>403 Forbidden</title></head><body>403 Forbidden</body></html>";
        let (addr_b, _captured_b) = spawn_mock(403, forbidden);
        let domains_body: &str =
            Box::leak(format!("[\"127.0.0.1:{}\"]", addr_b.port()).into_boxed_str());
        let (addr_a, _captured_a) = spawn_mock(200, domains_body);

        let uc = format!("http://{addr_a}");
        let rsf = format!("http://{addr_b}");
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let mut provider = QiniuProvider::with_endpoints(cred, &uc, &rsf).unwrap();
        provider.use_local_download_server();
        let dest =
            std::env::temp_dir().join(format!("cloudstorage-forbidden-{}", std::process::id()));

        let err = tokio()
            .block_on(provider.download_object_to_file("b1", "k", &dest, None))
            .unwrap_err();
        match err {
            StorageError::Api { status, message } => {
                assert_eq!(status, 403);
                assert!(message.contains("下载域名拒绝访问"), "实际: {message}");
                assert!(message.contains("已尝试下载域名"), "实际: {message}");
                assert!(message.contains(&addr_b.to_string()), "实际: {message}");
                assert!(!message.contains("<html>"), "不应把 HTML 原样展示给用户");
            }
            other => panic!("应报 Api 错误，实际 {other:?}"),
        }
    }

    #[test]
    fn download_rejects_empty_key_before_network() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let err = tokio()
            .block_on(provider.download_object_to_file(
                "b1",
                "",
                &std::env::temp_dir().join("nope"),
                None,
            ))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)), "实际 {err:?}");
    }

    #[test]
    fn upload_form_posts_multipart_without_authorization_header() {
        let (addr, captured) = spawn_mock(200, r#"{"hash":"etag","key":"dir/a.bin"}"#);
        let provider = test_provider(addr);
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-up-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.bin");
        std::fs::write(&src, b"hello-upload").unwrap();

        let n = tokio()
            .block_on(provider.upload_object_from_file("b1", "dir/a.bin", &src, None))
            .unwrap();
        assert_eq!(n, 12);

        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.starts_with("POST / HTTP/1.1")
                || req.request_line.starts_with("POST / HTTP/1.0"),
            "request_line={}",
            req.request_line
        );
        let ct = req.header("Content-Type").unwrap_or("");
        assert!(
            ct.starts_with("multipart/form-data"),
            "Content-Type 应为 multipart，实际 {ct}"
        );
        assert!(
            req.header("Authorization").is_none(),
            "表单上传凭证在 body 的 token 字段，不应再带 Authorization"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn upload_rejects_empty_key_before_network() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let err = tokio()
            .block_on(provider.upload_object_from_file("b1", "", Path::new("/tmp/x"), None))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)), "实际 {err:?}");
    }

    #[test]
    fn delete_object_posts_encoded_entry_with_v2_auth() {
        let (addr, captured) = spawn_mock(200, r#"{}"#);
        let provider = test_provider(addr);
        tokio()
            .block_on(provider.delete_object("b1", "a/b"))
            .unwrap();

        let req = captured.lock().unwrap().take().unwrap();
        let entry = sign::encoded_entry("b1", "a/b");
        assert!(
            req.request_line
                .starts_with(&format!("POST /delete/{entry} ")),
            "request_line={}",
            req.request_line
        );
        let auth = req.header("Authorization").expect("删除必须 V2 签名");
        assert!(auth.starts_with("Qiniu test-ak:"), "实际 {auth}");
        let expected = sign::authorization_v2_for_url(
            &QiniuCredential::new("test-ak", "test-sk").unwrap(),
            "POST",
            &format!("http://{addr}/delete/{entry}").parse().unwrap(),
        );
        assert_eq!(auth, expected);
    }

    #[test]
    fn delete_rejects_empty_key_before_network() {
        let provider = test_provider("127.0.0.1:9".parse().unwrap());
        let err = tokio()
            .block_on(provider.delete_object("b1", ""))
            .unwrap_err();
        assert!(matches!(err, StorageError::InvalidInput(_)), "实际 {err:?}");
    }

    #[test]
    fn region_query_parses_up_domains_and_caches() {
        // UC mock 返回官方 /v4/query 结构（新字段名 hosts + preferred domains）
        let body = r#"{
            "hosts": [
                {
                    "region": "z1",
                    "ttl": 3600,
                    "up": {"domains": ["up-z1.qiniup.com", "upload-z1.qiniup.com"]},
                    "io": {"domains": ["iovip-z1.qiniuio.com"]},
                    "uc": {"domains": ["ucqbox.com"]},
                    "rs": {"domains": ["rs-z1.qbox.me"]},
                    "rsf": {"domains": ["rsf-z1.qbox.me"]},
                    "api": {"domains": ["api-z1.qiniuapi.com"]},
                    "s3": {"domains": ["s3-z1.qiniuapi.com"]}
                }
            ]
        }"#;
        let (addr, captured) = spawn_mock(200, body);
        let provider = test_provider(addr);

        // 测试模式 is_test_mode 挡住真实解析；这里直接调 query_up_host 验证解析
        let (host, ttl) = tokio().block_on(provider.query_up_host("b1")).unwrap();
        assert_eq!(
            host, "up-z1.qiniup.com",
            "取 up.domains 第一个（preferred）"
        );
        assert_eq!(ttl, 3600);
        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.starts_with("GET /v4/query?"),
            "request_line={}",
            req.request_line
        );
        assert!(
            req.request_line.contains("bucket=b1"),
            "请求必须带 bucket 参数"
        );
        assert!(
            req.request_line.contains("ak=test-ak"),
            "请求必须带 ak 参数"
        );
        assert!(
            req.header("Authorization").is_none(),
            "/v4/query 是公开接口，不带 Authorization"
        );

        // 直接调用真实解析入口，首次成功后即使一次性服务已关闭也应命中缓存。
        let (addr, _) = spawn_mock(200, body);
        let provider = test_provider(addr);
        let runtime = tokio();
        assert_eq!(runtime.block_on(provider.bucket_up_host("b1")), host);
        assert_eq!(runtime.block_on(provider.bucket_up_host("b1")), host);
    }

    #[test]
    fn region_query_accepts_legacy_regions_field_and_default_ttl() {
        // 旧字段名 regions + 无 ttl（官方 serde alias + default_ttl 语义）
        let body = r#"{"regions": [{"up": {"domains": ["up-z0.qiniup.com"]}}]}"#;
        let (addr, _captured) = spawn_mock(200, body);
        let provider = test_provider(addr);
        let (host, ttl) = tokio().block_on(provider.query_up_host("b1")).unwrap();
        assert_eq!(host, "up-z0.qiniup.com");
        assert_eq!(ttl, 86_400);
    }

    #[test]
    fn region_query_error_response_fails_cleanly() {
        // 631 空间不存在：check_status 报 Api 错误（不静默吞掉）
        let (addr, _captured) = spawn_mock(631, r#"{"error":"no such bucket"}"#);
        let provider = test_provider(addr);
        let err = tokio().block_on(provider.query_up_host("b1")).unwrap_err();
        assert!(matches!(err, StorageError::Api { .. }), "实际 {err:?}");
    }

    #[test]
    fn signed_get_url_queries_domains_and_embeds_token() {
        let (addr, captured) = spawn_mock(200, r#"["cdn.example.com"]"#);
        let provider = test_provider(addr);
        let url = tokio()
            .block_on(provider.signed_get_url("b1", "a b/中文.png", 3600))
            .unwrap();
        assert!(
            url.starts_with("https://cdn.example.com/a%20b/%E4%B8%AD%E6%96%87.png?e="),
            "url={url}"
        );
        assert!(url.contains("&token=test-ak:"), "url={url}");
        assert!(!url.contains(' '), "url={url}");
        assert!(!url.contains("中文"), "url={url}");
        let req = captured.lock().unwrap().take().unwrap();
        assert!(
            req.request_line.starts_with("GET /v2/domains?tbl=b1 "),
            "request_line={}",
            req.request_line
        );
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
    fn empty_bound_domains_fails_actionably_without_falling_back_to_io_vip() {
        let (uc_dl, _) = spawn_mock(200, "[]");
        let cred = QiniuCredential::new("test-ak", "test-sk").unwrap();
        let provider = QiniuProvider::with_endpoints(
            cred.clone(),
            &format!("http://{uc_dl}"),
            &format!("http://{uc_dl}"),
        )
        .unwrap();
        let dest =
            std::env::temp_dir().join(format!("cloudstorage-nodomain-{}", std::process::id()));
        let dl_err = tokio()
            .block_on(provider.download_object_to_file("b1", "a.txt", &dest, None))
            .unwrap_err();
        match &dl_err {
            StorageError::InvalidResponse(msg) => {
                assert!(msg.contains("未绑定可用下载域名"), "实际: {msg}");
                assert!(!msg.contains("iovip"), "不应回退到公共源站: {msg}");
            }
            other => panic!("应报 InvalidResponse，实际: {other:?}"),
        }

        let (uc_url, _) = spawn_mock(200, "[]");
        let provider = QiniuProvider::with_endpoints(
            cred,
            &format!("http://{uc_url}"),
            &format!("http://{uc_url}"),
        )
        .unwrap();
        let url_err = tokio()
            .block_on(provider.signed_get_url("b1", "a.txt", 3600))
            .unwrap_err();
        match &url_err {
            StorageError::InvalidResponse(msg) => {
                assert!(msg.contains("未绑定可用下载域名"), "实际: {msg}");
                assert!(
                    !msg.contains("iovip"),
                    "复制外链不应生成公共源站链接: {msg}"
                );
            }
            other => panic!("应报 InvalidResponse，实际: {other:?}"),
        }
    }

    #[test]
    fn signed_get_url_prioritizes_custom_https_domain_and_never_downgrades() {
        for (body, prefix) in [
            (
                r#"["http://plain.example.com","demo.hn-bkt.clouddn.com","https://cdn.example.com/"]"#,
                "https://cdn.example.com/",
            ),
            (
                r#"["demo.bkt.clouddn.com"]"#,
                "https://demo.bkt.clouddn.com/",
            ),
        ] {
            let provider = test_provider(spawn_mock(200, body).0);
            let url = tokio()
                .block_on(provider.signed_get_url("b1", "a.txt", 3600))
                .unwrap();
            assert!(url.starts_with(prefix));
        }
    }

    #[test]
    fn rejects_unsafe_domain_for_both_signed_links_and_downloads() {
        const UNSAFE: &str = r#"["http://plain.example.com","https://user@cdn.example.com","test.com/path","test.com?token=secret","ftp://invalid"]"#;
        let provider = test_provider(spawn_mock(200, UNSAFE).0);
        let err = tokio()
            .block_on(provider.signed_get_url("b1", "a.txt", 3600))
            .unwrap_err();
        assert!(err.to_string().contains("HTTPS"));
        let provider = test_provider(spawn_mock(200, UNSAFE).0);
        let dest = std::env::temp_dir().join(format!("stratum-no-http-{}", std::process::id()));
        let err = tokio()
            .block_on(provider.download_object_to_file("b1", "a.txt", &dest, None))
            .unwrap_err();
        assert!(err.to_string().contains("HTTPS"));
        assert!(!err.to_string().contains("secret"));
        assert!(!dest.exists());
        let err = tokio()
            .block_on(provider.download_http.get("http://127.0.0.1:9/").send())
            .unwrap_err();
        assert!(err.is_builder());
    }

    #[test]
    fn tls_failure_tries_next_https_domain_without_plaintext_retry() {
        let listeners = [
            TcpListener::bind("127.0.0.1:0").unwrap(),
            TcpListener::bind("127.0.0.1:0").unwrap(),
        ];
        let addresses = listeners.each_ref().map(|l| l.local_addr().unwrap());
        let servers = listeners.each_ref().map(|l| {
            let listener = l.try_clone().unwrap();
            thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut first = [0; 1];
                stream.read_exact(&mut first).unwrap();
                assert_eq!(first[0], 0x16, "应首先发起 TLS 握手");
            })
        });
        let domains = format!(r#"["{}","{}"]"#, addresses[0], addresses[1]);
        let provider = test_provider(spawn_mock(200, domains.leak()).0);
        let dest = std::env::temp_dir().join(format!("stratum-tls-only-{}", std::process::id()));
        let err = tokio().block_on(async {
            tokio::time::timeout(
                Duration::from_secs(4),
                provider.download_object_to_file("b1", "private.txt", &dest, None),
            )
            .await
            .unwrap()
            .unwrap_err()
        });
        let message = err.to_string();
        for ((listener, server), addr) in listeners.into_iter().zip(servers).zip(addresses) {
            assert!(message.contains(&format!("https://{addr}")));
            server.join().unwrap();
            listener.set_nonblocking(true).unwrap();
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
        assert!(!message.contains("http://"));
        assert!(!message.contains("private.txt"));
        assert!(!message.contains("token="));
        assert!(!dest.exists());
    }
}
