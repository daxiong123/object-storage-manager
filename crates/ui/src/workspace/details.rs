use object_storage_app::cloud::{DetailError, ObjectDetails, ShareMode};

use super::*;

#[derive(Default)]
pub(super) struct DetailsState {
    generation: u64,
    pending: bool,
    result: Option<Result<ObjectDetails, DetailError>>,
    last_good: Option<ObjectDetails>,
    sharing: Option<String>,
    changed: bool,
    metadata: bool,
    feedback: Option<String>,
    pub(super) previous_focus: Option<FocusHandle>,
}

fn detail_version_differs(a: Option<&str>, b: Option<&str>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.trim_matches('"') != b.trim_matches('"'))
}

type Snapshot = (Result<ObjectDetails, DetailError>, bool);

fn read_snapshot(
    account: &Account,
    bucket: &str,
    key: &str,
    previous: Option<&str>,
    mut read: impl FnMut(&Account, &str, &str) -> Result<ObjectDetails, DetailError>,
) -> Snapshot {
    let first = read(account, bucket, key);
    if let Ok(value) = &first
        && detail_version_differs(previous, value.etag.as_deref())
    {
        let second = read(account, bucket, key);
        let changed = second
            .as_ref()
            .is_ok_and(|next| detail_version_differs(value.etag.as_deref(), next.etag.as_deref()));
        (second, changed)
    } else {
        (first, false)
    }
}

impl DetailsState {
    fn snapshot_heading(&self) -> &'static str {
        if self.pending {
            "上次读取的属性 · 正在刷新"
        } else if self.result.as_ref().is_some_and(Result::is_err) {
            "上次读取的属性"
        } else {
            "已读取存储端属性"
        }
    }

    pub(super) fn reset_for_open(&mut self) {
        let generation = self.generation + 1;
        *self = Self {
            generation,
            ..Self::default()
        };
    }
}

impl WorkspaceView {
    pub(super) fn load_selected_object_details(&mut self, cx: &mut Context<Self>) {
        let Some((account, bucket)) = self.current_browse_target() else {
            return;
        };
        let Some(object) = self.selected_cloud_object().cloned() else {
            return;
        };
        let key = object.key;
        self.details.generation += 1;

        self.details.pending = true;
        self.details.changed = false;
        self.details.feedback = None;
        let generation = self.details.generation;
        let services = self.services.clone();
        let expected = key.clone();
        let target = account.clone();
        let previous = object.etag;
        let bucket_name = bucket.name;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ((result, changed), sharing) = cx
                .background_executor()
                .spawn(async move {
                    let sharing = match services.share_preference(&target, &bucket_name, None) {
                        Ok(Some(ShareMode::Storage)) => "存储端点签名".into(),
                        Ok(Some(ShareMode::QiniuPrivate(host))) => format!("{host} · 七牛私有签名"),
                        Ok(Some(ShareMode::Public(host))) => format!("{host} · 公开 CDN"),
                        Ok(Some(ShareMode::Manual(host))) => format!("{host} · 手动，未核验"),
                        Ok(None) => "尚未选择此空间的分享方式".into(),
                        Err(error) => format!("无法读取分享方式：{error}"),
                    };
                    let result = read_snapshot(
                        &target,
                        &bucket_name,
                        &key,
                        previous.as_deref(),
                        |a, b, k| services.object_details(a, b, k),
                    );
                    (result, sharing)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.settle_snapshot(
                    &account,
                    &expected,
                    generation,
                    (result, changed),
                    sharing,
                    cx,
                );
            });
        })
        .detach();
    }

    fn settle_snapshot(
        &mut self,
        account: &Account,
        expected: &str,
        generation: u64,
        (result, changed): Snapshot,
        sharing: String,
        cx: &mut Context<Self>,
    ) {
        if generation != self.details.generation
            || !self.details_overlay_open
            || self.selected_object_key.as_deref() != Some(expected)
            || !self
                .accounts
                .iter()
                .any(|live| remote_navigation::same_account_identity(live, account))
        {
            return;
        }
        self.details.changed = changed;
        self.details.sharing = Some(sharing);
        self.details.pending = false;
        eprintln!(
            "[objects] event=detail_settled success={} version_changed={changed}",
            result.is_ok()
        );
        if let Ok(value) = &result {
            self.details.last_good = Some(value.clone());
        } else if result.as_ref().is_err_and(|error| error.missing) {
            self.details.last_good = None;
        }
        self.details.result = Some(result);
        cx.notify();
    }
    pub(super) fn object_details_missing(&self) -> bool {
        self.details
            .result
            .as_ref()
            .is_some_and(|result| result.as_ref().is_err_and(|error| error.missing))
    }

    fn copy_metadata_value(&mut self, value: &str, cx: &mut Context<Self>) {
        self.cancel_pending_copy();
        self.details.feedback = Some(match object_storage_macos::copy_to_clipboard(value) {
            Ok(()) => "已复制元数据值".into(),
            Err(error) => format!("无法写入剪贴板：{error}"),
        });
        cx.notify();
    }

    pub(super) fn render_object_detail_body(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(object) = self.selected_cloud_object() else {
            return div().into_any_element();
        };
        let c = crate::theme::app_colors(theme.mode);
        let mut body = v_flex()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(tokens::gap_item())
            .id("detail-scroll")
            .debug_selector(|| "details-body".into())
            .overflow_y_scroll()
            .px(tokens::pad_sheet())
            .pt(tokens::pad_menu())
            .pb(tokens::pad_sheet());
        let location = self.current_browse_target();
        let fixed = [
            ("名称", display_name(&object.key).to_owned(), false),
            ("对象 Key", object.key.clone(), true),
            (
                "账号",
                location
                    .as_ref()
                    .map(|(account, _)| account.name.clone())
                    .unwrap_or_default(),
                false,
            ),
            (
                "空间",
                location
                    .as_ref()
                    .map(|(_, bucket)| bucket.name.clone())
                    .unwrap_or_default(),
                false,
            ),
            (
                "地域",
                location
                    .as_ref()
                    .and_then(|(_, bucket)| bucket.region.clone())
                    .unwrap_or_else(|| "未提供".into()),
                false,
            ),
        ];
        for (label, value, mono) in fixed {
            body = body.child(detail_row(theme, label, value, mono, None));
        }
        if let Some(Err(error)) = &self.details.result {
            let label = if error.missing {
                "对象已失效"
            } else {
                "未能读取存储端属性"
            };
            body = body
                .child(detail_heading(theme, label))
                .child(ui::field_error(theme, error.message.clone()));
        }
        if let Some(details) = self.details.last_good.as_ref() {
            let size = |bytes| format!("{}（{bytes} 字节）", format_size(bytes));
            let time =
                |value: Option<i64>| value.map(format_time).unwrap_or_else(|| "未提供".into());
            body = body
                .child(detail_heading(theme, self.details.snapshot_heading()))
                .child(detail_row(
                    theme,
                    "大小",
                    details.size.map(size).unwrap_or_else(|| "未提供".into()),
                    false,
                    None,
                ))
                .child(detail_row(
                    theme,
                    "修改时间",
                    time(details.modified_millis),
                    false,
                    None,
                ))
                .child(detail_row(
                    theme,
                    "上传时间",
                    time(details.uploaded_millis),
                    false,
                    None,
                ))
                .child(detail_row(
                    theme,
                    "ETag 或哈希",
                    details.etag.clone().unwrap_or_else(|| "未提供".into()),
                    true,
                    None,
                ));
            if self.details.changed {
                body = body.child(ui::status_dot_label(
                    theme,
                    c.warning,
                    "内容持续变化，请手动刷新",
                ));
            }
            let (headers, storage): (Vec<_>, Vec<_>) =
                details.fields.iter().partition(|(label, _)| {
                    matches!(
                        label.as_str(),
                        "Content-Type"
                            | "Content-Disposition"
                            | "Cache-Control"
                            | "Content-Encoding"
                            | "Expires"
                    )
                });
            body = body.child(detail_heading(theme, "存储状态"));
            for (label, value) in storage {
                body = body.child(detail_row(theme, label, value.clone(), false, None));
            }
            body = body.child(detail_heading(theme, "响应头")).child(
                div()
                    .text_size(tokens::caption())
                    .text_color(c.muted_foreground)
                    .child("CDN 可能另有缓存规则"),
            );
            for (label, value) in headers {
                body = body.child(detail_row(theme, label, value.clone(), true, None));
            }
            if !details.metadata.is_empty() {
                body = body.child(
                    ui::btn_ghost(
                        cx,
                        "detail-metadata",
                        if self.details.metadata {
                            "收起自定义元数据"
                        } else {
                            "展开自定义元数据"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.details.metadata = !this.details.metadata;
                        cx.notify();
                    })),
                );
                if self.details.metadata {
                    for (i, (label, value)) in details.metadata.iter().enumerate() {
                        let copy = value.clone();
                        let button = ui::btn_ghost_sm(cx, ("copy-metadata-value", i), "复制值")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_metadata_value(&copy, cx)
                            }));
                        body =
                            body.child(detail_row(theme, label, value.clone(), true, Some(button)));
                    }
                }
            }
        } else if !self.object_details_missing() {
            let label = if self.details.pending {
                "列表快照 · 正在读取存储端属性"
            } else {
                "列表快照"
            };
            body = body
                .child(detail_heading(theme, label))
                .child(detail_row(
                    theme,
                    "大小",
                    format!("{}（{} 字节）", format_size(object.size), object.size),
                    false,
                    None,
                ))
                .child(detail_row(
                    theme,
                    "修改时间",
                    if object.put_time_millis != 0 {
                        format_time(object.put_time_millis)
                    } else {
                        "未提供".into()
                    },
                    false,
                    None,
                ));
        }
        if let Some(feedback) = &self.details.feedback {
            body = body.child(div().text_size(tokens::caption()).child(feedback.clone()));
        }
        if let Some(sharing) = &self.details.sharing {
            body = body
                .child(detail_heading(theme, "分享与维护"))
                .child(detail_row(
                    theme,
                    "当前分享方式",
                    sharing.clone(),
                    false,
                    None,
                ));
        }
        body.into_any_element()
    }

    pub(super) fn render_object_detail_footer(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.selected_cloud_object().is_none() {
            return div().into_any_element();
        }
        let no_share = self.object_details_missing();
        ui::modal_footer(theme)
            .flex_shrink_0()
            .flex_wrap()
            .justify_between()
            .gap(tokens::gap_item())
            .child(
                ui::btn_ghost_sm(
                    cx,
                    "detail-refresh",
                    if self.details.pending {
                        "刷新中…"
                    } else {
                        "刷新属性"
                    },
                )
                .loading(self.details.pending)
                .disabled(self.details.pending)
                .on_click(cx.listener(|this, _, _, cx| this.load_selected_object_details(cx))),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(tokens::gap_compact())
                    .child(
                        ui::btn_secondary_sm(cx, "detail-copy-key", "复制对象 Key").on_click(
                            cx.listener(|this, _, window, cx| {
                                this.share_selected(super::sharing::ShareAction::Key, window, cx)
                            }),
                        ),
                    )
                    .child(
                        ui::btn_secondary_sm(cx, "detail-copy-link", "复制链接")
                            .disabled(no_share)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.share_selected(super::sharing::ShareAction::Copy, window, cx)
                            })),
                    )
                    .child(
                        ui::btn_secondary_sm(cx, "detail-other-link", "复制其他链接…")
                            .disabled(no_share)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.share_selected(super::sharing::ShareAction::Other, window, cx)
                            })),
                    )
                    .child(
                        ui::btn_secondary_sm(cx, "detail-purge-cdn", "刷新 CDN 缓存…")
                            .disabled(no_share)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.share_selected(super::sharing::ShareAction::Purge, window, cx)
                            })),
                    ),
            )
            .into_any_element()
    }
}

fn detail_heading(theme: &Theme, text: &'static str) -> gpui::Div {
    div()
        .pt(tokens::pad_ctrl())
        .text_size(tokens::label())
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme.foreground)
        .child(text)
}

fn detail_row(
    theme: &Theme,
    label: &str,
    value: String,
    mono: bool,
    button: Option<Button>,
) -> gpui::Div {
    let display = if mono && label == "对象 Key" {
        ui::middle_truncate_path(&value, 46)
    } else {
        value
    };
    let label_id = match label {
        "名称" => "name",
        "对象 Key" => "key",
        "ETag 或哈希" => "etag",
        _ => "other",
    };
    h_flex()
        .w_full()
        .min_w_0()
        .items_start()
        .gap(tokens::gap_item())
        .border_b_1()
        .border_color(theme.border)
        .pb(tokens::gap_compact())
        .text_size(tokens::body())
        .child(
            div()
                .flex_shrink_0()
                .w(tokens::layout(124.))
                .debug_selector(move || format!("detail-name-{label_id}"))
                .text_color(theme.muted_foreground)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(mono, |el| {
                    el.font_family(theme.mono_font_family.clone()).truncate()
                })
                .debug_selector(move || format!("detail-value-{label_id}"))
                .map(|el| {
                    #[cfg(test)]
                    let el = super::test_ui::observe(el, &display);
                    el
                })
                .child(display),
        )
        .when_some(button, |row, button| row.child(button))
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[gpui::test]
    fn details_refetch_only_once_and_discard_stale_responses(cx: &mut gpui::TestAppContext) {
        let (workspace, cx) = crate::workspace::test_ui::setup(cx, 1.);
        let account = Account {
            id: "dev".into(),
            name: "离线".into(),
            access_key: "mock".into(),
            provider: ProviderKind::Aliyun,
            created_at_millis: 1,
        };
        let key = "dir/中文 logo.png";
        let version = |s: &str| ObjectDetails {
            etag: Some(s.into()),
            ..Default::default()
        };
        let load = |mut responses: Vec<Result<ObjectDetails, DetailError>>| {
            let mut expected = responses.drain(..);
            let result = read_snapshot(&account, "assets", key, Some("V1"), |a, b, k| {
                assert!(remote_navigation::same_account_identity(a, &account));
                assert_eq!((b, k), ("assets", key));
                expected.next().expect("属性查询超过预期次数")
            });
            assert_eq!(expected.len(), 0);
            result
        };
        assert_eq!(
            load(vec![Ok(version("\"V1\""))]),
            (Ok(version("\"V1\"")), false)
        );
        let previous = ObjectDetails {
            size: Some(100),
            metadata: vec![("old".into(), "old".into())],
            ..version("V2")
        };
        let stable = load(vec![Ok(previous.clone()), Ok(version("V2"))]);
        assert_eq!(stable, (Ok(version("V2")), false));
        let changing = load(vec![Ok(previous), Ok(version("V3"))]);
        assert_eq!(changing, (Ok(version("V3")), true));
        let failure = |missing| {
            Err(DetailError {
                missing,
                message: if missing { "404" } else { "403" }.into(),
            })
        };
        let refused = load(vec![Ok(version("V2")), failure(false)]);
        assert_eq!(refused, (failure(false), false));
        let gone = load(vec![failure(true)]);
        cx.update(|_, cx| {
            workspace.update(cx, |v, cx| {
                v.accounts = vec![account.clone()];
                v.details_overlay_open = true;
                v.selected_object_key = Some(key.into());
                v.details.reset_for_open();
                let generation = v.details.generation;
                let apply =
                    |v: &mut WorkspaceView, result: Snapshot, cx: &mut Context<WorkspaceView>| {
                        v.settle_snapshot(&account, key, generation, result, "限时".into(), cx);
                    };
                apply(v, changing, cx);
                assert!(v.details.changed);
                assert_eq!(v.details.last_good, Some(version("V3")));
                apply(v, stable, cx);
                assert!(!v.details.changed);
                assert_eq!(v.details.last_good, Some(version("V2")));
                apply(v, refused, cx);
                assert_eq!(v.details.last_good, Some(version("V2")));
                assert_eq!(v.details.snapshot_heading(), "上次读取的属性");
                assert!(!v.object_details_missing());
                apply(v, gone, cx);
                assert!(v.details.last_good.is_none());
                assert!(v.object_details_missing());
                for phase in ["关闭", "改选", "新请求"] {
                    v.details_overlay_open = phase != "关闭";
                    v.selected_object_key =
                        Some(if phase == "改选" { "dir/other" } else { key }.into());
                    if phase == "新请求" {
                        v.details.generation += 1;
                    }
                    v.details.pending = true;
                    v.details.sharing = Some("新状态".into());
                    apply(v, (Ok(version("迟到")), false), cx);
                    assert!(v.details.pending);
                    assert!(v.object_details_missing());
                    assert!(v.details.last_good.is_none());
                    assert_eq!(v.details.sharing.as_deref(), Some("新状态"));
                }
            })
        });
    }
}

#[cfg(test)]
#[gpui::test]
fn detail_footer_stays_visible_and_technical_rows_line_up(cx: &mut gpui::TestAppContext) {
    use super::{advanced_search::write_fixture::SearchCloud, test_ui as h};
    let (workspace, cx) = h::setup(cx, 1.4);
    let key = format!("assets/{}/封面.png", "中文/".repeat(36));
    let cloud = SearchCloud::new(&[]);
    let mono = cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            cloud.setup(v, &[&key], cx);
            v.advanced_search = None;
            v.details_overlay_open = true;
            v.details.metadata = true;
            let info = ObjectDetails {
                etag: Some("etag-123".into()),
                metadata: (0..18)
                    .map(|i| (format!("x-{i}"), format!("value-{i}")))
                    .collect(),
                ..Default::default()
            };
            v.details.last_good = Some(info.clone());
            v.details.result = Some(Ok(info));
            cx.notify();
            cx.theme().mono_font_family.clone()
        })
    });
    h::draw(cx);
    let ids = [
        "detail-refresh",
        "detail-copy-key",
        "detail-copy-link",
        "detail-other-link",
        "detail-purge-cdn",
    ];
    let before = h::footer(cx, "details-body", &ids);
    let mut lefts = None;
    for (label, value) in [
        ("detail-name-name", "detail-value-name"),
        ("detail-name-key", "detail-value-key"),
        ("detail-name-etag", "detail-value-etag"),
    ] {
        let a = h::bounds(cx, label);
        let b = h::bounds(cx, value);
        assert!((a.size.width - tokens::layout(124.)).abs() <= px(0.5));
        assert_eq!(
            *lefts.get_or_insert((a.left(), b.left())),
            (a.left(), b.left())
        );
    }
    let labels = h::labels();
    for text in [
        ui::middle_truncate_path(&key, 46),
        "etag-123".into(),
        "value-17".into(),
    ] {
        assert!(
            labels
                .iter()
                .any(|l| l.text == text && l.font.as_ref() == Some(&mono)),
            "{text}"
        );
    }
    assert!(
        labels
            .iter()
            .any(|l| l.text == "封面.png" && l.font.is_none())
    );
    let start = h::bounds(cx, "detail-value-name");
    h::scroll(cx, "details-body", -2500.);
    assert!(h::bounds(cx, "detail-value-name").top() < start.top());
    assert_eq!(h::footer(cx, "details-body", &ids), before);
    cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            v.details.pending = true;
            cx.notify();
        })
    });
    h::draw(cx);
    h::assert_loading(cx);
    assert_eq!(h::control(cx, "detail-refresh").disabled(), Some(true));
    h::press(cx, "detail-refresh");
    cx.update(|_, cx| {
        workspace.update(cx, |v, cx| {
            assert_eq!(v.details.generation, 0);
            v.details.pending = false;
            v.details.last_good = None;
            v.details.result = Some(Err(DetailError {
                missing: true,
                message: "对象不存在，请核对原始路径。".repeat(45),
            }));
            cx.notify();
        })
    });
    h::draw(cx);
    assert_eq!(h::footer(cx, "details-body", &ids), before);
    for id in &ids[2..] {
        assert_eq!(h::control(cx, *id).disabled(), Some(true));
        h::press(cx, *id);
    }
    h::press(cx, "detail-copy-key");
    workspace.read_with(cx, |v, _| {
        assert!(!v.sharing.open());
        assert_eq!(v.test_board_snapshot(), (1, key, 1));
    });
    assert!(cloud.server.take_requests().is_empty());
}
