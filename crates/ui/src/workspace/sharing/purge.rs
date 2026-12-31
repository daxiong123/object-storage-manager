//! 刷新记录仅在本次会话有效。对话框只展示状态，不拥有在途任务。
use super::*;
use object_storage_app::cloud::{PurgeItem, PurgeState};

#[derive(Default)]
pub(super) struct PurgeLog {
    sequence: u64,
    rows: Vec<Row>,
    review: Option<u64>,
    batch: Option<Vec<u64>>,
}
struct Row {
    uid: u64,
    account: Account,
    bucket: Bucket,
    key: String,
    item: PurgeItem,
    domain: DomainInfo,
    submitting: bool,
    querying: bool,
    hidden: bool,
    ended: bool,
    checked: Option<String>,
    query_problem: Option<String>,
}

fn identity(a: &Account, b: &Account) -> bool {
    a.id == b.id
        && a.created_at_millis == b.created_at_millis
        && a.provider == b.provider
        && a.access_key == b.access_key
}
impl Row {
    fn tracked(&self) -> bool {
        self.submitting
            || (!self.ended
                && matches!(
                    self.item.state,
                    PurgeState::Accepted | PurgeState::Processing | PurgeState::Unknown
                ))
    }
    fn visible(&self, account: &Account) -> bool {
        !self.hidden && identity(&self.account, account)
    }
    fn can_review(&self) -> bool {
        !self.submitting
            && !self.querying
            && !self.ended
            && (self.item.state == PurgeState::Unknown
                || self.item.state == PurgeState::Accepted && self.query_problem.is_some())
    }
    fn confirm_review(&mut self, rejected: bool) {
        if !self.can_review() {
            return;
        }
        if self.item.state == PurgeState::Unknown {
            if rejected {
                self.item.state = PurgeState::Failed;
                self.item.message = "人工核对未受理。重新提交须再次确认。".into();
            } else {
                self.item.state = PurgeState::Accepted;
                self.item.message = "人工核对已受理，本地继续跟踪。".into();
                self.query_problem = Some("缺少任务编号，请在控制台核实进度。".into());
            }
        } else if !rejected {
            self.ended = true;
            self.item.message = "人工核对后已结束本地跟踪，云端任务未撤销。".into();
            self.query_problem = None;
        }
    }
    fn title(&self) -> &'static str {
        if self.submitting {
            return "提交中";
        }
        if self.ended {
            return "已结束跟踪，结果未知";
        }
        match self.item.state {
            PurgeState::Accepted => "已受理",
            PurgeState::Processing => "处理中",
            PurgeState::Success => "刷新成功",
            PurgeState::Failed => "刷新失败",
            PurgeState::Unknown => "受理结果未知",
        }
    }
}

fn chosen(dialog: &Dialog) -> Option<String> {
    let mut choices = dialog.domains.iter().filter(|d| d.refresh);
    if let Some(ShareMode::Public(host) | ShareMode::QiniuPrivate(host)) = &dialog.mode
        && choices.clone().any(|d| d.host == *host)
    {
        return Some(host.clone());
    }
    let first = choices.next()?;
    choices.next().is_none().then(|| first.host.clone())
}

impl PurgeLog {
    fn duplicate(&self, account: &Account, urls: &[(String, String)]) -> bool {
        self.rows.iter().any(|row| {
            identity(&row.account, account)
                && row.tracked()
                && urls.iter().any(|(_, url)| row.item.url == *url)
        })
    }
    fn start(
        &mut self,
        target: &Target,
        domain: &DomainInfo,
        urls: Vec<(String, String)>,
    ) -> Vec<u64> {
        urls.into_iter()
            .map(|(key, url)| {
                self.sequence += 1;
                let uid = self.sequence;
                self.rows.push(Row {
                    uid,
                    account: target.account.clone(),
                    bucket: target.bucket.clone(),
                    key,
                    domain: domain.clone(),
                    submitting: true,
                    querying: false,
                    hidden: false,
                    ended: false,
                    checked: None,
                    query_problem: None,
                    item: PurgeItem {
                        url,
                        id: None,
                        state: PurgeState::Unknown,
                        message: "正在核验目标并提交，请勿重复操作".into(),
                    },
                });
                uid
            })
            .collect()
    }
    fn settle(&mut self, ids: &[u64], response: Result<Vec<PurgeItem>, String>) {
        self.rows.retain_mut(|row| {
            if !ids.contains(&row.uid) || !row.submitting {
                return true;
            }
            if row.hidden {
                return false;
            }
            row.submitting = false;
            match &response {
                Err(reason) => {
                    row.item.state = PurgeState::Failed;
                    row.item.message = format!("未提交。{reason}");
                }
                Ok(items) => match items.iter().find(|item| item.url == row.item.url) {
                    Some(item) => row.item = item.clone(),
                    None => row.item.message = "回执缺失，请核对控制台，不要重复提交。".into(),
                },
            }
            true
        });
    }
    fn clear(&mut self, owner: &Account) {
        self.rows.retain(|row| !row.visible(owner) || row.tracked());
    }
    fn invalidate(&mut self, id: &str) {
        self.rows.retain_mut(|row| {
            if row.account.id != id {
                return true;
            }
            row.hidden = true;
            row.submitting
        });
    }
}

impl WorkspaceView {
    pub(in crate::workspace) fn purge_submitting(&self) -> bool {
        self.sharing.purge.rows.iter().any(|row| row.submitting)
    }
    pub(in crate::workspace) fn purge_tracked(&self) -> bool {
        self.sharing.purge.rows.iter().any(Row::tracked)
    }
    pub(in crate::workspace) fn invalidate_purge(&mut self, account_id: &str) {
        self.sharing.purge.invalidate(account_id);
    }
    fn submit_purge(&mut self, confirmed: &str, cx: &mut Context<Self>) {
        if self.exit_busy
            || self
                .sharing
                .dialog
                .as_ref()
                .is_none_or(|d| !self.current_target(d))
        {
            self.share_notice(true, "目标已经变化，请重新选择后再刷新", cx);
            return;
        }
        let Some(dialog) = self.sharing.dialog.as_mut() else {
            return;
        };
        if !matches!(dialog.action, ShareAction::Purge)
            || dialog.busy
            || chosen(dialog).as_deref() != Some(confirmed)
        {
            return;
        }
        let target = dialog.target.clone();
        let urls = match cloud::purge_targets(&target.keys, confirmed) {
            Ok(urls) => urls,
            Err(e) => {
                dialog.error = Some(e);
                cx.notify();
                return;
            }
        };
        if self.sharing.purge.duplicate(&target.account, &urls) {
            dialog.error = Some("所选地址有正在跟踪的刷新，请先查看原任务。".into());
            cx.notify();
            return;
        }
        let keys = urls.iter().map(|(key, _)| key.clone()).collect::<Vec<_>>();
        let Some(verified) = dialog
            .domains
            .iter()
            .find(|d| d.host == confirmed && d.refresh)
        else {
            dialog.error = Some("域名已经变化，请重新选择".into());
            cx.notify();
            return;
        };
        let ids = self.sharing.purge.start(&target, verified, urls);
        self.sharing.purge.batch = Some(ids.clone());
        dialog.origin = None;
        dialog.action = ShareAction::History;
        dialog.error = None;
        self.sharing.purge.review = None;
        let account = target.account;
        let domain = confirmed.to_owned();
        let services = self.services.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let owner = account.clone();
            let result = cx
                .background_executor()
                .spawn(async move { services.purge_cdn(&owner, &target.bucket, &domain, &keys) })
                .await;
            if let Err(e) = this.update(cx, |view, cx| {
                view.sharing.purge.settle(&ids, result);
                view.query_purge_rows(account, Some(ids), cx);
                cx.notify();
            }) {
                eprintln!("[cdn] event=update_failed {e}");
            }
        })
        .detach();
    }
    pub(in crate::workspace) fn refresh_purge_status(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.sharing.dialog.as_ref() else {
            return;
        };
        if matches!(dialog.action, ShareAction::History) {
            self.sharing.purge.review = None;
            self.sharing.purge.batch = None;
            self.query_purge_rows(dialog.target.account.clone(), None, cx);
        }
    }
    fn query_purge_rows(
        &mut self,
        account: Account,
        only: Option<Vec<u64>>,
        cx: &mut Context<Self>,
    ) {
        let mut ids = Vec::new();
        let mut items = Vec::new();
        for row in &mut self.sharing.purge.rows {
            if row.visible(&account)
                && row.tracked()
                && !row.querying
                && !row.submitting
                && row.item.id.is_some()
                && only.as_ref().is_none_or(|list| list.contains(&row.uid))
            {
                row.querying = true;
                ids.push(row.uid);
                items.push(row.item.clone());
            }
        }
        if items.is_empty() {
            cx.notify();
            return;
        }
        let services = self.services.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { services.query_purge(&account, &items) })
                .await;
            if let Err(e) = this.update(cx, |view, cx| {
                let time = chrono::Local::now().format("%H:%M:%S").to_string();
                for row in &mut view.sharing.purge.rows {
                    if !ids.contains(&row.uid) || !row.querying {
                        continue;
                    }
                    row.querying = false;
                    row.checked = Some(time.clone());
                    match &result {
                        Err(e) => {
                            row.item.state = PurgeState::Accepted;
                            row.item.message = "已受理，当前进度未知".into();
                            row.query_problem = Some(e.clone());
                        }
                        Ok(items) => {
                            let Some(item) = items.iter().find(|i| i.url == row.item.url) else {
                                row.query_problem = Some("未查到匹配回执".into());
                                continue;
                            };
                            row.item = item.clone();
                            row.query_problem = (item.state == PurgeState::Accepted)
                                .then(|| "暂时无法关联执行结果".into());
                        }
                    }
                }
                cx.notify();
            }) {
                eprintln!("[cdn] event=update_failed {e}");
            }
        })
        .detach();
    }
    fn finish_purge_review(&mut self, uid: u64, rejected: bool, cx: &mut Context<Self>) {
        let Some(dialog) = self.sharing.dialog.as_ref() else {
            return;
        };
        let log = &mut self.sharing.purge;
        if !matches!(dialog.action, ShareAction::History) || log.review != Some(uid) {
            return;
        }
        let Some(row) = log
            .rows
            .iter_mut()
            .find(|row| row.uid == uid && row.visible(&dialog.target.account) && row.can_review())
        else {
            return;
        };
        row.confirm_review(rejected);
        log.review = None;
        cx.notify();
    }
    fn retry_purge_row(&mut self, uid: u64, w: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.sharing.dialog.as_mut() else {
            return;
        };
        if !matches!(dialog.action, ShareAction::History) {
            return;
        }
        let Some(row) = self.sharing.purge.rows.iter().find(|r| {
            r.uid == uid
                && r.visible(&dialog.target.account)
                && r.item.state == PurgeState::Failed
                && !r.submitting
        }) else {
            return;
        };
        dialog.target.bucket = row.bucket.clone();
        dialog.target.keys = vec![row.key.clone()];
        dialog.mode = Some(ShareMode::Public(row.domain.host.clone()));
        dialog.domains = vec![row.domain.clone()];
        dialog.origin = None;
        dialog.verified_at = None;
        dialog.action = ShareAction::Purge;
        w.focus(&dialog.cancel, cx);
        dialog.error = None;
        self.sharing.purge.review = None;
        cx.notify();
    }
}
impl WorkspaceView {
    pub(super) fn render_purge(
        &self,
        dialog: &Dialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        if matches!(dialog.action, ShareAction::History) {
            return self.purge_history(&dialog.target.account, theme, cx);
        }
        let c = crate::theme::app_colors(theme.mode);
        let target = &dialog.target;
        let selected = chosen(dialog);
        let cancel = ui::btn_primary(cx, "purge-cancel", "取消")
            .track_focus(&dialog.cancel)
            .on_click(cx.listener(|this, _, w, cx| this.close_share(w, cx)));
        let footer_base = || {
            ui::modal_footer(theme)
                .flex_shrink_0()
                .justify_end()
                .items_center()
                .flex_wrap()
                .gap(tokens::gap_item())
        };
        let mut body = v_flex()
            .debug_selector(|| "purge-form".into())
            .w_full()
            .min_w_0()
            .gap(tokens::gap_item())
            .text_size(tokens::body())
            .child(ui::field_label(
                theme,
                format!(
                    "{}　{} / {}",
                    target.account.provider.display_name(),
                    target.account.name,
                    target.bucket.name
                ),
            ))
            .child(ui::field_hint(
                theme,
                "选择本次刷新的 HTTPS 加速域名，不会改变默认分享域名。",
            ));
        for (i, d) in dialog.domains.iter().enumerate() {
            let host = d.host.clone();
            let picked = selected.as_deref() == Some(host.as_str());
            let selectable = d.refresh && !dialog.busy;
            body = body.child(
                h_flex()
                    .id(("purge-domain", i))
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(tokens::gap_item())
                    .px(tokens::pad_ctrl())
                    .py(tokens::pad_ctrl_sm())
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if picked { c.accent } else { c.border })
                    .bg(if picked { c.accent_soft } else { c.background })
                    .when(!selectable, |el| el.opacity(0.48))
                    .when(selectable, |el| {
                        let host_click = host.clone();
                        el.cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(d) = this.sharing.dialog.as_mut()
                                    && matches!(d.action, ShareAction::Purge)
                                    && d.domains.iter().any(|e| e.host == host_click && e.refresh)
                                {
                                    d.mode = Some(ShareMode::Public(host_click.clone()));
                                    d.error = None;
                                    cx.notify();
                                }
                            }))
                    })
                    .child(div().mt(px(2.)).child(ui::radio_indicator(theme, picked)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(tokens::gap_micro())
                            .child(
                                div()
                                    .font_family(theme.mono_font_family.clone())
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .whitespace_normal()
                                    .child(host),
                            )
                            .when(!d.refresh, |el| {
                                el.child(ui::field_hint(theme, d.note.clone()))
                            }),
                    )
                    .child(
                        ui::status_dot_label(
                            theme,
                            if d.refresh {
                                c.success
                            } else {
                                c.muted_foreground
                            },
                            if d.refresh { "可刷新" } else { "不可用" },
                        )
                        .flex_shrink_0(),
                    ),
            );
        }
        let Some(domain) = selected else {
            if !dialog.busy && !dialog.domains.iter().any(|d| d.refresh) {
                body = body.child(ui::field_hint(
                    theme,
                    "未找到能核验回源路径的域名。请到厂商 CDN 控制台核对源站、路径规则和访问权限。",
                ));
            }
            let footer = footer_base()
                .child(
                    ui::btn_secondary(
                        cx,
                        "purge-check",
                        if dialog.busy {
                            "核对中…"
                        } else {
                            "重新核对"
                        },
                    )
                    .loading(dialog.busy)
                    .disabled(dialog.busy)
                    .on_click(cx.listener(|this, _, w, cx| this.discover(true, w, cx))),
                )
                .child(cancel)
                .into_any_element();
            return (body.into_any_element(), Some(footer));
        };
        let urls = match cloud::purge_targets(&target.keys, &domain) {
            Ok(value) => value,
            Err(e) => {
                let footer = footer_base().child(cancel).into_any_element();
                return (
                    body.child(ui::field_error(theme, e)).into_any_element(),
                    Some(footer),
                );
            }
        };
        let duplicate = self.sharing.purge.duplicate(&target.account, &urls);
        let count = urls.len();
        body = body
            .child(ui::field_label(theme, format!("文件地址（{count}）")))
            .children(urls.into_iter().map(|(_, url)| {
                div()
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(tokens::label())
                    .map(|el| {
                        #[cfg(test)]
                        let el = crate::workspace::test_ui::observe(el, &url);
                        el.child(url)
                    })
            }));
        let warning = "额度未知。刷新消耗配额，后续访问可能产生回源流量。不会清除浏览器缓存，也不保证所有带参数的地址同时失效。";
        body = body.child(ui::field_hint(theme, warning).debug_selector(|| "quota-unknown".into()));
        if duplicate {
            body = body
                .child(ui::field_error(theme, "部分地址仍在跟踪，请先查看原任务。"))
                .child(
                    ui::btn_secondary_sm(cx, "purge-open-history", "查看刷新记录").on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(d) = this.sharing.dialog.as_mut() {
                                d.action = ShareAction::History;
                                d.error = None;
                            }
                            this.refresh_purge_status(cx);
                            cx.notify();
                        }),
                    ),
                );
        }
        let footer = footer_base()
            .child(
                ui::btn_secondary(
                    cx,
                    "purge-submit",
                    if dialog.busy {
                        "提交中…".to_owned()
                    } else {
                        format!("确认刷新 {count} 项")
                    },
                )
                .loading(dialog.busy)
                .disabled(duplicate || dialog.busy)
                .on_click(cx.listener(move |this, _, w, cx| {
                    this.submit_purge(&domain, cx);
                    w.focus(&this.sharing.focus, cx)
                })),
            )
            .child(cancel)
            .into_any_element();
        (body.into_any_element(), Some(footer))
    }

    fn purge_history(
        &self,
        account: &Account,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let log = &self.sharing.purge;
        let rows = log
            .rows
            .iter()
            .rev()
            .filter(|r| {
                r.visible(account)
                    && log
                        .batch
                        .as_ref()
                        .is_none_or(|batch| batch.contains(&r.uid))
            })
            .collect::<Vec<_>>();
        let active = rows.iter().any(|r| r.querying);
        let pending = rows
            .iter()
            .filter(|r| r.submitting || (r.tracked() && r.item.state != PurgeState::Unknown))
            .count();
        let success = rows
            .iter()
            .filter(|r| r.item.state == PurgeState::Success)
            .count();
        let failed = rows
            .iter()
            .filter(|r| r.item.state == PurgeState::Failed)
            .count();
        let unknown = rows.len() - pending - success - failed;
        let owner = account.clone();
        let query_owner = account.clone();
        let mut body = v_flex()
            .w_full()
            .min_w_0()
            .gap(tokens::gap_item())
            .text_size(tokens::body())
            .child(ui::field_label(
                theme,
                format!("{}　{}", account.provider.display_name(), account.name),
            ));
        if rows.is_empty() {
            let footer = ui::modal_footer(theme)
                .flex_shrink_0()
                .justify_end()
                .child(
                    ui::btn_secondary(cx, "purge-history-close", "关闭")
                        .on_click(cx.listener(|this, _, w, cx| this.close_share(w, cx))),
                )
                .into_any_element();
            return (
                body.child(ui::field_hint(theme, "本次会话暂无刷新记录。"))
                    .into_any_element(),
                Some(footer),
            );
        }
        let can_query = !active && rows.iter().any(|r| r.tracked() && r.item.id.is_some());
        let can_clear = rows.iter().any(|r| !r.tracked());
        let c = crate::theme::app_colors(theme.mode);
        body = body
            .child(
                h_flex()
                    .id("purge-progress")
                    .role(gpui::Role::Status)
                    .flex_wrap()
                    .gap(tokens::gap_group())
                    .child(ui::status_dot_label(
                        theme,
                        c.success,
                        format!("成功 {success}"),
                    ))
                    .child(ui::status_dot_label(
                        theme,
                        c.danger,
                        format!("失败 {failed}"),
                    ))
                    .child(ui::status_dot_label(
                        theme,
                        c.accent,
                        format!("处理中 {pending}"),
                    ))
                    .child(ui::status_dot_label(
                        theme,
                        c.warning,
                        format!("未知 {unknown}"),
                    )),
            )
            .child(ui::field_hint(
                theme,
                "退出后记录不保留，请先保存任务编号。关闭面板或清理本地记录无法撤销云端任务。",
            ));
        for row in rows {
            let uid = row.uid;
            let tint = if row.submitting {
                c.accent
            } else if row.ended {
                c.muted_foreground
            } else {
                match row.item.state {
                    PurgeState::Success => c.success,
                    PurgeState::Failed => c.danger,
                    PurgeState::Accepted | PurgeState::Unknown => c.warning,
                    PurgeState::Processing => c.accent,
                }
            };
            let mut block = v_flex()
                .debug_selector(move || format!("purge-entry-{uid}"))
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .border_t_1()
                .border_color(theme.border)
                .pt(tokens::gap_item())
                .gap(tokens::gap_tight())
                .child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(tokens::gap_item())
                        .flex_wrap()
                        .child(ui::status_dot_label(theme, tint, row.title()))
                        .child(ui::field_hint(theme, row.bucket.name.clone()))
                        .when_some(row.checked.clone(), |el, t| {
                            el.child(ui::field_hint(theme, format!("上次查询 {t}")))
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .whitespace_normal()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(tokens::label())
                        .map(|el| {
                            #[cfg(test)]
                            let el = crate::workspace::test_ui::observe(el, &row.item.url);
                            el.child(row.item.url.clone())
                        }),
                )
                .child(ui::field_hint(theme, row.item.message.clone()));
            if let Some(id) = row.item.id.clone() {
                block = block.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap(tokens::gap_compact())
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .font_family(theme.mono_font_family.clone())
                                .text_size(tokens::label())
                                .whitespace_normal()
                                .map(|el| {
                                    let value = format!("编号 {id}");
                                    #[cfg(test)]
                                    let el = crate::workspace::test_ui::observe(el, &value);
                                    el.child(value)
                                }),
                        )
                        .child(
                            ui::btn_secondary_sm(cx, ("purge-copy-id", uid), "复制编号").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.copy_plain_text(&id, cx);
                                }),
                            ),
                        ),
                );
            }
            if let Some(problem) = &row.query_problem {
                block = block.child(ui::field_error(theme, problem.clone()));
            }
            if row.item.state == PurgeState::Failed && !row.submitting {
                block = block.child(h_flex().child(
                    ui::btn_secondary_sm(cx, ("purge-retry", uid), "重新确认此项…").on_click(
                        cx.listener(move |this, _, w, cx| this.retry_purge_row(uid, w, cx)),
                    ),
                ));
            }
            if row.can_review() {
                if log.review == Some(uid) {
                    let unknown = row.item.state == PurgeState::Unknown;
                    let note = if unknown {
                        "请先到厂商 CDN 控制台核对。无法判断时请选择取消。确认已受理会保留本地跟踪，不会再次提交。"
                    } else {
                        "请先核对控制台。仍在处理时请选择取消。仅在已结束或查询已失效且查不到进度时结束跟踪。此操作不撤销云端任务，重新提交可能重复消耗配额。"
                    };
                    block = block
                        .child(
                            div()
                                .text_color(c.warning)
                                .text_size(tokens::label())
                                .child(note),
                        )
                        .child(
                            h_flex()
                                .w_full()
                                .flex_wrap()
                                .gap(tokens::gap_compact())
                                .child(
                                    ui::btn_secondary_sm(cx, ("purge-review-cancel", uid), "取消")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sharing.purge.review = None;
                                            cx.notify();
                                        })),
                                )
                                .when(unknown, |el| {
                                    el.child(
                                        ui::btn_secondary_sm(
                                            cx,
                                            ("purge-not-accepted", uid),
                                            "确认未受理",
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.finish_purge_review(uid, true, cx)
                                            }),
                                        ),
                                    )
                                })
                                .child(
                                    ui::btn_secondary_sm(
                                        cx,
                                        ("purge-end", uid),
                                        if unknown {
                                            "确认已受理"
                                        } else {
                                            "确认已结束或查无进度，结束跟踪"
                                        },
                                    )
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.finish_purge_review(uid, false, cx)
                                        },
                                    )),
                                ),
                        );
                } else {
                    block = block.child(h_flex().child(
                        ui::btn_secondary_sm(cx, ("purge-review", uid), "人工核对…").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.sharing.purge.review = Some(uid);
                                cx.notify();
                            }),
                        ),
                    ));
                }
            }
            body = body.child(block);
        }
        let footer = ui::modal_footer(theme)
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .gap(tokens::gap_item())
            .child(
                h_flex()
                    .items_center()
                    .gap(tokens::gap_compact())
                    .when(log.batch.is_some(), |el| {
                        el.child(
                            ui::btn_ghost_sm(cx, "purge-all", "查看全部记录").on_click(
                                cx.listener(|this, _, _, cx| this.refresh_purge_status(cx)),
                            ),
                        )
                    })
                    .when(log.batch.is_none(), |el| {
                        el.child(
                            ui::btn_ghost_sm(cx, "purge-clear", "清除已结束记录")
                                .disabled(!can_clear)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.sharing.purge.clear(&owner);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(tokens::gap_item())
                    .child(
                        ui::btn_secondary(
                            cx,
                            "purge-query",
                            if active {
                                "查询中…"
                            } else {
                                "更新状态"
                            },
                        )
                        .loading(active)
                        .disabled(!can_query)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let batch = this.sharing.purge.batch.clone();
                            this.sharing.purge.review = None;
                            this.query_purge_rows(query_owner.clone(), batch, cx);
                        })),
                    )
                    .child(
                        ui::btn_secondary(cx, "purge-history-close", "关闭")
                            .on_click(cx.listener(|this, _, w, cx| this.close_share(w, cx))),
                    ),
            )
            .into_any_element();
        (body.into_any_element(), Some(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Target, DomainInfo) {
        let account = Account {
            id: "a".into(),
            name: "A".into(),
            provider: ProviderKind::Qiniu,
            access_key: "ak-a".into(),
            created_at_millis: 1,
        };
        let bucket = Bucket {
            name: "b".into(),
            kind: account.provider,
            region: None,
        };
        (
            Target {
                account,
                bucket,
                keys: vec!["a?#".into(), "b".into(), "b".into()],
            },
            DomainInfo {
                host: "cdn.example.com".into(),
                public: true,
                private: false,
                refresh: true,
                note: String::new(),
            },
        )
    }

    #[gpui::test]
    fn purge_confirmation_starts_on_cancel_and_enter_never_submits(cx: &mut gpui::TestAppContext) {
        use crate::workspace::test_ui as h;
        cx.update(|cx| {
            cx.set_reduce_motion(true);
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
                v.settings.ui_font_scale = 1.4;
                crate::theme::apply_settings(&v.settings, Some(w), cx);
                let (mut target, domain) = fixture();
                target
                    .keys
                    .extend((0..12).map(|i| format!("dir/{i}/{}.png", "image-".repeat(16))));
                v.accounts = vec![target.account.clone()];
                v.focus_handle.focus(w, cx);
                v.open_share(target, ShareAction::Purge, false, w, cx);
                // 本地提供候选。废弃异步发现，隔离库中没有任何凭据。
                v.sharing.generation += 1;
                let d = v.sharing.dialog.as_mut().unwrap();
                d.busy = false;
                d.domains = vec![domain];
                assert!(chosen(d).is_some());
                cx.notify();
            })
        });
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, _| {
                assert!(v.sharing.dialog.as_ref().unwrap().cancel.is_focused(w));
            })
        });
        h::draw(cx);
        h::sharing_scroll(cx, "quota-unknown", &["purge-cancel", "purge-submit"]);
        assert!(
            h::labels()
                .iter()
                .any(|l| l.text.starts_with("https://cdn.example.com/dir/0/") && l.font.is_some())
        );
        let generation = cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.sharing.dialog.as_mut().unwrap().busy = true;
                cx.notify();
                v.sharing.generation
            })
        });
        h::draw(cx);
        h::assert_loading(cx);
        assert_eq!(h::control(cx, "purge-submit").disabled(), Some(true));
        assert_eq!(h::control(cx, "purge-submit").label(), Some("提交中…"));
        h::press(cx, "purge-submit");
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                assert!(v.sharing.purge.rows.is_empty());
                assert_eq!(v.sharing.generation, generation);
                let d = v.sharing.dialog.as_mut().unwrap();
                d.busy = false;
                w.focus(&d.cancel, cx);
                cx.notify();
            })
        });
        h::draw(cx);
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
        cx.update(|w, cx| {
            workspace.update(cx, |v, _| {
                assert!(v.sharing.purge.rows.is_empty());
                assert!(!v.sharing.open());
                assert!(v.focus_handle.is_focused(w));
            })
        });
    }

    #[gpui::test]
    fn purge_history_distinguishes_receipt_execution_and_retry(cx: &mut gpui::TestAppContext) {
        use crate::workspace::test_ui as h;
        let (workspace, cx) = h::setup(cx, 1.4);
        let (mut target, domain) = fixture();
        target.keys = ["failed", "unknown", "success", "accepted"]
            .map(|key| format!("path/{key}.png"))
            .to_vec();
        let urls = cloud::purge_targets(&target.keys, &domain.host).unwrap();
        let (ids, c, mono) = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.accounts = vec![target.account.clone()];
                let log = &mut v.sharing.purge;
                let ids = log.start(&target, &domain, urls.clone());
                let items = [
                    PurgeState::Failed,
                    PurgeState::Unknown,
                    PurgeState::Success,
                    PurgeState::Accepted,
                ]
                .into_iter()
                .enumerate()
                .map(|(i, state)| PurgeItem {
                    url: urls[i].1.clone(),
                    id: Some(format!("receipt-{i}")),
                    state,
                    message: format!("回执 {i}"),
                })
                .collect();
                log.settle(&ids, Ok(items));
                v.open_share(target.clone(), ShareAction::History, false, w, cx);
                (
                    ids,
                    crate::theme::app_colors(cx.theme().mode),
                    cx.theme().mono_font_family.clone(),
                )
            })
        });
        h::draw(cx);
        let controls = ["purge-clear", "purge-query", "purge-history-close"];
        h::sharing_scroll(cx, "purge-entry-4", &controls);
        for (i, (id, title, color)) in [
            ("purge-entry-1", "刷新失败", c.danger),
            ("purge-entry-2", "受理结果未知", c.warning),
            ("purge-entry-3", "刷新成功", c.success),
            ("purge-entry-4", "已受理", c.warning),
        ]
        .into_iter()
        .enumerate()
        {
            h::center_on(cx, "sharing-body", id);
            let area = h::bounds(cx, id);
            assert_eq!(h::dots(cx, area, color), 1, "{title}");
            assert!(h::has(title), "{title} {:?}", h::labels());
            for field in [urls[i].1.clone(), format!("编号 receipt-{i}")] {
                assert!(
                    h::labels()
                        .iter()
                        .any(|l| l.text == field && l.font.as_ref() == Some(&mono)),
                    "{field}"
                );
            }
            if i != 0 {
                assert!(cx.update(|w, _| {
                    gpui_base::test_support::find(w, &[], &("purge-retry", ids[i]).into()).is_none()
                }));
                cx.update(|w, cx| {
                    workspace.update(cx, |v, cx| {
                        v.retry_purge_row(ids[i], w, cx);
                        assert!(v.sharing.dialog.as_ref().unwrap().action == ShareAction::History);
                    })
                });
            }
        }
        h::scroll(cx, "sharing-body", -3000.);
        h::press(cx, ("purge-retry", ids[0]));
        cx.update(|w, cx| {
            workspace.update(cx, |v, _| {
                let d = v.sharing.dialog.as_ref().unwrap();
                assert!(d.action == ShareAction::Purge && d.cancel.is_focused(w));
                assert_eq!(d.target.keys, ["path/failed.png"]);
                assert_eq!(v.sharing.purge.sequence, 4);
            })
        });
        h::press(cx, "purge-cancel");
        workspace.read_with(cx, |v, _| {
            assert!(!v.sharing.open() && v.sharing.purge.rows.len() == 4)
        });
    }
    #[test]
    fn submitting_prevents_replay_even_when_hidden_until_receipt() {
        let (target, domain) = fixture();
        let urls = cloud::purge_targets(&target.keys, &domain.host).unwrap();
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0].1, "https://cdn.example.com/a%3F%23");
        let mut log = PurgeLog::default();
        let ids = log.start(&target, &domain, urls.clone());
        log.clear(&target.account);
        assert!(log.duplicate(&target.account, &urls));
        log.invalidate(&target.account.id);
        assert!(log.duplicate(&target.account, &urls));
        assert!(
            log.rows
                .iter()
                .all(|row| !row.visible(&target.account) && !row.can_review())
        );
        let mut other = target.account.clone();
        other.created_at_millis += 1;
        assert!(!log.duplicate(&other, &urls));
        log.settle(&ids, Ok(Vec::new()));
        assert!(log.rows.is_empty());
    }

    #[test]
    fn absent_receipt_requires_manual_review_only_explicit_failures_can_retry() {
        let (target, domain) = fixture();
        let urls = cloud::purge_targets(&target.keys, &domain.host).unwrap();
        let mut log = PurgeLog::default();
        let ids = log.start(&target, &domain, urls.clone());
        log.settle(
            &ids,
            Ok(vec![PurgeItem {
                url: urls[1].1.clone(),
                id: None,
                state: PurgeState::Failed,
                message: "invalid".into(),
            }]),
        );
        assert!(log.rows[0].can_review());
        assert!(!log.duplicate(&target.account, &urls[1..]));
        log.clear(&target.account);
        assert_eq!(log.rows.len(), 1);
        let row = &mut log.rows[0];
        row.confirm_review(false);
        assert_eq!(row.item.state, PurgeState::Accepted);
        assert!(row.tracked() && row.can_review());
        row.item.state = PurgeState::Processing;
        row.query_problem = None;
        row.confirm_review(false);
        assert!(row.tracked() && !row.can_review());
        row.item.state = PurgeState::Accepted;
        assert!(!row.can_review());
        row.query_problem = Some("查询不可用".into());
        assert!(row.can_review());
        row.confirm_review(false);
        assert!(row.ended && !row.can_review());
        assert!(!log.duplicate(&target.account, &urls));
    }
    #[test]
    fn refuses_wildcards_directories_and_oversized_selection() {
        let (mut target, domain) = fixture();
        for key in ["dir/", "a*", "a/../b"] {
            target.keys = vec![key.to_string()];
            assert!(cloud::purge_targets(&target.keys, &domain.host).is_err());
        }
        target.keys = (0..21).map(|n| n.to_string()).collect();
        assert!(cloud::purge_targets(&target.keys, &domain.host).is_err());
    }
}
