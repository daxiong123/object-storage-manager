//! 上传：文件/文件夹选择、目录递归收集、Finder 拖放。

use super::*;
use object_storage_transfer::TransferItem;
use std::collections::{BTreeMap, BTreeSet, HashSet};

pub(super) fn skip_folder_entry_name(name: &str) -> bool {
    name == ".DS_Store" || name == ".localized" || name.starts_with("._")
}

/// 上传大小上限判据（纯函数，单测锁死边界）。
///
/// - `cap_mb == 0` = 不限制，任何大小都放行。
/// - `size == cap` 视为**未超限**：「上限」是闭区间上界，正好等于上限的文件应当放行。
pub(super) fn upload_exceeds_cap(size_bytes: u64, cap_mb: u64) -> bool {
    cap_mb > 0 && size_bytes > cap_mb * 1024 * 1024
}

/// 被上限拦下的文件的状态条文案。`rejected` = (显示名, 字节数)。
///
/// 逐个点名（最多 3 个），而不是只说「N 个文件超限」——用户需要知道是哪几个，
/// 否则在大目录里无从下手。
pub(super) fn upload_cap_rejection_message(rejected: &[(String, u64)], cap_mb: u64) -> String {
    let cap = format_size(cap_mb * 1024 * 1024);
    if rejected.len() == 1 {
        let (name, size) = &rejected[0];
        return format!("未上传：{name}（{}）超过上限 {cap}", format_size(*size));
    }
    let shown: Vec<String> = rejected
        .iter()
        .take(3)
        .map(|(name, size)| format!("{name}（{}）", format_size(*size)))
        .collect();
    let tail = if rejected.len() > shown.len() {
        "…"
    } else {
        ""
    };
    format!(
        "未上传 {} 个超过上限 {cap} 的文件：{}{tail}",
        rejected.len(),
        shown.join("、")
    )
}

/// 递归收集目录内普通文件。不跟随符号链接。相对 key 以 `/` 连接。
pub(super) fn collect_folder_uploads(
    root: &std::path::Path,
) -> Result<Vec<FolderUploadFile>, String> {
    let folder_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("目录名不是合法 UTF-8：{}", root.display()))?;
    let meta = std::fs::symlink_metadata(root)
        .map_err(|e| format!("读取 {} 失败：{e}", root.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("不跟随符号链接：{}", root.display()));
    }
    if !meta.is_dir() {
        return Err(format!("{} 不是目录", root.display()));
    }
    let mut out = Vec::new();
    walk_folder(root, folder_name, &mut out)?;
    Ok(out)
}

pub(super) fn walk_folder(
    dir: &std::path::Path,
    key_prefix: &str,
    out: &mut Vec<FolderUploadFile>,
) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let name_os = entry.file_name();
        let name = name_os
            .to_str()
            .ok_or_else(|| format!("文件名不是合法 UTF-8：{}", entry.path().display()))?;
        if skip_folder_entry_name(name) {
            continue;
        }
        let ft = entry
            .file_type()
            .map_err(|e| format!("读取 {} 类型失败：{e}", entry.path().display()))?;
        if ft.is_symlink() {
            continue;
        }
        let rel = format!("{key_prefix}/{name}");
        if ft.is_dir() {
            walk_folder(&entry.path(), &rel, out)?;
        } else if ft.is_file() {
            // 大小在这里顺手取（后台线程），供上传上限在入队前筛选
            let metadata = entry
                .metadata()
                .map_err(|e| format!("读取 {} 大小失败：{e}", entry.path().display()))?;
            let size = metadata.len();
            out.push(FolderUploadFile {
                source: entry.path(),
                metadata,
                relative_key: rel,
                display_name: name.to_string(),
                size,
            });
        }
    }
    Ok(())
}

/// 直接文件与文件夹递归共用的待上传候选。
fn collect_upload_batch(paths: Vec<PathBuf>) -> UploadBatch {
    let mut batch = UploadBatch {
        files: Vec::new(),
        errors: Vec::new(),
        rejected: Vec::new(),
    };
    for source in paths {
        match std::fs::symlink_metadata(&source) {
            Ok(metadata) if metadata.is_dir() => match collect_folder_uploads(&source) {
                Ok(files) => batch.files.extend(files),
                Err(error) => batch.errors.push(error),
            },
            Ok(metadata) if metadata.is_file() => {
                let Some(name) = source
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                else {
                    batch
                        .errors
                        .push(format!("文件名不是有效 UTF-8，已跳过 {}", source.display()));
                    continue;
                };
                batch.files.push(FolderUploadFile {
                    source,
                    relative_key: name.clone(),
                    display_name: name,
                    size: metadata.len(),
                    metadata,
                });
            }
            Ok(_) => batch
                .errors
                .push(format!("已跳过符号链接或特殊文件 {}", source.display())),
            Err(error) => batch
                .errors
                .push(format!("无法读取 {}：{error}", source.display())),
        }
    }
    batch
}

struct UploadPlan {
    source: PathBuf,
    metadata: std::fs::Metadata,
    key: String,
    display_name: String,
}

struct UploadBatch {
    files: Vec<FolderUploadFile>,
    errors: Vec<String>,
    rejected: Vec<(String, u64)>,
}

/// 同一目录只有一种文件名主干时，原名和所有编号候选都以该主干开头。
/// 多个不同主干仍合并为一次目录分页，不逐文件发请求。
fn include_upload_stem(dirs: &mut BTreeMap<String, String>, dir: &str, name: &str) {
    let (stem, _) = super::copy_move::split_conflict_rename(name);
    dirs.entry(dir.to_owned())
        .and_modify(|previous| {
            if previous != stem {
                previous.clear();
            }
        })
        .or_insert_with(|| stem.to_owned());
}

pub(super) fn list_existing_upload_children(
    mut request: ListObjectsRequest,
    mut list: impl FnMut(ListObjectsRequest) -> Result<object_storage_domain::ObjectPage, String>,
) -> Result<BTreeSet<String>, String> {
    let mut existing = BTreeSet::new();
    let mut markers = HashSet::new();
    loop {
        let page = list(request.clone())?;
        for entry in page.entries {
            if let ListingEntry::Object(object) = entry {
                existing.insert(object.key);
            }
        }
        let Some(next) = page.next_marker.filter(|marker| !marker.is_empty()) else {
            return Ok(existing);
        };
        if !markers.insert(next.clone()) {
            return Err("无法完整核对上传目标，分页标记重复。".into());
        }
        request.marker = Some(next);
    }
}

/// 上传前解析同名冲突：复用复制/移动的 `name (1).ext` 规则；先列每个目标
/// 目录的直接子对象，再按批内 `assigned` 顺延，确保上传不再静默覆盖。
fn resolve_upload_plans(
    services: &AppServices,
    account_id: &str,
    bucket: &str,
    prefix: &str,
    region: Option<&str>,
    files: Vec<FolderUploadFile>,
) -> Result<(Vec<UploadPlan>, usize), String> {
    let mut dirs = BTreeMap::new();
    let mut candidates = Vec::with_capacity(files.len());
    for file in files {
        let FolderUploadFile {
            source,
            metadata,
            relative_key,
            size: _,
            display_name: _,
        } = file;
        let key = format!("{prefix}{relative_key}");
        let (dir, name) = match key.rsplit_once('/') {
            Some((dir, name)) => (format!("{dir}/"), name.to_string()),
            None => (String::new(), key.clone()),
        };
        include_upload_stem(&mut dirs, &dir, &name);
        candidates.push((source, metadata, dir, name));
    }
    let mut existing_by_dir = BTreeMap::new();
    let start = std::time::Instant::now();
    let mut pages = 0usize;
    for (dir, stem) in dirs {
        let prefix = format!("{dir}{stem}");
        let request = ListObjectsRequest {
            bucket: bucket.to_string(),
            prefix: (!prefix.is_empty()).then_some(prefix),
            delimiter: Some("/".into()),
            marker: None,
            limit: OBJECTS_PAGE_LIMIT,
            region: region.map(str::to_string),
        };
        let existing = list_existing_upload_children(request, |request| {
            pages += 1;
            services
                .list_objects(account_id, request)
                .map_err(|error| error.to_string())
        })?;
        existing_by_dir.insert(dir, existing);
    }
    eprintln!(
        "[transfer] event=upload_target_scan files={} directories={} pages={pages} elapsed_ms={}",
        candidates.len(),
        existing_by_dir.len(),
        start.elapsed().as_millis()
    );
    let mut assigned = HashSet::new();
    let mut plans = Vec::with_capacity(candidates.len());
    let mut renamed = 0usize;
    for (source, metadata, dir, name) in candidates {
        let existing = existing_by_dir.get(&dir).expect("每个 dir 都在上面列举过");
        let (target_key, did_rename) =
            super::copy_move::resolve_conflict_in_dir(&dir, &name, existing, &mut assigned);
        if did_rename {
            renamed += 1;
        }
        plans.push(UploadPlan {
            source,
            metadata,
            display_name: display_name(&target_key).to_string(),
            key: target_key,
        });
    }
    Ok((plans, renamed))
}

impl WorkspaceView {
    pub(super) fn handle_upload_files(
        &mut self,
        _: &UploadFiles,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() {
            return;
        }
        self.start_files_upload(cx);
    }

    pub(super) fn handle_upload_folder(
        &mut self,
        _: &UploadFolder,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some() {
            return;
        }
        self.start_folder_upload(cx);
    }

    /// 上传所需的账号 / 空间 / 当前前缀。缺一则提示并返回 None。
    pub(super) fn upload_target(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(String, String, String)> {
        let Some(account_id) = self.selected_account_id.clone() else {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选中一个账号和空间再上传".into(),
            });
            cx.notify();
            return None;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "请先选中一个空间再上传".into(),
            });
            cx.notify();
            return None;
        };
        let prefix = directory_of_prefix(self.current_prefix.as_deref())
            .unwrap_or_default()
            .to_string();
        Some((account_id, bucket, prefix))
    }

    /// 上传本地文件：gpui `prompt_for_paths`（多选，只要文件）→ 入队。
    /// 云端 key = 当前前缀 + 文件名。
    pub(super) fn start_files_upload(&mut self, cx: &mut Context<Self>) {
        if self.uploading {
            return;
        }
        let Some((account_id, bucket, prefix)) = self.upload_target(cx) else {
            return;
        };
        self.uploading = true;
        self.download_message = None;
        cx.notify();

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("上传文件".into()),
        });

        cx.spawn(async move |this, cx| {
            enum PanelOutcome {
                Picked(Vec<PathBuf>),
                Cancelled,
                Failed(String),
            }
            let outcome = match receiver.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => PanelOutcome::Picked(paths),
                Ok(Ok(Some(_))) | Ok(Ok(None)) => PanelOutcome::Cancelled,
                Ok(Err(e)) => PanelOutcome::Failed(format!("无法打开文件面板：{e}")),
                Err(_) => PanelOutcome::Failed("文件面板结果通道已关闭".into()),
            };

            this.update(cx, |this, cx| {
                this.uploading = false;
                match outcome {
                    PanelOutcome::Cancelled => {}
                    PanelOutcome::Failed(text) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text,
                        });
                    }
                    PanelOutcome::Picked(paths) => {
                        this.scan_upload_paths(account_id, bucket, prefix, paths, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 上传本地目录：`prompt_for_paths`（只要目录）→ 后台递归列举文件 → 入队。
    /// 云端 key = 当前前缀 + 目录名 + 相对路径（`/` 分隔，含顶层目录名）。
    pub(super) fn start_folder_upload(&mut self, cx: &mut Context<Self>) {
        if self.uploading {
            return;
        }
        let Some((account_id, bucket, prefix)) = self.upload_target(cx) else {
            return;
        };
        self.uploading = true;
        self.download_message = None;
        cx.notify();

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("上传文件夹".into()),
        });

        cx.spawn(async move |this, cx| {
            enum PanelOutcome {
                Picked(Vec<PathBuf>),
                Cancelled,
                Failed(String),
            }
            let outcome = match receiver.await {
                Ok(Ok(Some(paths))) if !paths.is_empty() => PanelOutcome::Picked(paths),
                Ok(Ok(Some(_))) | Ok(Ok(None)) => PanelOutcome::Cancelled,
                Ok(Err(e)) => PanelOutcome::Failed(format!("无法打开目录面板：{e}")),
                Err(_) => PanelOutcome::Failed("目录面板结果通道已关闭".into()),
            };

            let roots = match outcome {
                PanelOutcome::Picked(paths) => paths,
                PanelOutcome::Cancelled => {
                    this.update(cx, |this, cx| {
                        this.uploading = false;
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                PanelOutcome::Failed(text) => {
                    this.update(cx, |this, cx| {
                        this.uploading = false;
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text,
                        });
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };

            this.update(cx, |this, cx| {
                this.uploading = false;
                this.scan_upload_paths(account_id, bucket, prefix, roots, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 文件面板、文件夹与混合拖入共用一次后台扫描及一次批次提交。
    fn scan_upload_paths(
        &mut self,
        account_id: String,
        bucket: String,
        prefix: String,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.accounts.iter().find(|a| a.id == account_id).cloned() else {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "账号已移除，未上传".into(),
            });
            cx.notify();
            return;
        };
        self.upload_scans += 1;
        cx.spawn(async move |this, cx| {
            let batch = cx
                .background_executor()
                .spawn(async move { collect_upload_batch(paths) })
                .await;
            this.update(cx, |this, cx| {
                this.upload_scans -= 1;
                this.enqueue_upload_candidates(account, bucket, prefix, batch, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 对象浏览区接收 Finder 和其他应用拖入的文件。
    pub(super) fn with_file_drop(
        &self,
        el: gpui::Div,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        // gpui 只在「已有 hover 样式 / 正在拖」时注册 mousemove→notify。
        // 系统文件拖入前一帧 active_drag 为空，不注册监听 → drag_over 永不刷新。
        // 空 hover() 让监听常驻；透明 2px 边框避免拖入时布局跳动。
        //
        // 拖入时的样子照参照实现：**灰色虚线框、整个内容区不加底色**（它只有一圈虚线，
        // 底色不变）。所以这里不设 `.bg(theme.drop_target)`——彩色底叠在虚线上会显得脏，
        // 也不是参照的观感。
        el.id("object-browser-drop")
            .border_2()
            .border_color(gpui::transparent_black())
            .hover(|style| style)
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.handle_dropped_paths(paths.paths(), cx);
            }))
            .drag_over::<ExternalPaths>(|style, _, _, cx| {
                style.border_dashed().border_color(cx.theme().drag_border)
            })
    }

    /// 统一的上传入队入口：先按上传大小上限分流，再后台检查目标目录同名
    /// 冲突（自动 `name (1).ext` 改名）后入队。文件选择 / 目录 / Finder 拖放
    /// 三条路径共用，避免「上传静默覆盖、复制移动改名」的不一致。
    fn enqueue_upload_candidates(
        &mut self,
        account: Account,
        bucket: String,
        prefix: String,
        batch: UploadBatch,
        cx: &mut Context<Self>,
    ) {
        let UploadBatch {
            files,
            errors,
            mut rejected,
        } = batch;
        let cap_mb = self.settings.max_upload_size_mb;
        let mut uploadable = Vec::new();
        for file in files {
            if upload_exceeds_cap(file.size, cap_mb) {
                rejected.push((file.display_name.clone(), file.size));
            } else {
                uploadable.push(file);
            }
        }
        if uploadable.is_empty() && rejected.is_empty() && errors.is_empty() {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: "没有可上传的文件".into(),
            });
            cx.notify();
            return;
        }
        let account_id = account.id.clone();
        self.upload_scans += 1;
        let region = self
            .buckets
            .iter()
            .find(|b| b.name == bucket)
            .and_then(|b| b.region.clone());
        let services = Arc::clone(&self.services);
        self.download_message = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let bg_services = Arc::clone(&services);
            let bg_account_id = account_id.clone();
            let bg_bucket = bucket.clone();
            let bg_prefix = prefix.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    resolve_upload_plans(
                        &bg_services,
                        &bg_account_id,
                        &bg_bucket,
                        &bg_prefix,
                        region.as_deref(),
                        uploadable,
                    )
                })
                .await;
            this.update(cx, |this, cx| {
                this.upload_scans -= 1;
                if !this.accounts.iter().any(|a| {
                    a.id == account.id
                        && a.provider == account.provider
                        && a.access_key == account.access_key
                }) {
                    this.download_message = Some(DownloadMessage {
                        is_error: true,
                        text: "账号已移除或凭据已变更，未上传".into(),
                    });
                    cx.notify();
                    return;
                }
                match result {
                    Ok((plans, renamed)) => {
                        let n = plans.len();
                        let make_item = |source, key, name: String| {
                            TransferItem::new(
                                TransferKind::Upload {
                                    account_id: account_id.clone(),
                                    bucket: bucket.clone(),
                                    key,
                                    source,
                                },
                                name,
                            )
                            .for_account(&account)
                        };
                        let mut items = Vec::with_capacity(n + rejected.len() + errors.len());
                        for plan in plans {
                            items.push(
                                make_item(plan.source, plan.key, plan.display_name)
                                    .with_source_metadata(&plan.metadata),
                            );
                        }
                        for (name, size) in &rejected {
                            items.push(
                                make_item(PathBuf::new(), format!("{prefix}{name}"), name.clone())
                                    .skipped(format!(
                                        "{} 超过上传上限 {cap_mb} MB",
                                        format_size(*size)
                                    )),
                            );
                        }
                        for error in &errors {
                            items.push(
                                make_item(PathBuf::new(), prefix.clone(), "扫描未完成".into())
                                    .skipped(error),
                            );
                        }
                        if let Err(error) = this.engine.enqueue_batch(items) {
                            this.transfer_error(format!("未提交上传：{error}"));
                            cx.notify();
                            return;
                        }
                        let mut text = if n == 0 {
                            "未上传任何文件".into()
                        } else {
                            format!("已加入传输队列：{n} 个文件")
                        };
                        if renamed > 0 {
                            text.push_str(&format!("（{renamed} 个因同名自动改名）"));
                        }
                        if !errors.is_empty() {
                            text.push_str("；扫描出错：");
                            text.push_str(&errors.join("；"));
                        }
                        if !rejected.is_empty() {
                            text.push('；');
                            text.push_str(&upload_cap_rejection_message(&rejected, cap_mb));
                        }
                        this.download_message = Some(DownloadMessage {
                            is_error: !errors.is_empty() || !rejected.is_empty(),
                            text,
                        });
                    }
                    Err(error) => {
                        this.download_message = Some(DownloadMessage {
                            is_error: true,
                            text: format!("检查目标目录同名对象失败，未上传：{error}"),
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn handle_dropped_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.exit_busy || self.any_overlay_open() || paths.is_empty() {
            return;
        }
        let Some((account_id, bucket, prefix)) = self.upload_target(cx) else {
            return;
        };
        self.scan_upload_paths(account_id, bucket, prefix, paths.to_vec(), cx);
    }
}

#[cfg(test)]
mod upload_target_tests {
    use super::*;
    use object_storage_domain::ObjectPage;

    #[test]
    fn upload_prefix_includes_numbered_conflicts_without_scanning_unrelated_keys() {
        let mut dirs = BTreeMap::new();
        for (name, stem) in [
            ("报告.v2.zip", "报告.v2"),
            (".config", ".config"),
            ("README", "README"),
        ] {
            let dir = format!("{name}/");
            include_upload_stem(&mut dirs, &dir, name);
            assert_eq!(&dirs[&dir], stem);
            assert!(super::super::copy_move::conflict_rename_candidate(name, 42).starts_with(stem));
        }
        include_upload_stem(&mut dirs, "folder/", "report.png");
        include_upload_stem(&mut dirs, "folder/", "report.zip");
        assert_eq!(dirs["folder/"], "report");
        include_upload_stem(&mut dirs, "folder/", "other.jpg");
        assert!(dirs["folder/"].is_empty());
    }

    #[test]
    fn target_pages_are_complete_or_upload_is_refused() {
        let mut request = ListObjectsRequest::new("test");
        request.prefix = Some("dir/report".into());
        let existing = list_existing_upload_children(request.clone(), |query| {
            assert_eq!(query.prefix, request.prefix);
            let (key, next_marker) = match query.marker.as_deref() {
                None => ("dir/report.zip", Some("2".into())),
                Some("2") => ("dir/report (1).zip", None),
                _ => panic!("unexpected page"),
            };
            Ok(ObjectPage {
                entries: vec![ListingEntry::Object(CloudObject {
                    key: key.into(),
                    size: 1,
                    mime_type: None,
                    etag: None,
                    put_time_millis: 1,
                })],
                next_marker,
            })
        })
        .unwrap();
        let (name, renamed) = super::super::copy_move::resolve_conflict_in_dir(
            "dir/",
            "report.zip",
            &existing,
            &mut HashSet::new(),
        );
        assert!(renamed);
        assert_eq!(name, "dir/report (2).zip");
        let error = list_existing_upload_children(request, |query| {
            Ok(ObjectPage {
                entries: vec![],
                next_marker: Some(
                    if query.marker.as_deref() == Some("a") {
                        "b"
                    } else {
                        "a"
                    }
                    .into(),
                ),
            })
        })
        .unwrap_err();
        assert!(error.contains("分页标记重复"));
    }
}
