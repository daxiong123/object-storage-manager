use super::*;
impl TencentProvider {
    pub async fn bucket_region(&self, bucket: &str) -> Result<String, StorageError> {
        self.require_bucket_shape(bucket)?;
        self.resolve_region(bucket, None).await
    }
    pub async fn head_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<reqwest::header::HeaderMap, StorageError> {
        self.require_bucket_and_key(bucket, key)?;
        let region = self.resolve_region(bucket, None).await?;
        let host = self.bucket_host(bucket, &region)?;
        let url = self.object_url(bucket, &region, key)?;
        let auth = self.sign_request("HEAD", &host, &Self::signing_path(key), &[], &[])?;
        let response = self
            .http
            .head(url)
            .timeout(Duration::from_secs(15))
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?;
        Ok(self
            .check_status(response, "head_object")
            .await?
            .headers()
            .clone())
    }

    pub async fn versioning(&self, bucket: &str) -> Result<reqwest::Response, StorageError> {
        let region = self.bucket_region(bucket).await?;
        let host = self.bucket_host(bucket, &region)?;
        let mut url = self.object_url(bucket, &region, "")?;
        if !self.test_mode {
            url.set_path("/");
        }
        url.set_query(Some("versioning"));
        let auth = self.sign_request(
            "GET",
            &host,
            "/",
            &[("versioning".into(), String::new())],
            &[],
        )?;
        let response = self
            .http
            .get(url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?;
        self.check_status(response, "get_bucket_versioning").await
    }

    pub async fn copy_new(
        &self,
        bucket: &str,
        from: &str,
        to: &str,
        etag: &str,
        modified: &str,
    ) -> Result<reqwest::Response, StorageError> {
        self.require_bucket_and_key(bucket, from)?;
        self.require_bucket_and_key(bucket, to)?;
        let region = self.bucket_region(bucket).await?;
        let host = self.bucket_host(bucket, &region)?;
        let url = self.object_url(bucket, &region, to)?;
        let source = format!("{host}/{}", sign::percent_encode_path(from));
        let headers = [
            ("x-cos-copy-source", source.as_str()),
            ("x-cos-copy-source-if-match", etag),
            ("x-cos-copy-source-if-unmodified-since", modified),
            ("x-cos-forbid-overwrite", "true"),
        ];
        let auth = self.sign_request("PUT", &host, &Self::signing_path(to), &[], &headers)?;
        let mut request = self
            .http
            .put(url)
            .header(AUTHORIZATION, auth)
            .header("content-length", 0);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let response = request
            .send()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?;
        self.check_status(response, "copy_object").await
    }
}
