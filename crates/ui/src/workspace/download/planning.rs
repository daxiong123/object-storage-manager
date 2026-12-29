//! 在后台预估下载名称供用户核对，最终名称仍以卷上的排他提交为准。
use super::*;
use std::{
    collections::{HashMap, HashSet},
    io,
};

#[derive(Debug)]
pub(super) struct Location {
    pub path: PathBuf,
    pub identity: DownloadIdentity,
    sensitive: bool,
}
impl Location {
    pub fn open(path: &Path) -> Result<Self, String> {
        let path = path
            .canonicalize()
            .map_err(|err| format!("无法访问下载目录：{err}"))?;
        let identity =
            DownloadIdentity::directory(&path).map_err(|e| format!("下载目录不可用：{e}"))?;
        let sensitive = DownloadIdentity::case_sensitive(&path).map_err(|e| e.to_string())?;
        Ok(Self {
            path,
            identity,
            sensitive,
        })
    }

    pub fn comparable(&self, name: &str) -> String {
        object_storage_core::download_name_key(name, self.sensitive)
    }

    pub fn propose(&self, key: &str, reserved: &mut HashSet<String>) -> Result<PathBuf, String> {
        valid_component(display_name(key))?;
        let original = download_dest_path(&self.path, key);
        for ix in 0..=10_000 {
            let path = numbered_path(&original, ix);
            let key = self.comparable(path.file_name().unwrap().to_str().expect("源名称为 UTF-8"));
            if reserved.contains(&key) {
                continue;
            }
            match std::fs::symlink_metadata(&path) {
                Ok(_) => continue,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    reserved.insert(key);
                    return Ok(path);
                }
                Err(e) => return Err(format!("检查本地同名文件失败：{e}，请另选目录或名称")),
            }
        }
        Err("本地同名项过多，请另选目录".into())
    }
}

pub(super) fn valid_component(name: &str) -> Result<(), String> {
    if name.is_empty()
        || matches!(name, "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
        || name.encode_utf16().count() > 255
    {
        return Err("文件名含不安全的路径段、特殊字符或过长，无法安全保存".into());
    }
    Ok(())
}

/// 普通多选的无效文件名逐个跳过，不牵连同批中可下载的文件。
/// 目录树则由 DirectoryScan 统一检查，任何路径风险都无法通过确认。
pub(super) fn proposal(
    keys: &[String],
    location: &Location,
) -> Result<Vec<Result<PathBuf, String>>, String> {
    let mut used = HashSet::new();
    let paths = keys
        .iter()
        .map(|key| location.propose(key, &mut used))
        .collect::<Vec<_>>();
    if paths.iter().all(Result::is_err)
        && let Some(Err(first)) = paths.first()
    {
        return Err(first.clone());
    }
    Ok(paths)
}

pub(super) fn confirm_copy(
    keys: &[String],
    destinations: &[Result<PathBuf, String>],
    dir: &Path,
) -> (String, String, String, String) {
    let skipped = destinations.iter().filter(|dest| dest.is_err()).count();
    let total = keys.len() - skipped;
    let changes = keys
        .iter()
        .zip(destinations)
        .filter_map(|(key, path)| {
            let name = display_name(key);
            let target = path.as_ref().ok()?.file_name()?.to_string_lossy();
            (target != name).then(|| format!("{name} → {target}"))
        })
        .collect::<Vec<_>>();
    let count = changes.len();
    let title = if skipped > 0 {
        format!("所选 {} 项中可下载 {total} 项，{count} 项重名", keys.len())
    } else {
        match (total, count) {
            (1, 0) => format!("下载「{}」？", display_name(&keys[0])),
            (1, _) => "下载目录已有同名文件".into(),
            (_, 0) => format!("下载 {total} 个文件？"),
            _ => format!("下载 {total} 个文件，其中 {count} 个重名"),
        }
    };
    let mut desc = if count == 0 {
        "如遇同名文件，将自动保留两份。".to_string()
    } else {
        "同名文件将自动加上编号，本地原件保留。".to_string()
    };
    if count > 0 && count < total {
        desc.push_str(&format!("其余 {} 个文件按原名下载。", total - count));
    }
    if skipped > 0 {
        desc.push_str(&format!(
            "将跳过 {skipped} 项无法安全保存的文件，可在传输面板查看原因。"
        ));
    }
    let mut lines = vec![dir.display().to_string()];
    lines.extend(changes.iter().take(4).cloned());
    if count > 4 {
        lines.push(format!("另有 {} 个重名文件", count - 4));
    }
    let action = if skipped > 0 {
        format!("下载 {total} 项")
    } else if total > 1 {
        format!("下载全部 {total} 项")
    } else if count > 0 {
        "保留两份".into()
    } else {
        "开始下载".into()
    };
    (title, desc, lines.join("\n"), action)
}

#[derive(Debug)]
pub(super) struct DirectoryScan {
    pub page: usize,
    pub bytes: u64,
    pub keys: Vec<String>,
    pub request: ListObjectsRequest,
    seen_markers: HashSet<String>,
    /// 本地路径 → 云端原始段及类型。按目标卷规则拦截文件、目录歧义。
    names: HashMap<String, (String, bool)>,
}

impl DirectoryScan {
    pub fn start(request: ListObjectsRequest) -> Self {
        Self {
            request,
            page: 0,
            bytes: 0,
            keys: vec![],
            seen_markers: HashSet::new(),
            names: HashMap::new(),
        }
    }
    pub fn add(
        &mut self,
        page: object_storage_domain::ObjectPage,
        loc: &Location,
    ) -> Result<bool, String> {
        let prefix = self
            .request
            .prefix
            .as_deref()
            .filter(|p| !p.is_empty() && p.ends_with('/'))
            .ok_or("文件夹前缀无效")?;
        self.page += 1;
        let has_more = page.has_more();
        for entry in page.entries {
            let ListingEntry::Object(obj) = entry else {
                return Err("服务商返回了折叠目录，无法确认已完整列举".into());
            };
            let relative = obj.key.strip_prefix(prefix).ok_or_else(|| {
                format!(
                    "第 {} 页包含所选文件夹以外的对象，无法确认清单完整。未开始下载。",
                    self.page
                )
            })?;
            if obj.key.ends_with('/') {
                // 只有零字节占位符可以忽略。带内容的对象不能在本地等价表示成目录。
                if obj.size == 0 {
                    continue;
                }
                return Err(format!(
                    "第 {} 页存在以 / 结尾但含有内容的对象，无法安全保存。未开始下载。",
                    self.page
                ));
            }
            if relative.len() > 1024 || relative.split('/').count() > 128 {
                return Err("相对路径过长或目录层级过深，请选择较小的子目录".into());
            }
            let mut path = String::new();
            let mut duplicate = false;
            let mut parts = relative.split('/').peekable();
            while let Some(segment) = parts.next() {
                valid_component(segment)?;
                let folder = parts.peek().is_some();
                path.push('/');
                path.push_str(&loc.comparable(segment));
                if let Some((first, is_dir)) = self.names.get(&path) {
                    if *is_dir != folder || first != segment {
                        return Err("本地名称或文件与目录冲突，未下载任何文件".into());
                    }
                    duplicate = !folder;
                } else {
                    self.names
                        .insert(path.clone(), (segment.to_owned(), folder));
                }
            }
            if duplicate {
                continue;
            }
            self.bytes = self
                .bytes
                .checked_add(obj.size)
                .ok_or("目录总大小超出范围")?;
            self.keys.push(obj.key);
            if self.keys.len() > 10_000 || self.names.len() > 30_000 {
                return Err("文件夹过大，请分批选择子目录。未开始下载".into());
            }
        }
        if !has_more {
            return Ok(false);
        }
        let marker = page.next_marker.unwrap();
        if !self.seen_markers.insert(marker.clone()) {
            return Err("分页标记重复，扫描未完成".into());
        }
        if self.page >= 10_000 {
            return Err("分页次数过多，扫描未完成".into());
        }
        self.request.marker = Some(marker);
        Ok(true)
    }

    /// 用户确认后才创建目录。每个目录只创建一次，外部插入的同名目录和符号链接都拒绝进入。
    pub fn prepare(
        self,
        location: &Location,
        root: PathBuf,
        input: &Source,
    ) -> Result<Vec<TransferItem>, String> {
        let prefix = self.request.prefix.as_deref().ok_or("缺少文件夹前缀")?;
        let root_id = location
            .identity
            .create_child(&root)
            .map_err(|e| format!("无法新建下载目录：{e}，请重新选择"))?;
        let mut dirs = HashMap::from([(root.clone(), root_id)]);
        let mut items = Vec::with_capacity(self.keys.len());
        for key in self.keys {
            let relative = key.strip_prefix(prefix).ok_or("对象不在下载目录中")?;
            let mut path = root.clone();
            let mut parts = relative.split('/').peekable();
            while let Some(segment) = parts.next() {
                valid_component(segment)?;
                let sub = path.join(segment);
                if parts.peek().is_none() {
                    let plan = DownloadPlan {
                        parent: Some(dirs[&path].clone()),
                        directory: Some(root.clone()),
                        replace: None,
                    };
                    items.push(input.item(&key, sub, plan, relative.to_owned()));
                    break;
                }
                if !dirs.contains_key(&sub) {
                    let id = dirs[&path]
                        .create_child(&sub)
                        .map_err(|e| format!("无法安全创建子目录：{e}，未开始下载"))?;
                    dirs.insert(sub.clone(), id);
                }
                path = sub;
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_domain::ObjectPage;

    fn page(entries: &[(&str, u64)], marker: Option<&str>) -> ObjectPage {
        ObjectPage {
            entries: entries
                .iter()
                .map(|(key, size)| {
                    ListingEntry::Object(CloudObject {
                        key: key.to_string(),
                        size: *size,
                        mime_type: None,
                        etag: None,
                        put_time_millis: 0,
                    })
                })
                .collect(),
            next_marker: marker.map(str::to_owned),
        }
    }

    fn scan() -> DirectoryScan {
        let mut req = ListObjectsRequest::new("demo");
        req.prefix = Some("images/".into());
        DirectoryScan::start(req)
    }

    fn source() -> Source {
        Source {
            account: Account {
                id: "id".into(),
                provider: ProviderKind::Aliyun,
                name: "demo".into(),
                access_key: "test".into(),
                created_at_millis: 1,
            },
            bucket: "demo".into(),
            region: None,
            keys: vec!["images/".into()],
        }
    }

    #[test]
    fn download_proposal_counts_duplicates_and_preserves_local_files() {
        let temp = tempfile::tempdir().unwrap();
        let loc = Location::open(temp.path()).unwrap();
        std::fs::write(loc.path.join("海报.png"), "local").unwrap();
        let keys = vec![
            "a/海报.png".to_string(),
            "b/海报.png".into(),
            "c.png".into(),
            "d.png".into(),
        ];
        let paths = proposal(&keys, &loc).unwrap();
        assert_eq!(paths[0], Ok(loc.path.join("海报 (1).png")));
        assert_eq!(paths[1], Ok(loc.path.join("海报 (2).png")));
        let (title, detail, note, action) = confirm_copy(&keys, &paths, &loc.path);
        assert_eq!(title, "下载 4 个文件，其中 2 个重名");
        assert!(detail.contains("其余 2 个文件按原名下载"));
        assert!(note.contains("海报.png → 海报 (2).png"));
        assert_eq!(action, "下载全部 4 项");
        assert_eq!(loc.path.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn download_preflight_skips_only_invalid_names_in_a_multi_selection() {
        let temp = tempfile::tempdir().unwrap();
        let loc = Location::open(temp.path()).unwrap();
        let keys = vec!["ok.txt".to_string(), "x/..".into()];
        let paths = proposal(&keys, &loc).unwrap();
        assert!(paths[0].is_ok() && paths[1].is_err());
        let (title, detail, _, action) = confirm_copy(&keys, &paths, &loc.path);
        assert!(title.contains("可下载 1 项"));
        assert!(detail.contains("跳过 1 项"));
        assert_eq!(action, "下载 1 项");
        assert!(proposal(&keys[1..], &loc).is_err());
    }

    #[test]
    fn scan_aborts_before_confirmation_on_incomplete_or_unrepresentable_listings() {
        let temp = tempfile::tempdir().unwrap();
        let loc = Location::open(temp.path()).unwrap();
        for (key, size, detail) in [
            ("images2/file", 4, "以外"),
            ("other/", 0, "以外"),
            ("images/", 2, "含有内容"),
            ("images/sub/", 15, "含有内容"),
        ] {
            let mut s = scan();
            assert!(
                s.add(page(&[("images/file", 10)], Some("two")), &loc)
                    .unwrap()
            );
            let reason = s.add(page(&[(key, size)], None), &loc).unwrap_err();
            assert!(
                reason.contains("第 2 页") && reason.contains(detail),
                "{reason}"
            );
        }
        assert_eq!(loc.path.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn download_scan_paginates_deduplicates_and_keeps_hierarchy_after_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let loc = Location::open(temp.path()).unwrap();
        let mut s = scan();
        assert!(
            s.add(
                page(
                    &[("images/", 0), ("images/sub/", 0), ("images/a/file", 0)],
                    Some("next")
                ),
                &loc
            )
            .unwrap()
        );
        assert_eq!(s.request.marker.as_deref(), Some("next"));
        assert!(
            !s.add(
                page(&[("images/a/file", 0), ("images/b/file", 100)], None),
                &loc
            )
            .unwrap()
        );
        assert_eq!(s.keys, ["images/a/file", "images/b/file"]);
        assert_eq!(s.bytes, 100);
        assert_eq!(loc.path.read_dir().unwrap().count(), 0);
        let root = loc.path.join("images");
        let items = s.prepare(&loc, root.clone(), &source()).unwrap();
        assert_eq!(items.len(), 2);
        assert!(root.join("a").is_dir() && root.join("b").is_dir());
        assert!(!root.join("a/file").exists());
    }

    #[test]
    fn download_scan_rejects_unfinished_or_unsafe_listing_without_writes() {
        let temp = tempfile::tempdir().unwrap();
        let mut loc = Location::open(temp.path()).unwrap();
        loc.sensitive = false;
        let mut repeated = scan();
        assert!(repeated.add(page(&[], Some("next")), &loc).unwrap());
        assert!(repeated.add(page(&[], Some("next")), &loc).is_err());
        for invalid in ["../other", "a/./name", "a//b", "/b", "a\\b", "a:b", "a\0b"] {
            assert!(
                scan()
                    .add(page(&[(&format!("images/{invalid}"), 1)], None), &loc)
                    .is_err(),
                "{invalid}"
            );
        }
        for (one, two) in [
            ("foo", "foo/a"),
            ("Foo/a", "foo/b"),
            ("é", "e\u{301}"),
            ("a/sub", "a"),
        ] {
            assert!(
                scan()
                    .add(
                        page(
                            &[(&format!("images/{one}"), 1), (&format!("images/{two}"), 1)],
                            None
                        ),
                        &loc
                    )
                    .is_err(),
                "{one}/{two}"
            );
        }
        assert_eq!(loc.path.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn download_scan_never_follows_root_replaced_by_symlink_after_confirmation() {
        let temp = tempfile::tempdir().unwrap();
        let external = tempfile::tempdir().unwrap();
        let loc = Location::open(temp.path()).unwrap();
        let mut s = scan();
        s.add(page(&[("images/a/file", 1)], None), &loc).unwrap();
        let root = loc.path.join("images");
        std::os::unix::fs::symlink(external.path(), &root).unwrap();
        assert!(s.prepare(&loc, root, &source()).is_err());
        assert_eq!(external.path().read_dir().unwrap().count(), 0);
    }
}
