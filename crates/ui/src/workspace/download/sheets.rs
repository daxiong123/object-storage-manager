//! 使用 GPUI 异步文件面板选择位置。扫描期间只有取消可用，确认后才创建目录和任务。
use super::*;
use std::{future::poll_fn, task::Poll};

pub(super) struct Sheet {
    title: String,
    detail: String,
    note: String,
    buttons: Vec<PromptButtonSpec>,
}
impl Sheet {
    pub(super) fn new(
        title: impl Into<String>,
        detail: impl Into<String>,
        note: String,
        action: impl Into<SharedString>,
    ) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            note,
            buttons: vec![
                PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                PromptButtonSpec::new(action, PromptButtonStyle::Primary),
            ],
        }
    }
    pub(super) fn message(title: &str, detail: &str, note: String) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            note,
            buttons: vec![PromptButtonSpec::new("知道了", PromptButtonStyle::Primary)],
        }
    }
    fn alternate(mut self, label: &'static str, style: PromptButtonStyle) -> Self {
        self.buttons.insert(1, PromptButtonSpec::new(label, style));
        self
    }
}

pub(super) async fn ask(
    this: &WeakEntity<WorkspaceView>,
    cx: &mut AsyncWindowContext,
    sheet: Sheet,
) -> Result<usize, String> {
    this.update_in(cx, |view, w, cx| {
        if view.pending_prompt.is_some() {
            return Err("请先完成其他操作，再重试。".to_string());
        }
        Ok(view.prompt_sheet(
            w,
            cx,
            "download-confirm",
            PromptTone::Info,
            ui::download_icon(),
            sheet.title,
            sheet.detail,
            Some(PromptNote::new(PromptNoteTone::Neutral, sheet.note)),
            sheet.buttons,
            0,
        ))
    })
    .map_err(|e| e.to_string())??
    .await
    .map_err(|_| "确认窗口已关闭".into())
}

async fn pick_directory(
    this: &WeakEntity<WorkspaceView>,
    cx: &mut AsyncWindowContext,
) -> Result<Option<PathBuf>, String> {
    let paths = this
        .update(cx, |_, cx| {
            cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("选择下载目录".into()),
            })
        })
        .map_err(|e| e.to_string())?
        .await
        .map_err(|_| "目录选择已中断")?
        .map_err(|e| format!("选择目录失败：{e}"))?;
    Ok(paths.and_then(|mut paths| paths.pop()))
}

/// 取消与页结果同时就绪时，优先取消。即使一个阻塞的云请求仍在返回，
/// 用户也可以马上继续操作；晚到的结果没有入队、创建目录或修改视图的能力。
async fn next_scan_page<T>(
    cancel: &mut futures_channel::oneshot::Receiver<usize>,
    mut page: impl Future<Output = Result<T, String>> + Unpin,
) -> Result<Option<T>, String> {
    poll_fn(|ctx| {
        if let Poll::Ready(answer) = std::pin::Pin::new(&mut *cancel).poll(ctx) {
            return Poll::Ready(
                answer
                    .map(|_| None)
                    .map_err(|_| "扫描确认窗口已关闭".to_string()),
            );
        }
        std::pin::Pin::new(&mut page).poll(ctx).map(|r| r.map(Some))
    })
    .await
}

impl Source {
    pub(super) async fn choose(
        &self,
        this: &WeakEntity<WorkspaceView>,
        cx: &mut AsyncWindowContext,
        default: Option<PathBuf>,
        services: Arc<AppServices>,
    ) -> Result<Vec<TransferItem>, String> {
        let mut selection = cx
            .background_executor()
            .spawn(async move { effective_default_download_dir(default.as_deref()) })
            .await;
        let folder = self.keys.len() == 1 && self.keys[0].ends_with('/');
        let single = self.keys.len() == 1 && !folder;
        if single && selection.is_none() {
            return self
                .save_as(this, cx, std::env::home_dir().ok_or("无法读取用户目录")?)
                .await;
        }
        loop {
            let path = match selection.take() {
                Some(p) => p,
                None => match pick_directory(this, cx).await? {
                    Some(p) => p,
                    None => return Ok(vec![]),
                },
            };
            let loc = cx
                .background_executor()
                .spawn(async move { Location::open(&path) })
                .await?;
            let keys = self.keys.clone();
            let (loc, paths) = cx
                .background_executor()
                .spawn(async move {
                    let paths = proposal(&keys, &loc)?;
                    Ok::<_, String>((loc, paths))
                })
                .await?;
            let root = if folder {
                Some(paths[0].as_ref().map_err(Clone::clone)?.clone())
            } else {
                None
            };
            let sheet = if let Some(root) = &root {
                Sheet::new(
                    format!("下载文件夹「{}」？", display_name(&self.keys[0])),
                    if root
                        .file_name()
                        .is_some_and(|name| name != display_name(&self.keys[0]))
                    {
                        "已有同名目录，新目录将自动添加编号。扫描并确认后按原层级下载。"
                    } else {
                        "将先扫描所有子目录，确认后按原层级下载。"
                    },
                    root.display().to_string(),
                    "开始扫描",
                )
            } else {
                let (title, detail, note, action) = confirm_copy(&self.keys, &paths, &loc.path);
                Sheet::new(title, detail, note, action)
            }
            .alternate(
                if single {
                    "另存为…"
                } else {
                    "另选目录…"
                },
                PromptButtonStyle::Outline,
            );
            match ask(this, cx, sheet).await? {
                0 => return Ok(vec![]),
                1 if single => return self.save_as(this, cx, loc.path).await,
                1 => continue,

                _ => {
                    if let Some(root) = root {
                        return self.folder(this, cx, loc, root, services).await;
                    }
                    return Ok(self
                        .keys
                        .iter()
                        .zip(paths)
                        .map(|(key, dest)| {
                            let dest = match dest {
                                Ok(path) => path,
                                Err(reason) => {
                                    return self
                                        .item(
                                            key,
                                            PathBuf::new(),
                                            DownloadPlan::default(),
                                            display_name(key).to_owned(),
                                        )
                                        .skipped(reason);
                                }
                            };
                            self.item(
                                key,
                                dest,
                                DownloadPlan {
                                    parent: Some(loc.identity.clone()),
                                    ..Default::default()
                                },
                                display_name(key).to_string(),
                            )
                        })
                        .collect());
                }
            }
        }
    }

    async fn save_as(
        &self,
        this: &WeakEntity<WorkspaceView>,
        cx: &mut AsyncWindowContext,
        initial: PathBuf,
    ) -> Result<Vec<TransferItem>, String> {
        let key = &self.keys[0];
        let name = display_name(key);
        valid_component(name)?;
        let Some(dest) = this
            .update(cx, |_, cx| cx.prompt_for_new_path(&initial, Some(name)))
            .map_err(|e| e.to_string())?
            .await
            .map_err(|_| "存储面板已关闭")?
            .map_err(|e| format!("打开存储面板失败：{e}"))?
        else {
            return Ok(vec![]);
        };
        let (loc, dest) = cx
            .background_executor()
            .spawn(async move {
                let loc = Location::open(dest.parent().ok_or("本地路径缺少目录")?)?;
                let dest = loc.path.join(dest.file_name().ok_or("请指定文件名")?);
                Ok::<_, String>((loc, dest))
            })
            .await?;
        let read_target = |dest: PathBuf| async move {
            match DownloadIdentity::file(&dest) {
                Ok(file) => Ok(Some(file)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(format!("无法检查本地文件：{e}")),
            }
        };
        let mut existing = cx
            .background_executor()
            .spawn(read_target(dest.clone()))
            .await?;
        let mut changed = false;
        let mut plan = DownloadPlan {
            parent: Some(loc.identity.clone()),
            ..Default::default()
        };
        while let Some(target) = existing {
            let title = if changed {
                "本地文件已发生变化".to_string()
            } else {
                format!(
                    "替换「{}」吗？",
                    dest.file_name().expect("已校验文件名").to_string_lossy()
                )
            };
            let sheet = Sheet {
                title,
                detail: if changed {
                    "之前的确认已失效，请核对新文件后再决定是否替换。"
                } else {
                    "新文件下载完整后才会替换原件，此操作无法撤销。"
                }
                .into(),
                note: format!("{} · {}", dest.display(), format_size(target.size())),
                buttons: vec![
                    PromptButtonSpec::new("取消", PromptButtonStyle::Ghost),
                    PromptButtonSpec::new("保留两份", PromptButtonStyle::Outline),
                    PromptButtonSpec::new("替换", PromptButtonStyle::Danger),
                ],
            };
            match ask(this, cx, sheet).await? {
                0 => return Ok(vec![]),
                2 => {
                    existing = cx
                        .background_executor()
                        .spawn(read_target(dest.clone()))
                        .await?;
                    if existing.as_ref() != Some(&target) {
                        changed = true;
                        continue;
                    }
                    plan.replace = Some(target);
                    break;
                }
                _ => break,
            }
        }
        Ok(vec![self.item(key, dest, plan, name.into())])
    }

    async fn folder(
        &self,
        this: &WeakEntity<WorkspaceView>,
        cx: &mut AsyncWindowContext,
        location: Location,
        root: PathBuf,
        services: Arc<AppServices>,
    ) -> Result<Vec<TransferItem>, String> {
        let mut cancel = this
            .update_in(cx, |view, w, cx| {
                view.prompt_sheet(
                    w,
                    cx,
                    "download-scan",
                    PromptTone::Info,
                    ui::download_icon(),
                    "正在扫描文件夹",
                    "正在读取第 1 页，尚未下载文件。",
                    Some(PromptNote::new(
                        PromptNoteTone::Neutral,
                        root.display().to_string(),
                    )),
                    vec![PromptButtonSpec::new("取消扫描", PromptButtonStyle::Ghost)],
                    0,
                )
            })
            .map_err(|e| e.to_string())?;
        let mut scan = DirectoryScan::start(ListObjectsRequest {
            bucket: self.bucket.clone(),
            prefix: Some(self.keys[0].clone()),
            delimiter: None,
            marker: None,
            limit: 1000,
            region: self.region.clone(),
        });
        let location = Arc::new(location);
        loop {
            let client = services.clone();
            let account = self.account.id.clone();
            let loc = location.clone();
            let page = cx.background_executor().spawn(async move {
                let response = client
                    .list_objects(&account, scan.request.clone())
                    .map_err(|e| format!("第 {} 页扫描失败：{e}。未开始下载。", scan.page + 1))?;
                let more = scan.add(response, &loc)?;
                Ok::<_, String>((scan, more))
            });
            let result = next_scan_page(&mut cancel, page).await;
            let more = matches!(result, Ok(Some((_, true))));
            this.update_in(cx, |view, window, cx| {
                if let Some(prompt) = view
                    .pending_prompt
                    .as_mut()
                    .filter(|p| p.id.as_ref() == "download-scan")
                {
                    if more && let Ok(Some((ref s, _))) = result {
                        prompt.detail = format!(
                            "已扫描 {} 页 · {} 个文件 · {}",
                            s.page,
                            s.keys.len(),
                            format_size(s.bytes)
                        )
                        .into();
                        cx.notify();
                    } else {
                        view.cancel_prompt(window, cx)
                    }
                }
            })
            .map_err(|e| e.to_string())?;
            let Some((next, _)) = result? else {
                return Ok(vec![]);
            };
            scan = next;
            if !more {
                break;
            }
        }
        if scan.keys.is_empty() {
            ask(
                this,
                cx,
                Sheet::message(
                    "该目录没有可下载文件",
                    "已跳过目录占位符，未创建本地目录。",
                    root.display().to_string(),
                ),
            )
            .await?;
            return Ok(vec![]);
        }
        let count = scan.keys.len();
        let sheet = Sheet::new(
            format!("下载 {count} 个文件？"),
            format!(
                "已扫描全部 {} 页，共 {}，将保留文件夹层级。可在传输面板取消剩余任务。",
                scan.page,
                format_size(scan.bytes)
            ),
            root.display().to_string(),
            format!("下载全部 {count} 项"),
        );
        if ask(this, cx, sheet).await? == 0 {
            return Ok(vec![]);
        }
        if !this
            .update(cx, |view, _| self.still_valid(view))
            .map_err(|e| e.to_string())?
        {
            return Err("账号已变更，请重新扫描".into());
        }
        let source = self.clone();
        cx.background_executor()
            .spawn(async move { scan.prepare(&location, root, &source) })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    #[test]
    fn download_scan_cancellation_wins_before_page_result_and_propagates_errors() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (tx, mut rx) = futures_channel::oneshot::channel();
        tx.send(0).unwrap();
        assert_eq!(
            rt.block_on(next_scan_page(&mut rx, ready(Ok(42)))),
            Ok(None)
        );
        let (tx, mut rx) = futures_channel::oneshot::channel();
        tx.send(0).unwrap();
        assert_eq!(
            rt.block_on(next_scan_page::<u8>(&mut rx, pending())),
            Ok(None)
        );
        let (_tx, mut rx) = futures_channel::oneshot::channel();
        assert_eq!(
            rt.block_on(next_scan_page::<u8>(&mut rx, ready(Err("网络中断".into())))),
            Err("网络中断".into())
        );
    }
}
