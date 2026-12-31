use super::*;
use object_storage_domain::ProviderKind;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PurgeState {
    Accepted,
    Processing,
    Success,
    Failed,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurgeItem {
    pub url: String,
    pub id: Option<String>,
    pub state: PurgeState,
    pub message: String,
}

/// 确认界面和实际提交共用本函数，按原顺序去重，保留每项实际对象键。
pub fn purge_targets(keys: &[String], domain: &str) -> Result<Vec<(String, String)>, String> {
    let mut urls = Vec::new();
    for key in keys {
        if key.ends_with('/') || key.contains('*') {
            return Err("仅支持具体文件，不能刷新目录或通配符。".into());
        }
        let url = public_url(domain, key)?;
        if !urls.iter().any(|(_, prev)| prev == &url) {
            urls.push((key.clone(), url));
        }
        if urls.len() > 20 {
            return Err("一次最多刷新 20 项，请缩小选择。".into());
        }
    }
    if urls.is_empty() {
        return Err("请选择需要刷新的文件。".into());
    }
    Ok(urls)
}

impl AppServices {
    /// 所有 Err 均在提交前产生。发送后超时、断连及缺失回执返回 Unknown，不能重试。
    pub fn purge_cdn(
        &self,
        account: &Account,
        bucket: &Bucket,
        domain: &str,
        keys: &[String],
    ) -> Result<Vec<PurgeItem>, String> {
        if bucket.kind != account.provider {
            return Err("空间所属服务商已变化，未提交刷新".into());
        }
        let urls = purge_targets(keys, domain)?
            .into_iter()
            .map(|(_, url)| url)
            .collect::<Vec<_>>();
        let p = self.cloud_provider(account)?;
        self.runtime_handle().block_on(async {
            tokio::time::timeout(
                Duration::from_secs(30),
                domains::verified(&p, bucket, domain),
            )
            .await
            .map_err(|_| "回源配置核验超时，尚未发出刷新请求".to_owned())?
        })?;
        self.confirm_session(account, &p)?;
        let response = self.runtime_handle().block_on(async {
            match &p {
                BuiltProvider::Qiniu(q) => q.refresh_api(false, json!({"urls":urls})).await,
                BuiltProvider::Aliyun(a) => {
                    a.cdn_api(
                        "RefreshObjectCaches",
                        &[
                            ("ObjectPath", urls.join("\n")),
                            ("ObjectType", "File".into()),
                        ],
                    )
                    .await
                }
                BuiltProvider::Tencent(t) => {
                    t.cdn_api("PurgeUrlsCache", json!({"Urls":urls,"UrlEncode":false}))
                        .await
                }
            }
        });
        let items = receipts(account.provider, &urls, response);
        eprintln!(
            "[cdn] stage=submit provider={} count={} unknown={}",
            account.provider.as_str(),
            items.len(),
            items
                .iter()
                .filter(|i| i.state == PurgeState::Unknown)
                .count()
        );
        Ok(items)
    }

    pub fn query_purge(
        &self,
        account: &Account,
        items: &[PurgeItem],
    ) -> Result<Vec<PurgeItem>, String> {
        let p = self.cloud_provider(account)?;
        let mut ids = BTreeSet::new();
        for item in items
            .iter()
            .filter(|i| matches!(i.state, PurgeState::Accepted | PurgeState::Processing))
        {
            if let Some(id) = &item.id {
                for part in id.split(',') {
                    if !valid_id(part) {
                        return Err("刷新任务编号无效".into());
                    }
                    ids.insert(part.to_owned());
                }
            }
        }
        if ids.is_empty() {
            return Ok(items.to_vec());
        }
        let ids = ids.into_iter().collect::<Vec<_>>();
        let rows = self
            .runtime_handle()
            .block_on(load_status(&p, &ids))
            .map_err(|e| {
                format!("查询暂不可用，已保留受理记录。请检查 CDN 任务查询权限或查询时限。{e}")
            })?;
        self.confirm_session(account, &p)?;
        Ok(merge_status(items, &rows))
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn receipts(
    kind: ProviderKind,
    urls: &[String],
    response: Result<Value, StorageError>,
) -> Vec<PurgeItem> {
    urls.iter()
        .map(|url| receipt(kind, url, &response))
        .collect()
}

fn receipt(kind: ProviderKind, url: &str, response: &Result<Value, StorageError>) -> PurgeItem {
    let mut item = PurgeItem {
        url: url.to_owned(),
        id: None,
        state: PurgeState::Unknown,
        message: "未收到可关联的受理编号，可能已执行，请先核对控制台".into(),
    };
    let value = match response {
        Ok(v) => v,
        Err(e) => {
            if matches!(e, StorageError::Api { status: 200..=299 | 400..=407 | 409..=499, .. }
                | StorageError::Auth(_) | StorageError::RateLimited(_))
            {
                item.state = PurgeState::Failed;
                item.message = format!("提交被拒绝，请检查 CDN 刷新权限、额度与地址。{e}");
            } else {
                item.message = format!("受理结果未知，可能已执行，请核对控制台。{e}");
            }
            return item;
        }
    };
    let id = match kind {
        ProviderKind::Qiniu => {
            if value["invalidUrls"]
                .as_array()
                .is_some_and(|list| list.iter().any(|u| u == url))
            {
                if value["taskIds"][url].is_null() {
                    item.state = PurgeState::Failed;
                    item.message = "七牛拒绝了该地址".into();
                }
                return item;
            }
            value["taskIds"][url].as_str().filter(|s| valid_id(s))
        }
        ProviderKind::Aliyun => value["RefreshTaskId"]
            .as_str()
            .filter(|ids| ids.split(',').count() <= 20 && ids.split(',').all(valid_id)),
        ProviderKind::Tencent => value["TaskId"].as_str().filter(|s| valid_id(s)),
    };
    if let Some(id) = id {
        item.id = Some(id.into());
        item.state = PurgeState::Accepted;
        item.message = "已受理，等待查询结果".into();
    }
    item
}

struct Record {
    url: String,
    id: String,
    state: PurgeState,
    failure: &'static str,
}

const UNCLASSIFIED: &str = "刷新执行失败，请凭任务编号核对厂商控制台";

// 描述可能包含签名地址或凭据。只转换明确的整句，不能把厂商原文带入记录。
fn failure_reason(provider: ProviderKind, status: &str, v: &Value) -> &'static str {
    let detail = match (provider, status) {
        (ProviderKind::Aliyun, "Timeout") => return "刷新超时未执行，请核对控制台的任务状态",
        (ProviderKind::Aliyun, "Canceled") => return "刷新已取消，请在控制台核对取消记录",
        (ProviderKind::Aliyun, "Failed") => &v["Description"],
        (ProviderKind::Qiniu, "failure") => &v["stateDetail"],
        // 腾讯的 PurgeTask 只提供状态，不提供逐项失败原因。
        _ => return UNCLASSIFIED,
    };
    let Some(reason) = detail.as_str().filter(|s| s.len() <= 128) else {
        return UNCLASSIFIED;
    };
    match reason.trim().to_ascii_lowercase().as_str() {
        "internal error" | "内部错误" => "云服务内部错误，请凭任务编号联系厂商",
        "origin timeout" | "源站响应超时" => "源站响应超时，请检查源站可用性与回源网络",
        "origin return statuscode 5xx" => "源站返回 5xx，请检查源站服务与回源日志",
        "timeout" | "刷新超时" => "刷新超时，请核对控制台的任务状态",
        "canceled" | "cancelled" | "已取消" => "刷新已取消，请在控制台核对取消记录",
        "quota exceeded" | "刷新额度不足" => "刷新额度不足，请在控制台核对剩余额度",
        "access denied" | "permission denied" | "无权限" => {
            "没有刷新权限，请检查账号的 CDN 授权"
        }
        "domain offline" | "domain disabled" | "域名已停用" => {
            "域名未启用，请检查 CDN 域名状态"
        }
        "invalid url" | "无效地址" => "刷新地址无效，请检查域名与对象路径",
        _ => UNCLASSIFIED,
    }
}

fn record(v: &Value, provider: ProviderKind) -> Option<Record> {
    use ProviderKind::*;
    let (url, id, status) = match provider {
        Qiniu => ("url", "taskId", "state"),
        Aliyun => ("ObjectPath", "TaskId", "Status"),
        Tencent => ("Url", "TaskId", "Status"),
    };
    let status = v[status].as_str().unwrap_or_default();
    let state = match (provider, status) {
        (Tencent, "done") | (Aliyun, "Complete") | (Qiniu, "success") => PurgeState::Success,
        (Tencent, "fail") | (Qiniu, "failure") | (Aliyun, "Canceled" | "Timeout" | "Failed") => {
            PurgeState::Failed
        }
        (Tencent, "process") | (Qiniu, "processing") | (Aliyun, "Refreshing") => {
            PurgeState::Processing
        }
        // 有编号却缺少明确执行状态时保留受理，不能丢弃冲突行后把其他结果当作终态。
        _ => PurgeState::Accepted,
    };
    Some(Record {
        url: v[url].as_str()?.into(),
        id: v[id].as_str()?.into(),
        state,
        failure: failure_reason(provider, status, v),
    })
}
async fn load_status(p: &BuiltProvider, ids: &[String]) -> Result<Vec<Record>, StorageError> {
    let mut out = Vec::new();
    let invalid = || StorageError::InvalidResponse("刷新记录格式不完整或分页异常".into());
    match p {
        BuiltProvider::Qiniu(q) => {
            for chunk in ids.chunks(20) {
                let mut count = 0;
                for page in 0..100 {
                    let data = q
                        .refresh_api(true, json!({"taskIds":chunk,"pageNo":page,"pageSize":100}))
                        .await?;
                    let rows = data["items"].as_array().ok_or_else(invalid)?;
                    out.extend(rows.iter().filter_map(|v| record(v, ProviderKind::Qiniu)));
                    count += rows.len() as u64;
                    if count >= data["total"].as_u64().ok_or_else(invalid)? {
                        break;
                    }
                    if rows.is_empty() || page == 99 {
                        return Err(invalid());
                    }
                }
            }
        }
        BuiltProvider::Aliyun(a) => {
            for chunk in ids.chunks(10) {
                let data = a
                    .cdn_api("DescribeRefreshTaskById", &[("TaskId", chunk.join(","))])
                    .await?;
                let rows = data["Tasks"].as_array().ok_or_else(invalid)?;
                out.extend(rows.iter().filter_map(|v| record(v, ProviderKind::Aliyun)));
            }
        }
        BuiltProvider::Tencent(t) => {
            for id in ids {
                let mut offset = 0;
                for page in 0..100 {
                    let data = t
                        .cdn_api(
                            "DescribePurgeTasks",
                            json!({"TaskId":id,"Offset":offset,"Limit":100}),
                        )
                        .await?;
                    let rows = data["PurgeLogs"].as_array().ok_or_else(invalid)?;
                    out.extend(rows.iter().filter_map(|v| record(v, ProviderKind::Tencent)));
                    offset += rows.len() as u64;
                    if offset >= data["TotalCount"].as_u64().ok_or_else(invalid)? {
                        break;
                    }
                    if rows.is_empty() || page == 99 {
                        return Err(invalid());
                    }
                }
            }
        }
    }
    Ok(out)
}
fn merge_status(items: &[PurgeItem], rows: &[Record]) -> Vec<PurgeItem> {
    let mut out = items.to_owned();
    for item in &mut out {
        if !matches!(item.state, PurgeState::Accepted | PurgeState::Processing) {
            continue;
        }
        let Some(ids) = &item.id else { continue };
        let mut matches = rows
            .iter()
            .filter(|r| r.url == item.url && ids.split(',').any(|part| part == r.id));
        let Some(row) = matches.next() else {
            item.state = PurgeState::Accepted;
            item.message = "暂未查到该地址的结果，请核对控制台或稍后更新".into();
            continue;
        };
        if matches.any(|other| {
            other.id != row.id || other.state != row.state || other.failure != row.failure
        }) {
            item.state = PurgeState::Accepted;
            item.message = "多条回执存在歧义，请核对控制台".into();
            continue;
        }
        item.id = Some(row.id.clone());
        item.state = row.state;
        item.message = match row.state {
            PurgeState::Success => "刷新成功",
            PurgeState::Processing => "云端处理中",
            PurgeState::Failed => row.failure,
            _ => "暂未查到对应记录",
        }
        .into();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_domain::ProviderKind::*;
    #[test]
    fn receipt_is_not_execution_and_invalid_url_is_isolated() {
        let urls = vec!["a".into(), "b".into(), "c".into()];
        let out = receipts(
            Qiniu,
            &urls,
            Ok(json!({"taskIds":{"a":"1"},"invalidUrls":["b"]})),
        );
        assert_eq!(
            out.iter().map(|i| i.state).collect::<Vec<_>>(),
            [
                PurgeState::Accepted,
                PurgeState::Failed,
                PurgeState::Unknown
            ]
        );
        let lost = receipts(Qiniu, &urls, Err(StorageError::Network("timeout".into())));
        assert!(lost.iter().all(|i| i.state == PurgeState::Unknown));
    }
    #[test]
    fn match_both_task_id_and_exact_url_never_position() {
        let urls = vec!["a".into(), "b".into(), "c".into()];
        let out = receipts(Aliyun, &urls, Ok(json!({"RefreshTaskId":"7,8"})));
        let rows = [
            ("b", "8", "Failed"),
            ("a", "7", "Complete"),
            ("c", "9", "Complete"),
        ]
        .map(|(url, id, status)| {
            record(
                &json!({"ObjectPath":url,"TaskId":id,"Status":status}),
                Aliyun,
            )
            .unwrap()
        });
        let merged = merge_status(&out, &rows);
        assert_eq!(merged[0].state, PurgeState::Success);
        assert_eq!(merged[1].state, PurgeState::Failed);
        assert_eq!(merged[2].state, PurgeState::Accepted);
        let t = receipts(Tencent, &urls, Ok(json!({"TaskId":"8"})));
        assert_eq!(merge_status(&t, &rows)[0].state, PurgeState::Accepted);
    }

    #[test]
    fn failure_reasons_follow_exact_receipts_and_never_echo_cloud_text() {
        let urls = ["a", "b", "c", "d", "e", "f"].map(String::from);
        let out = receipts(Aliyun, &urls, Ok(json!({"RefreshTaskId":"1,2,3,4,5,6"})));
        let secret = "Origin Timeout https://example.test/object?token=secret";
        let rows = [
            ("d", "4", "Timeout", secret),
            ("c", "3", "Failed", secret),
            ("b", "2", "Canceled", secret),
            ("f", "6", "Failed", "Internal Error"),
            ("e", "5", "Failed", "Origin Return StatusCode 5XX"),
            ("a", "1", "Failed", "Origin Timeout"),
        ]
        .map(|(url, id, status, detail)| {
            record(
                &json!({"ObjectPath":url,"TaskId":id,"Status":status,"Description":detail}),
                Aliyun,
            )
            .unwrap()
        });
        let merged = merge_status(&out, &rows);
        assert!(merged.iter().all(|item| item.state == PurgeState::Failed
            && !item.message.contains("https")
            && !item.message.contains("secret")));
        assert!(merged[0].message.contains("源站响应超时"));
        assert!(merged[1].message.contains("已取消"));
        assert_eq!(merged[2].message, UNCLASSIFIED);
        assert!(merged[3].message.contains("超时未执行"));
        assert!(merged[4].message.contains("5xx"));
        assert!(merged[5].message.contains("内部错误"));
    }

    #[test]
    fn only_trusted_per_provider_detail_fields_are_used() {
        for (detail, action) in [
            ("quota exceeded", "额度"),
            ("access denied", "权限"),
            ("domain offline", "域名"),
            ("invalid url", "地址"),
        ] {
            let value = json!({"stateDetail":detail, "Description":"token=secret"});
            assert!(failure_reason(Qiniu, "failure", &value).contains(action));
            assert_eq!(failure_reason(Tencent, "fail", &value), UNCLASSIFIED);
            assert_eq!(failure_reason(Aliyun, "Failed", &value), UNCLASSIFIED);
        }
        let value = json!({"stateDetail":"invalid url https://example.test?token=secret"});
        assert_eq!(failure_reason(Qiniu, "failure", &value), UNCLASSIFIED);
    }

    #[test]
    fn shared_task_and_conflicting_statuses_are_not_success() {
        let urls = vec!["a".into(), "b".into()];
        let out = receipts(Tencent, &urls, Ok(json!({"TaskId":"8"})));
        let rows = [("a", "done"), ("b", "process"), ("a", "Complete")].map(|(url, status)| {
            record(&json!({"Url":url,"TaskId":"8","Status":status}), Tencent).unwrap()
        });
        let partial = merge_status(&out, &rows);
        assert_eq!(partial[0].state, PurgeState::Accepted);
        assert_eq!(partial[1].state, PurgeState::Processing);
        let finished = merge_status(&partial, &rows[..1]);
        assert_eq!(finished[0].state, PurgeState::Success);
        assert_eq!(finished[1].state, PurgeState::Accepted);
        assert_eq!(finished[1].id.as_deref(), Some("8"));
    }
    #[test]
    fn ambiguous_transport_failure_never_allows_automatic_resend() {
        for status in [408, 500, 503] {
            let result = Err(StorageError::Api {
                status,
                message: "test".into(),
            });
            assert_eq!(receipt(Aliyun, "a", &result).state, PurgeState::Unknown);
        }
        let result = Ok(json!({"taskIds":{"a":"1"},"invalidUrls":["a"]}));
        assert_eq!(receipt(Qiniu, "a", &result).state, PurgeState::Unknown);
    }
}
