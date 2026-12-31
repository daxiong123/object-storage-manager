use super::*;

fn validate_choice(
    mode: &ShareMode,
    domains: &[DomainInfo],
    confirmed: bool,
) -> Result<(), String> {
    match mode {
        ShareMode::Manual(host)
            if domains
                .iter()
                .any(|d| d.host.eq_ignore_ascii_case(host) && !d.public) =>
        {
            return Err("此域名的回源路径或公开权限受限，不能改为手填".into());
        }
        ShareMode::Public(h) if !domains.iter().any(|d| d.host == *h && d.public) => {
            return Err("该公开域名已失效，请重新核验".into());
        }
        ShareMode::QiniuPrivate(h) if !domains.iter().any(|d| d.host == *h && d.private) => {
            return Err("该私有域名已失效，请重新核验".into());
        }
        _ => {}
    }
    if !signed(mode) && !confirmed {
        return Err("请先确认该域名和路径允许匿名访问".into());
    }
    Ok(())
}

fn join_links(
    keys: &[String],
    results: &[Result<String, String>],
    partial: bool,
    as_markdown: bool,
) -> Result<String, String> {
    if keys.len() != results.len() {
        return Err("生成数量与选择不一致，未复制".into());
    }
    let mut lines = Vec::new();
    for (key, res) in keys.iter().zip(results) {
        match res {
            Ok(url) if !url.is_empty() && !url.contains(['\r', '\n']) => {
                lines.push(if as_markdown {
                    markdown(key, url)
                } else {
                    url.clone()
                })
            }
            Err(_) if partial => continue,
            _ => return Err("部分链接生成失败，尚未复制".into()),
        }
    }
    if lines.is_empty() {
        return Err("没有可复制的链接".into());
    }
    Ok(lines.join("\n"))
}
fn earliest(
    provider: ProviderKind,
    mode: &ShareMode,
    links: &[Result<String, String>],
) -> Result<Option<i64>, String> {
    if !signed(mode) {
        return Ok(None);
    }
    let mut earliest = None;
    for link in links.iter().flatten() {
        let at = cloud::signature_expiry(provider, link)?;
        earliest = Some(earliest.map_or(at, |first: i64| first.min(at)));
    }
    Ok(earliest)
}
type LinkResults = Vec<Result<String, String>>;
struct BatchDelivery {
    generation: u64,
    partial: bool,
    total: usize,
    response: Result<(LinkResults, Option<i64>), String>,
}
enum Run {
    New,
    Failed,
    Successes,
}

impl WorkspaceView {
    pub(in crate::workspace) fn has_known_cdn(&self, account_id: &str, bucket: &str) -> bool {
        self.sharing
            .known
            .contains(&(account_id.to_owned(), bucket.to_owned()))
    }
    pub(super) fn confirm_mode(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_ref() else {
            return;
        };
        if d.busy || !self.current_target(d) {
            return self.share_notice(true, "目标已变化，请关闭后重新选择", cx);
        }
        let mut mode = match d.mode.clone() {
            Some(m) => m,
            None => return self.share_notice(true, "请选择分享域名与访问方式", cx),
        };
        if let ShareMode::Manual(host) = &mut mode {
            match cloud::manual_host(&d.manual.read(cx).value()) {
                Ok(h) => *host = h,
                Err(e) => return self.share_notice(true, e, cx),
            }
        }
        if let Err(e) = validate_choice(&mode, &d.domains, d.approved_public) {
            return self.share_notice(true, e, cx);
        }
        if let ShareMode::Manual(host) = &mode
            && self.sharing.restricted.contains(&(
                d.target.account.id.clone(),
                d.target.bucket.name.clone(),
                host.clone(),
            ))
        {
            return self.share_notice(true, "此域名已知受限，不能改为手填", cx);
        }
        let action = d.action;
        if action == ShareAction::Manage && d.discovery_failed {
            return self.share_notice(true, "请重新核对后保存", cx);
        }
        let target = d.target.clone();
        // 编辑单次链接绝不改变全局或桶设置。失败后的再次明确复制需取得新代次。
        let retry =
            d.error.is_some() && action != ShareAction::Picture && action != ShareAction::Manage;
        let permit = if retry {
            match self.new_permit() {
                Ok(p) => Some(p),
                Err(e) => return self.share_notice(true, e, cx),
            }
        } else {
            None
        };
        let d = self.sharing.dialog.as_mut().expect("选择框仍打开");
        if let Some(p) = permit {
            d.permit = Some(p)
        }
        d.mode = Some(mode.clone());
        if action == ShareAction::Other || d.discovery_failed {
            if action == ShareAction::Picture {
                return self.prepare_screenshot(w, cx);
            }
            return self.generate(w, cx);
        }
        d.busy = true;
        d.error = None;
        let services = self.services.clone();
        let generation = self.sharing.generation;
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    services.share_preference(&target.account, &target.bucket.name, Some(&mode))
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
                    Ok(pref) => {
                        d.preference = pref;
                        if !matches!(d.mode, Some(ShareMode::Storage)) {
                            v.sharing.known.insert((
                                d.target.account.id.clone(),
                                d.target.bucket.name.clone(),
                            ));
                        }
                        match action {
                            ShareAction::Manage => {
                                v.close_share(w, cx);
                                v.share_notice(false, "已保存此空间的分享方式", cx)
                            }
                            ShareAction::Picture => v.prepare_screenshot(w, cx),
                            _ => v.generate(w, cx),
                        }
                    }
                    Err(e) => v.share_notice(true, e, cx),
                }
            }) {
                eprintln!("[share] event=setting_not_delivered {e}")
            }
        })
        .detach()
    }
    pub(super) fn generate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.generate_links(Run::New, w, cx)
    }
    pub(super) fn retry_links(
        &mut self,
        only_successes: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let p = match self.new_permit() {
            Ok(p) => p,
            Err(e) => return self.share_notice(true, e, cx),
        };
        if let Some(d) = self.sharing.dialog.as_mut() {
            d.permit = Some(p)
        }
        self.generate_links(
            if only_successes {
                Run::Successes
            } else {
                Run::Failed
            },
            w,
            cx,
        )
    }
    fn generate_links(&mut self, run: Run, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_ref() else {
            return;
        };
        if !self.current_target(d) {
            return self.share_notice(true, "来源已变化，未复制", cx);
        }
        let Some(mode) = d.mode.clone() else {
            return self.share_notice(true, "请先选择分享方式", cx);
        };
        let secs = if signed(&mode) && d.action == ShareAction::Other {
            match ttl(&d.duration.read(cx).value(), d.unit) {
                Ok(s) => s,
                Err(e) => return self.share_notice(true, e, cx),
            }
        } else {
            self.settings.signed_url_ttl_secs
        };
        let new = matches!(run, Run::New);
        let partial = matches!(run, Run::Successes);
        let d = self.sharing.dialog.as_mut().expect("分享窗口");
        if !new
            && d.expires
                .is_some_and(|e| e <= chrono::Utc::now().timestamp())
        {
            d.results.clear();
            return self.share_notice(true, "已有链接已过期，请重新生成整批", cx);
        }
        let mut results = if new {
            vec![Err("尚未生成".into()); d.target.keys.len()]
        } else {
            std::mem::take(&mut d.results)
        };
        let indices = results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| (r.is_ok() == partial).then_some(i))
            .collect::<Vec<_>>();
        let keys = indices
            .iter()
            .map(|i| d.target.keys[*i].clone())
            .collect::<Vec<_>>();
        if keys.is_empty() {
            return self.share_notice(true, "没有可处理的对象", cx);
        }
        let t = d.target.clone();
        let preference = d.preference.clone();
        d.busy = true;
        d.error = None;
        let total = keys.len();
        d.progress = Some((0, total));
        let (updates, mut progress) = tokio::sync::watch::channel(0usize);
        let generation = self.sharing.generation;
        d.progress_task = Some(cx.spawn(async move |this, cx| {
            while progress.changed().await.is_ok() {
                let done = *progress.borrow_and_update();
                if this
                    .update(cx, |v, cx| {
                        if generation == v.sharing.generation
                            && let Some(d) = v.sharing.dialog.as_mut()
                            && d.busy
                        {
                            d.progress = Some((done, total));
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        let services = self.services.clone();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let response = cx
                .background_executor()
                .spawn(async move {
                    let links =
                        services.share_links(&t.account, &t.bucket, &keys, &mode, secs, |n| {
                            updates.send(n).is_ok()
                        })?;
                    if links.len() != indices.len() {
                        return Err("分享响应数量不一致".to_string());
                    }
                    if preference != services.share_preference(&t.account, &t.bucket.name, None)? {
                        return Err("空间的分享设置已改变，请重新生成".to_string());
                    }
                    for (i, link) in indices.into_iter().zip(links) {
                        // 仅复制成功项时也复核原地址，不能因重签偷偷延长有效期。
                        if !partial || link.is_err() {
                            results[i] = link
                        }
                    }
                    let deadline = earliest(t.account.provider, &mode, &results)?;
                    Ok((results, deadline))
                })
                .await;
            if let Err(e) = this.update_in(cx, |v, w, cx| {
                v.deliver_links(
                    BatchDelivery {
                        generation,
                        partial,
                        total,
                        response,
                    },
                    chrono::Utc::now().timestamp(),
                    w,
                    cx,
                );
            }) {
                eprintln!("[share] event=result_not_delivered {e}")
            }
        })
        .detach()
    }
    pub(super) fn auto_markdown(
        &mut self,
        uploaded: &UploadedObject,
        p: Permit,
        mode: ShareMode,
        expected: Option<ShareMode>,
        cx: &mut Context<Self>,
    ) {
        if p.order != self.sharing.order {
            return;
        }
        let Some(target) = self.upload_target_ref(uploaded) else {
            return self.share_feedback(true, "截图已上传，账号身份已变化，未复制", cx);
        };
        let services = self.services.clone();
        let ttl = self.settings.signed_url_ttl_secs;
        let secure = signed(&mode);
        let task_id = uploaded.task_id;
        cx.spawn(async move |this, cx| {
            let generated = cx
                .background_executor()
                .spawn(async move {
                    if services.share_preference(&target.account, &target.bucket.name, None)?
                        != expected
                    {
                        return Err("分享方式已变化".to_string());
                    }
                    let links = services.share_links(
                        &target.account,
                        &target.bucket,
                        &target.keys,
                        &mode,
                        ttl,
                        |_| true,
                    )?;
                    if services.share_preference(&target.account, &target.bucket.name, None)?
                        != expected
                    {
                        return Err("分享方式已变化".to_string());
                    }
                    let output = join_links(&target.keys, &links, false, true)?;
                    Ok((output, earliest(target.account.provider, &mode, &links)?))
                })
                .await;
            if let Err(e) = this.update(cx, |v, cx| {
                v.deliver_markdown(
                    task_id,
                    p,
                    secure,
                    generated,
                    chrono::Utc::now().timestamp(),
                    cx,
                );
            }) {
                eprintln!("[share] event=auto_copy_not_delivered {e}")
            }
        })
        .detach()
    }
    fn deliver_links(
        &mut self,
        delivery: BatchDelivery,
        now: i64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let BatchDelivery {
            generation,
            partial,
            total,
            response,
        } = delivery;
        if self.sharing.generation != generation {
            return;
        }
        let Some(d) = self.sharing.dialog.as_ref() else {
            return;
        };
        if !self.current_target(d) {
            return self.share_notice(true, "选择或账号已变化，未复制", cx);
        }
        let (links, deadline) = match response {
            Ok(data) => data,
            Err(e) => return self.share_notice(true, e, cx),
        };
        let count = links.iter().filter(|l| l.is_ok()).count();
        let d = self.sharing.dialog.as_mut().expect("同一份分享表单");
        d.busy = false;
        d.progress_task = None;
        d.progress = None;
        if deadline.is_some_and(|t| t <= now) {
            d.results.clear();
            return self.share_notice(true, "签名已经过期，未写入剪贴板。请延长有效期并重试", cx);
        }
        if partial && count != total {
            d.results = links;
            d.expires = deadline;
            return self.share_notice(true, "可复制的数量已变化，请重新核对后确认", cx);
        }
        let text = match join_links(
            &d.target.keys,
            &links,
            partial,
            d.action == ShareAction::Markdown,
        ) {
            Ok(text) => text,
            Err(err) => {
                d.results = links;
                d.expires = deadline;
                return self.share_notice(true, err, cx);
            }
        };
        let Some(p) = d.permit else {
            return self.share_notice(true, "复制授权已结束，请重试", cx);
        };
        let kind = if d.action == ShareAction::Markdown {
            "Markdown"
        } else if deadline.is_some() {
            "签名链接"
        } else {
            "公开链接"
        };
        match self.write_result(p, &text, deadline.is_some(), cx) {
            Ok(()) => {
                self.close_share(w, cx);
                let suffix = deadline
                    .map(|at| {
                        let time = chrono::DateTime::from_timestamp(at, 0)
                            .expect("已校验的签名时间")
                            .with_timezone(&chrono::Local);
                        format!("，最早到期 {}", time.format("%Y-%m-%d %H:%M:%S %:z"))
                    })
                    .unwrap_or_default();
                let note = if kind == "Markdown" && deadline.is_some() {
                    "，文档中的链接到期后会失效"
                } else {
                    ""
                };
                self.share_notice(false, format!("已复制 {count} 项{kind}{suffix}{note}"), cx);
                eprintln!(
                    "[share] event=copied count={count} signed={}",
                    deadline.is_some()
                );
            }
            Err(e) => self.share_notice(true, e, cx),
        }
    }
    fn deliver_markdown(
        &mut self,
        task_id: TransferId,
        p: Permit,
        secure: bool,
        generated: Result<(String, Option<i64>), String>,
        now: i64,
        cx: &mut Context<Self>,
    ) {
        if p.order != self.sharing.order {
            return;
        }
        if let Some(reason) = self.upload_row_change(task_id) {
            return self.share_feedback(true, format!("截图已上传，Markdown 未复制。{reason}"), cx);
        }
        let result = generated.and_then(|(output, at)| {
            if at.is_some_and(|end| end <= now) {
                return Err("链接已过期".into());
            }
            self.write_result(p, &output, secure, cx)
        });
        match result {
            Ok(()) => self.share_feedback(
                false,
                if secure {
                    "截图已上传，已复制限时 Markdown，文档中的链接到期后将失效"
                } else {
                    "截图已上传，已复制公开 Markdown"
                },
                cx,
            ),
            Err(reason) => self.share_feedback(
                true,
                format!("截图已上传，Markdown 未复制。{reason}。可在成功行重试复制"),
                cx,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::workspace::test_ui as fixture;

    fn local_target(
        v: &mut WorkspaceView,
        server: &fixture::Loopback,
        provider: ProviderKind,
        keys: &[&str],
        cx: &mut Context<WorkspaceView>,
    ) -> Target {
        let (services, account) = AppServices::loopback_fixture(server.address, provider);
        let bucket = Bucket {
            name: "assets".into(),
            region: Some("oss-cn-hangzhou".into()),
            kind: provider,
        };
        v.services = Arc::new(services);
        v.accounts = vec![account.clone()];
        v.buckets = vec![bucket.clone()];
        v.selected_account_id = Some(account.id.clone());
        v.selected_bucket = Some(bucket.name.clone());
        v.entries = keys.iter().map(|k| entry(k)).collect();
        v.clear_object_selection();
        for key in keys {
            v.toggle_object_key_selection(key, cx);
        }
        v.settings.clipboard_clear_secs = 0;
        Target {
            account,
            bucket,
            keys: keys.iter().map(|k| k.to_string()).collect(),
        }
    }

    fn verify_saved_domain(cx: &mut gpui::TestAppContext, provider: ProviderKind) {
        use serde_json::json;
        const A: &str = "a.example.org";
        const B: &str = "b.example.org";
        let private = provider == ProviderKind::Qiniu;
        let mode = if private {
            ShareMode::QiniuPrivate(B.into())
        } else {
            ShareMode::Public(B.into())
        };
        let server = fixture::Loopback::new();
        let (workspace, cx) = fixture::setup(cx, 1.);
        let target = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                let t = local_target(v, &server, provider, &["dir/a b.png"], cx);
                v.services
                    .share_preference(&t.account, &t.bucket.name, Some(&mode))
                    .unwrap();
                v.settings.signed_url_ttl_secs = 321;
                v.sharing.board.replace("原文");
                t
            })
        });
        for (round, hosts) in [vec![A, B], vec![B, A], vec![A], vec![A, B]]
            .into_iter()
            .enumerate()
        {
            if private && round == 3 {
                break;
            }
            if private {
                server.reply(200, json!(hosts));
                if round != 2 {
                    server.reply(200,json!({"name":B,"type":"normal","protocol":"https","operatingState":"success",
                        "source":{"sourceType":"qiniuBucket","sourceQiniuBucket":"assets"},
                        "cache":{"ignoreParam":false},"bsauth":{"isQiniuPrivate":true,"enable":true}}));
                }
            } else {
                let rows=hosts.iter().map(|host|json!({"DomainName":host,"SslProtocol":"on","DomainStatus":"online",
                    "Sources":{"Source":[{"Type":"oss","Content":"assets.oss-cn-hangzhou.aliyuncs.com"}]}})).collect::<Vec<_>>();
                server.reply(
                    200,
                    json!({"TotalCount":rows.len(),"Domains":{"PageData":rows}}),
                );
                if round == 3 {
                    server.reply(
                        403,
                        json!({"Code":"Forbidden","Message":"Denied","RequestId":"local"}),
                    );
                } else if round != 2 {
                    server.reply(200, json!({"DomainConfigs":{"DomainConfig":[]}}));
                }
            }
            let start = chrono::Utc::now().timestamp();
            let before = cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let before = v.sharing.board.snapshot();
                    v.share_selected(ShareAction::Copy, w, cx);
                    before
                })
            });
            fixture::draw(cx);
            let end = chrono::Utc::now().timestamp();
            let calls = server.take_requests();
            cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    let after = v.sharing.board.snapshot();
                    let message = v
                        .download_message
                        .as_ref()
                        .map(|m| m.text.as_str())
                        .unwrap_or_default();
                    assert_eq!(
                        calls.len(),
                        if round == 2 { 1 } else { 2 },
                        "{round} {calls:?} {message}"
                    );
                    if private {
                        assert!(calls[0].starts_with("GET /v2/domains?tbl=assets "));
                        if round != 2 {
                            assert!(calls[1].starts_with("GET /domain/b.example.org "));
                        }
                    } else {
                        assert!(calls[0].contains("DescribeUserDomains"));
                        assert!(
                            calls
                                .iter()
                                .all(|r| r.contains("DomainName=b.example.org") && !r.contains(A))
                        );
                        if round != 2 {
                            assert!(calls[1].contains("DescribeCdnDomainConfigs"));
                        }
                    }
                    assert_eq!(
                        v.services
                            .share_preference(&target.account, &target.bucket.name, None)
                            .unwrap()
                            .as_ref(),
                        Some(&mode)
                    );
                    if round < 2 {
                        assert_eq!(after.2, before.2 + 1, "{message}");
                        assert_eq!(after.0, before.0 + 1);
                        assert!(!v.sharing.open());
                        if private {
                            let url = reqwest::Url::parse(&after.1).unwrap();
                            assert_eq!(url.scheme(), "https");
                            assert_eq!(url.host_str(), Some(B));
                            assert_eq!(url.path(), "/dir/a%20b.png");
                            let params = url.query_pairs().collect::<HashMap<_, _>>();
                            assert!(!params["token"].is_empty());
                            let expiry = params["e"].parse::<i64>().unwrap();
                            assert!((start + 321..=end + 321).contains(&expiry));
                            assert_eq!(
                                cloud::signature_expiry(provider, &after.1).unwrap(),
                                expiry
                            );
                        } else {
                            assert_eq!(after.1, "https://b.example.org/dir/a%20b.png");
                        }
                    } else {
                        assert_eq!(before, after);
                        assert!(v.download_message.as_ref().unwrap().is_error);
                        assert!(
                            message.contains(if round == 2 { "解绑" } else { "权限" }),
                            "{message}"
                        );
                        assert!(v.sharing.dialog.as_ref().unwrap().error.is_some());
                        v.close_share(w, cx);
                    }
                })
            });
        }
    }

    #[gpui::test]
    fn saved_cdn_domain_is_reverified_by_copy_and_never_replaced_silently(
        cx: &mut gpui::TestAppContext,
    ) {
        verify_saved_domain(cx, ProviderKind::Aliyun)
    }

    #[gpui::test]
    fn saved_qiniu_private_domain_signs_after_reorder_and_rejects_unbound_host(
        cx: &mut gpui::TestAppContext,
    ) {
        verify_saved_domain(cx, ProviderKind::Qiniu)
    }
    #[gpui::test]
    fn manual_copy_delivery_rejects_stale_result_and_preserves_partial_order(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx) = fixture::setup(cx, 1.);
        let server = fixture::Loopback::new();
        let board = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let t = local_target(
                    v,
                    &server,
                    ProviderKind::Aliyun,
                    &["a.png", "dir/../blocked.png", "z.png"],
                    cx,
                );
                let mode = ShareMode::Manual("cdn.example.org".into());
                v.services
                    .share_preference(&t.account, &t.bucket.name, Some(&mode))
                    .unwrap();
                v.settings.clipboard_clear_secs = 3;
                v.sharing.board.replace("之前");
                v.share_selected(ShareAction::Copy, w, cx);
                v.sharing.board.clone()
            })
        });
        fixture::draw(cx);
        assert_eq!(board.snapshot(), (1, "之前".into(), 0));
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let d = v.sharing.dialog.as_ref().unwrap();
                assert!(d.error.as_ref().unwrap().contains("部分链接生成失败"));
                assert_eq!(
                    d.results.iter().map(Result::is_ok).collect::<Vec<_>>(),
                    [true, false, true]
                );
                v.retry_links(true, w, cx);
            })
        });
        fixture::draw(cx);
        assert_eq!(
            board.snapshot(),
            (
                2,
                "https://cdn.example.org/a.png\nhttps://cdn.example.org/z.png".into(),
                1
            )
        );
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        assert_eq!(board.cleanups(), 0);
        assert!(server.take_requests().is_empty());

        for condition in [
            "正常",
            "后来复制",
            "切换目录",
            "切换选择",
            "关闭再开",
            "截止",
            "同文",
            "失败",
        ] {
            let (board, before) = cx.update(|w, cx| {
                workspace.update(cx, |v, cx| {
                    if v.sharing.open() {
                        v.close_share(w, cx);
                    }
                    let t = local_target(v, &server, ProviderKind::Aliyun, &["a.png"], cx);
                    v.settings.clipboard_clear_secs = 3;
                    v.sharing.board = Default::default();
                    let board = v.sharing.board.clone();
                    board.replace("之前");
                    v.download_message = None;
                    v.open_share(t.clone(), ShareAction::Uploaded, true, w, cx);
                    let permit = v.new_permit().unwrap();
                    let d = v.sharing.dialog.as_mut().unwrap();
                    d.permit = Some(permit);
                    d.action = ShareAction::Copy;
                    d.busy = true;
                    let delivery = BatchDelivery {
                        generation: v.sharing.generation,
                        partial: false,
                        total: 1,
                        response: Ok((vec![Ok("signed".into())], Some(100))),
                    };
                    match condition {
                        "切换目录" => v.browse_generation += 1,
                        "切换选择" => v.clear_object_selection(),
                        "关闭再开" => {
                            v.close_share(w, cx);
                            v.open_share(t, ShareAction::Uploaded, true, w, cx);
                        }
                        "同文" => board.replace("之前"),
                        "失败" => board.fail_writes(),
                        _ => (),
                    }
                    let before = board.snapshot();
                    v.deliver_links(delivery, if condition == "截止" { 100 } else { 99 }, w, cx);
                    match condition {
                        "正常" | "后来复制" => {
                            assert_eq!(board.snapshot(), (2, "signed".into(), 1));
                            let msg = v.download_message.as_ref().unwrap();
                            assert!(!msg.is_error && msg.text.contains("最早到期"));
                            if condition == "后来复制" {
                                board.replace("signed");
                            }
                        }
                        "关闭再开" => {
                            assert!(v.sharing.dialog.as_ref().unwrap().error.is_none());
                            assert!(v.download_message.is_none());
                        }
                        _ => {
                            let msg = v.download_message.as_ref().unwrap();
                            let cause = match condition {
                                "截止" => "过期",
                                "失败" => "写入失败",
                                "同文" => "剪贴板已变化",
                                _ => "选择或账号已变化",
                            };
                            assert!(
                                msg.is_error && msg.text.contains(cause),
                                "{condition} {}",
                                msg.text
                            );
                        }
                    }
                    (board, before)
                })
            });
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(4));
            cx.run_until_parked();
            match condition {
                "正常" => assert_eq!(board.snapshot(), (3, String::new(), 1)),
                "后来复制" => assert_eq!(board.snapshot(), (3, "signed".into(), 1)),
                _ => assert_eq!(before, board.snapshot(), "{condition}"),
            }
            assert_eq!(
                board.cleanups(),
                usize::from(matches!(condition, "正常" | "后来复制"))
            );
        }
    }

    #[gpui::test]
    fn screenshot_markdown_delivery_uses_final_key_and_drops_replaced_permits(
        cx: &mut gpui::TestAppContext,
    ) {
        let (workspace, cx) = fixture::setup(cx, 1.);
        let server = fixture::Loopback::new();
        let key = "dir/截图 test (1).png";
        for condition in [
            "正常",
            "换板",
            "公开",
            "后续取消",
            "同文",
            "覆盖",
            "账号",
            "截止",
            "失败",
        ] {
            let (board, before) = cx.update(|_, cx| {
                workspace.update(cx, |v, cx| {
                    let t = local_target(v, &server, ProviderKind::Aliyun, &[key], cx);
                    v.settings.clipboard_clear_secs = 3;
                    v.sharing.board = Default::default();
                    v.sharing.uploaded_changes.clear();
                    v.download_message = None;
                    let board = v.sharing.board.clone();
                    board.replace("之前");
                    let p = v.new_permit().unwrap();
                    let upload = UploadedObject {
                        task_id: TransferId(9),
                        account: UploadAccount::from(&t.account),
                        bucket: t.bucket.name,
                        region: t.bucket.region,
                        key: key.into(),
                        single: true,
                    };
                    if condition == "账号" {
                        v.accounts[0].access_key = "different".into();
                    }
                    if condition == "失败" {
                        board.fail_writes();
                    }
                    if condition == "截止" {
                        v.deliver_markdown(
                            upload.task_id,
                            p,
                            true,
                            Ok((markdown(key, "https://cdn.example.org/a"), Some(100))),
                            100,
                            cx,
                        );
                    } else {
                        let mode = if condition == "公开" {
                            ShareMode::Manual("cdn.example.org".into())
                        } else {
                            ShareMode::Storage
                        };
                        v.auto_markdown(&upload, p, mode, None, cx);
                    }
                    match condition {
                        "后续取消" => {
                            v.new_permit().unwrap();
                            v.cancel_pending_copy();
                        }
                        "同文" => board.replace("之前"),
                        "覆盖" => v.record_upload_settlements(&[
                            upload.clone(),
                            UploadedObject {
                                task_id: TransferId(10),
                                ..upload
                            },
                        ]),
                        _ => (),
                    }
                    let before = board.snapshot();
                    assert_eq!(before.2, 0);
                    (board, before)
                })
            });
            fixture::draw(cx);
            let after = board.snapshot();
            let signed = matches!(condition, "正常" | "换板");
            cx.update(|_, cx| {
                workspace.update(cx, |v, _| {
                    let msg = v.download_message.as_ref();
                    if signed || condition == "公开" {
                        let msg = msg.unwrap();
                        assert!(!msg.is_error, "{}", msg.text);
                        assert_eq!((after.0, after.2), (2, 1));
                        let raw = after
                            .1
                            .strip_prefix("![截图 test (1)](<")
                            .unwrap()
                            .strip_suffix(">)")
                            .unwrap();
                        let url = reqwest::Url::parse(raw).unwrap();
                        let base = if signed { "/assets" } else { "" };
                        assert_eq!(
                            url.path(),
                            format!("{base}/dir/%E6%88%AA%E5%9B%BE%20test%20%281%29.png")
                        );
                        if signed {
                            assert!(msg.text.contains("到期后将失效"));
                            assert!(
                                cloud::signature_expiry(ProviderKind::Aliyun, raw).unwrap()
                                    > chrono::Utc::now().timestamp()
                            );
                        } else {
                            assert!(msg.text.contains("公开 Markdown"));
                            assert_eq!(url.host_str(), Some("cdn.example.org"));
                            assert!(url.query().is_none());
                        }
                    } else {
                        assert_eq!(after, before, "{condition}");
                        if condition == "后续取消" {
                            assert!(msg.is_none());
                        } else {
                            let msg = msg.unwrap();
                            let cause = match condition {
                                "截止" => "过期",
                                "账号" => "账号身份",
                                "失败" => "写入失败",
                                "覆盖" => "新的写入",
                                _ => "剪贴板已变化",
                            };
                            assert!(
                                msg.is_error && msg.text.contains(cause),
                                "{condition} {}",
                                msg.text
                            );
                        }
                    }
                })
            });
            if condition == "换板" {
                board.replace("用户新内容");
            }
            cx.executor().advance_clock(Duration::from_secs(4));
            cx.run_until_parked();
            assert_eq!(board.cleanups(), usize::from(signed));
            match condition {
                "正常" => assert_eq!(board.snapshot(), (3, String::new(), 1)),
                "换板" => assert_eq!(board.snapshot(), (3, "用户新内容".into(), 1)),
                _ => assert_eq!(board.snapshot(), after),
            }
        }
        assert!(server.take_requests().is_empty());
    }
    fn entry(key: &str) -> ListingEntry {
        ListingEntry::Object(CloudObject {
            key: key.into(),
            size: 0,
            mime_type: None,
            etag: None,
            put_time_millis: 0,
        })
    }
    #[test]
    fn keys_preserve_display_order_case_and_characters_without_silent_truncation() {
        let original = ["A/ X#%.png", "a/ X#%.png"].map(str::to_owned);
        let entries = [
            entry(&original[0]),
            entry(&original[1]),
            ListingEntry::CommonPrefix("folder/".into()),
            entry("new"),
        ];
        let keys = ordered_keys(&entries, &[2, 1, 1, 0, 3], &original);
        assert_eq!(key_text(&keys).unwrap(), "a/ X#%.png\nA/ X#%.png");
        let mut batch: Vec<_> = (0..500).map(|i| i.to_string()).collect();
        assert_eq!(key_text(&batch).unwrap().lines().count(), 500);
        batch.push("501".into());
        assert!(key_text(&batch).is_err());
        assert!(key_text(&[]).is_err());
        assert!(
            key_text(&["a".into(), "b\rc".into()])
                .unwrap_err()
                .contains("第 2")
        );
        assert_eq!(key_text(&["x\ny".into()]).unwrap(), "x\ny");
    }
    #[test]
    fn ttl_rejects_overflow_fractions_and_out_of_range_input() {
        for (value, unit) in [
            ("0", 1),
            ("-1", 60),
            ("1.5", 60),
            ("604801", 1),
            ("18446744073709551615", 86400),
            ("", 1),
            ("+1", 1),
        ] {
            assert!(ttl(value, unit).is_err());
        }
        assert_eq!(ttl(" 1 ", 1), Ok(1));
        assert_eq!(ttl("15", 60), Ok(900));
        assert_eq!(ttl("7", 86400), Ok(604800));
    }
    #[test]
    fn manual_host_cannot_bypass_known_restrictions_and_private_requires_binding() {
        let host = "assets.example.com";
        let mut list = [DomainInfo {
            host: host.into(),
            public: false,
            private: true,
            refresh: true,
            note: String::new(),
        }];
        let private = ShareMode::QiniuPrivate(host.into());
        assert!(validate_choice(&private, &list, false).is_ok());
        assert!(validate_choice(&private, &[], true).is_err());
        assert!(validate_choice(&ShareMode::Manual(host.to_uppercase()), &list, true).is_err());
        list[0].public = true;
        let public = ShareMode::Public(host.into());
        assert!(validate_choice(&public, &list, false).is_err());
        assert!(validate_choice(&public, &list, true).is_ok());
        assert!(validate_choice(&ShareMode::Storage, &[], false).is_ok());
    }
    #[test]
    fn explicit_partial_copy_keeps_positions_and_earliest_signed_time() {
        let keys = ["a.png", "b.png", "c.png"].map(str::to_owned);
        let results = [
            Ok("https://example.com/a?e=1200".into()),
            Err("denied".into()),
            Ok("https://example.com/c?e=1000".into()),
        ];
        assert!(join_links(&keys, &results, false, false).is_err());
        assert!(join_links(&keys[..2], &results, true, false).is_err());
        assert!(join_links(&keys[1..2], &results[1..2], true, false).is_err());
        assert_eq!(
            join_links(&keys, &results, true, false).unwrap(),
            "https://example.com/a?e=1200\nhttps://example.com/c?e=1000"
        );
        assert_eq!(
            earliest(
                ProviderKind::Qiniu,
                &ShareMode::QiniuPrivate("example.com".into()),
                &results
            ),
            Ok(Some(1000))
        );
        assert_eq!(
            earliest(
                ProviderKind::Qiniu,
                &ShareMode::Public("example.com".into()),
                &results
            ),
            Ok(None)
        );
    }
    #[test]
    fn markdown_uses_final_numbered_stem_and_preserves_encoded_absolute_url() {
        let url = "https://files.example.com/dir/x%20%281%29.png";
        assert_eq!(
            markdown(r"dir/x[a]\b (1).png", url),
            r"![x\[a\]\\b (1)](<https://files.example.com/dir/x%20%281%29.png>)"
        );
        assert_eq!(
            markdown("a/readme.txt", "https://example.com/t"),
            "[readme](<https://example.com/t>)"
        );
        assert_eq!(
            cloud::public_url("files.example.com", "dir/x (1).png").unwrap(),
            url
        );
    }
    #[gpui::test]
    fn paging_preserves_copy_but_reselection_navigation_and_new_attempts_do_not(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let workspace = cx.new(|cx| {
            WorkspaceView::for_test(Arc::new(AppServices::open_at(":memory:").unwrap()), cx)
        });
        let (_, cx) =
            cx.add_window_view(|w, cx| gpui_component::Root::new(workspace.clone(), w, cx));
        cx.simulate_resize(gpui::size(px(720.), px(520.)));
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                let account = Account {
                    id: "one".into(),
                    name: "样例".into(),
                    created_at_millis: 1,
                    access_key: "mock".into(),
                    provider: ProviderKind::Tencent,
                };
                let bucket = Bucket {
                    name: "sample".into(),
                    region: Some("ap-guangzhou".into()),
                    kind: account.provider,
                };
                v.accounts = vec![account.clone()];
                v.buckets = vec![bucket.clone()];
                v.selected_account_id = Some(account.id.clone());
                v.selected_bucket = Some(bucket.name.clone());
                v.entries = vec![entry("a.png")];
                v.select_object_for_row_action("a.png");
                v.focus_handle.focus(w, cx);
                let permit = Permit {
                    order: v.sharing.order,
                    count: 17,
                };
                v.sharing.pending = Some((TransferId(42), permit, ShareMode::Storage, None));
                // 仅本地打开弹层，避免读系统剪贴板或访问厂商接口。
                v.open_share(
                    Target {
                        account,
                        bucket,
                        keys: vec!["a.png".into()],
                    },
                    ShareAction::Uploaded,
                    true,
                    w,
                    cx,
                );
                assert!(v.sharing.pending.is_some());
                let d = v.sharing.dialog.as_mut().unwrap();
                d.action = ShareAction::Other;
                d.mode = Some(ShareMode::Storage);
                v.settings.ui_font_scale = 1.4;
                crate::theme::apply_settings(&v.settings, Some(w), cx);
                v.entries.push(entry("b.png"));
                v.object_gen += 1;
                assert!(v.current_target(v.sharing.dialog.as_ref().unwrap()));
                v.select_object_for_row_action("b.png");
                assert!(!v.current_target(v.sharing.dialog.as_ref().unwrap()));
                v.select_object_for_row_action("a.png");
                v.browse_generation += 1;
                assert!(!v.current_target(v.sharing.dialog.as_ref().unwrap()));
                v.sharing.dialog.as_mut().unwrap().busy = true;
                v.share_feedback(true, "旧截图已上传但未复制", cx);
                assert!(v.sharing.dialog.as_ref().unwrap().busy);
                v.sharing.dialog.as_mut().unwrap().busy = false;
                v.cancel_pending_copy();
                assert!(v.sharing.pending.is_none());
                assert!(v.write_result(permit, "never", false, cx).is_err());
                cx.notify();
            })
        });
        cx.run_until_parked();
        let before = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                cx.set_reduce_motion(true);
                let d = v.sharing.dialog.as_mut().unwrap();
                d.target.keys = (0..18)
                    .map(|i| format!("folder/{i}-{}.png", "长路径".repeat(10)))
                    .collect();
                d.results = vec![Err("权限不足".into()); 18];
                d.results[17] = Ok("https://cdn.example.org/a".into());
                d.busy = true;
                d.progress = Some((1, 18));
                cx.notify();
                (
                    v.sharing.generation,
                    v.sharing.order,
                    cx.theme().mono_font_family.clone(),
                )
            })
        });
        fixture::draw(cx);
        fixture::sharing_scroll(
            cx,
            "sharing-failure-0",
            &[
                "share-failed-cancel",
                "share-failed-retry",
                "share-copy-successful",
            ],
        );
        assert!(
            fixture::labels()
                .iter()
                .any(|l| l.text.starts_with("folder/0-") && l.font.as_ref() == Some(&before.2))
        );
        assert_eq!(
            fixture::control(cx, "share-copy-successful").label(),
            Some("复制中…")
        );
        fixture::assert_loading(cx);
        assert_eq!(
            fixture::control(cx, "share-copy-successful").disabled(),
            Some(true)
        );
        fixture::press(cx, "share-copy-successful");
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                assert_eq!(v.sharing.generation, before.0);
                assert_eq!(v.sharing.order, before.1);
                assert_eq!(v.sharing.board.snapshot(), (0, String::new(), 0));
                let d = v.sharing.dialog.as_mut().unwrap();
                assert_eq!(d.progress, Some((1, 18)));
                d.progress = None;
                d.busy = false;
                d.results.clear();
                d.target.keys = vec!["a.png".into()];
                d.origin = None;
                cx.notify();
            })
        });
        fixture::draw(cx);
        assert_ne!(fixture::control(cx, "share-confirm").disabled(), Some(true));
        cx.simulate_keystrokes("cmd-k");
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                assert!(v.palette.is_none());
                assert!(v.sharing.focus.contains_focused(w, cx));
            })
        });
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, _| {
                assert!(!v.sharing.open());
                assert!(v.focus_handle.is_focused(w));
                assert_eq!(v.settings.signed_url_ttl_secs, 3600);
            })
        });
    }
}
