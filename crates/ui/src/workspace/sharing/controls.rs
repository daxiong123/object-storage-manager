use super::*;

impl WorkspaceView {
    pub(in crate::workspace) fn render_sharing(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(dialog) = &self.sharing.dialog else {
            return div().into_any_element();
        };
        let title = match dialog.action {
            ShareAction::Copy => "复制链接",
            ShareAction::Other => "复制其他链接",
            ShareAction::Key => "复制对象 Key",
            ShareAction::Markdown => "复制 Markdown",
            ShareAction::Manage => "分享域名",
            ShareAction::Purge => "刷新 CDN 缓存",
            ShareAction::History => "CDN 刷新记录",
            ShareAction::Picture => "上传剪贴板图片",
            ShareAction::Uploaded => "上传结果",
        };
        let uploading_picture = dialog.action == ShareAction::Picture && self.uploading;
        let close = ui::icon_button("share-close", Icon::new(IconName::Close), "取消")
            .disabled(uploading_picture)
            .on_click(cx.listener(|this, _, window, cx| this.close_share(window, cx)));
        let (body, footer) = match dialog.action {
            ShareAction::Purge | ShareAction::History => self.render_purge(dialog, theme, cx),
            ShareAction::Picture => self.render_picture(dialog, theme, cx),
            ShareAction::Uploaded => self.render_uploaded(dialog, theme, cx),
            _ => self.render_modes(dialog, theme, cx),
        };
        let target = &dialog.target;
        let owner = format!(
            "{} · {} / {}",
            target.account.provider.display_name(),
            target.account.name,
            target.bucket.name
        );
        let head = ui::modal_header(theme, title, close);
        let status = if dialog.busy {
            Some(match dialog.progress {
                Some((done, total)) => format!("正在生成链接 · {done} / {total}"),
                None => "正在处理…".to_owned(),
            })
        } else {
            None
        };
        overlay::fade_in(
            "sharing-dialog",
            overlay::sheet_mask(theme)
                .occlude()
                .key_context("Sharing")
                .track_focus(&self.sharing.focus)
                .tab_group()
                .focus_trap("sharing-dialog-focus", &self.sharing.focus)
                .on_action(
                    cx.listener(|this, _: &crate::actions::DismissSharing, window, cx| {
                        let uploading_picture =
                            this.sharing.dialog.as_ref().is_some_and(|dialog| {
                                dialog.action == ShareAction::Picture && this.uploading
                            });
                        if !uploading_picture {
                            this.close_share(window, cx);
                        }
                    }),
                )
                .child(
                    overlay::surface(theme)
                        .debug_selector(|| "sharing-sheet".into())
                        .w_full()
                        .max_w(px(600.))
                        .overflow_hidden()
                        .child(head)
                        .child(
                            v_flex()
                                .id("sharing-content")
                                .debug_selector(|| "sharing-body".into())
                                .w_full()
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .px(tokens::pad_sheet())
                                .pt(tokens::pad_menu())
                                .pb(tokens::pad_sheet())
                                .gap(tokens::gap_item())
                                .when(
                                    !matches!(
                                        dialog.action,
                                        ShareAction::Purge | ShareAction::History
                                    ),
                                    |section| section.child(ui::field_label(theme, owner)),
                                )
                                .when_some(status, |section, status| {
                                    section.child(
                                        h_flex()
                                            .gap(tokens::gap_compact())
                                            .items_center()
                                            .child(Spinner::new().with_size(Size::Small))
                                            .child(ui::field_hint(theme, status)),
                                    )
                                })
                                .when_some(dialog.error.clone(), |section, message| {
                                    section.child(
                                        div()
                                            .id("sharing-error")
                                            .role(gpui::Role::Status)
                                            .child(ui::field_error(theme, message)),
                                    )
                                })
                                .child(body),
                        )
                        .when_some(footer, |surface, footer| surface.child(footer)),
                ),
        )
        .into_any_element()
    }

    fn select_share_mode(&mut self, mode: ShareMode, cx: &mut Context<Self>) {
        if let Some(dialog) = self.sharing.dialog.as_mut()
            && !dialog.busy
        {
            dialog.mode = Some(mode);
            dialog.approved_public = false;
            dialog.results.clear();
            dialog.expires = None;
            dialog.error = None;
            cx.notify();
        }
    }

    pub(super) fn render_modes(
        &self,
        dialog: &Dialog,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<AnyElement>) {
        let c = crate::theme::app_colors(theme.mode);
        let mut form = v_flex().w_full().min_w_0().gap(tokens::gap_item());
        if !dialog.results.is_empty() {
            let success = dialog
                .results
                .iter()
                .filter(|result| result.is_ok())
                .count();
            let failed = dialog.results.len() - success;
            form = form
                .child(ui::field_label(
                    theme,
                    format!("已生成 {success} 项 · 失败 {failed} 项"),
                ))
                .child(ui::field_hint(
                    theme,
                    "核对失败的对象。选择下一步前，剪贴板保持原样。",
                ));
            for (ix, result) in dialog.results.iter().enumerate() {
                if let Err(error) = result {
                    let key = dialog
                        .target
                        .keys
                        .get(ix)
                        .map(String::as_str)
                        .unwrap_or("未知对象");
                    form = form.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .whitespace_normal()
                            .font_family(theme.mono_font_family.clone())
                            .text_size(tokens::label())
                            .map(|el| {
                                let text = format!("{key} · {error}");
                                #[cfg(test)]
                                let el = crate::workspace::test_ui::observe(el, &text);
                                el.debug_selector(move || format!("sharing-failure-{ix}"))
                                    .child(text)
                            }),
                    );
                }
            }
            let footer = ui::modal_footer(theme)
                .flex_shrink_0()
                .flex_wrap()
                .justify_end()
                .gap(tokens::gap_item())
                .child(
                    ui::btn_secondary(cx, "share-failed-cancel", "取消")
                        .disabled(dialog.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.close_share(window, cx))),
                )
                .child(
                    ui::btn_secondary(
                        cx,
                        "share-failed-retry",
                        if dialog.busy {
                            "重试中…"
                        } else if failed > 0 {
                            "重试失败项"
                        } else {
                            "重新复制"
                        },
                    )
                    .loading(dialog.busy)
                    .disabled(dialog.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.retry_links(failed == 0, window, cx)
                    })),
                )
                .when(success > 0 && failed > 0, |row| {
                    row.child(
                        ui::btn_primary(
                            cx,
                            "share-copy-successful",
                            if dialog.busy {
                                "复制中…".to_owned()
                            } else {
                                format!("仅复制成功的 {success} 项")
                            },
                        )
                        .loading(dialog.busy)
                        .disabled(dialog.busy)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.retry_links(true, window, cx)),
                        ),
                    )
                })
                .into_any_element();
            return (form.into_any_element(), Some(footer));
        }
        let count = dialog.target.keys.len();
        if count > 0 && dialog.action != ShareAction::Picture {
            let target = if count == 1 {
                ui::middle_truncate_path(&dialog.target.keys[0], 56)
            } else {
                format!("{count} 个对象")
            };
            form = form.child(
                div()
                    .font_family(theme.mono_font_family.clone())
                    .text_size(tokens::caption())
                    .text_color(c.faint_foreground)
                    .truncate()
                    .child(target),
            );
        }
        if dialog.discovery_failed {
            form = form.child(ui::field_hint(
                theme,
                if dialog.action == ShareAction::Manage {
                    "尚未核实域名。请重新核对后保存，现有分享设置保持不变。"
                } else {
                    "重新核对，或仅为本次操作选择其他方式。现有分享设置保持不变。"
                },
            ));
        }
        let availability = match (&dialog.verified_at, dialog.busy, dialog.domains.is_empty()) {
            (_, true, _) => "正在核对域名…".to_owned(),
            (Some(time), false, true) => format!("未找到绑定的候选域名 · 核对于 {time}"),
            (Some(time), false, false) => format!("候选核对时间 {time}"),
            _ => "尚未取得可用的候选域名".to_owned(),
        };
        form = form.child(
            h_flex()
                .w_full()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(tokens::gap_compact())
                .child(
                    v_flex()
                        .min_w_0()
                        .child(ui::field_label(theme, "域名与访问方式"))
                        .child(ui::field_hint(theme, availability)),
                )
                .child(
                    ui::btn_secondary_sm(
                        cx,
                        "share-reload-domains",
                        if dialog.busy {
                            "核对中…"
                        } else {
                            "重新核对"
                        },
                    )
                    .loading(dialog.busy)
                    .disabled(dialog.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.discover(true, window, cx))),
                ),
        );
        let mut options = v_flex().w_full().min_w_0().gap(tokens::gap_compact());
        for (i, domain) in dialog.domains.iter().enumerate() {
            if domain.public {
                let mode = ShareMode::Public(domain.host.clone());
                let selected = dialog.mode.as_ref() == Some(&mode);
                options = options.child(share_radio_row(
                    theme,
                    ("share-public", i),
                    &domain.host,
                    true,
                    format!("公开 CDN · HTTPS · {}", domain.note),
                    ("已核验", c.success),
                    selected,
                    dialog.busy,
                    cx.listener(move |this, _, _, cx| this.select_share_mode(mode.clone(), cx)),
                ));
            }
            if domain.private {
                let mode = ShareMode::QiniuPrivate(domain.host.clone());
                let selected = dialog.mode.as_ref() == Some(&mode);
                options = options.child(share_radio_row(
                    theme,
                    ("share-private", i),
                    &domain.host,
                    true,
                    format!("七牛私有签名 · HTTPS · {}", domain.note),
                    ("已核验", c.success),
                    selected,
                    dialog.busy,
                    cx.listener(move |this, _, _, cx| this.select_share_mode(mode.clone(), cx)),
                ));
            }
        }
        let manual = matches!(dialog.mode, Some(ShareMode::Manual(_)));
        let storage = dialog.mode == Some(ShareMode::Storage);
        if dialog.target.account.provider != ProviderKind::Qiniu {
            options = options.child(share_radio_row(
                theme,
                ("share-storage", 0),
                "存储端点签名",
                false,
                "使用云服务商原生签名链接，按有效期访问".to_owned(),
                ("签名", c.accent),
                storage,
                dialog.busy,
                cx.listener(|this, _, _, cx| this.select_share_mode(ShareMode::Storage, cx)),
            ));
        }
        options = options.child(share_radio_row(
            theme,
            ("share-manual", 0),
            "手填公开域名",
            false,
            "手动声明 HTTPS 业务域名，仅用于公开链接".to_owned(),
            ("未核验", c.warning),
            manual,
            dialog.busy,
            cx.listener(|this, _, _, cx| {
                this.select_share_mode(ShareMode::Manual(String::new()), cx)
            }),
        ));
        form = form.child(options);
        let manual_value = dialog.manual.read(cx).value();
        let manual_validation = if manual && !manual_value.trim().is_empty() {
            cloud::manual_host(&manual_value).err()
        } else {
            None
        };
        if manual {
            form = form
                .child(ui::invalid_input_frame(
                    theme,
                    manual_validation.is_some(),
                    gpui::Styled::h(
                        Input::new(&dialog.manual)
                            .small()
                            .aria_label("手填 HTTPS 公开域名")
                            .disabled(dialog.busy),
                        px(28.),
                    ),
                ))
                .child(match &manual_validation {
                    Some(err) => ui::field_error(theme, err.clone()).into_any_element(),
                    None => ui::field_hint(theme, "手动，未核验。请填写允许匿名访问的业务域名。")
                        .into_any_element(),
                });
        }
        let is_public = matches!(
            dialog.mode,
            Some(ShareMode::Public(_) | ShareMode::Manual(_))
        );
        if is_public {
            form = form.child(
                Checkbox::new("share-public-approval")
                    .label("确认此域名允许匿名访问")
                    .checked(dialog.approved_public)
                    .disabled(dialog.busy)
                    .on_click(cx.listener(|this, checked, _, cx| {
                        if let Some(dialog) = this.sharing.dialog.as_mut()
                            && !dialog.busy
                        {
                            dialog.approved_public = *checked;
                            dialog.error = None;
                            cx.notify();
                        }
                    })),
            );
        }
        let signed_choice = dialog.mode.as_ref().is_some_and(signed);
        let expires_valid = ttl(&dialog.duration.read(cx).value(), dialog.unit);
        if dialog.action == ShareAction::Other {
            form = form.child(ui::field_label(theme, "本次有效期"));
            if signed_choice {
                form = form.child(render_ttl_controls(dialog, theme, cx, &expires_valid));
            } else {
                form = form.child(ui::field_hint(theme, "公开 CDN 地址不附带过期参数。"));
            }
        }
        if signed_choice {
            let hint = if self.settings.clipboard_clear_secs == 0 {
                "生成临时访问链接。当前已关闭剪贴板自动清理。".into()
            } else {
                format!(
                    "签名链接将在 {} 秒后尝试从剪贴板清理。剪贴板内容变化时会保留新内容。",
                    self.settings.clipboard_clear_secs
                )
            };
            form = form.child(ui::field_hint(theme, hint));
        }
        let disabled = dialog.busy
            || (dialog.discovery_failed && dialog.action == ShareAction::Manage)
            || dialog.mode.is_none()
            || (is_public && !dialog.approved_public)
            || (manual && cloud::manual_host(&manual_value).is_err())
            || (signed_choice && dialog.action == ShareAction::Other && expires_valid.is_err());
        let label = if dialog.busy {
            match dialog.action {
                ShareAction::Manage => "保存中…",
                ShareAction::Picture => "处理中…",
                ShareAction::Markdown => "生成中…",
                _ => "生成中…",
            }
        } else {
            match dialog.action {
                ShareAction::Manage => "保存分享方式",
                ShareAction::Picture => "继续",
                ShareAction::Markdown => "复制 Markdown",
                _ => "复制链接",
            }
        };
        let footer = ui::modal_footer(theme)
            .flex_shrink_0()
            .flex_wrap()
            .justify_end()
            .gap(tokens::gap_item())
            .child(
                ui::btn_secondary(cx, "share-cancel", "取消")
                    .disabled(dialog.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.close_share(window, cx))),
            )
            .child(
                ui::btn_primary(cx, "share-confirm", label)
                    .loading(dialog.busy)
                    .disabled(disabled)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_mode(window, cx))),
            )
            .into_any_element();
        (form.into_any_element(), Some(footer))
    }
}

#[allow(clippy::too_many_arguments)]
fn share_radio_row(
    theme: &Theme,
    id: (&'static str, usize),
    title: &str,
    mono_title: bool,
    detail: String,
    status: (&'static str, gpui::Hsla),
    selected: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let c = crate::theme::app_colors(theme.mode);
    h_flex()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .w_full()
        .min_w_0()
        .items_start()
        .gap(tokens::gap_item())
        .px(tokens::pad_ctrl())
        .py(tokens::pad_ctrl_sm())
        .rounded(px(8.))
        .border_1()
        .border_color(if selected { c.accent } else { c.border })
        .bg(if selected {
            c.accent_soft
        } else {
            c.background
        })
        .when(disabled, |el| el.opacity(0.48))
        .when(!disabled, |el| el.cursor_pointer().on_click(on_click))
        .child(div().mt(px(2.)).child(ui::radio_indicator(theme, selected)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(tokens::gap_micro())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(tokens::body())
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(c.foreground)
                        .when(mono_title, |el| {
                            el.font_family(theme.mono_font_family.clone())
                        })
                        .child(title.to_owned()),
                )
                .child(ui::field_hint(theme, detail)),
        )
        .child(ui::status_dot_label(theme, status.1, status.0).flex_shrink_0())
        .into_any_element()
}

fn render_ttl_controls(
    dialog: &Dialog,
    theme: &Theme,
    cx: &mut Context<WorkspaceView>,
    validity: &Result<u64, String>,
) -> AnyElement {
    const UNITS: [(u64, &str); 4] = [(1, "秒"), (60, "分钟"), (3600, "小时"), (86_400, "天")];
    let presets = [
        (15, 60, "15 分钟"),
        (1, 3600, "1 小时"),
        (6, 3600, "6 小时"),
        (24, 3600, "24 小时"),
        (7, 86_400, "7 天"),
    ];
    let expires = validity.as_ref().map(|seconds| {
        let end = chrono::Local::now() + chrono::Duration::seconds(*seconds as i64);
        format!(
            "预计过期 {}，生成后开始计时。",
            end.format("%Y-%m-%d %H:%M:%S %:z")
        )
    });
    v_flex()
        .w_full()
        .min_w_0()
        .gap(tokens::gap_compact())
        .child(
            ui::segmented_group(theme)
                .flex_wrap()
                .children(
                    presets
                        .into_iter()
                        .enumerate()
                        .map(|(i, (value, unit, label))| {
                            ui::segmented_item(
                                cx,
                                theme,
                                ("share-ttl-preset", i),
                                label,
                                validity.as_ref() == Ok(&(value * unit)),
                            )
                            .disabled(dialog.busy)
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if let Some(dialog) = this.sharing.dialog.as_mut()
                                        && !dialog.busy
                                    {
                                        dialog.unit = unit;
                                        dialog.duration.update(cx, |field, cx| {
                                            field.set_value(value.to_string(), window, cx)
                                        });
                                        dialog.error = None;
                                        cx.notify();
                                    }
                                },
                            ))
                        }),
                ),
        )
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap(tokens::gap_item())
                .child(
                    div().flex_1().min_w_0().child(
                        ui::invalid_input_frame(
                            theme,
                            validity.is_err(),
                            gpui::Styled::h(
                                Input::new(&dialog.duration)
                                    .small()
                                    .aria_label("有效期数值")
                                    .disabled(dialog.busy),
                                px(28.),
                            ),
                        )
                        .debug_selector(|| "ttl-value".into()),
                    ),
                )
                .child(
                    ui::segmented_group(theme).children(UNITS.into_iter().enumerate().map(
                        |(i, (unit, label))| {
                            ui::segmented_item(
                                cx,
                                theme,
                                ("share-ttl-unit", i),
                                label,
                                dialog.unit == unit,
                            )
                            .disabled(dialog.busy)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(dialog) = this.sharing.dialog.as_mut()
                                        && !dialog.busy
                                    {
                                        dialog.unit = unit;
                                        dialog.error = None;
                                        cx.notify();
                                    }
                                },
                            ))
                        },
                    )),
                ),
        )
        .child(match expires {
            Ok(label) => ui::field_hint(theme, label).into_any_element(),
            Err(error) => ui::field_error(theme, error.clone()).into_any_element(),
        })
        .into_any_element()
}

#[cfg(test)]
#[gpui::test]
fn domain_radio_and_ttl_controls_render_selection_and_field_error(cx: &mut gpui::TestAppContext) {
    use crate::workspace::{advanced_search::write_fixture::SearchCloud, test_ui as h};
    let (workspace, cx) = h::setup(cx, 1.);
    let cloud = SearchCloud::new(&[]);
    let (account, bucket) = cx.update(|w, cx| {
        workspace.update(cx, |v, cx| {
            let (services, account) =
                AppServices::loopback_fixture(cloud.server.address, ProviderKind::Aliyun);
            v.services = Arc::new(services);
            let bucket = Bucket {
                name: "assets".into(),
                region: Some("oss-cn-hangzhou".into()),
                kind: account.provider,
            };
            v.accounts = vec![account.clone()];
            v.open_share(
                Target {
                    account: account.clone(),
                    bucket: bucket.clone(),
                    keys: vec!["dir/img.png".into()],
                },
                ShareAction::Uploaded,
                false,
                w,
                cx,
            );
            let d = v.sharing.dialog.as_mut().unwrap();
            d.action = ShareAction::Other;
            d.domains = ["a.example.org", "b.example.org"]
                .map(|host| DomainInfo {
                    host: host.into(),
                    public: true,
                    private: false,
                    refresh: true,
                    note: "已核对".into(),
                })
                .to_vec();
            (account, bucket)
        })
    });
    h::draw(cx);
    let radios = ["share-public-0", "share-public-1", "share-storage-0"];
    for (i, id) in radios.into_iter().enumerate() {
        h::center_on(cx, "sharing-body", id);
        h::click(cx, id);
        for (j, radio) in radios.iter().enumerate() {
            let area = h::bounds(cx, radio);
            assert_eq!(
                h::dots(cx, area, gpui::white()),
                usize::from(j == i),
                "{id} {radio}"
            );
        }
        workspace.read_with(cx, |v, _| {
            let d = v.sharing.dialog.as_ref().unwrap();
            assert_eq!(
                d.mode,
                Some(if i == 2 {
                    ShareMode::Storage
                } else {
                    ShareMode::Public(d.domains[i].host.clone())
                })
            );
        });
        if i != 2 {
            assert!(cx.debug_bounds("ttl-value").is_none());
            assert_eq!(h::control(cx, "share-confirm").disabled(), Some(true));
        }
    }
    h::scroll(cx, "sharing-body", -1200.);
    h::press(cx, ("share-ttl-preset", 0usize));
    let editor = workspace.read_with(cx, |v, cx| {
        let d = v.sharing.dialog.as_ref().unwrap();
        assert_eq!(ttl(&d.duration.read(cx).value(), d.unit), Ok(900));
        d.duration.clone()
    });
    h::press(cx, ("share-ttl-unit", 0usize));
    assert_eq!(
        h::control(cx, ("share-ttl-unit", 0usize)).selected(),
        Some(true)
    );
    let icons = h::icons(cx);
    for (input, bad) in [("0", true), ("604801", true), ("900", false)] {
        cx.update(|w, cx| editor.update(cx, |s, cx| s.set_value(input, w, cx)));
        icons.borrow_mut().clear();
        h::draw(cx);
        h::center_on(cx, "sharing-body", "ttl-value");
        h::assert_frame(cx, "ttl-value", bad);
        assert_eq!(
            icons
                .borrow()
                .iter()
                .any(|path| path.contains("triangle-alert")),
            bad
        );
        assert_eq!(
            h::control(cx, "share-confirm").disabled() == Some(true),
            bad
        );
    }
    workspace.read_with(cx, |v, cx| {
        let d = v.sharing.dialog.as_ref().unwrap();
        assert_eq!(ttl(&d.duration.read(cx).value(), d.unit), Ok(900));
    });
    h::center_on(cx, "sharing-body", radios[0]);
    h::click(cx, radios[0]);
    assert!(cx.debug_bounds("ttl-value").is_none());
    h::press(cx, "share-cancel");
    workspace.read_with(cx, |v, _| {
        assert!(!v.sharing.open());
        assert_eq!(v.sharing.board.snapshot(), (0, String::new(), 0));
        assert_eq!(
            v.services
                .share_preference(&account, &bucket.name, None)
                .unwrap(),
            None
        );
        assert_eq!(v.settings.signed_url_ttl_secs, 3600);
    });
    assert!(cloud.server.take_requests().is_empty());
}
