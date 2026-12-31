//! 身份固定的分享、对象属性和 CDN 操作。由后台执行器调用。
mod details;
mod domains;
mod purge;
pub use details::{DetailError, ObjectDetails};
pub use domains::DomainInfo;
pub use purge::{PurgeItem, PurgeState, purge_targets};

use crate::{AppServices, BuiltProvider};
use object_storage_core::StorageError;
use object_storage_domain::{Account, Bucket};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ShareMode {
    Storage,
    Public(String),
    QiniuPrivate(String),
    Manual(String),
}

pub fn manual_host(input: &str) -> Result<String, String> {
    let invalid = "请输入 HTTPS 业务域名，不能包含路径、用户信息、参数或非标准端口";
    let host = input.trim().to_ascii_lowercase();
    let host = host.strip_prefix("https://").unwrap_or(&host);
    let host = host.strip_suffix(":443").unwrap_or(host);
    if host.len() > 253
        || !host.contains('.')
        || !host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'-')
        })
        || !host
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
        || reqwest::Url::parse(&format!("https://{host}"))
            .ok()
            .and_then(|u| u.domain().map(String::from))
            .as_deref()
            != Some(host)
    {
        return Err(invalid.into());
    }
    Ok(host.into())
}
fn check_key(key: &str) -> Result<(), String> {
    if key.is_empty() || object_storage_core::dot_segment_error(key).is_some() {
        return Err("对象键包含无法按原样寻址的路径".into());
    }
    Ok(())
}
pub fn public_url(host: &str, key: &str) -> Result<String, String> {
    use std::fmt::Write;
    check_key(key)?;
    let mut url = format!("https://{}/", manual_host(host)?);
    for byte in key.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            url.push(byte as char);
        } else {
            write!(url, "%{byte:02X}").expect("写入字符串");
        }
    }
    Ok(url)
}

/// 从已签名的最终地址读取精确截止时刻，避免把网络准备时间或整秒截断算进签名有效期。
pub fn signature_expiry(
    provider: object_storage_domain::ProviderKind,
    link: &str,
) -> Result<i64, String> {
    use object_storage_domain::ProviderKind;
    let invalid = "无法核对签名的到期时间，未复制";
    let url = reqwest::Url::parse(link).map_err(|_| invalid)?;
    let param = |name: &str| {
        url.query_pairs()
            .find_map(|(k, v)| (k == name).then(|| v.into_owned()))
            .ok_or(invalid)
    };
    let seconds = match provider {
        ProviderKind::Qiniu => param("e")?.parse().ok(),
        ProviderKind::Tencent => param("q-sign-time")?
            .split_once(';')
            .and_then(|(_, end)| end.parse().ok()),
        ProviderKind::Aliyun => {
            let time =
                chrono::NaiveDateTime::parse_from_str(&param("x-oss-date")?, "%Y%m%dT%H%M%SZ")
                    .map_err(|_| invalid)?;
            time.and_utc().timestamp().checked_add(
                param("x-oss-expires")?
                    .parse::<i64>()
                    .map_err(|_| invalid)?,
            )
        }
    }
    .ok_or(invalid)?;
    chrono::DateTime::from_timestamp(seconds, 0)
        .map(|d| d.timestamp())
        .ok_or_else(|| invalid.to_owned())
}

impl AppServices {
    pub(crate) fn cloud_provider(&self, account: &Account) -> Result<BuiltProvider, String> {
        let (current, p) = self
            .build_provider(&account.id)
            .map_err(|e| e.to_string())?;
        if current.provider != account.provider
            || current.access_key != account.access_key
            || current.created_at_millis != account.created_at_millis
        {
            return Err("账号身份已变更，请重新选择".into());
        }
        Ok(p)
    }

    pub(crate) fn confirm_session(
        &self,
        account: &Account,
        original: &BuiltProvider,
    ) -> Result<(), String> {
        let same = match (original, self.cloud_provider(account)?) {
            (BuiltProvider::Qiniu(a), BuiltProvider::Qiniu(b)) => a.same_credentials(&b),
            (BuiltProvider::Aliyun(a), BuiltProvider::Aliyun(b)) => a.same_credentials(&b),
            (BuiltProvider::Tencent(a), BuiltProvider::Tencent(b)) => a.same_credentials(&b),
            _ => false,
        };
        if same {
            Ok(())
        } else {
            Err("账号凭据已变化，请重新发起操作".into())
        }
    }

    pub fn share_domains(
        &self,
        account: &Account,
        bucket: &Bucket,
    ) -> Result<Vec<DomainInfo>, String> {
        let p = self.cloud_provider(account)?;
        if bucket.kind != account.provider {
            return Err("空间所属服务商已变化".into());
        }
        let domains = self
            .runtime_handle()
            .block_on(domains::discover(&p, bucket, None))?;
        self.confirm_session(account, &p)?;
        Ok(domains)
    }

    pub fn share_links(
        &self,
        account: &Account,
        target: &Bucket,
        keys: &[String],
        mode: &ShareMode,
        ttl: u64,
        mut progress: impl FnMut(usize) -> bool,
    ) -> Result<Vec<Result<String, String>>, String> {
        let bucket = &target.name;
        if target.kind != account.provider || !(1..=500).contains(&keys.len()) || bucket.is_empty()
        {
            return Err("请选择同一空间内的 1 至 500 个文件".into());
        }
        if matches!(mode, ShareMode::Storage | ShareMode::QiniuPrivate(_))
            && !(1..=604800).contains(&ttl)
        {
            return Err("链接有效期需为 1 秒至 7 天".into());
        }
        let p = self.cloud_provider(account)?;
        let region = target.region.as_deref();
        let results = self.runtime_handle().block_on(async {
            let location = match mode {
                ShareMode::Storage => match &p {
                    BuiltProvider::Aliyun(a) => Some(
                        a.sharing_region(bucket, region)
                            .await
                            .map_err(|e| e.to_string())?,
                    ),
                    BuiltProvider::Tencent(t) => Some(
                        t.sharing_region(bucket, region)
                            .await
                            .map_err(|e| e.to_string())?,
                    ),
                    BuiltProvider::Qiniu(_) => {
                        return Err("请选择已核验的七牛私有下载域名".to_string());
                    }
                },
                ShareMode::Public(host) | ShareMode::QiniuPrivate(host) => {
                    let d = domains::verified(&p, target, host).await?;
                    if !match mode {
                        ShareMode::Public(_) => d.public,
                        _ => d.private,
                    } {
                        return Err(format!("所选域名不支持此访问方式。{}", d.note));
                    }
                    None
                }
                ShareMode::Manual(host) => {
                    manual_host(host)?;
                    None
                }
            };
            let mut results = Vec::with_capacity(keys.len());
            for key in keys {
                if !progress(results.len()) {
                    return Err("已取消生成链接".into());
                }
                let result = if let Err(e) = check_key(key) {
                    Err(e)
                } else {
                    match (mode, &p) {
                        (ShareMode::Public(host) | ShareMode::Manual(host), _) => {
                            public_url(host, key)
                        }
                        (ShareMode::QiniuPrivate(host), BuiltProvider::Qiniu(q)) => {
                            q.private_url(host, key, ttl).map_err(|e| e.to_string())
                        }
                        (ShareMode::Storage, BuiltProvider::Aliyun(a)) => a
                            .share_url(bucket, location.as_deref().ok_or("缺少地域")?, key, ttl)
                            .map_err(|e| e.to_string()),
                        (ShareMode::Storage, BuiltProvider::Tencent(t)) => t
                            .share_url(bucket, location.as_deref().ok_or("缺少地域")?, key, ttl)
                            .map_err(|e| e.to_string()),
                        _ => Err("当前服务商不支持所选访问方式".into()),
                    }
                };
                results.push(result);
            }
            if !progress(results.len()) {
                return Err("已取消生成链接".into());
            }
            Ok(results)
        })?;
        self.confirm_session(account, &p)?;
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_uses_only_the_signed_deadline() {
        use object_storage_domain::ProviderKind::*;
        for (provider, query) in [
            (Qiniu, "e=3600&token=fake"),
            (Tencent, "q-sign-time=0%3B3600"),
            (Aliyun, "x-oss-date=19700101T000000Z&x-oss-expires=3600"),
        ] {
            assert_eq!(
                signature_expiry(provider, &format!("https://files.example.com/x?{query}"))
                    .unwrap(),
                3600
            );
            assert!(
                !signature_expiry(provider, "https://files.example.com/x?token=private")
                    .unwrap_err()
                    .contains("private")
            );
        }
    }
    #[test]
    fn preserves_literal_path_segments() {
        assert_eq!(
            public_url("HTTPS://IMG.Example.com:443", "/猫 +%2F//a?#").unwrap(),
            "https://img.example.com//%E7%8C%AB%20%2B%252F//a%3F%23"
        );
        for key in ["", ".", "..", "a/../b", "a/./b"] {
            assert!(public_url("a.example.com", key).is_err());
        }
    }
    #[test]
    fn manual_names_are_hosts_only() {
        for name in [
            "http://a.example",
            "https://admin@a.example",
            "https://a.example/path",
            "*.example",
            "127.0.0.1",
            "a.example?x",
            "a.example#c",
            "a.example:80",
            "a..example",
            "a.example\\evil",
            "-a.example",
            "a.example/",
        ] {
            assert!(manual_host(name).is_err(), "{name}");
        }
    }
}
