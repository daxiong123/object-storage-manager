use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum UploadedChange {
    Removed,
    Replaced,
    Credentials,
    Unconfirmed,
}

impl UploadedChange {
    fn description(self) -> &'static str {
        match self {
            Self::Removed => "这次上传的对象已删除、移动或改名。请在对象列表核对当前位置。",
            Self::Replaced => "此路径已有新的写入。请在对象列表核对当前对象后分享。",
            Self::Credentials => "上传账号的凭据已变更。请用当前账号重新核对对象。",
            Self::Unconfirmed => "此路径的写操作结果待确认。请先刷新对象列表核对。",
        }
    }
}

fn same_object(left: &UploadedObject, right: &UploadedObject) -> bool {
    left.account == right.account
        && left.bucket == right.bucket
        && left.key == right.key
        && !matches!((&left.region, &right.region), (Some(a), Some(b)) if a != b)
}

fn settlement_path(upload: &UploadedObject) -> (&str, &str, &str) {
    (&upload.account.id, &upload.bucket, &upload.key)
}

fn replaced_uploads<'a>(
    previous: impl Iterator<Item = &'a UploadedObject>,
    settled: &[UploadedObject],
) -> Vec<TransferId> {
    // 结算事件按云端完成被确认的顺序交付，入队 ID 不能用于排序。
    let mut by_path: HashMap<_, Vec<&UploadedObject>> = HashMap::new();
    let mut earlier = Vec::new();
    for upload in settled.iter().rev() {
        let newer = by_path.entry(settlement_path(upload)).or_default();
        if newer
            .iter()
            .any(|prev| same_object(prev, upload) && prev.task_id != upload.task_id)
        {
            earlier.push(upload.task_id);
        }
        newer.push(upload);
    }
    earlier.extend(previous.filter_map(|old| {
        by_path
            .get(&settlement_path(old))
            .is_some_and(|recent| {
                recent
                    .iter()
                    .any(|new| new.task_id != old.task_id && same_object(new, old))
            })
            .then_some(old.task_id)
    }));
    earlier
}

impl WorkspaceView {
    pub(in crate::workspace) fn upload_row_change(&self, id: TransferId) -> Option<&'static str> {
        self.sharing
            .uploaded_changes
            .get(&id)
            .copied()
            .map(UploadedChange::description)
    }

    pub(in crate::workspace) fn record_upload_settlements(&mut self, settled: &[UploadedObject]) {
        if settled.is_empty() {
            return;
        }
        for id in replaced_uploads(
            self.transfers
                .iter()
                .filter_map(|task| task.uploaded.as_ref()),
            settled,
        ) {
            self.sharing
                .uploaded_changes
                .entry(id)
                .or_insert(UploadedChange::Replaced);
        }
    }

    fn record_upload_change(
        &mut self,
        account_id: &str,
        bucket: Option<&str>,
        keys: Option<&[String]>,
        change: UploadedChange,
    ) {
        if keys.is_some_and(<[_]>::is_empty) {
            return;
        }
        let keys = keys.map(|keys| keys.iter().map(String::as_str).collect::<HashSet<_>>());
        let matches_location = |id: &str, space: &str, key: &str| {
            id == account_id
                && bucket.is_none_or(|bucket| bucket == space)
                && keys.as_ref().is_none_or(|keys| keys.contains(key))
        };
        let in_flight = self.sharing.dialog.as_ref().and_then(|dialog| {
            let id = dialog.uploaded_origin?;
            let target = &dialog.target;
            target
                .keys
                .first()
                .filter(|key| matches_location(&target.account.id, &target.bucket.name, key))
                .map(|_| id)
        });
        let ids = self
            .engine
            .snapshot()
            .into_iter()
            .filter_map(|task| task.uploaded)
            .filter(|upload| matches_location(&upload.account.id, &upload.bucket, &upload.key))
            .map(|upload| upload.task_id)
            .chain(in_flight);
        for id in ids {
            if matches!(change, UploadedChange::Credentials) {
                self.sharing.uploaded_changes.insert(id, change);
            } else {
                self.sharing.uploaded_changes.entry(id).or_insert(change);
            }
        }
    }

    pub(in crate::workspace) fn record_uploaded_paths_removed(
        &mut self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) {
        self.record_upload_change(account, Some(bucket), Some(keys), UploadedChange::Removed);
    }

    pub(in crate::workspace) fn record_uploaded_paths_replaced(
        &mut self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) {
        self.record_upload_change(account, Some(bucket), Some(keys), UploadedChange::Replaced);
    }

    pub(in crate::workspace) fn record_uploaded_paths_unconfirmed(
        &mut self,
        account: &str,
        bucket: &str,
        keys: &[String],
    ) {
        self.record_upload_change(
            account,
            Some(bucket),
            Some(keys),
            UploadedChange::Unconfirmed,
        );
    }

    pub(super) fn invalidate_uploaded_identity(&mut self, account: &str) {
        self.record_upload_change(account, None, None, UploadedChange::Credentials);
    }

    pub(super) fn upload_target_ref(&self, upload: &UploadedObject) -> Option<Target> {
        let account = self
            .accounts
            .iter()
            .find(|account| UploadAccount::from(*account) == upload.account)?
            .clone();
        let bucket = Bucket {
            name: upload.bucket.clone(),
            kind: account.provider,
            region: upload.region.clone(),
        };
        Some(Target {
            account,
            bucket,
            keys: vec![upload.key.clone()],
        })
    }

    pub(in crate::workspace) fn upload_success_actions(
        &self,
        task: &TransferTask,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut container = v_flex().w_full().min_w_0().gap(tokens::gap_tight());
        if let Some(upload) = task.uploaded.as_ref().filter(|_| !task.is_text_save) {
            let theme = cx.theme().clone();
            let c = crate::theme::app_colors(theme.mode);
            let reason = self.upload_row_change(upload.task_id);
            let target_available = self.upload_target_ref(upload).is_some();
            let link_disabled = reason.is_some() || !target_available;
            let notice = reason.or((!target_available).then_some("上传账号已变更，无法分享原记录"));
            if let Some(reason) = notice {
                container = container.child(ui::status_dot_label(&theme, c.warning, reason));
            }
            let menu_open = self.transfer_panel.upload_menu == Some(task.id);
            let link_upload = upload.clone();
            let locate_upload = upload.clone();
            let task_id = task.id;
            let row = h_flex()
                .items_center()
                .gap(tokens::gap_compact())
                .flex_wrap()
                .child(
                    ui::btn_ghost_sm(cx, ("result-link", task.id.0 as usize), "复制链接")
                        .disabled(link_disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(reason) = this.upload_row_change(link_upload.task_id) {
                                this.cancel_pending_copy();
                                this.share_notice(true, reason, cx);
                                return;
                            }
                            if let Some(target) = this.upload_target_ref(&link_upload) {
                                this.open_uploaded_share(
                                    target,
                                    link_upload.task_id,
                                    ShareAction::Copy,
                                    window,
                                    cx,
                                );
                            } else {
                                this.cancel_pending_copy();
                                this.share_notice(true, "上传账号已变更，无法分享原记录", cx);
                            }
                        })),
                )
                .child(
                    ui::btn_ghost_sm(cx, ("result-locate", task.id.0 as usize), "在云端显示")
                        .disabled(link_disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.transfer_panel.upload_menu = None;
                            if let Some(reason) = this.upload_row_change(locate_upload.task_id) {
                                this.share_notice(true, reason, cx);
                                return;
                            }
                            let Some(target) = this.upload_target_ref(&locate_upload) else {
                                this.share_notice(true, "上传账号已变更，无法定位原记录", cx);
                                return;
                            };
                            if this.transfers_expanded {
                                this.dismiss_transfers(window, cx);
                            }
                            this.locate_remote_object(
                                target.account,
                                target.bucket,
                                locate_upload.key.clone(),
                                window,
                                cx,
                            );
                        })),
                )
                .child(
                    ui::btn_ghost_sm(cx, ("result-more", task.id.0 as usize), "⋯")
                        .accessibility_label("更多上传操作")
                        .aria_expanded(menu_open)
                        .tooltip("更多上传操作")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.transfer_panel.upload_menu =
                                if this.transfer_panel.upload_menu == Some(task_id) {
                                    None
                                } else {
                                    Some(task_id)
                                };
                            cx.notify();
                        })),
                );
            if menu_open {
                let raw_key = upload.key.clone();
                let md_upload = upload.clone();
                let other_upload = upload.clone();
                let inline_menu = h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap(tokens::gap_compact())
                    .p(tokens::pad_menu())
                    .rounded(tokens::radius())
                    .bg(c.surface_subtle)
                    .border_1()
                    .border_color(c.border)
                    .child(
                        ui::btn_ghost_sm(cx, ("result-key", task.id.0 as usize), "复制对象 Key")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.transfer_panel.upload_menu = None;
                                this.copy_plain_text(&raw_key, cx);
                            })),
                    )
                    .child(
                        ui::btn_ghost_sm(
                            cx,
                            ("result-markdown", task.id.0 as usize),
                            "复制为 Markdown",
                        )
                        .disabled(link_disabled)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.transfer_panel.upload_menu = None;
                                if let Some(reason) = this.upload_row_change(md_upload.task_id) {
                                    this.cancel_pending_copy();
                                    this.share_notice(true, reason, cx);
                                    return;
                                }
                                if let Some(target) = this.upload_target_ref(&md_upload) {
                                    this.open_uploaded_share(
                                        target,
                                        md_upload.task_id,
                                        ShareAction::Markdown,
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )),
                    )
                    .child(
                        ui::btn_ghost_sm(
                            cx,
                            ("result-other-link", task.id.0 as usize),
                            "复制其他链接…",
                        )
                        .disabled(link_disabled)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.transfer_panel.upload_menu = None;
                                if let Some(reason) = this.upload_row_change(other_upload.task_id) {
                                    this.cancel_pending_copy();
                                    this.share_notice(true, reason, cx);
                                    return;
                                }
                                if let Some(target) = this.upload_target_ref(&other_upload) {
                                    this.open_uploaded_share(
                                        target,
                                        other_upload.task_id,
                                        ShareAction::Other,
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )),
                    );
                container = container.child(row).child(inline_menu);
                return container;
            }
            container = container.child(row);
        }
        container
    }

    fn open_uploaded_share(
        &mut self,
        target: Target,
        id: TransferId,
        action: ShareAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sharing.open() || self.pending_prompt.is_some() {
            return;
        }
        self.open_share(target, action, false, window, cx);
        if let Some(dialog) = self.sharing.dialog.as_mut() {
            dialog.uploaded_origin = Some(id);
        }
    }

    pub(super) fn render_uploaded(
        &self,
        d: &Dialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let t = d.target.clone();
        let Some(&id) = d.uploaded_origin.as_ref() else {
            return (div().child("无法核对这条上传记录").into_any_element(), None);
        };
        let key = t.keys[0].clone();
        let raw = key.clone();
        let changed = self.upload_row_change(id);
        let body = v_flex()
            .gap(tokens::gap_group())
            .child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(tokens::body())
                    .whitespace_normal()
                    .child(format!("{} / {} / {}", t.account.name, t.bucket.name, key)),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .text_size(tokens::caption())
                    .child(
                        changed.unwrap_or("链接指向此路径当前的内容。文件被替换后，内容可能不同。"),
                    ),
            )
            .into_any_element();
        let mut footer = ui::modal_footer(theme)
            .flex_shrink_0()
            .flex_wrap()
            .justify_end()
            .gap(tokens::gap_item())
            .child(
                ui::btn_secondary_sm(cx, "uploaded-key", "复制对象 Key").on_click(cx.listener(
                    move |v, _, w, cx| {
                        v.close_share(w, cx);
                        v.copy_plain_text(&raw, cx)
                    },
                )),
            );
        for (id_label, label, action) in [
            ("uploaded-md", "复制为 Markdown", ShareAction::Markdown),
            ("uploaded-custom", "复制其他链接…", ShareAction::Other),
        ] {
            let target = t.clone();
            footer = footer.child(
                ui::btn_secondary_sm(cx, id_label, label)
                    .disabled(changed.is_some())
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.close_share(w, cx);
                        if let Some(reason) = v.upload_row_change(id) {
                            v.cancel_pending_copy();
                            v.share_notice(true, reason, cx);
                        } else {
                            v.open_uploaded_share(target.clone(), id, action, w, cx);
                        }
                    })),
            );
        }
        let footer = footer
            .child(
                ui::btn_primary(cx, "uploaded-locate", "在云端显示")
                    .disabled(changed.is_some())
                    .on_click(cx.listener(move |v, _, w, cx| {
                        v.close_share(w, cx);
                        if let Some(reason) = v.upload_row_change(id) {
                            v.share_notice(true, reason, cx);
                            return;
                        }
                        if v.transfers_expanded {
                            v.dismiss_transfers(w, cx)
                        }
                        v.locate_remote_object(
                            t.account.clone(),
                            t.bucket.clone(),
                            key.clone(),
                            w,
                            cx,
                        )
                    })),
            )
            .into_any_element();
        (body, Some(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, ak: &str) -> Account {
        Account {
            id: id.into(),
            provider: ProviderKind::Qiniu,
            access_key: ak.into(),
            name: "测试账号".into(),
            created_at_millis: 1,
        }
    }

    fn upload(id: u64, account: &Account, bucket: &str, region: &str, key: &str) -> UploadedObject {
        UploadedObject {
            task_id: TransferId(id),
            account: UploadAccount::from(account),
            bucket: bucket.into(),
            region: Some(region.into()),
            key: key.into(),
            single: true,
        }
    }

    #[test]
    fn repeated_path_invalidates_only_earlier_confirmed_tasks() {
        let primary = account("owner", "AK-a");
        let other = account("other", "AK-b");
        let prior = [
            upload(26, &primary, "bucket", "z0", "dir/x.png"),
            upload(27, &other, "bucket", "z0", "dir/x.png"),
            upload(28, &primary, "other", "z0", "dir/x.png"),
            upload(29, &primary, "bucket", "z0", "second/x.png"),
            upload(30, &primary, "bucket", "z2", "dir/x.png"),
            upload(31, &account("owner", "AK-new"), "bucket", "z0", "dir/x.png"),
        ];
        let settled = [
            upload(40, &primary, "bucket", "z0", "dir/x.png"),
            upload(8, &primary, "bucket", "z0", "dir/x.png"),
        ];
        assert_eq!(
            replaced_uploads(prior.iter(), &settled),
            [TransferId(40), TransferId(26)]
        );
    }

    #[gpui::test]
    fn upload_dialog_detects_replacement_and_removal_after_it_opens(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let services = Arc::new(AppServices::open_at(":memory:").unwrap());
        let mut view = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let workspace = cx.new(|cx| WorkspaceView::for_test(services, cx));
            view = Some(workspace.clone());
            gpui_component::Root::new(workspace, window, cx)
        });
        let view = view.unwrap();
        cx.run_until_parked();
        cx.update(|window, cx| {
            view.update(cx, |workspace, cx| {
                let owner = account("owner", "AK-a");
                let first = upload(9, &owner, "assets", "z0", "dir/x.png");
                let later = upload(7, &owner, "assets", "z0", "dir/x.png");
                workspace.accounts = vec![owner];
                let target = workspace.upload_target_ref(&first).unwrap();
                workspace.open_uploaded_share(
                    target,
                    first.task_id,
                    ShareAction::Uploaded,
                    window,
                    cx,
                );
                assert!(workspace.current_target(workspace.sharing.dialog.as_ref().unwrap()));
                workspace.record_upload_settlements(&[first, later]);
                let dialog = workspace.sharing.dialog.as_ref().unwrap();
                assert!(!workspace.current_target(dialog));
                // 失效记录仍保留原始 Key，独立的 Key 复制入口不生成链接。
                assert_eq!(dialog.target.keys, ["dir/x.png"]);
                assert!(
                    workspace
                        .upload_row_change(TransferId(9))
                        .unwrap()
                        .contains("新的写入")
                );
                assert!(workspace.upload_row_change(TransferId(7)).is_none());
                // 旧记录已从列表清除时，在途弹层仍需感知对原路径的已知删除。
                workspace.close_share(window, cx);
                let fresh = upload(7, &workspace.accounts[0], "assets", "z0", "dir/x.png");
                let target = workspace.upload_target_ref(&fresh).unwrap();
                workspace.open_uploaded_share(
                    target,
                    fresh.task_id,
                    ShareAction::Uploaded,
                    window,
                    cx,
                );
                workspace.record_uploaded_paths_removed("another", "assets", &["dir/x.png".into()]);
                workspace.record_uploaded_paths_removed(
                    "owner",
                    "assets",
                    &["second/x.png".into()],
                );
                assert!(workspace.current_target(workspace.sharing.dialog.as_ref().unwrap()));
                workspace.record_uploaded_paths_removed("owner", "assets", &["dir/x.png".into()]);
                assert!(!workspace.current_target(workspace.sharing.dialog.as_ref().unwrap()));
                assert!(
                    workspace
                        .upload_row_change(TransferId(7))
                        .unwrap()
                        .contains("已删除")
                );
            })
        });
    }
    #[gpui::test]
    fn upload_success_actions_keep_more_inline_and_disable_stale_links(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::workspace::{test_ui as h, transfers::tests::item};
        let (workspace, cx) = h::setup(cx, 1.);
        cx.simulate_resize(gpui::size(px(1100.), px(800.)));
        let owner = account("primary", "mock");
        let key = "原目录/长中文 logo (1).png";
        let first = upload(1, &owner, "assets", "z0", key);
        let second = upload(2, &owner, "assets", "z2", "dir/second.png");
        let generation = cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.accounts = vec![owner.clone(), account("other", "other-mock")];
                v.selected_account_id = Some("other".into());
                v.transfers = [
                    first.clone(),
                    second.clone(),
                    upload(3, &owner, "assets", "z0", "notes.txt"),
                ]
                .into_iter()
                .map(|upload| {
                    let mut task = item(upload.task_id.0, "images", TransferState::Completed);
                    task.kind = TransferKind::Upload {
                        account_id: owner.id.clone(),
                        bucket: "assets".into(),
                        key: upload.key.clone(),
                        source: "sample".into(),
                    };
                    task.is_text_save = task.id == TransferId(3);
                    task.uploaded = Some(upload);
                    task
                })
                .collect();
                v.transfer_panel.expanded.insert("images".into());
                v.transfer_panel.update(&v.transfers);
                v.toggle_transfers(w, cx);
                v.browse_generation
            })
        });
        h::draw(cx);
        for id in ["result-link", "result-locate", "result-more"] {
            for i in [1usize, 2] {
                assert!(h::visible(cx, (id, i)), "{id} {i}");
            }
            assert!(!h::visible(cx, (id, 3usize)));
        }
        for (id, expanded) in [(1usize, Some(1usize)), (2, Some(2)), (2, None)] {
            h::press(cx, ("result-more", id));
            for item in [1usize, 2] {
                for kind in ["result-key", "result-markdown", "result-other-link"] {
                    assert_eq!(
                        h::visible(cx, (kind, item)),
                        expanded == Some(item),
                        "{kind} {item}"
                    );
                }
            }
            workspace.read_with(cx, |v, _| assert!(!v.sharing.open()));
        }
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.record_upload_settlements(&[UploadedObject {
                    task_id: TransferId(10),
                    ..first
                }]);
                assert!(v.upload_row_change(TransferId(1)).is_some());
                assert!(v.upload_row_change(TransferId(2)).is_none());
                cx.notify();
            })
        });
        h::draw(cx);
        h::press(cx, ("result-more", 1usize));
        for kind in [
            "result-link",
            "result-locate",
            "result-markdown",
            "result-other-link",
        ] {
            assert_eq!(h::control(cx, (kind, 1usize)).disabled(), Some(true));
            h::press(cx, (kind, 1usize));
            workspace.read_with(cx, |v, _| {
                assert!(!v.sharing.open());
                assert_eq!(v.browse_generation, generation);
                assert_eq!(v.sharing.board.snapshot(), (0, String::new(), 0));
            });
        }
        h::press(cx, ("result-key", 1usize));
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                assert_eq!(v.sharing.board.snapshot(), (1, key.into(), 1));
                assert!(v.transfer_panel.upload_menu.is_none() && !v.sharing.open());
                assert_eq!(v.selected_account_id.as_deref(), Some("other"));
                v.accounts[0].access_key = "rebound".into();
                cx.notify();
            })
        });
        h::draw(cx);
        assert_eq!(
            h::control(cx, ("result-link", 2usize)).disabled(),
            Some(true)
        );
        assert_eq!(
            h::control(cx, ("result-locate", 2usize)).disabled(),
            Some(true)
        );
    }
}
