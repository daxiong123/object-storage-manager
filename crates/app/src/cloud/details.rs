use super::*;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObjectDetails {
    pub size: Option<u64>,
    pub modified_millis: Option<i64>,
    pub uploaded_millis: Option<i64>,
    pub etag: Option<String>,
    pub fields: Vec<(String, String)>,
    pub metadata: Vec<(String, String)>,
}
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct DetailError {
    pub missing: bool,
    pub message: String,
}

impl From<StorageError> for DetailError {
    fn from(e: StorageError) -> Self {
        let missing = matches!(
            &e,
            StorageError::Api {
                status: 404 | 612,
                ..
            }
        );
        let message = if missing {
            "未找到该对象，请刷新列表".into()
        } else {
            e.to_string()
        };
        Self { missing, message }
    }
}
impl AppServices {
    pub fn object_details(
        &self,
        account: &Account,
        bucket: &str,
        key: &str,
    ) -> Result<ObjectDetails, DetailError> {
        let invalid = |message| DetailError {
            missing: false,
            message,
        };
        check_key(key).map_err(invalid)?;
        let p = self.cloud_provider(account).map_err(invalid)?;
        let response = self
            .runtime_handle()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(15), async {
                    match &p {
                        BuiltProvider::Qiniu(q) => from_stat(&q.stat_object(bucket, key).await?),
                        BuiltProvider::Aliyun(a) => {
                            Ok(from_headers(&a.head_object(bucket, key).await?, "x-oss-"))
                        }
                        BuiltProvider::Tencent(t) => {
                            Ok(from_headers(&t.head_object(bucket, key).await?, "x-cos-"))
                        }
                    }
                })
                .await
            })
            .map_err(|_| invalid("读取属性超时，请重试".into()))?;
        self.confirm_session(account, &p).map_err(invalid)?;
        response.map_err(Into::into)
    }
}
fn visible(name: &str) -> bool {
    let key = name.to_ascii_lowercase();
    ![
        "authorization",
        "cookie",
        "secret",
        "token",
        "credential",
        "signature",
        "access-key",
        "accesskey",
        "password",
        "api-key",
    ]
    .iter()
    .any(|s| key.contains(s))
}
fn from_headers(h: &reqwest::header::HeaderMap, prefix: &str) -> ObjectDetails {
    let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok());
    let mut d = ObjectDetails {
        size: get("content-length").and_then(|v| v.parse().ok()),
        modified_millis: get("last-modified")
            .and_then(|v| chrono::DateTime::parse_from_rfc2822(v).ok())
            .map(|t| t.timestamp_millis()),
        etag: get("etag").map(|s| s.trim_matches('"').to_owned()),
        ..Default::default()
    };
    for key in [
        "Content-Type",
        "Content-Disposition",
        "Cache-Control",
        "Content-Encoding",
        "Expires",
    ] {
        d.fields
            .push((key.into(), get(key).unwrap_or("未设置").into()));
    }
    for (suffix, label) in [
        ("storage-class", "存储类型"),
        ("restore", "归档恢复"),
        ("expiration", "对象到期"),
        ("version-id", "版本 ID"),
        ("hash-crc64ecma", "CRC64"),
    ] {
        d.fields.push((
            label.into(),
            get(&format!("{prefix}{suffix}")).unwrap_or("未提供").into(),
        ));
    }
    if get(&format!("{prefix}storage-class")).is_some_and(|class| {
        matches!(
            class.to_ascii_lowercase().as_str(),
            "archive" | "coldarchive" | "deeparchive" | "deep_archive"
        )
    }) && !get(&format!("{prefix}restore"))
        .is_some_and(|v| v.contains("ongoing-request=\"false\""))
    {
        d.fields.push((
            "读取提示".into(),
            "归档对象尚未确认恢复，读取前请在控制台核对恢复状态。".into(),
        ));
    }
    let meta = format!("{prefix}meta-");
    for (key, value) in h {
        if let Some(name) = key.as_str().strip_prefix(&meta)
            && visible(name)
        {
            d.metadata.push((
                name.into(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            ));
        }
    }
    d.metadata.sort();
    d
}
fn from_stat(v: &Value) -> Result<ObjectDetails, StorageError> {
    let ms = |k: &str| v[k].as_i64().filter(|v| *v > 0).map(|v| v / 10000);
    let mut d = ObjectDetails {
        size: Some(
            v["fsize"]
                .as_u64()
                .ok_or_else(|| StorageError::InvalidResponse("七牛属性缺少文件大小".into()))?,
        ),
        etag: v["hash"].as_str().map(String::from),
        modified_millis: ms("lastModify"),
        uploaded_millis: ms("putTime"),
        ..Default::default()
    };
    for (key, label) in [
        ("mimeType", "Content-Type"),
        ("type", "存储类型"),
        ("restoreStatus", "归档恢复"),
        ("expiration", "对象到期（Unix 秒）"),
        ("md5", "MD5"),
        ("status", "文件状态"),
    ] {
        let value = match (key, v[key].as_u64()) {
            ("type", Some(0)) => "标准存储".into(),
            ("type", Some(1)) => "低频存储".into(),
            ("type", Some(2)) => "归档存储".into(),
            ("type", Some(3)) => "深度归档存储".into(),
            ("type", Some(4)) => "归档直读存储".into(),
            ("type", Some(5)) => "智能分层存储".into(),
            ("restoreStatus", Some(1)) => "解冻中，暂不可读".into(),
            ("restoreStatus", Some(2)) => "解冻完成".into(),
            ("restoreStatus", None) if matches!(v["type"].as_u64(), Some(2 | 3)) => {
                "尚未解冻，请在控制台申请恢复".into()
            }
            ("status", Some(1)) => "已禁用".into(),
            _ => match &v[key] {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => "未提供".into(),
            },
        };
        d.fields.push((label.into(), value));
    }
    for label in [
        "Content-Disposition",
        "Cache-Control",
        "Content-Encoding",
        "Expires",
    ] {
        d.fields
            .push((label.into(), "服务商不支持通过此接口读取".into()));
    }
    if let Some(meta) = v["x-qn-meta"].as_object() {
        for (k, v) in meta {
            if let Some(text) = v.as_str()
                && visible(k)
            {
                d.metadata.push((k.clone(), text.into()));
            }
        }
    }
    d.metadata.sort();
    Ok(d)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_dates_and_filtered_metadata() {
        let v = json!({"fsize":2,"lastModify":2000000,"putTime":1000000,"x-qn-meta":{"name":"hello","token":"omit"}});
        let d = from_stat(&v).unwrap();
        assert_eq!(d.modified_millis, Some(200));
        assert_eq!(d.uploaded_millis, Some(100));
        assert_eq!(d.metadata.len(), 1);
        let archive = from_stat(&json!({"fsize":0,"type":2})).unwrap();
        assert!(archive.fields.iter().any(|(_, v)| v.contains("尚未解冻")));
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-oss-meta-name", "photo".parse().unwrap());
        h.insert("x-oss-meta-cookie", "private".parse().unwrap());
        h.insert(
            "last-modified",
            "Tue, 04 Jun 2024 16:29:00 GMT".parse().unwrap(),
        );
        let d = from_headers(&h, "x-oss-");
        assert!(d.modified_millis.is_some());
        assert_eq!(d.metadata.len(), 1);
    }
}
