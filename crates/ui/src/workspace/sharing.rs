//! 分享入口共用固定的来源、偏好和剪贴板写入资格。
use super::*;
use object_storage_app::cloud::{self, DomainInfo, ShareMode};
mod board;
use object_storage_transfer::{TransferId, UploadAccount, UploadedObject};
use std::collections::HashSet;
use std::time::{Duration, Instant};
mod controls;
mod links;
mod picture;
mod purge;
mod uploaded;
use picture::Picture;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ShareAction {
    Copy,
    Key,
    Markdown,
    Other,
    Manage,
    Purge,
    History,
    Picture,
    #[cfg_attr(not(test), allow(dead_code))]
    Uploaded,
}
#[derive(Clone)]
struct Target {
    account: Account,
    bucket: Bucket,
    keys: Vec<String>,
}
#[derive(Clone, Copy)]
struct Permit {
    order: u64,
    count: i64,
}
struct Dialog {
    cancel: FocusHandle,
    target: Target,
    action: ShareAction,
    mode: Option<ShareMode>,
    domains: Vec<DomainInfo>,
    verified_at: Option<String>,
    manual: Entity<InputState>,
    duration: Entity<InputState>,
    unit: u64,
    busy: bool,
    error: Option<String>,
    origin: Option<u64>,
    uploaded_origin: Option<TransferId>,
    permit: Option<Permit>,
    preference: Option<ShareMode>,
    results: Vec<Result<String, String>>,
    expires: Option<i64>,
    discovery_failed: bool,
    progress: Option<(usize, usize)>,
    progress_task: Option<gpui::Task<()>>,
    picture: Option<Picture>,
    approved_public: bool,
}
struct CachedDomains {
    owner: UploadAccount,
    bucket: Bucket,
    at: Instant,
    label: String,
    items: Vec<DomainInfo>,
}
pub(super) struct Sharing {
    board: board::Board,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    dialog: Option<Dialog>,
    order: u64,
    generation: u64,
    cache: Option<CachedDomains>,
    restricted: HashSet<(String, String, String)>,
    known: HashSet<(String, String)>,
    uploaded_changes: HashMap<TransferId, uploaded::UploadedChange>,
    purge: purge::PurgeLog,
    pending: Option<(TransferId, Permit, ShareMode, Option<ShareMode>)>,
    collecting: bool,
    decoding: bool,
    dirty: bool,
    pub(super) quit_reminded: bool,
}
impl Sharing {
    pub(super) fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            board: Default::default(),
            previous: None,
            dialog: None,
            order: 0,
            generation: 0,
            cache: None,
            known: HashSet::new(),
            restricted: HashSet::new(),
            uploaded_changes: HashMap::new(),
            purge: Default::default(),
            pending: None,
            collecting: false,
            decoding: false,
            dirty: false,
            quit_reminded: false,
        }
    }
    pub(super) fn open(&self) -> bool {
        self.dialog.is_some()
    }
}
fn signed(mode: &ShareMode) -> bool {
    matches!(mode, ShareMode::Storage | ShareMode::QiniuPrivate(_))
}
fn ttl(input: &str, unit: u64) -> Result<u64, String> {
    let raw = input.trim();
    if !raw.bytes().all(|c| c.is_ascii_digit()) {
        return Err("有效期须为正整数".into());
    }
    raw.parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .filter(|n| (1..=604800).contains(n))
        .ok_or_else(|| "有效期应为 1 秒至 7 天".into())
}
fn markdown(key: &str, url: &str) -> String {
    let name = display_name(key);
    let label = name
        .rsplit_once('.')
        .filter(|(s, _)| !s.is_empty())
        .map(|v| v.0)
        .unwrap_or(name)
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\r', '\n'], " ");
    let prefix = if crate::file_type::file_icon_kind(key) == crate::file_type::FileIconKind::Image {
        "!"
    } else {
        ""
    };
    format!("{prefix}[{label}](<{url}>)")
}
fn key_text(keys: &[String]) -> Result<String, String> {
    if !(1..=500).contains(&keys.len()) {
        return Err(format!(
            "已选择 {} 项，每次可复制 1 至 500 个文件",
            keys.len()
        ));
    }
    if keys.len() > 1
        && let Some(ix) = keys.iter().position(|s| s.contains(['\n', '\r']))
    {
        return Err(format!(
            "第 {} 个对象 Key 包含换行，请单独复制或改用链接",
            ix + 1
        ));
    }
    Ok(keys.join("\n"))
}
fn ordered_keys(entries: &[ListingEntry], order: &[usize], selected: &[String]) -> Vec<String> {
    let mut keys: HashSet<&str> = selected.iter().map(String::as_str).collect();
    order
        .iter()
        .filter_map(|&i| match entries.get(i) {
            Some(ListingEntry::Object(o)) if keys.remove(o.key.as_str()) => Some(o.key.clone()),
            _ => None,
        })
        .collect()
}
impl WorkspaceView {
    pub(super) fn cancel_pending_copy(&mut self) {
        self.sharing.order = self.sharing.order.wrapping_add(1);
        self.sharing.pending = None;
    }
    fn new_permit(&mut self) -> Result<Permit, String> {
        self.cancel_pending_copy();
        Ok(Permit {
            order: self.sharing.order,
            count: self.sharing.board.change_count()?,
        })
    }
    pub(super) fn invalidate_sharing(&mut self, id: &str, cx: &mut Context<Self>) {
        self.invalidate_uploaded_identity(id);
        self.cancel_pending_copy();
        self.sharing.restricted.retain(|(owner, _, _)| owner != id);
        self.invalidate_purge(id);
        self.sharing.known.retain(|(owner, _)| owner != id);
        self.sharing.cache = None;
        if self
            .sharing
            .dialog
            .as_ref()
            .is_some_and(|d| d.target.account.id == id)
        {
            self.sharing.generation += 1;
            self.sharing.dialog = None;
        }
        cx.notify();
    }
    fn share_notice(&mut self, error: bool, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if error && let Some(d) = self.sharing.dialog.as_mut() {
            d.busy = false;
            d.progress = None;
            d.progress_task = None;
            d.error = Some(text.clone())
        }
        self.share_feedback(error, text, cx);
    }

    // 截图回写和剪贴板清理可能晚于下一张表单。仅更新工作区，不改变新表单的提交状态。
    fn share_feedback(&mut self, error: bool, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if self.transfers_expanded {
            self.transfer_panel.message = Some(text.clone());
        }
        self.download_message = Some(DownloadMessage {
            is_error: error,
            text,
        });
        cx.notify()
    }
    pub(super) fn copy_plain_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let result = self
            .new_permit()
            .and_then(|p| self.write_result(p, text, false, cx));
        match result {
            Ok(()) => self.share_notice(false, "已复制", cx),
            Err(e) => self.share_notice(true, e, cx),
        }
    }
    fn write_result(
        &mut self,
        permit: Permit,
        text: &str,
        secure: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if permit.order != self.sharing.order || self.exit_busy {
            return Err("新的复制操作已取代本次操作".into());
        }
        let count = self
            .sharing
            .board
            .copy_if_current(text, permit.count)
            .map_err(|e| format!("剪贴板写入失败，原内容可能已变化。{e}"))?
            .ok_or("剪贴板已变化，请主动重新复制")?;
        let clear = self.settings.clipboard_clear_secs;
        if secure && clear > 0 {
            let board = self.sharing.board.clone();
            let text = text.to_string();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(clear))
                    .await;
                if let Err(err) = board.clear_if_current(&text, count) {
                    eprintln!("[clipboard] event=clear_failed");
                    if let Err(e) = this.update(cx, |v, cx| {
                        v.share_feedback(
                            true,
                            format!("未能清理签名链接，请手动检查剪贴板。{err}"),
                            cx,
                        )
                    }) {
                        eprintln!("[clipboard] event=notice_failed {e}")
                    }
                }
            })
            .detach();
        }
        Ok(())
    }
    pub(super) fn share_selected(
        &mut self,
        action: ShareAction,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sharing.open() || self.pending_prompt.is_some() {
            return;
        }
        if matches!(
            action,
            ShareAction::Copy | ShareAction::Other | ShareAction::Markdown | ShareAction::Key
        ) {
            self.cancel_pending_copy();
        }
        let Some((account, bucket)) = self.current_browse_target() else {
            return self.share_notice(true, "请先选择账号和空间", cx);
        };
        let selected = if self.preview_overlay_open || self.details_overlay_open {
            self.selected_cloud_object()
                .map(|o| vec![o.key.clone()])
                .unwrap_or_default()
        } else {
            self.action_target_keys()
        };
        let keys = ordered_keys(
            &self.entries,
            &display_entry_order(&self.entries, self.object_sort),
            &selected,
        );
        if keys.is_empty()
            || keys.len() != selected.len()
            || keys.len() > 500
            || (action == ShareAction::Purge && keys.len() > 20)
        {
            let max = if action == ShareAction::Purge {
                20
            } else {
                500
            };
            return self.share_notice(
                true,
                format!("已选择 {} 项，请选择 1 至 {max} 个有效文件", selected.len()),
                cx,
            );
        }
        if action == ShareAction::Key {
            return match key_text(&keys) {
                Ok(s) => self.copy_plain_text(&s, cx),
                Err(e) => self.share_notice(true, e, cx),
            };
        }
        self.open_share(
            Target {
                account,
                bucket,
                keys,
            },
            action,
            true,
            w,
            cx,
        );
    }
    pub(super) fn manage_share_domains(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((account, bucket)) = self.current_browse_target() {
            self.open_share(
                Target {
                    account,
                    bucket,
                    keys: vec![],
                },
                ShareAction::Manage,
                false,
                w,
                cx,
            )
        }
    }
    pub(super) fn open_cdn_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((account, bucket)) = self.current_browse_target() {
            self.open_share(
                Target {
                    account,
                    bucket,
                    keys: vec![],
                },
                ShareAction::History,
                false,
                w,
                cx,
            );
            self.refresh_purge_status(cx)
        }
    }
    fn open_share(
        &mut self,
        target: Target,
        action: ShareAction,
        selection: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let permit = if matches!(
            action,
            ShareAction::Copy | ShareAction::Other | ShareAction::Markdown
        ) {
            match self.new_permit() {
                Ok(p) => Some(p),
                Err(e) => return self.share_notice(true, e, cx),
            }
        } else {
            None
        };
        let manual = cx.new(|cx| InputState::new(w, cx).placeholder("cdn.example.com"));
        let secs = self.settings.signed_url_ttl_secs;
        let unit = if secs.is_multiple_of(3600) {
            3600
        } else if secs.is_multiple_of(60) {
            60
        } else {
            1
        };
        let duration = cx.new(|cx| InputState::new(w, cx).default_value((secs / unit).to_string()));
        for input in [&duration, &manual] {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(d) = this.sharing.dialog.as_mut() {
                        d.error = None;
                        d.approved_public = false;
                    }
                    cx.notify()
                }
            })
            .detach();
        }
        self.sharing.previous = w.focused(cx);
        self.sharing.generation += 1;
        let cancel = cx.focus_handle();
        let initial_focus = if action == ShareAction::Purge {
            &cancel
        } else {
            &self.sharing.focus
        };
        w.focus(initial_focus, cx);
        self.sharing.dialog = Some(Dialog {
            cancel,
            target,
            action,
            domains: vec![],
            verified_at: None,
            mode: None,
            preference: None,
            manual,
            duration,
            unit,
            busy: false,
            error: None,
            origin: selection.then_some(self.browse_generation),
            uploaded_origin: None,
            permit,
            results: vec![],
            expires: None,
            discovery_failed: false,
            progress: None,
            progress_task: None,
            picture: None,
            approved_public: false,
        });
        cx.notify();
        if !matches!(
            action,
            ShareAction::History | ShareAction::Picture | ShareAction::Uploaded
        ) {
            self.discover(false, w, cx)
        }
    }
    pub(super) fn close_share(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.uploading
            && self
                .sharing
                .dialog
                .as_ref()
                .is_some_and(|d| d.action == ShareAction::Picture)
        {
            return;
        }
        self.sharing.generation += 1;
        self.sharing.dialog = None;
        if let Some(focus) = self.sharing.previous.take() {
            w.focus(&focus, cx)
        } else {
            self.restore_workspace_focus(w, cx)
        }
        cx.notify()
    }
    fn current_target(&self, d: &Dialog) -> bool {
        if d.uploaded_origin
            .is_some_and(|id| self.upload_row_change(id).is_some())
        {
            return false;
        }
        let t = &d.target;
        if !self
            .accounts
            .iter()
            .any(|a| UploadAccount::from(a) == UploadAccount::from(&t.account))
        {
            return false;
        }
        if let Some(gen_id) = d.origin {
            if self.browse_generation != gen_id
                || self.selected_bucket.as_ref() != Some(&t.bucket.name)
                || self.selected_account_id.as_ref() != Some(&t.account.id)
            {
                return false;
            }
            let selected = self.selected_object_keys_vec();
            if self.preview_overlay_open || self.details_overlay_open {
                return self
                    .selected_cloud_object()
                    .is_some_and(|o| t.keys == [o.key.clone()]);
            }
            return selected.len() == t.keys.len()
                && t.keys.iter().all(|key| selected.contains(key));
        }
        true
    }
    fn discover(&mut self, force: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.sharing.dialog.as_mut() else {
            return;
        };
        d.busy = true;
        d.error = None;
        d.progress = None;
        d.approved_public = false;
        let t = d.target.clone();
        let action = d.action;
        let services = self.services.clone();
        self.sharing.generation += 1;
        let generation = self.sharing.generation;
        let cache = self
            .sharing
            .cache
            .as_ref()
            .filter(|c| {
                !force
                    && c.owner == UploadAccount::from(&t.account)
                    && c.bucket == t.bucket
                    && c.at.elapsed() < Duration::from_secs(900)
            })
            .map(|c| (c.items.clone(), c.label.clone(), c.at));
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let preference = services.share_preference(&t.account, &t.bucket.name, None);
                    let direct = !force
                        && matches!(
                            action,
                            ShareAction::Copy | ShareAction::Markdown | ShareAction::Picture
                        )
                        && matches!(preference, Ok(Some(_)));
                    let domains = if direct {
                        None
                    } else {
                        Some(cache.map_or_else(
                            || {
                                services.share_domains(&t.account, &t.bucket).map(|v| {
                                    (
                                        v,
                                        chrono::Local::now().format("%H:%M:%S").to_string(),
                                        Instant::now(),
                                    )
                                })
                            },
                            Ok,
                        ))
                    };
                    (preference, domains)
                })
                .await;
            if let Err(e) = this.update_in(cx, |v, w, cx| {
                if generation != v.sharing.generation {
                    return;
                }
                let Some(d) = v.sharing.dialog.as_mut() else {
                    return;
                };
                d.busy = false;
                let (pref, domains) = result;
                let can_default = pref.is_ok()
                    && matches!(&domains,Some(Ok((list,_,_))) if list.is_empty())
                    && d.target.account.provider != ProviderKind::Qiniu;
                d.discovery_failed = matches!(&domains, Some(Err(_)));
                match pref {
                    Ok(pref) => {
                        if matches!(
                            pref,
                            Some(
                                ShareMode::Public(_)
                                    | ShareMode::Manual(_)
                                    | ShareMode::QiniuPrivate(_)
                            )
                        ) {
                            v.sharing.known.insert((
                                d.target.account.id.clone(),
                                d.target.bucket.name.clone(),
                            ));
                        }
                        d.preference = pref.clone();
                        d.mode = pref
                    }
                    Err(e) => d.error = Some(e),
                }
                match domains {
                    Some(Ok((items, label, at))) => {
                        for domain in &items {
                            let row = (
                                d.target.account.id.clone(),
                                d.target.bucket.name.clone(),
                                domain.host.to_ascii_lowercase(),
                            );
                            if domain.public {
                                v.sharing.restricted.remove(&row);
                            } else {
                                v.sharing.restricted.insert(row);
                            }
                        }
                        d.verified_at = Some(label.clone());
                        v.sharing.cache = Some(CachedDomains {
                            owner: UploadAccount::from(&d.target.account),
                            bucket: d.target.bucket.clone(),
                            at,
                            items: items.clone(),
                            label,
                        });
                        if items.iter().any(|i| i.refresh || i.public || i.private) {
                            v.sharing.known.insert((
                                d.target.account.id.clone(),
                                d.target.bucket.name.clone(),
                            ));
                        }
                        d.domains = items;
                    }
                    Some(Err(e)) => {
                        d.domains.clear();
                        d.verified_at = None;
                        d.mode = None;
                        d.error = Some(format!("域名查询失败。{e}"))
                    }
                    None => {}
                }
                if can_default && d.mode.is_none() {
                    d.mode = Some(ShareMode::Storage)
                }
                if d.mode.is_none() && d.domains.len() == 1 {
                    let first = &d.domains[0];
                    d.mode = if first.private {
                        Some(ShareMode::QiniuPrivate(first.host.clone()))
                    } else if first.public {
                        Some(ShareMode::Public(first.host.clone()))
                    } else {
                        None
                    };
                }
                if let Some(ShareMode::Manual(h)) = &d.mode {
                    d.manual.update(cx, |s, cx| s.set_value(h.clone(), w, cx));
                }
                if let Some(ShareMode::Manual(host)) = &d.mode
                    && v.sharing.restricted.contains(&(
                        d.target.account.id.clone(),
                        d.target.bucket.name.clone(),
                        host.to_ascii_lowercase(),
                    ))
                {
                    d.error = Some("此手填域名已知受限，请选择其他分享方式".into());
                    d.mode = None;
                }
                let direct = !force && d.error.is_none() && (d.preference.is_some() || can_default);
                if direct && matches!(action, ShareAction::Copy | ShareAction::Markdown) {
                    v.generate(w, cx)
                } else if direct && action == ShareAction::Picture {
                    v.prepare_screenshot(w, cx)
                }
                cx.notify()
            }) {
                eprintln!("[share] event=discovery_not_delivered {e}")
            }
        })
        .detach();
    }
}

#[cfg(test)]
impl WorkspaceView {
    pub(super) fn test_board_snapshot(&self) -> (i64, String, usize) {
        self.sharing.board.snapshot()
    }
}
