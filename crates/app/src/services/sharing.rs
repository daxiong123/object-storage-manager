use super::*;
use crate::cloud::{ShareMode, manual_host};
impl AppServices {
    pub fn share_preference(
        &self,
        account: &Account,
        bucket: &str,
        write: Option<&ShareMode>,
    ) -> Result<Option<ShareMode>, String> {
        let check = |m: &ShareMode| match m {
            ShareMode::Storage if account.provider == ProviderKind::Qiniu => {
                Err("七牛签名需要正式下载域名".into())
            }
            ShareMode::Storage => Ok(()),
            ShareMode::QiniuPrivate(_) if account.provider != ProviderKind::Qiniu => {
                Err("账号不支持七牛签名".into())
            }
            ShareMode::QiniuPrivate(host) | ShareMode::Public(host) | ShareMode::Manual(host) => {
                manual_host(host).map(|_| ())
            }
        };
        if let Some(mode) = write {
            check(mode)?;
        }
        let encoded = write
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| "无法保存分享方式")?;
        let result = self
            .lock_accounts()
            .repo
            .share_preference(account, bucket, encoded.as_deref())
            .map_err(|e| e.to_string())?;
        result
            .map(|raw| {
                let mode =
                    serde_json::from_str(&raw).map_err(|_| "分享偏好损坏，请重新选择域名")?;
                check(&mode)?;
                Ok(mode)
            })
            .transpose()
    }
    pub(crate) fn saved_sources(&self) -> Result<Vec<String>, String> {
        self.lock_accounts()
            .repo
            .list_transfers()
            .map(|v| {
                v.into_iter()
                    .filter(|t| t.kind == "upload")
                    .map(|t| t.dest)
                    .collect()
            })
            .map_err(|e| e.to_string())
    }
}
