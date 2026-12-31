use super::*;
use serde_json::Value;

// 旧下载路径有自己的域名优先级。分享必须完全排除厂商的临时测试域名。
fn temporary_domain(host: &str) -> bool {
    [".clouddn.com", ".qiniucdn.com", ".qiniudn.com", ".qbox.me"]
        .iter()
        .any(|suffix| host.ends_with(suffix))
}

impl QiniuProvider {
    pub async fn stat_object(&self, bucket: &str, key: &str) -> Result<Value, StorageError> {
        if bucket.is_empty() || key.is_empty() {
            return Err(StorageError::InvalidInput("空间与对象键不能为空".into()));
        }
        let url = self.rs_url(&format!("stat/{}", sign::encoded_entry(bucket, key)))?;
        let auth = sign::authorization_v2_for_url(&self.cred, "GET", &url);
        self.control_json(
            self.http.get(url).header(AUTHORIZATION, auth),
            "stat_object",
        )
        .await
    }

    pub async fn bound_domains(&self, bucket: &str) -> Result<Vec<String>, StorageError> {
        Ok(self
            .bucket_domains(bucket)
            .await?
            .into_iter()
            .filter_map(|host| download_domain_host(&host))
            .filter(|host| !temporary_domain(host))
            .collect())
    }

    #[cfg(feature = "test-support")]
    pub fn with_loopback_domain_info(mut self) -> Self {
        assert_eq!(self.uc_base.host_str(), Some("127.0.0.1"));
        self.local_domain_info = true;
        self
    }

    pub async fn domain_info(&self, host: &str) -> Result<Value, StorageError> {
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        {
            return Err(StorageError::InvalidInput("无法读取该加速域名配置".into()));
        }
        let path = format!("/domain/{host}");
        if self.is_test_mode() {
            #[cfg(feature = "test-support")]
            if self.local_domain_info {
                return self
                    .control_json(self.http.get(self.uc_url(&path)?), "domain_info")
                    .await;
            }
            return Err(StorageError::InvalidInput("无法读取该加速域名配置".into()));
        }
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let data = sign::build_v2_sign_data(
            "GET",
            &path,
            None,
            "api.qiniu.com",
            None,
            None,
            &[("X-Qiniu-Date", &stamp)],
        );
        let auth = sign::authorization_v2(&self.cred, &data);
        self.control_json(
            self.http
                .get(format!("https://api.qiniu.com{path}"))
                .header(AUTHORIZATION, auth)
                .header("X-Qiniu-Date", stamp),
            "domain_info",
        )
        .await
    }

    pub fn private_url(&self, host: &str, key: &str, ttl: u64) -> Result<String, StorageError> {
        if download_domain_host(host).as_deref() != Some(host)
            || host.contains(':')
            || temporary_domain(host)
            || key.is_empty()
            || object_storage_core::dot_segment_error(key).is_some()
            || !(1..=604800).contains(&ttl)
        {
            return Err(StorageError::InvalidInput("私有签名参数无效".into()));
        }
        let deadline = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| StorageError::InvalidInput("系统时间异常".into()))?
            .as_secs()
            + ttl;
        let path = key
            .split('/')
            .map(sign::percent_encode_query_value)
            .collect::<Vec<_>>()
            .join("/");
        let url = format!("https://{host}/{path}?e={deadline}");
        Ok(format!(
            "{url}&token={}",
            sign::sign_token(&self.cred, url.as_bytes())
        ))
    }

    pub async fn refresh_api(&self, query: bool, params: Value) -> Result<Value, StorageError> {
        if self.is_test_mode() {
            return Err(StorageError::InvalidInput(
                "模拟环境禁止调用在线刷新".into(),
            ));
        }
        let path = if query {
            "/v2/tune/refresh/list"
        } else {
            "/v2/tune/refresh"
        };
        let token = sign::sign_token(&self.cred, format!("{path}\n").as_bytes());
        let request = self
            .http
            .post(format!("https://fusion.qiniuapi.com{path}"))
            .header(AUTHORIZATION, format!("QBox {token}"))
            .json(&params);
        self.control_json(request, "refresh").await
    }

    async fn control_json(
        &self,
        request: reqwest::RequestBuilder,
        stage: &str,
    ) -> Result<Value, StorageError> {
        let response = request
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|e| StorageError::Network(format!("{stage}: {}", e.without_url())))?;
        let mut response = self.check_status(response, stage).await?;
        let mut body = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?
        {
            if body.len() + part.len() > 1024 * 1024 {
                return Err(StorageError::InvalidResponse(format!("{stage}: 响应过大")));
            }
            body.extend_from_slice(&part);
        }
        serde_json::from_slice(&body)
            .map_err(|_| StorageError::InvalidResponse(format!("{stage}: 响应格式错误")))
    }
}
