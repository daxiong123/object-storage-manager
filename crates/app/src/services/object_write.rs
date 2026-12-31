//! 同桶操作按原始对象键核对来源。服务器拒绝、回执丢失和部分成功分别报告。
use super::{AppServices, AppServicesError as Error, BuiltProvider, ObjectWriteSession};
use object_storage_core::StorageError;
use object_storage_domain::{Account, CloudObject};
use reqwest::{Response, header::HeaderMap};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Copy,
    Move,
    Rename,
}

fn validate(from: &str, to: &str, op: Operation) -> Result<(), Error> {
    if from == to {
        return Err(StorageError::InvalidInput("新名称与原名称相同".into()).into());
    }
    if op == Operation::Rename {
        let split = |key: &str| key.rfind('/').map_or(0, |pos| pos + 1);
        let (dir, name) = to.split_at(split(to));
        if dir != &from[..split(from)] || name.trim().is_empty() || matches!(name, "." | "..") {
            return Err(StorageError::InvalidInput("请在原目录内输入有效的文件名".into()).into());
        }
    }
    for key in [from, to] {
        if key.is_empty()
            || key.ends_with('/')
            || object_storage_core::dot_segment_error(key).is_some()
        {
            return Err(StorageError::InvalidInput("请指定可按原样访问的文件".into()).into());
        }
    }
    Ok(())
}

impl AppServices {
    pub fn copy_move_in_session(
        &self,
        session: &ObjectWriteSession,
        bucket: &str,
        expected: &CloudObject,
        to: &str,
        remove_source: bool,
    ) -> Result<(), Error> {
        let op = if remove_source {
            Operation::Move
        } else {
            Operation::Copy
        };
        self.write_new_key(session, bucket, &expected.key, to, op, Some(expected))
    }

    pub fn rename_object_checked(
        &self,
        account: &Account,
        bucket: &str,
        expected: &CloudObject,
        to: &str,
    ) -> Result<(), Error> {
        let session = self.begin_object_write(account)?;
        self.write_new_key(
            &session,
            bucket,
            &expected.key,
            to,
            Operation::Rename,
            Some(expected),
        )
    }

    pub fn copy_object(&self, id: &str, bucket: &str, from: &str, to: &str) -> Result<(), Error> {
        self.write_by_id(id, bucket, from, to, Operation::Copy)
    }
    pub fn move_object(&self, id: &str, bucket: &str, from: &str, to: &str) -> Result<(), Error> {
        self.write_by_id(id, bucket, from, to, Operation::Move)
    }
    pub fn rename_object(&self, id: &str, bucket: &str, from: &str, to: &str) -> Result<(), Error> {
        self.write_by_id(id, bucket, from, to, Operation::Rename)
    }
    fn write_by_id(
        &self,
        id: &str,
        bucket: &str,
        from: &str,
        to: &str,
        op: Operation,
    ) -> Result<(), Error> {
        validate(from, to, op)?;
        let (account, provider) = self.build_provider(id)?;
        self.write_new_key(
            &ObjectWriteSession { account, provider },
            bucket,
            from,
            to,
            op,
            None,
        )
    }
    fn write_new_key(
        &self,
        session: &ObjectWriteSession,
        bucket: &str,
        from: &str,
        to: &str,
        op: Operation,
        expected: Option<&CloudObject>,
    ) -> Result<(), Error> {
        let check = || {
            self.confirm_session(&session.account, &session.provider)
                .map_err(Error::Rename)
        };
        check()?;
        self.runtime.block_on(write_new_key_with_provider(
            &session.provider,
            bucket,
            from,
            to,
            op,
            expected,
            check,
        ))
    }
}

fn check_snapshot(
    expected: Option<&CloudObject>,
    key: &str,
    size: Option<u64>,
    etag: Option<&str>,
    modified: Option<i64>,
    precise: bool,
) -> Result<(), Error> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let same_time = modified.is_some_and(|time| {
        if precise {
            time == expected.put_time_millis
        } else {
            time / 1000 == expected.put_time_millis / 1000
        }
    });
    if expected.key != key
        || size != Some(expected.size)
        || expected.put_time_millis <= 0
        || !same_time
        || etag.is_none_or(str::is_empty)
        || expected.etag.as_deref() != etag
    {
        return Err(Error::Rename(format!(
            "来源「{key}」已变化或缺少核验信息，未执行，请刷新后重新选择"
        )));
    }
    Ok(())
}

async fn xml_body(mut response: Response) -> Result<String, StorageError> {
    if response.status() != reqwest::StatusCode::OK {
        return Err(StorageError::InvalidResponse("未收到完成确认".into()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| StorageError::Network("读取操作回执失败".into()))?
    {
        if bytes.len() + chunk.len() > 64 * 1024 {
            return Err(StorageError::InvalidResponse("操作回执过大".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(bytes).map_err(|_| StorageError::InvalidResponse("操作回执编码不正确".into()))
}

fn require_unversioned(xml: &str) -> Result<(), Error> {
    let invalid =
        || Error::Rename("无法确认版本控制状态，未执行。请检查存储桶的版本控制读取权限".into());
    let doc = roxmltree::Document::parse(xml).map_err(|_| invalid())?;
    let root = doc.root_element();
    if !root.has_tag_name("VersioningConfiguration") {
        return Err(invalid());
    }
    for node in root.children() {
        if node.is_text() && node.text().is_some_and(|v| v.trim().is_empty()) {
            continue;
        }
        if node.has_tag_name("Status")
            && matches!(node.text().map(str::trim), Some("Enabled" | "Suspended"))
        {
            return Err(Error::Rename(
                "存储桶已开启或暂停版本控制，无法保证不覆盖同名对象，未执行。请在厂商控制台处理"
                    .into(),
            ));
        }
        return Err(invalid());
    }
    Ok(())
}

async fn check_versioning(provider: &BuiltProvider, bucket: &str) -> Result<(), Error> {
    let response = match provider {
        BuiltProvider::Aliyun(a) => a.versioning(bucket).await,
        BuiltProvider::Tencent(t) => t.versioning(bucket).await,
        BuiltProvider::Qiniu(_) => unreachable!(),
    }
    .map_err(|e| {
        Error::Rename(format!(
            "无法核验版本控制，请检查存储桶版本控制读取权限。{e}"
        ))
    })?;
    require_unversioned(&xml_body(response).await?)
}

#[derive(PartialEq, Eq)]
struct Properties {
    etag: String,
    size: u64,
    modified: String,
    metadata: Vec<(String, Vec<u8>)>,
}
impl Properties {
    fn parse(headers: &HeaderMap) -> Result<Self, Error> {
        let missing = || Error::Rename("缺少对象校验属性，请刷新后重新选择".into());
        let get = |key: &str| {
            headers
                .get(key)
                .and_then(|v| v.to_str().ok())
                .filter(|s| !s.is_empty())
                .ok_or_else(missing)
        };
        let etag = get("etag")?;
        let tag = etag.trim_matches('"');
        if tag.is_empty()
            || !tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(missing());
        }
        if headers.contains_key("x-oss-version-id") || headers.contains_key("x-cos-version-id") {
            return Err(Error::Rename(
                "对象带版本标记，无法保证安全操作，请改用厂商控制台".into(),
            ));
        }
        let mut metadata: Vec<_> = headers
            .iter()
            .filter_map(|(name, value)| {
                let name = name.as_str();
                (matches!(
                    name,
                    "content-type"
                        | "content-language"
                        | "content-encoding"
                        | "cache-control"
                        | "content-disposition"
                        | "expires"
                        | "x-oss-storage-class"
                        | "x-cos-storage-class"
                ) || name.starts_with("x-oss-meta-")
                    || name.starts_with("x-cos-meta-"))
                .then(|| (name.to_owned(), value.as_bytes().to_vec()))
            })
            .collect();
        metadata.sort();
        Ok(Self {
            etag: etag.to_owned(),
            size: get("content-length")?.parse().map_err(|_| missing())?,
            modified: get("last-modified")?.to_owned(),
            metadata,
        })
    }
}
async fn head(provider: &BuiltProvider, bucket: &str, key: &str) -> Result<Properties, Error> {
    let headers = match provider {
        BuiltProvider::Aliyun(a) => a.head_object(bucket, key).await?,
        BuiltProvider::Tencent(t) => t.head_object(bucket, key).await?,
        BuiltProvider::Qiniu(_) => unreachable!(),
    };
    Properties::parse(&headers)
}

fn denied(error: &StorageError) -> bool {
    matches!(error,
        StorageError::Auth(_) | StorageError::InvalidInput(_) |
        StorageError::Api{status:400..=407|409..=499|612|614|631,..}
    )
}
fn write_error(from: &str, to: &str, moving: bool, error: StorageError) -> Error {
    eprintln!(
        "[object_write] stage=create rejected={} moving={moving}",
        denied(&error)
    );
    if denied(&error) {
        let reason = match error {
            StorageError::Api {
                status: 409 | 614, ..
            } => "目标已存在或写入冲突",
            StorageError::Api { status: 412, .. } => "来源已变化",
            _ => "写入请求被拒绝",
        };
        Error::WriteRejected(format!(
            "{reason}，未写入「{to}」，源对象「{from}」已保留。{error}"
        ))
    } else if moving {
        Error::MoveUnknown(format!(
            "移动结果未知，请核对「{from}」和「{to}」，不要直接重试。{error}"
        ))
    } else {
        Error::DestinationUnknown(format!(
            "目标「{to}」写入结果未知，未删除源对象「{from}」。请核对后再操作。{error}"
        ))
    }
}

struct CopyReceipt {
    etag: String,
    modified: i64,
}
async fn copy_receipt(response: Response) -> Result<CopyReceipt, StorageError> {
    let invalid = || StorageError::InvalidResponse("未收到可核验的复制回执".into());
    if response.headers().contains_key("x-oss-version-id")
        || response.headers().contains_key("x-cos-version-id")
    {
        return Err(StorageError::InvalidResponse(
            "复制期间桶版本状态改变，请核对目标版本".into(),
        ));
    }
    let raw = xml_body(response).await?;
    let doc = roxmltree::Document::parse(&raw).map_err(|_| invalid())?;
    let root = doc.root_element();
    if !root.has_tag_name("CopyObjectResult") || root.descendants().any(|n| n.has_tag_name("Error"))
    {
        return Err(invalid());
    }
    let mut tags = root.children().filter(|n| n.has_tag_name("ETag"));
    let tag = tags
        .next()
        .and_then(|n| n.text())
        .map(|t| t.trim_matches('"'))
        .filter(|v| !v.is_empty())
        .ok_or_else(invalid)?;
    if tags.next().is_some() {
        return Err(invalid());
    }
    let mut dates = root.children().filter(|n| n.has_tag_name("LastModified"));
    let modified = dates
        .next()
        .and_then(|n| n.text())
        .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
        .ok_or_else(invalid)?;
    if dates.next().is_some() {
        return Err(invalid());
    }
    Ok(CopyReceipt {
        etag: tag.to_owned(),
        modified: modified.timestamp(),
    })
}

async fn write_new_key_with_provider(
    provider: &BuiltProvider,
    bucket: &str,
    from: &str,
    to: &str,
    op: Operation,
    expected: Option<&CloudObject>,
    check: impl Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    validate(from, to, op)?;
    if let BuiltProvider::Qiniu(q) = provider {
        let stat = q.stat_object(bucket, from).await?;
        check_snapshot(
            expected,
            from,
            stat["fsize"].as_u64(),
            stat["hash"].as_str(),
            stat["lastModify"].as_i64().map(|v| v / 10_000),
            true,
        )?;
        check()?;
        let moving = op != Operation::Copy;
        return q
            .copy_or_move_new(bucket, from, to, moving)
            .await
            .map_err(|error| write_error(from, to, moving, error));
    }
    let original = head(provider, bucket, from).await?;
    let modified = chrono::DateTime::parse_from_rfc2822(&original.modified)
        .map_err(|_| Error::Rename("来源修改时间无效，未执行".into()))?;
    check_snapshot(
        expected,
        from,
        Some(original.size),
        Some(original.etag.trim_matches('"')),
        Some(modified.timestamp_millis()),
        false,
    )?;
    check_versioning(provider, bucket).await?;
    check()?;
    let request = match provider {
        BuiltProvider::Aliyun(a) => {
            a.copy_new(bucket, from, to, &original.etag, &original.modified)
                .await
        }
        BuiltProvider::Tencent(t) => {
            t.copy_new(bucket, from, to, &original.etag, &original.modified)
                .await
        }
        BuiltProvider::Qiniu(_) => unreachable!(),
    };
    let receipt = copy_receipt(request.map_err(|e| write_error(from, to, false, e))?)
        .await
        .map_err(|e| write_error(from, to, false, e))?;
    if op == Operation::Copy {
        return Ok(());
    }
    let retained = |reason: &str| {
        Error::SourceRetained(format!(
            "目标「{to}」已创建，源对象「{from}」已保留。{reason}"
        ))
    };
    if op == Operation::Move {
        return Err(retained(
            "服务商无法按原对象条件删除。请核对两处文件后，在原列表手动删除源对象。",
        ));
    }
    // 同目录改名沿用复制后删除。删除前重查两端和版本开关，已知变化一律停下。
    let verify = async {
        check_versioning(provider, bucket).await?;
        let created = head(provider, bucket, to).await?;
        let timestamp = chrono::DateTime::parse_from_rfc2822(&created.modified)
            .map_err(|_| Error::Rename("无法核验目标时间".into()))?;
        if created.etag.trim_matches('"') != receipt.etag
            || timestamp.timestamp() != receipt.modified
            || created.metadata != original.metadata
            || created.size != original.size
            || head(provider, bucket, from).await? != original
        {
            return Err(Error::Rename("来源或目标已变化，请刷新核对".into()));
        }
        check()
    }
    .await;
    if let Err(error) = verify {
        return Err(retained(&error.to_string()));
    }
    provider.delete_object(bucket, from).await.map_err(|error| {
        if denied(&error) {
            retained(&format!("删除请求被拒绝。{error}"))
        } else {
            Error::SourceUnknown(format!(
                "目标「{to}」已创建，源对象「{from}」删除结果未知，请刷新核对。{error}"
            ))
        }
    })
}

#[cfg(test)]
mod tests;
