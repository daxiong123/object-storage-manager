//! OSS Signature Version 4.
use object_storage_core::StorageError;
/// 阿里云密钥对。`Debug` 永远不输出 SecretKey。
#[derive(Clone, PartialEq, Eq)]
pub struct AliyunCredential {
    access_key: String,
    pub(crate) secret_key: String,
}

impl AliyunCredential {
    pub fn new(
        access_key: impl Into<String>,
        secret_key: impl Into<String>,
    ) -> Result<Self, StorageError> {
        let access_key = access_key.into().trim().to_string();
        let secret_key = secret_key.into().trim().to_string();
        if access_key.is_empty() || secret_key.is_empty() {
            return Err(StorageError::InvalidInput(
                "Aliyun AccessKey/SecretKey 不能为空".into(),
            ));
        }
        Ok(Self {
            access_key,
            secret_key,
        })
    }

    pub fn access_key(&self) -> &str {
        &self.access_key
    }
}

impl std::fmt::Debug for AliyunCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AliyunCredential")
            .field("access_key", &self.access_key)
            .field("secret_key", &"***")
            .finish()
    }
}

/// 对象 Key 的 URL path 编码：保留 `/`，其余按 RFC 3986 百分号编码。
pub(crate) fn percent_encode_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub(crate) fn percent_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &b in value.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
const ALG: &str = "OSS4-HMAC-SHA256";
const PAYLOAD: &str = "UNSIGNED-PAYLOAD";

fn hmac(key: &[u8], data: &str) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC 接受任意长度密钥");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().into()
}
fn scope(location: &str, stamp: &str) -> String {
    format!(
        "{}/{}/oss/aliyun_v4_request",
        &stamp[..8],
        location.strip_prefix("oss-").unwrap_or(location)
    )
}
fn signature(cred: &AliyunCredential, scope: &str, stamp: &str, canonical: &str) -> String {
    let mut key = hmac(
        format!("aliyun_v4{}", cred.secret_key).as_bytes(),
        &stamp[..8],
    );
    for part in scope.split('/').skip(1) {
        key = hmac(&key, part);
    }
    let digest = hex::encode(Sha256::digest(canonical.as_bytes()));
    hex::encode(hmac(&key, &format!("{ALG}\n{stamp}\n{scope}\n{digest}")))
}
fn now() -> String {
    chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string()
}
pub(crate) fn headers(
    cred: &AliyunCredential,
    method: &str,
    location: &str,
    path: &str,
    query: &str,
    create_only: bool,
) -> (String, String) {
    let stamp = now();
    let auth = header_at(cred, method, location, path, query, create_only, &stamp);
    (stamp, auth)
}
pub(crate) fn header_at(
    cred: &AliyunCredential,
    method: &str,
    location: &str,
    path: &str,
    query: &str,
    create_only: bool,
    stamp: &str,
) -> String {
    let scope = scope(location, stamp);
    let content = if method == "PUT" {
        "content-type:application/octet-stream\n"
    } else {
        ""
    };
    let extra = if create_only {
        "x-oss-forbid-overwrite:true\n"
    } else {
        ""
    };
    let path = percent_encode_path(path);
    let canonical = format!(
        "{method}\n{path}\n{query}\n{content}x-oss-content-sha256:{PAYLOAD}\nx-oss-date:{stamp}\n{extra}\n\n{PAYLOAD}"
    );
    let sig = signature(cred, &scope, stamp, &canonical);
    format!(
        "{ALG} Credential={}/{scope},Signature={sig}",
        cred.access_key()
    )
}
/// CopyObject 的附加头均以 x-oss- 开头，按名称排序写入规范请求。
pub(crate) fn copy_headers(
    cred: &AliyunCredential,
    location: &str,
    path: &str,
    source: &str,
    etag: &str,
    modified: &str,
) -> (String, String) {
    let stamp = now();
    let scope = scope(location, &stamp);
    let path = percent_encode_path(path);
    let canonical = format!(
        "PUT\n{path}\n\nx-oss-content-sha256:{PAYLOAD}\nx-oss-copy-source:{source}\nx-oss-copy-source-if-match:{etag}\nx-oss-copy-source-if-unmodified-since:{modified}\nx-oss-date:{stamp}\nx-oss-forbid-overwrite:true\n\n\n{PAYLOAD}"
    );
    let sig = signature(cred, &scope, &stamp, &canonical);
    (
        stamp,
        format!(
            "{ALG} Credential={}/{scope},Signature={sig}",
            cred.access_key()
        ),
    )
}

pub(crate) fn presigned_query(
    cred: &AliyunCredential,
    location: &str,
    path: &str,
    ttl: u64,
) -> String {
    presigned_at(cred, location, path, ttl, &now())
}
fn presigned_at(
    cred: &AliyunCredential,
    location: &str,
    path: &str,
    ttl: u64,
    stamp: &str,
) -> String {
    let scope = scope(location, stamp);
    let credential = percent_encode_query(&format!("{}/{scope}", cred.access_key()));
    let query = format!(
        "x-oss-credential={credential}&x-oss-date={stamp}&x-oss-expires={ttl}&x-oss-signature-version={ALG}"
    );
    let canonical = format!("GET\n{}\n{query}\n\n\n{PAYLOAD}", percent_encode_path(path));
    let sig = signature(cred, &scope, stamp, &canonical);
    format!("{query}&x-oss-signature={sig}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v4_header_vector() {
        let cred = AliyunCredential::new("ak", "sk").unwrap();
        let signed = header_at(
            &cred,
            "PUT",
            "oss-cn-beijing",
            "/b/1 +#/%2F",
            "",
            true,
            "20261201T120000Z",
        );
        assert_eq!(
            signed,
            "OSS4-HMAC-SHA256 Credential=ak/20261201/cn-beijing/oss/aliyun_v4_request,Signature=9b99fdc37e4ffde4aa2d3efd9e0db66ea8883df281bc8e474cf5ab6d3e63ff9d"
        );
    }
    #[test]
    fn v4_presigned_vector() {
        let cred = AliyunCredential::new("ak", "sk").unwrap();
        let query = presigned_at(
            &cred,
            "oss-cn-beijing",
            "/b/1 +#/%2F",
            900,
            "20261201T120000Z",
        );
        assert_eq!(
            query,
            "x-oss-credential=ak%2F20261201%2Fcn-beijing%2Foss%2Faliyun_v4_request&x-oss-date=20261201T120000Z&x-oss-expires=900&x-oss-signature-version=OSS4-HMAC-SHA256&x-oss-signature=99b13f53fcea9623ee05870b1e0cf7050a575cf6a63b928d2ffd1ae37f791097"
        );
    }
    #[test]
    fn escaping() {
        assert_eq!(percent_encode_query("中/ +?%"), "%E4%B8%AD%2F%20%2B%3F%25");
        assert_eq!(percent_encode_path("中/ +?%"), "%E4%B8%AD/%20%2B%3F%25");
    }
}
