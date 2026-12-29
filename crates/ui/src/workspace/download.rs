//! 下载准备与入队。固定操作发起时的账号、空间和选择，所有落盘都经过同一套提交校验。
use super::*;
use gpui::{AsyncWindowContext, WeakEntity};
use object_storage_core::{DownloadIdentity, DownloadPlan, StorageError, numbered_path};
use object_storage_transfer::TransferItem;
mod planning;
mod sheets;
use planning::*;
use sheets::*;

pub(super) fn effective_default_download_dir(dir: Option<&Path>) -> Option<PathBuf> {
    dir.filter(|path| path.is_dir()).map(Path::to_path_buf)
}

pub(super) fn download_dest_path(dest_dir: &Path, object_key: &str) -> PathBuf {
    dest_dir.join(display_name(object_key))
}

pub(super) async fn run_download(
    provider: &object_storage_app::BuiltProvider,
    request: &TransferRequest,
    cb: ByteProgress,
) -> Result<u64, String> {
    let staged = provider
        .stage_download(
            &request.bucket,
            &request.key,
            &request.dest,
            &request.download_plan,
            Some(cb),
        )
        .await
        .map_err(|err| {
            if matches!(
                err,
                StorageError::Network(_)
                    | StorageError::RateLimited(_)
                    | StorageError::Api {
                        status: 500 | 502 | 503 | 504,
                        ..
                    }
            ) {
                request.progress.mark_retryable();
            }
            err.to_string()
        })?;
    // 暂停、取消和提交只允许一方成功。锁定后不再 await，先报告实际落盘身份再结束本次执行。
    if !request.progress.begin_download_commit() {
        return Err("下载已停止，未保存文件".into());
    }
    let (path, identity) = staged.commit(&request.key).map_err(|e| e.to_string())?;
    let bytes = identity.size();
    request.progress.set_download_path(path, identity);
    Ok(bytes)
}

#[derive(Clone)]
struct Source {
    account: Account,
    bucket: String,
    region: Option<String>,
    keys: Vec<String>,
}
impl Source {
    fn item(&self, key: &str, dest: PathBuf, plan: DownloadPlan, display: String) -> TransferItem {
        TransferItem::new(
            TransferKind::Download {
                account_id: self.account.id.clone(),
                bucket: self.bucket.clone(),
                key: key.to_owned(),
                dest,
            },
            display,
        )
        .for_account(&self.account)
        .download_plan(plan)
    }

    fn still_valid(&self, view: &WorkspaceView) -> bool {
        view.accounts.iter().any(|a| {
            a.id == self.account.id
                && a.provider == self.account.provider
                && a.access_key == self.account.access_key
        })
    }
}

impl WorkspaceView {
    /// 目录只参与下载，不进可删除、重命名、移动的对象集合。
    pub(super) fn select_download_directory(&mut self, prefix: &str, cx: &mut Context<Self>) {
        self.clear_object_selection();
        self.object_menu_targets.clear();
        if prefix.ends_with('/')
            && self
                .entries
                .iter()
                .any(|e| matches!(e, ListingEntry::CommonPrefix(p) if p==prefix))
        {
            self.selected_object_key = Some(prefix.into());
        }
        cx.notify();
    }

    pub(super) fn selected_download_directory(&self) -> Option<&str> {
        let prefix = self.selected_object_key.as_deref()?;
        (self.selected_object_keys.is_empty()
            && prefix.ends_with('/')
            && self
                .entries
                .iter()
                .any(|e| matches!(e, ListingEntry::CommonPrefix(p) if p==prefix)))
        .then_some(prefix)
    }

    pub(super) fn can_download_selection(&self) -> bool {
        !self.downloading
            && (!self.selected_object_keys.is_empty()
                || self.selected_download_directory().is_some()
                || self.selected_cloud_object().is_some())
    }

    pub(super) fn handle_download_object(
        &mut self,
        _: &DownloadObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_object_download(window, cx);
    }

    pub(super) fn start_object_download(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.downloading || self.pending_prompt.is_some() {
            return;
        }
        let keys = match self.selected_download_directory() {
            Some(prefix) => vec![prefix.to_owned()],
            None => self.action_target_keys(),
        };
        if keys.is_empty() {
            return;
        }
        let Some(account) = self
            .accounts
            .iter()
            .find(|a| Some(&a.id) == self.selected_account_id.as_ref())
            .cloned()
        else {
            return;
        };
        let Some(bucket) = self.selected_bucket.clone() else {
            return;
        };
        let region = self
            .buckets
            .iter()
            .find(|b| b.name == bucket)
            .and_then(|b| b.region.clone());
        let source = Source {
            account,
            bucket,
            region,
            keys,
        };
        let default = self.settings.default_download_dir.clone();
        let services = self.services.clone();
        self.downloading = true;
        self.download_message = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let prepared = source.choose(&this, cx, default, services).await;
            if let Err(err) = this.update_in(cx, |view, window, cx| {
                view.downloading = false;
                match prepared {
                    Ok(items) if items.is_empty() => {}
                    Ok(items) if source.still_valid(view) => {
                        let ids = match view.engine.enqueue_batch(items) {
                            Ok(ids) => ids,
                            Err(error) => {
                                view.download_problem(error, window, cx);
                                return;
                            }
                        };
                        view.download_message = Some(DownloadMessage {
                            is_error: false,
                            text: format!("已提交 {} 项，可在传输面板查看进度", ids.len()),
                        });
                    }
                    Ok(_) => {
                        view.download_problem("账号已变更，请重新选择文件。".into(), window, cx)
                    }
                    Err(err) => view.download_problem(err, window, cx),
                }
                cx.notify();
            }) {
                eprintln!("下载准备结果无法送达：{err}")
            }
        })
        .detach();
    }

    fn download_problem(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        eprintln!("下载操作未完成：{text}");
        self.download_message = Some(DownloadMessage {
            is_error: true,
            text: text.clone(),
        });
        if self.pending_prompt.is_none() {
            drop(self.prompt_sheet(
                window,
                cx,
                "download-problem",
                PromptTone::Warning,
                ui::download_icon(),
                "下载操作未完成",
                text,
                None,
                vec![PromptButtonSpec::new("知道了", PromptButtonStyle::Primary)],
                0,
            ));
        }
        cx.notify();
    }

    pub(super) fn reveal_download(
        &mut self,
        task: &TransferTask,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, id)) = task.downloaded.clone() else {
            self.download_problem("找不到实际保存位置。".into(), window, cx);
            return;
        };
        let plan = task.download_plan.clone();
        cx.spawn_in(window, async move |this, cx| {
            if let Err(err) = locate(&this, cx, path, id, plan, folder).await
                && let Err(e) = this.update_in(cx, |view, w, cx| view.download_problem(err, w, cx))
            {
                eprintln!("定位下载结果无法送达：{e}");
            }
        })
        .detach();
    }
}

async fn locate(
    this: &WeakEntity<WorkspaceView>,
    cx: &mut AsyncWindowContext,
    path: PathBuf,
    id: DownloadIdentity,
    plan: DownloadPlan,
    folder: bool,
) -> Result<(), String> {
    let parent = path.parent().ok_or("下载路径缺少目录")?.to_owned();
    let dir = if folder {
        plan.directory.unwrap_or_else(|| parent.clone())
    } else {
        parent.clone()
    };
    if !parent.starts_with(&dir) {
        return Err("保存目录与文件不匹配".into());
    }
    if !folder {
        let target = path.clone();
        let check_parent = parent.clone();
        let parent_id = plan.parent.clone();
        let (directory_valid, file_valid) = cx
            .background_executor()
            .spawn(async move {
                let directory_valid = match parent_id {
                    Some(id) => id.matches_directory(&check_parent).is_ok_and(|same| same),
                    None => DownloadIdentity::directory(&check_parent).is_ok(),
                };
                let file_valid = directory_valid
                    && DownloadIdentity::file(&target).is_ok_and(|actual| actual == id);
                (directory_valid, file_valid)
            })
            .await;
        if file_valid {
            return this
                .update(cx, |_, cx| cx.reveal_path(&path))
                .map_err(|e| e.to_string());
        }
        let message = if directory_valid {
            Sheet::new(
                "原下载文件已不可用",
                "文件可能已移动、替换或删除。",
                path.display().to_string(),
                "打开所在目录",
            )
        } else {
            Sheet::message(
                "原下载文件已不可用",
                "原目录已移动、删除或被替换，无法安全打开。",
                path.display().to_string(),
            )
        };
        if ask(this, cx, message).await? == 0 {
            return Ok(());
        }
    }
    let target = dir.clone();
    cx.background_executor()
        .spawn(async move {
            if let Some(id) = plan.parent
                && !id
                    .matches_directory(&parent)
                    .map_err(|e| format!("原目录已不可用：{e}"))?
            {
                return Err("原下载目录已被替换。".to_string());
            }
            DownloadIdentity::directory(&target).map_err(|e| format!("原目录已不可用：{e}"))?;
            Ok::<_, String>(())
        })
        .await?;
    object_storage_macos::open_directory_in_finder(&dir)
}
