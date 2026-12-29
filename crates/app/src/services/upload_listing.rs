//! 上传后的定向列举。查询使用独立游标，绝不改变浏览列表已加载的页和下一页标记。

use super::{AppServices, ListObjectsRequest, ObjectPage, StorageError};
use object_storage_domain::{CloudObject, ListingEntry};
use object_storage_transfer::UploadAccount;
use std::collections::{BTreeMap, HashSet};

const PAGE_LIMIT: u32 = 1000;
const MISSING: &str = "云端列表尚未包含全部已上传文件，请稍后重试";

/// 一次查询可能只确认了部分目标。保留成功行，失败项可单独重试。
#[derive(Debug, Default)]
pub struct UploadListing {
    pub objects: Vec<CloudObject>,
    pub failure: Option<(Vec<String>, String)>,
}

impl AppServices {
    /// 同一次同步始终使用同一账号会话，网络请求期间不持有账号锁。
    pub fn list_uploaded_objects(
        &self,
        owner: &UploadAccount,
        request: ListObjectsRequest,
        keys: Vec<String>,
    ) -> UploadListing {
        if keys.is_empty() {
            return UploadListing::default();
        }
        let Ok((account, provider)) = self.build_provider(&owner.id) else {
            return UploadListing {
                objects: Vec::new(),
                failure: Some((keys, "无法取得上传账号的存储服务，请检查账号授权".into())),
            };
        };
        if UploadAccount::from(&account) != *owner {
            return UploadListing {
                objects: Vec::new(),
                failure: Some((keys, "上传账号已变更，请重新打开空间".into())),
            };
        }
        let mut requests = 0;
        let started = std::time::Instant::now();
        let count = keys.len();
        let result = uploaded_objects(request, keys, |query| {
            requests += 1;
            self.runtime.block_on(provider.list_objects(query))
        });
        eprintln!(
            "[objects] event=upload_sync targets={count} requests={requests} elapsed_ms={} found={}",
            started.elapsed().as_millis(),
            result.objects.len()
        );
        result
    }
}

fn listing_error(error: StorageError) -> String {
    // 服务商错误可能包含签名 URL、原始响应或对象名，只向界面交付类别和状态码。
    match error {
        StorageError::Network(_) => "网络异常，无法查询已上传文件".into(),
        StorageError::Auth(_) => "无权列举已上传文件，请检查账号权限".into(),
        StorageError::RateLimited(_) => "列举请求受限，请稍后重试".into(),
        StorageError::Api { status, .. } => format!("云端列举失败（HTTP {status}）"),
        StorageError::InvalidResponse(_) => "云端返回的对象列表无效".into(),
        StorageError::InvalidInput(_) => "查询已上传文件的参数无效".into(),
        StorageError::Io(_) => "读取已上传文件信息失败".into(),
    }
}

fn uploaded_objects(
    query: ListObjectsRequest,
    mut keys: Vec<String>,
    list: impl FnMut(ListObjectsRequest) -> Result<ObjectPage, StorageError>,
) -> UploadListing {
    keys.sort_unstable();
    keys.dedup();
    let mut found = BTreeMap::new();
    let result = collect_objects(query, &keys, &mut found, list);
    let objects = found.into_values().collect::<Vec<_>>();
    keys.retain(|key| objects.binary_search_by(|o| o.key.cmp(key)).is_err());
    UploadListing {
        objects,
        failure: (!keys.is_empty()).then(|| (keys, result.err().unwrap_or_else(|| MISSING.into()))),
    }
}

fn collect_objects<'a>(
    mut query: ListObjectsRequest,
    keys: &'a [String],
    found: &mut BTreeMap<&'a str, CloudObject>,
    mut list: impl FnMut(ListObjectsRequest) -> Result<ObjectPage, StorageError>,
) -> Result<(), String> {
    let scope = query.prefix.as_deref().unwrap_or_default();
    if keys.iter().any(|key| {
        key.is_empty()
            || key.ends_with('/')
            || key
                .strip_prefix(scope)
                .is_none_or(|suffix| suffix.contains('/'))
    }) {
        return Err("上传目标与当前列表不匹配".into());
    }
    let mut groups = vec![keys.iter().map(String::as_str).collect::<Vec<_>>()];
    query.delimiter = Some("/".into());
    while let Some(mut group) = groups.pop() {
        let (Some(&first), Some(&last)) = (group.first(), group.last()) else {
            continue;
        };
        // 有序键首尾的公共前缀覆盖整组。多字节字符的第一个不同字节可能不在字符边界。
        let shared = first
            .bytes()
            .zip(last.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let prefix = &first[..first.floor_char_boundary(shared)];
        query.prefix = (!prefix.is_empty()).then(|| prefix.to_owned());
        query.marker = None;
        query.limit = if group.len() == 1 { 1 } else { PAGE_LIMIT };
        let mut markers = HashSet::new();
        // 集中上传超过一页时允许连续翻页，页数只取决于本批目标数量。
        for _ in 0..group.len().div_ceil(PAGE_LIMIT as usize) {
            let page = list(query.clone()).map_err(listing_error)?;
            let more = page.has_more();
            let before = group.len();
            for entry in page.entries {
                if let ListingEntry::Object(object) = entry
                    && let Ok(index) = group.binary_search(&object.key.as_str())
                {
                    found.insert(group[index], object);
                }
            }
            group.retain(|key| !found.contains_key(key));
            if group.is_empty() {
                break;
            }
            if !more {
                group.clear();
                break;
            }
            // 已按该键查询仍未出现，不能再次用相同前缀递归，也不能阻断其他目标。
            if group.first() == Some(&prefix) {
                group.remove(0);
                if group.is_empty() {
                    break;
                }
            }
            if !markers.insert(page.next_marker.clone()) {
                return Err("云端对象列表返回了重复的分页标记".into());
            }
            if before == group.len() {
                break;
            }
            query.marker = page.next_marker;
        }
        // 大目录中的稀疏目标按下一个字符分组。每个子组都严格缩小前缀范围。
        for subset in group
            .chunk_by(|a, b| a[prefix.len()..].chars().next() == b[prefix.len()..].chars().next())
        {
            groups.push(subset.to_vec());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(key: &str) -> ListingEntry {
        ListingEntry::Object(CloudObject {
            key: key.into(),
            size: 321,
            mime_type: None,
            etag: Some("test-tag".into()),
            put_time_millis: 123,
        })
    }

    fn query() -> ListObjectsRequest {
        ListObjectsRequest {
            prefix: Some("目录/".into()),
            marker: Some("browser-cursor".into()),
            region: Some("test-region".into()),
            limit: 50,
            ..ListObjectsRequest::new("test")
        }
    }

    #[test]
    fn empty_and_out_of_scope_targets_do_not_query() {
        let empty = uploaded_objects(query(), vec![], |_| panic!("unexpected query"));
        assert!(empty.objects.is_empty() && empty.failure.is_none());
        for invalid in ["其他目录/x", "目录/子目录/x", "目录/"] {
            assert!(
                uploaded_objects(query(), vec![invalid.into()], |_| panic!(
                    "unexpected query"
                ))
                .failure
                .is_some()
            );
        }
    }

    #[test]
    fn exact_key_ignores_similar_names_and_browser_cursor() {
        let key = "目录/照片 (1).png";
        let mut req = query();
        req.prefix = Some(key.into());
        let result = uploaded_objects(req, vec![key.into(), key.into()], |r| {
            assert_eq!(r.prefix.as_deref(), Some(key));
            assert_eq!(r.marker, None);
            assert_eq!(r.region.as_deref(), Some("test-region"));
            assert_eq!(r.delimiter.as_deref(), Some("/"));
            assert_eq!(r.limit, 1);
            Ok(ObjectPage {
                entries: vec![object(key)],
                next_marker: Some("more".into()),
            })
        });
        assert!(result.failure.is_none());
        let result = result.objects;
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].key, key);
        assert_eq!(result[0].etag.as_deref(), Some("test-tag"));
        let err = uploaded_objects(query(), vec![key.into()], |_| {
            Ok(ObjectPage {
                entries: vec![object("目录/照片 (1).png.bak")],
                next_marker: Some("more".into()),
            })
        });
        assert_eq!(err.failure.unwrap().1, MISSING);
    }

    #[test]
    fn sparse_batch_narrows_only_unresolved_targets_without_scanning_the_bucket() {
        let keys = ["目录/新图1", "目录/新图2", "目录/新压缩包"].map(String::from);
        let mut calls = 0;
        let result = uploaded_objects(query(), keys.to_vec(), |r| {
            calls += 1;
            assert_eq!(r.marker, None);
            assert_eq!(r.limit, PAGE_LIMIT);
            match r.prefix.as_deref() {
                Some("目录/新") => Ok(ObjectPage {
                    entries: vec![
                        object(&keys[2]),
                        object("目录/新压缩包2"),
                        ListingEntry::CommonPrefix("目录/新目录/".into()),
                    ],
                    next_marker: Some("do-not-follow".into()),
                }),
                Some("目录/新图") => Ok(ObjectPage {
                    entries: vec![object(&keys[0]), object(&keys[1])],
                    next_marker: None,
                }),
                _ => panic!("wrong prefix"),
            }
        });
        assert!(result.failure.is_none());
        let objects = result.objects;
        assert_eq!(calls, 2);
        assert_eq!(objects.len(), 3);
        assert!(objects.iter().all(|o| keys.contains(&o.key)));
    }

    #[test]
    fn dense_batch_pages_only_on_its_own_marker() {
        let keys: Vec<_> = (0..1001).map(|n| format!("目录/file-{n:04}")).collect();
        let mut calls = 0;
        let result = uploaded_objects(query(), keys.to_vec(), |r| {
            calls += 1;
            assert_eq!(r.prefix.as_deref(), Some("目录/file-"));
            assert_eq!(r.limit, PAGE_LIMIT);
            match r.marker.as_deref() {
                None => Ok(ObjectPage {
                    entries: keys[..1000].iter().map(|k| object(k)).collect(),
                    next_marker: Some("sync-cursor".into()),
                }),
                Some("sync-cursor") => Ok(ObjectPage {
                    entries: vec![object(&keys[1000])],
                    next_marker: Some("remaining".into()),
                }),
                _ => panic!("wrong marker"),
            }
        });
        assert!(result.failure.is_none());
        let result = result.objects;
        assert_eq!(calls, 2);
        assert_eq!(result.len(), 1001);
    }

    #[test]
    fn repeated_marker_aborts_without_another_request() {
        let keys: Vec<_> = (0..1001).map(|n| format!("目录/file-{n:04}")).collect();
        let mut calls = 0;
        let result = uploaded_objects(query(), keys.to_vec(), |_| {
            calls += 1;
            assert!(calls <= 2);
            Ok(ObjectPage {
                entries: vec![object(&keys[0])],
                next_marker: Some("stuck".into()),
            })
        });
        assert_eq!(result.objects.len(), 1);
        let (missing, error) = result.failure.unwrap();
        assert_eq!(missing.len(), 1000);
        assert_eq!(calls, 2);
        assert!(error.contains("重复"));
    }

    #[test]
    fn partial_results_keep_confirmed_rows_and_retry_only_unresolved_targets() {
        let keys = ["目录/果1", "目录/板2"].map(String::from);
        let err = uploaded_objects(query(), keys.to_vec(), |r| {
            assert_eq!(r.prefix.as_deref(), Some("目录/"));
            Ok(ObjectPage {
                entries: vec![object(&keys[0])],
                next_marker: None,
            })
        });
        assert_eq!(err.objects[0].key, keys[0]);
        assert_eq!(
            err.failure.unwrap(),
            (vec![keys[1].clone()], MISSING.into())
        );
        for err in [
            StorageError::Network("private".into()),
            StorageError::Api {
                status: 403,
                message: "private".into(),
            },
        ] {
            let mut fail = Some(err);
            let reason = uploaded_objects(query(), keys.to_vec(), |_| Err(fail.take().unwrap()))
                .failure
                .unwrap()
                .1;
            assert!(!reason.is_empty() && !reason.contains("private"));
        }
    }
}
