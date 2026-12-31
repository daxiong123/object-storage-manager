use super::*;

impl AliyunProvider {
    pub fn share_url(
        &self,
        bucket: &str,
        location: &str,
        key: &str,
        ttl: u64,
    ) -> Result<String, StorageError> {
        if !(1..=604800).contains(&ttl)
            || key.is_empty()
            || object_storage_core::dot_segment_error(key).is_some()
        {
            return Err(StorageError::InvalidInput(
                "对象键或链接有效期不合法".into(),
            ));
        }
        let mut url = self.object_url(bucket, location, key)?;
        url.set_query(Some(&sign::presigned_query(
            &self.cred,
            location,
            &format!("/{bucket}/{key}"),
            ttl,
        )));
        Ok(url.to_string())
    }

    pub async fn head_object(
        &self,
        bucket: &str,
        key: &str,
    ) -> Result<reqwest::header::HeaderMap, StorageError> {
        if key.is_empty() || object_storage_core::dot_segment_error(key).is_some() {
            return Err(StorageError::InvalidInput("对象键不合法".into()));
        }
        let location = self.bucket_location(bucket).await?;
        let url = self.object_url(bucket, &location, key)?;
        let (date, auth) = sign::headers(
            &self.cred,
            "HEAD",
            &location,
            &format!("/{bucket}/{key}"),
            "",
            false,
        );
        let response = self
            .http
            .head(url)
            .timeout(Duration::from_secs(15))
            .header("x-oss-date", date)
            .header("x-oss-content-sha256", "UNSIGNED-PAYLOAD")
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
        let location = self.bucket_location(bucket).await?;
        let mut url = self.object_url(bucket, &location, "")?;
        url.set_query(Some("versioning"));
        let (stamp, auth) = sign::headers(
            &self.cred,
            "GET",
            &location,
            &format!("/{bucket}/"),
            "versioning",
            false,
        );
        let response = self
            .http
            .get(url)
            .header("x-oss-content-sha256", "UNSIGNED-PAYLOAD")
            .header("x-oss-date", stamp)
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
        for key in [from, to] {
            if key.is_empty() || object_storage_core::dot_segment_error(key).is_some() {
                return Err(StorageError::InvalidInput("对象键不合法".into()));
            }
        }
        let location = self.bucket_location(bucket).await?;
        let url = self.object_url(bucket, &location, to)?;
        let source = format!("/{bucket}/{}", sign::percent_encode_path(from));
        let (stamp, auth) = sign::copy_headers(
            &self.cred,
            &location,
            &format!("/{bucket}/{to}"),
            &source,
            etag,
            modified,
        );
        let response = self
            .http
            .put(url)
            .header("x-oss-content-sha256", "UNSIGNED-PAYLOAD")
            .header("x-oss-date", stamp)
            .header(AUTHORIZATION, auth)
            .header("x-oss-copy-source", source)
            .header("x-oss-copy-source-if-match", etag)
            .header("x-oss-copy-source-if-unmodified-since", modified)
            .header("x-oss-forbid-overwrite", "true")
            .header("content-length", 0)
            .send()
            .await
            .map_err(|e| StorageError::Network(e.without_url().to_string()))?;
        self.check_status(response, "copy_object").await
    }
}
