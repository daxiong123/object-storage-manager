//! 粘贴时固定上传目录和剪贴板代次。图片只留在内存中，确认后交给传输队列。
use super::*;
use object_storage_app::screenshots;

enum Source {
    Reading,
    Preview {
        count: i64,
        bytes: Arc<Vec<u8>>,
        thumbnail: Arc<gpui::Image>,
        width: u32,
        height: u32,
    },
    Retry {
        id: TransferId,
        original: String,
    },
}

enum Stage {
    Edit,
    Share,
    ConfirmRisk(String),
}

pub(super) struct Picture {
    directory: String,
    name: Entity<InputState>,
    source: Source,
    stage: Stage,
    searching: bool,
}

fn output_cap(mb: u64) -> u64 {
    if mb == 0 { u64::MAX } else { mb * 1024 * 1024 }
}

fn checked_stem(raw: &str) -> Result<&str, String> {
    let stem = raw.trim();
    if matches!(stem, "" | "." | "..")
        || raw.contains(['/', '\\'])
        || raw.chars().any(char::is_control)
    {
        return Err("请输入文件名，不能使用路径分隔符、控制字符或独立的点段".into());
    }
    Ok(stem)
}

fn default_name() -> String {
    chrono::Local::now()
        .format("截图-%Y%m%d-%H%M%S")
        .to_string()
}

fn candidate(
    bucket: &Bucket,
    directory: &str,
    stem: &str,
    mut list: impl FnMut(ListObjectsRequest) -> Result<object_storage_domain::ObjectPage, String>,
) -> Result<String, String> {
    let protected = bucket.kind == ProviderKind::Qiniu;
    let filename = if protected {
        format!("{stem}.png")
    } else {
        screenshots::random_name(stem)
    };
    if directory.len() + filename.len() > 1024 {
        return Err("目录和文件名合计超过 1024 字节，请缩短文件名".into());
    }
    if let Some(reason) = object_storage_core::dot_segment_error(directory) {
        return Err(reason);
    }
    let lookup = if protected { stem } else { &filename };
    let query = ListObjectsRequest {
        bucket: bucket.name.clone(),
        prefix: Some(format!("{directory}{lookup}")),
        delimiter: Some("/".into()),
        marker: None,
        region: bucket.region.clone(),
        limit: OBJECTS_PAGE_LIMIT,
    };
    let prefix = query.prefix.clone().expect("已指定候选前缀");
    let existing = upload::list_existing_upload_children(query, |q| {
        let page = list(q)?;
        if page.entries.iter().any(|entry| {
            let name = match entry {
                ListingEntry::Object(file) => &file.key,
                ListingEntry::CommonPrefix(name) => name,
            };
            !name.starts_with(&prefix)
        }) {
            return Err("服务商返回了不符合目标前缀的内容，请重新核对".into());
        }
        Ok(page)
    })?;
    let (key, _) =
        copy_move::resolve_conflict_in_dir(directory, &filename, &existing, &mut HashSet::new());
    // 随机名称只列举该完整键；若发生碰撞必须重新生成并核验，不能沿用未核验的编号。
    if !protected && key != format!("{directory}{filename}") {
        return Err("随机名称已被占用，请再试一次".into());
    }
    if key.len() > 1024 {
        return Err("目录和文件名合计超过 1024 字节，请缩短文件名".into());
    }
    Ok(key)
}

impl WorkspaceView {
    pub(in crate::workspace) fn paste_screenshot(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .sharing
            .dialog
            .as_ref()
            .is_some_and(|d| d.action == ShareAction::Picture)
        {
            w.focus(&self.sharing.focus, cx);
            return;
        }
        if self.any_overlay_open() || self.exit_busy {
            return;
        }
        if self.sharing.decoding || self.uploading {
            return self.share_notice(true, "上一项图片或上传仍在处理中，请稍后重试", cx);
        }
        let Some((account, bucket)) = self.current_browse_target() else {
            return self.share_notice(true, "请先选择上传截图的空间", cx);
        };
        let directory = directory_of_prefix(self.current_prefix.as_deref())
            .unwrap_or_default()
            .to_owned();
        self.open_share(
            Target {
                account,
                bucket,
                keys: vec![],
            },
            ShareAction::Picture,
            false,
            w,
            cx,
        );
        let name = cx.new(|cx| InputState::new(w, cx).default_value(default_name()));
        let d = self.sharing.dialog.as_mut().expect("已打开截图预览");
        d.picture = Some(Picture {
            directory,
            name,
            source: Source::Reading,
            stage: Stage::Edit,
            searching: self.search_prefix.is_some() || self.advanced_search.is_some(),
        });
        self.read_screenshot(cx);
    }

    fn read_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_mut() else {
            return;
        };
        let Some(pic) = d.picture.as_mut() else {
            return;
        };
        if d.busy || matches!(pic.source, Source::Retry { .. }) {
            return;
        }
        pic.source = Source::Reading;
        pic.stage = Stage::Edit;
        d.permit = None;
        d.busy = true;
        d.error = None;
        self.sharing.generation += 1;
        let generation = self.sharing.generation;
        let cap = output_cap(self.settings.max_upload_size_mb);
        // 在用户动作中取出一份表示，解码和 PNG 编码都在后台执行。
        let (count, data) = match self.sharing.board.read_single_image() {
            Ok(pair) => pair,
            Err(reason) => return self.share_notice(true, reason, cx),
        };
        self.sharing.decoding = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { screenshots::encode_image(data, cap) })
                .await;
            if let Err(e) = this.update(cx, |v, cx| {
                v.sharing.decoding = false;
                if v.sharing.generation != generation {
                    return;
                }
                let Some(d) = v.sharing.dialog.as_mut() else {
                    return;
                };
                let Some(pic) = d.picture.as_mut() else {
                    return;
                };
                d.busy = false;
                match result {
                    Ok(shot) => {
                        pic.source = Source::Preview {
                            count,
                            bytes: Arc::new(shot.png),
                            thumbnail: Arc::new(gpui::Image::from_bytes(
                                gpui::ImageFormat::Png,
                                shot.thumbnail,
                            )),
                            width: shot.width,
                            height: shot.height,
                        };
                    }
                    Err(reason) => d.error = Some(reason),
                }
                cx.notify()
            }) {
                eprintln!("[screenshot] event=preview_not_delivered {e}")
            }
        })
        .detach()
    }

    pub(in crate::workspace) fn confirm_screenshot_retry(
        &mut self,
        task: &TransferTask,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sharing.open() || self.pending_prompt.is_some() || self.exit_busy {
            return;
        }
        let TransferKind::Upload {
            source,
            account_id,
            bucket,
            key,
        } = &task.kind
        else {
            return;
        };
        if !task.needs_name_confirmation || !self.services.is_screenshot(source) {
            return;
        }
        let Some(account) = self.accounts.iter().find(|a| &a.id == account_id).cloned() else {
            return self.share_notice(true, "原账号已不可用，请重新粘贴", cx);
        };
        let region = match self.engine.pending_upload_region(task.id, &account, key) {
            Ok(region) => region,
            Err(e) => return self.share_notice(true, e, cx),
        };
        let bucket = Bucket {
            name: bucket.clone(),
            kind: account.provider,
            region,
        };
        let directory = directory_of_prefix(Some(key))
            .unwrap_or_default()
            .to_owned();
        let stem = if account.provider == ProviderKind::Qiniu {
            display_name(key).trim_end_matches(".png").to_owned()
        } else {
            default_name()
        };
        let name = cx.new(|cx| InputState::new(w, cx).default_value(stem));
        self.open_share(
            Target {
                account,
                bucket,
                keys: vec![],
            },
            ShareAction::Picture,
            false,
            w,
            cx,
        );
        let d = self.sharing.dialog.as_mut().expect("已打开名称确认");
        d.picture = Some(Picture {
            directory,
            name,
            source: Source::Retry {
                id: task.id,
                original: key.clone(),
            },
            stage: Stage::Edit,
            searching: false,
        });
    }

    fn screenshot_markdown(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(pic) = self
            .sharing
            .dialog
            .as_ref()
            .filter(|d| !d.busy)
            .and_then(|d| d.picture.as_ref())
        else {
            return;
        };
        let Source::Preview { count, .. } = pic.source else {
            return;
        };
        if let Err(reason) = checked_stem(&pic.name.read(cx).value()) {
            return self.share_notice(true, reason, cx);
        }
        let permit = match self.new_permit() {
            Ok(p) if p.count == count => p,
            Ok(_) => return self.share_notice(true, "剪贴板已变化，请重新读取或选择仅上传", cx),
            Err(reason) => return self.share_notice(true, reason, cx),
        };
        let d = self.sharing.dialog.as_mut().expect("已打开截图预览");
        d.permit = Some(permit);
        d.picture.as_mut().expect("已选截图").stage = Stage::Share;
        self.discover(false, w, cx);
    }

    fn picture_is_current(&self, d: &Dialog) -> bool {
        let Some(pic) = d.picture.as_ref() else {
            return false;
        };
        if !self.current_target(d)
            || self.exit_busy
            || d.target.account.provider != d.target.bucket.kind
        {
            return false;
        }
        match &pic.source {
            Source::Reading => false,
            Source::Retry { id, original } => self
                .engine
                .pending_upload_region(*id, &d.target.account, original)
                .is_ok_and(|r| r == d.target.bucket.region),
            Source::Preview { bytes, .. } => {
                bytes.len() as u64 <= output_cap(self.settings.max_upload_size_mb)
                    && self
                        .current_browse_target()
                        .is_some_and(|(account, bucket)| {
                            UploadAccount::from(&account) == UploadAccount::from(&d.target.account)
                                && bucket == d.target.bucket
                        })
                    && directory_of_prefix(self.current_prefix.as_deref()).unwrap_or_default()
                        == pic.directory
            }
        }
    }

    pub(super) fn prepare_screenshot(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_ref().filter(|d| !d.busy) else {
            return;
        };
        if !self.picture_is_current(d) {
            return self.share_notice(true, "上传目标、文件大小限制或任务已变化，请重新确认", cx);
        }
        let pic = d.picture.as_ref().expect("已核对截图");
        let directory = pic.directory.clone();
        let stem = match checked_stem(&pic.name.read(cx).value()) {
            Ok(s) => s.to_owned(),
            Err(reason) => return self.share_notice(true, reason, cx),
        };
        let target = d.target.clone();
        let protected = target.account.provider == ProviderKind::Qiniu;
        if protected
            && matches!(&pic.source,Source::Retry{original,..} if *original==format!("{directory}{stem}.png"))
        {
            return self.share_notice(true, "名称已冲突，请输入不同的新名称", cx);
        }
        let d = self.sharing.dialog.as_mut().expect("正在准备截图");
        d.busy = true;
        d.error = None;
        d.picture.as_mut().expect("已选截图").stage = Stage::Edit;
        let services = self.services.clone();
        self.sharing.generation += 1;
        let generation = self.sharing.generation;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    candidate(&target.bucket, &directory, &stem, |q| {
                        services
                            .list_objects_for_account(&target.account, q)
                            .map_err(|e| e.to_string())
                    })
                })
                .await;
            if let Err(e) = this.update_in(cx, |v, w, cx| {
                if v.sharing.generation != generation {
                    return;
                }
                let Some(d) = v.sharing.dialog.as_mut() else {
                    return;
                };
                d.busy = false;
                match result {
                    Err(reason) => {
                        v.share_notice(true, format!("无法核对截图名称，尚未上传。{reason}"), cx)
                    }
                    Ok(key) if protected => v.submit_screenshot(key, w, cx),
                    Ok(key) => {
                        d.picture.as_mut().expect("已选截图").stage = Stage::ConfirmRisk(key);
                        w.focus(&v.sharing.focus, cx);
                        cx.notify();
                    }
                }
            }) {
                eprintln!("[screenshot] event=preflight_not_delivered {e}")
            }
        })
        .detach();
    }
    fn submit_screenshot(&mut self, key: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_ref().filter(|d| !d.busy) else {
            return;
        };
        if !self.picture_is_current(d) {
            return self.share_notice(true, "上传目标、文件大小限制或任务已变化，未上传截图", cx);
        }
        if self.uploading {
            return self.share_notice(true, "请等待其他上传完成准备后重试", cx);
        }
        let pic = d.picture.as_ref().expect("已核对截图");
        if d.target.account.provider != ProviderKind::Qiniu
            && !matches!(&pic.stage,Stage::ConfirmRisk(accepted) if accepted==&key)
        {
            return self.share_notice(true, "截图名称发生变化，请重新核对", cx);
        }
        if let Source::Retry { id, original } = &pic.source {
            return match self.engine.confirm_upload_name(*id, original, key) {
                Ok(()) => {
                    self.close_share(w, cx);
                    self.consume_transfers(cx);
                }
                Err(reason) => self.share_notice(true, reason, cx),
            };
        }
        let Source::Preview { bytes, count, .. } = &pic.source else {
            return;
        };
        let copy = if let Some(permit) = d.permit {
            // 确认期间剪贴板也可能发生变化。保留当前预览，交给用户选择另读或仅上传。
            if permit.order != self.sharing.order || permit.count != *count {
                self.edit_picture(cx);
                return self.share_notice(true, "已有新的复制操作，请重新选择是否复制", cx);
            }
            match self.sharing.board.change_count() {
                Ok(current) if current == *count => {}
                result => {
                    let reason = match result {
                        Ok(_) => "剪贴板已变化，请重新读取或选择仅上传".to_owned(),
                        Err(reason) => format!("无法确认剪贴板，仍可仅上传。{reason}"),
                    };
                    self.edit_picture(cx);
                    return self.share_notice(true, reason, cx);
                }
            }
            let Some(mode) = d.mode.clone() else {
                return self.share_notice(true, "请确认分享方式", cx);
            };
            Some((permit, mode, d.preference.clone()))
        } else {
            None
        };
        let data = bytes.clone();
        let target = d.target.clone();
        let generation = self.sharing.generation;
        let d = self.sharing.dialog.as_mut().expect("截图仍在预览");
        d.busy = true;
        d.error = None;
        self.uploading = true;
        let engine = self.engine.clone();
        let services = self.services.clone();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    services.enqueue_screenshot(
                        &engine,
                        &target.account,
                        &target.bucket.name,
                        &key,
                        &data,
                    )
                })
                .await;
            if let Err(e) = this.update_in(cx, |v, w, cx| {
                v.uploading = false;
                let active = v.sharing.generation == generation;
                match result {
                    Ok(id) => {
                        if active {
                            v.close_share(w, cx);
                            v.share_notice(false, "截图已加入上传队列", cx);
                        }
                        if let Some((permit, mode, preference)) = copy.filter(|(permit, _, _)| {
                            permit.order == v.sharing.order && !v.exit_busy
                        }) {
                            v.sharing.pending = Some((id, permit, mode, preference));
                            // 极小图片可能在后台入队回调送达前已被消费，只接受同一任务的真实成功回执。
                            if let Some(uploaded) = v
                                .transfers
                                .iter()
                                .find(|t| t.id == id)
                                .and_then(|t| t.uploaded.clone())
                            {
                                v.on_shared_upload(&uploaded, cx);
                            }
                        }
                        v.consume_transfers(cx);
                    }
                    Err(reason) => {
                        if active {
                            if let Some(pic) =
                                v.sharing.dialog.as_mut().and_then(|d| d.picture.as_mut())
                            {
                                pic.stage = Stage::Edit;
                            }
                            v.share_notice(true, reason, cx)
                        } else {
                            v.transfer_error(format!("截图未加入队列。{reason}"));
                            cx.notify()
                        }
                    }
                }
            }) {
                eprintln!("[screenshot] event=enqueue_not_delivered {e}")
            }
        })
        .detach()
    }

    pub(in crate::workspace) fn on_shared_upload(
        &mut self,
        uploaded: &UploadedObject,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, permit, mode, preference)) = self
            .sharing
            .pending
            .take_if(|(id, _, _, _)| *id == uploaded.task_id)
            && permit.order == self.sharing.order
            && !self.exit_busy
        {
            self.auto_markdown(uploaded, permit, mode, preference, cx);
        }
    }

    pub(in crate::workspace) fn schedule_screenshot_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.transfer_panel.restoring
            || self.transfer_panel.restore_error.is_some()
            || self.exit_busy
        {
            return;
        }
        if self.sharing.collecting {
            self.sharing.dirty = true;
            return;
        }
        self.sharing.collecting = true;
        self.sharing.dirty = false;
        let engine = self.engine.clone();
        let services = self.services.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.clean_screenshots(&engine, false) })
                .await;
            if let Err(e) = this.update(cx, |v, cx| {
                v.sharing.collecting = false;
                if let Err(reason) = result {
                    v.transfer_error(format!("截图副本清理未完成，将在下次启动时重试。{reason}"));
                    cx.notify()
                }
                if v.sharing.dirty {
                    v.schedule_screenshot_cleanup(cx)
                }
            }) {
                eprintln!("[screenshot] event=cleanup_not_delivered {e}")
            }
        })
        .detach();
    }

    fn edit_picture(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = self.sharing.dialog.as_mut().filter(|d| !d.busy)
            && let Some(pic) = d.picture.as_mut()
        {
            pic.stage = Stage::Edit;
            d.permit = None;
            d.error = None;
            cx.notify();
        }
    }

    pub(super) fn render_picture(
        &self,
        d: &Dialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let Some(pic) = &d.picture else {
            return (div().child("截图预览未就绪").into_any_element(), None);
        };
        let c = crate::theme::app_colors(theme.mode);
        let dest = format!("/{}", pic.directory);
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .gap(tokens::gap_item())
            .text_size(tokens::body())
            .child(
                v_flex()
                    .w_full()
                    .gap(tokens::gap_micro())
                    .child(ui::field_label(
                        theme,
                        if pic.searching {
                            "搜索期间仍上传到实际目录"
                        } else {
                            "保存位置"
                        },
                    ))
                    .child(
                        div()
                            .w_full()
                            .font_family(theme.mono_font_family.clone())
                            .when(pic.searching, |el| el.text_color(c.warning))
                            .debug_selector(|| "shot-destination".into())
                            .child(dest),
                    ),
            );
        let cancel = ui::btn_secondary(cx, "shot-cancel", "取消")
            .disabled(self.uploading)
            .on_click(cx.listener(|v, _, w, cx| v.close_share(w, cx)));
        let back = ui::btn_ghost_sm(cx, "shot-edit", "返回")
            .disabled(d.busy)
            .on_click(cx.listener(|v, _, _, cx| v.edit_picture(cx)));
        match &pic.stage {
            Stage::ConfirmRisk(key) => {
                let accepted = key.clone();
                let busy = d.busy || self.uploading;
                let address = div()
                    .w_full()
                    .whitespace_normal()
                    .p(tokens::pad_ctrl())
                    .bg(c.surface_inset)
                    .rounded(tokens::radius())
                    .font_family(theme.mono_font_family.clone())
                    .text_size(tokens::label())
                    .map(|el| {
                        let value = format!("{}/{}", d.target.bucket.name, key);
                        #[cfg(test)]
                        let el = crate::workspace::test_ui::observe(el, &value);
                        el.child(value)
                    });
                let approve = ui::btn_secondary(
                    cx,
                    "shot-approve",
                    if busy {
                        "上传中…"
                    } else {
                        "使用此新名称上传"
                    },
                )
                .loading(busy)
                .disabled(busy)
                .on_click(
                    cx.listener(move |v, _, w, cx| v.submit_screenshot(accepted.clone(), w, cx)),
                );
                let cancel = ui::btn_primary(cx, "shot-risk-cancel", "取消")
                    .disabled(self.uploading)
                    .on_click(cx.listener(|v, _, w, cx| v.close_share(w, cx)));
                let footer = ui::modal_footer(theme)
                    .flex_shrink_0()
                    .flex_wrap()
                    .justify_between()
                    .gap(tokens::gap_item())
                    .child(back)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(tokens::gap_item())
                            .child(approve)
                            .child(cancel),
                    )
                    .into_any_element();
                return (
                    body.child(ui::field_label(theme, "需确认新的上传地址"))
                        .child(address)
                        .child(
                            div()
                                .w_full()
                                .text_color(c.warning)
                                .text_size(tokens::label())
                                .child("此桶不能保证拒绝同名写入。随机新名称能降低冲突概率，仍可能改变同名地址的当前内容。"),
                        )
                        .into_any_element(),
                    Some(footer),
                );
            }
            Stage::Share => {
                let (modes_body, modes_footer) = self.render_modes(d, theme, cx);
                return (
                    body.child(
                        h_flex()
                            .w_full()
                            .items_center()
                            .gap(tokens::gap_item())
                            .child(back)
                            .child(ui::field_hint(
                                theme,
                                "签名链接到期后，文档中的图片将无法通过该链接访问。",
                            )),
                    )
                    .child(modes_body)
                    .into_any_element(),
                    modes_footer,
                );
            }
            Stage::Edit => {}
        }
        let retry = matches!(pic.source, Source::Retry { .. });
        let reread = ui::btn_ghost_sm(cx, "shot-reread", "重新读取")
            .disabled(d.busy)
            .on_click(cx.listener(|v, _, _, cx| v.read_screenshot(cx)));
        match &pic.source {
            Source::Reading => {
                let footer = ui::modal_footer(theme)
                    .flex_shrink_0()
                    .justify_between()
                    .child(reread)
                    .child(cancel)
                    .into_any_element();
                return (body.into_any_element(), Some(footer));
            }
            Source::Preview {
                bytes,
                width,
                height,
                thumbnail,
                ..
            } => {
                let preview = div()
                    .w(tokens::layout(164.))
                    .h(tokens::layout(88.))
                    .bg(c.surface_inset)
                    .rounded(tokens::radius())
                    .overflow_hidden()
                    .child(
                        img(thumbnail.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    );
                let dimensions = v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(tokens::gap_micro())
                    .child({
                        let value = format!("{width} × {height} 像素");
                        let el = div();
                        #[cfg(test)]
                        let el = crate::workspace::test_ui::observe(el, &value);
                        el.child(value)
                    })
                    .child(ui::field_hint(
                        theme,
                        format!("PNG · {}", format_size(bytes.len() as u64)),
                    ));
                let notice = "确认后将暂存一份本机私有图片，用于暂停和退出后恢复，不保存到相册。上传完成或放弃后清理。可重试失败会保留至清除记录或正常退出。";
                body = body
                    .child(
                        h_flex()
                            .items_center()
                            .w_full()
                            .gap(tokens::gap_item())
                            .child(preview)
                            .child(dimensions)
                            .child(reread),
                    )
                    .child(ui::field_hint(theme, notice));
            }
            Source::Retry { original, .. } => {
                body = body.child(ui::field_hint(
                    theme,
                    format!("原对象键为 {original}。请确认新的名称，继续上传已保存的截图副本。"),
                ));
            }
        }
        let stem_err = checked_stem(&pic.name.read(cx).value()).err();
        body = body.child(
            v_flex()
                .w_full()
                .gap(tokens::gap_compact())
                .child(ui::field_label(theme, "文件名"))
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(tokens::gap_item())
                        .child(div().min_w_0().flex_1().child(ui::invalid_input_frame(
                            theme,
                            stem_err.is_some(),
                            gpui::Styled::h(
                                Input::new(&pic.name).small().disabled(d.busy),
                                px(28.),
                            ),
                        )))
                        .child(
                            div()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(c.muted_foreground)
                                .child(".png"),
                        ),
                )
                .when_some(stem_err, |field, err| {
                    field.child(ui::field_error(theme, err))
                }),
        );
        let busy = d.busy || self.uploading;
        let mut buttons = ui::modal_footer(theme)
            .flex_shrink_0()
            .flex_wrap()
            .justify_end()
            .gap(tokens::gap_item())
            .child(cancel);
        if !retry {
            buttons = buttons.child(
                ui::btn_secondary(cx, "shot-copy", "上传并复制 Markdown")
                    .disabled(busy)
                    .on_click(cx.listener(|v, _, w, cx| v.screenshot_markdown(w, cx))),
            );
        }
        let footer = buttons
            .child(
                ui::btn_primary(
                    cx,
                    "shot-upload",
                    if self.uploading {
                        "上传中…"
                    } else if d.busy {
                        "核对中…"
                    } else if retry {
                        "继续上传"
                    } else {
                        "上传"
                    },
                )
                .loading(busy)
                .disabled(busy)
                .on_click(cx.listener(|v, _, w, cx| {
                    if let Some(d) = v.sharing.dialog.as_mut() {
                        d.permit = None
                    }
                    v.prepare_screenshot(w, cx)
                })),
            )
            .into_any_element();
        (body.into_any_element(), Some(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stem_and_output_limits() {
        for bad in ["", ".", "  ", "..", "a/b", "x\\y", "a\n", "\u{0}"] {
            assert!(checked_stem(bad).is_err())
        }
        assert_eq!(checked_stem(" 图片 [1] ").unwrap(), "图片 [1]");
        assert_eq!(output_cap(0), u64::MAX);
        assert_eq!(output_cap(3), 3 * 1024 * 1024);
    }

    fn target(kind: ProviderKind) -> Bucket {
        Bucket {
            name: "bucket".into(),
            kind,
            region: Some("r".into()),
        }
    }

    fn page(key: &str, marker: Option<&str>) -> object_storage_domain::ObjectPage {
        object_storage_domain::ObjectPage {
            entries: vec![ListingEntry::Object(CloudObject {
                key: key.into(),
                size: 0,
                mime_type: None,
                etag: None,
                put_time_millis: 0,
            })],
            next_marker: marker.map(str::to_owned),
        }
    }

    #[test]
    fn protected_target_checks_every_page_before_numbering() {
        let bucket = target(ProviderKind::Qiniu);
        let key = candidate(&bucket, "dir/", "shot", |q| {
            assert_eq!(q.prefix.as_deref(), Some("dir/shot"));
            assert_eq!(q.region.as_deref(), Some("r"));
            match q.marker.as_deref() {
                None => Ok(page("dir/shot.png", Some("more"))),
                Some("more") => Ok(page("dir/shot (1).png", None)),
                _ => panic!("unexpected page"),
            }
        })
        .unwrap();
        assert_eq!(key, "dir/shot (2).png");
        assert!(candidate(&bucket, "dir/", "shot", |_| Err("denied".into())).is_err());
        assert!(candidate(&bucket, "dir/../", "shot", |_| panic!("illegal key")).is_err());
    }

    #[test]
    fn weak_protection_never_reuses_an_unverified_or_occupied_name() {
        for provider in [ProviderKind::Aliyun, ProviderKind::Tencent] {
            let bucket = target(provider);
            let mut seen = String::new();
            let key = candidate(&bucket, "dir/", "shot", |q| {
                seen = q.prefix.unwrap();
                Ok(object_storage_domain::ObjectPage {
                    entries: vec![],
                    next_marker: None,
                })
            })
            .unwrap();
            assert_eq!(key, seen);
            assert!(key.starts_with("dir/shot-") && key.ends_with(".png"));
            assert!(
                candidate(&bucket, "dir/", "shot", |q| Ok(page(
                    q.prefix.as_deref().unwrap(),
                    None
                )))
                .is_err()
            );
        }
    }

    #[gpui::test]
    fn risk_dialog_keeps_original_target_and_cancels_without_enqueuing(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::workspace::test_ui as h;
        cx.update(|cx| {
            cx.set_reduce_motion(true);
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let workspace = cx.new(|cx| WorkspaceView::for_test(services, cx));
        let (_, cx) =
            cx.add_window_view(|w, cx| gpui_component::Root::new(workspace.clone(), w, cx));
        cx.simulate_resize(gpui::size(px(720.), px(520.)));
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.settings.ui_font_scale = 1.4;
                crate::theme::apply_settings(&v.settings, Some(w), cx);
                let account = Account {
                    id: "sample".into(),
                    name: "样例".into(),
                    created_at_millis: 1,
                    access_key: "mock".into(),
                    provider: ProviderKind::Tencent,
                };
                let bucket = target(account.provider);
                v.accounts = vec![account.clone()];
                v.selected_account_id = Some(account.id.clone());
                v.buckets = vec![bucket.clone()];
                v.selected_bucket = Some(bucket.name.clone());
                v.current_prefix = Some("real/".into());
                v.open_share(
                    Target {
                        account,
                        bucket,
                        keys: vec![],
                    },
                    ShareAction::Picture,
                    false,
                    w,
                    cx,
                );
                let name = cx.new(|cx| InputState::new(w, cx).default_value("截图"));
                let d = v.sharing.dialog.as_mut().unwrap();
                d.picture = Some(Picture {
                    directory: "real/".into(),
                    name,
                    searching: true,
                    source: Source::Preview {
                        count: 42,
                        bytes: Arc::new(crate::app_icon_png(false).to_vec()),
                        width: 1600,
                        height: 800,
                        thumbnail: Arc::new(gpui::Image::from_bytes(
                            gpui::ImageFormat::Png,
                            crate::app_icon_png(false).to_vec(),
                        )),
                    },
                    stage: Stage::Edit,
                });
            });
            workspace.update(cx, |v, cx| {
                v.sharing.dialog.as_mut().unwrap().error = Some("正在核对截图。".repeat(50));
                cx.notify();
            });
        });
        h::draw(cx);
        assert!(h::has("1600 × 800 像素"));
        h::sharing_scroll(
            cx,
            "shot-destination",
            &["shot-cancel", "shot-copy", "shot-upload"],
        );
        let before = workspace.read_with(cx, |v, _| v.sharing.board.snapshot());
        for id in ["shot-upload", "shot-copy"] {
            cx.update(|_, cx| {
                workspace.update(cx, |v, cx| {
                    v.sharing.dialog.as_mut().unwrap().busy = true;
                    cx.notify();
                })
            });
            h::draw(cx);
            assert_eq!(h::control(cx, id).disabled(), Some(true));
            h::press(cx, id);
            workspace.read_with(cx, |v, _| assert!(v.engine.snapshot().is_empty()));
        }
        cx.update(|w, cx| {
            workspace.update(cx, |v, _| {
                let d = v.sharing.dialog.as_mut().unwrap();
                d.error = None;
                d.busy = false;
            });
            _ = w.draw(cx);
            workspace.update(cx, |v, cx| {
                let d = v.sharing.dialog.as_ref().unwrap();
                assert!(v.picture_is_current(d));
                v.current_prefix = Some("changed/".into());
                assert!(!v.picture_is_current(d));
                v.current_prefix = Some("real/".into());
                v.sharing
                    .dialog
                    .as_mut()
                    .unwrap()
                    .picture
                    .as_mut()
                    .unwrap()
                    .stage = Stage::ConfirmRisk("real/shot-name.png".into());
                v.submit_screenshot("real/other.png".into(), w, cx);
                assert!(v.sharing.dialog.as_ref().unwrap().error.is_some());
                assert!(v.engine.snapshot().is_empty());
            });
            _ = w.draw(cx);
        });
        let key = format!("real/{}shot-name.png", "测试路径/".repeat(45));
        let (address, mono) = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let d = v.sharing.dialog.as_mut().unwrap();
                d.picture.as_mut().unwrap().stage = Stage::ConfirmRisk(key.clone());
                d.error = Some("请再次核对完整地址。".repeat(28));
                d.busy = true;
                cx.notify();
                (
                    format!("{}/{}", d.target.bucket.name, key),
                    cx.theme().mono_font_family.clone(),
                )
            })
        });
        h::draw(cx);
        h::sharing_scroll(
            cx,
            "shot-destination",
            &["shot-edit", "shot-approve", "shot-risk-cancel"],
        );
        assert!(
            h::labels()
                .iter()
                .any(|l| l.text == address && l.font.as_ref() == Some(&mono))
        );
        h::assert_loading(cx);
        assert_eq!(h::control(cx, "shot-approve").disabled(), Some(true));
        assert_eq!(h::control(cx, "shot-approve").label(), Some("上传中…"));
        h::press(cx, "shot-approve");
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                assert!(v.engine.snapshot().is_empty());
                let d = v.sharing.dialog.as_mut().unwrap();
                assert_eq!(d.target.account.id, "sample");
                let pic = d.picture.as_ref().unwrap();
                assert_eq!(pic.directory, "real/");
                assert_eq!(pic.name.read(cx).value().as_ref(), "截图");
                assert!(matches!(pic.source, Source::Preview { count: 42, .. }));
                d.busy = false;
                cx.notify();
            })
        });
        h::draw(cx);
        assert_ne!(h::control(cx, "shot-risk-cancel").disabled(), Some(true));
        cx.dispatch_action(crate::actions::DismissSharing);
        cx.run_until_parked();
        workspace.read_with(cx, |v, _| {
            assert_eq!(v.sharing.board.snapshot(), before);
            assert_eq!(v.current_prefix.as_deref(), Some("real/"));
            assert!(!v.sharing.open());
            assert!(v.engine.snapshot().is_empty());
        });
    }
}
