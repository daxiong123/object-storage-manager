//! 菜单类浮层：对象右键菜单、上传 / 更多下拉菜单、对象详情弹层、关于入口。
//!
//! 设计依据：`design.md` §3.5（统一菜单形状）、§3.12（对象详情 520px）、§3.15。

use super::*;

pub(super) fn object_menu_items() -> Vec<ObjectMenuItem> {
    vec![
        ObjectMenuItem::Details,
        ObjectMenuItem::CopyUrl,
        ObjectMenuItem::Download,
        ObjectMenuItem::Rename,
        ObjectMenuItem::CopyTo,
        ObjectMenuItem::MoveTo,
        ObjectMenuItem::Delete,
    ]
}

/// 工具栏下拉菜单：上传 / 更多。同一时刻只开一个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolbarMenu {
    Upload,
    More,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UploadMenuItem {
    Files,
    Folder,
}

pub(super) fn upload_menu_items() -> Vec<UploadMenuItem> {
    vec![UploadMenuItem::Files, UploadMenuItem::Folder]
}

/// 弹出菜单打开时 **Esc 应关闭哪一个**（纯函数，单测锁死优先级）。
///
/// 优先级与 zi 序一致：对象右键菜单在最上层，其次是工具栏下拉（上传/更多），
/// 再次是面包屑折叠菜单、每页条数。返回 `None` 表示没有菜单打开，Esc 走原路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenMenu {
    Object,
    Toolbar,
    Breadcrumb,
    PageLimit,
}

pub(super) fn topmost_menu(
    object_menu_open: bool,
    toolbar_menu: bool,
    breadcrumb_menu_open: bool,
    page_limit_menu_open: bool,
) -> Option<OpenMenu> {
    if object_menu_open {
        Some(OpenMenu::Object)
    } else if toolbar_menu {
        Some(OpenMenu::Toolbar)
    } else if breadcrumb_menu_open {
        Some(OpenMenu::Breadcrumb)
    } else if page_limit_menu_open {
        Some(OpenMenu::PageLimit)
    } else {
        None
    }
}

/// 菜单条目的可用性（`true` = 可点、可被键盘高亮选中）。
pub(super) type MenuEnabled = [bool];

/// `↑ / ↓` 循环移动高亮，**跳过禁用项**；`None` 时从第一个（Down）/最后一个（Up）可用项开始。
///
/// 跳过禁用项是硬要求（走查 P1-3 残留 2b）：「更多 ▾」无选中对象时只有「新建目录…」可用，
/// 高亮若落到禁用项上，视觉上就是「按两次 ↓ 高亮消失了」。
pub(super) fn next_highlight(
    highlight: Option<usize>,
    len: usize,
    down: bool,
    enabled: &MenuEnabled,
) -> Option<usize> {
    if len == 0 || enabled.len() != len {
        return None;
    }
    let start = match highlight {
        None => {
            if down {
                0
            } else {
                len - 1
            }
        }
        Some(ix) => {
            // 未高亮时的起点本身不跳：它可能正是唯一可用项（重复按同一方向应停住）。
            if down {
                (ix + 1) % len
            } else {
                (ix + len - 1) % len
            }
        }
    };
    (0..len)
        .map(|step| (start + step) % len)
        .find(|ix| enabled[*ix])
}

/// 全部条目可用（对象右键 / 面包屑 / 每页条数等没有禁用态的菜单）。
pub(super) fn all_enabled(len: usize) -> Vec<bool> {
    vec![true; len]
}

pub(super) fn upload_menu_item_label(item: UploadMenuItem) -> &'static str {
    match item {
        UploadMenuItem::Files => "上传文件…",
        UploadMenuItem::Folder => "上传文件夹…",
    }
}

pub(super) fn top_more_menu_items() -> Vec<TopMoreMenuItem> {
    vec![
        TopMoreMenuItem::CreateFolder,
        TopMoreMenuItem::CopyTo,
        TopMoreMenuItem::MoveTo,
        TopMoreMenuItem::Delete,
    ]
}

pub(super) fn object_menu_item_label(item: ObjectMenuItem) -> &'static str {
    match item {
        ObjectMenuItem::Details => "详情",
        ObjectMenuItem::CopyUrl => "获取地址",
        ObjectMenuItem::Download => "下载",
        ObjectMenuItem::Rename => "重命名",
        ObjectMenuItem::CopyTo => "复制到",
        ObjectMenuItem::MoveTo => "移动到",
        ObjectMenuItem::Delete => "删除",
    }
}

/// 菜单项右侧键盘提示（design.md §3.5）。
fn object_menu_item_shortcut(item: ObjectMenuItem) -> Option<&'static str> {
    match item {
        ObjectMenuItem::Rename => Some("↵"),
        ObjectMenuItem::Delete => Some("⌘⌫"),
        _ => None,
    }
}

fn top_more_menu_item_shortcut(item: TopMoreMenuItem) -> Option<&'static str> {
    match item {
        TopMoreMenuItem::Delete => Some("⌘⌫"),
        _ => None,
    }
}

pub(super) fn top_more_menu_item_label(item: TopMoreMenuItem) -> &'static str {
    match item {
        TopMoreMenuItem::CreateFolder => "新建目录…",
        TopMoreMenuItem::CopyTo => "复制到…",
        TopMoreMenuItem::MoveTo => "移动到…",
        TopMoreMenuItem::Delete => "删除",
    }
}

pub(super) fn object_menu_item_icon(item: ObjectMenuItem) -> IconName {
    match item {
        ObjectMenuItem::Details => IconName::Info,
        ObjectMenuItem::CopyUrl => IconName::ExternalLink,
        ObjectMenuItem::Download => IconName::ArrowDown,
        ObjectMenuItem::Rename => IconName::Replace,
        ObjectMenuItem::CopyTo => IconName::Copy,
        ObjectMenuItem::MoveTo => IconName::Folder,
        ObjectMenuItem::Delete => IconName::Delete,
    }
}

/// 菜单动作的目标集合（纯函数，单测锁死）。
pub(super) fn menu_targets_for(
    key: &str,
    selection: &indexmap::IndexSet<String>,
    keep_selection: bool,
) -> Vec<String> {
    if keep_selection {
        return selection.iter().cloned().collect();
    }
    if selection.contains(key) {
        return selection.iter().cloned().collect();
    }
    vec![key.to_string()]
}

impl WorkspaceView {
    /// 打开对象菜单。`at` 是触发这次打开的窗口坐标（右键位置）。
    pub(super) fn open_object_menu(
        &mut self,
        key: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selected_object_keys.contains(key) {
            self.select_object_for_row_action(key);
        }
        self.object_menu_targets = menu_targets_for(key, &self.selected_object_keys, true);
        self.object_menu_open = Some(key.to_string());
        self.object_menu_at = Some(at);
        self.menu_highlight = None;
        self.preview_overlay_open = false;
        self.details_overlay_open = false;
        self.toolbar_menu = None;
        self.breadcrumb_menu_open = false;
        self.page_limit_menu_open = false;
        self.focus_menu_root(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_object_context_menu(
        &mut self,
        key: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.object_menu_open.as_deref() == Some(key) {
            self.object_menu_open = None;
            self.object_menu_at = None;
            self.menu_highlight = None;
            cx.notify();
            return;
        }
        self.open_object_menu(key, at, window, cx);
    }

    pub(super) fn toggle_toolbar_menu(
        &mut self,
        kind: ToolbarMenu,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.toolbar_menu = (self.toolbar_menu != Some(kind)).then_some(kind);
        self.toolbar_menu_at = Some(at);
        self.menu_highlight = None;
        self.object_menu_open = None;
        self.breadcrumb_menu_open = false;
        self.page_limit_menu_open = false;
        cx.notify();
    }

    pub(super) fn close_toolbar_menu(&mut self) {
        self.toolbar_menu = None;
        self.menu_highlight = None;
    }

    /// 打开某个一次性菜单（面包屑折叠 / 每页条数）前，先把其它菜单关掉。
    pub(super) fn close_other_menus_for(&mut self, keep: OpenMenu) {
        if keep != OpenMenu::Object {
            self.object_menu_open = None;
            self.object_menu_at = None;
            self.object_menu_targets.clear();
        }
        if keep != OpenMenu::Toolbar {
            self.toolbar_menu = None;
        }
        if keep != OpenMenu::Breadcrumb {
            self.breadcrumb_menu_open = false;
        }
        if keep != OpenMenu::PageLimit {
            self.page_limit_menu_open = false;
        }
        self.menu_highlight = None;
    }

    /// 当前最上层的弹出菜单（Esc / 键盘导航共用）。
    pub(super) fn open_menu(&self) -> Option<OpenMenu> {
        topmost_menu(
            self.object_menu_open.is_some(),
            self.toolbar_menu.is_some(),
            self.breadcrumb_menu_open,
            self.page_limit_menu_open,
        )
    }

    /// 关闭全部弹出菜单并把焦点归还工作区根。
    ///
    /// 菜单条目不抢焦点，但搜索框（`ObjectFilter`）/路径框可能持有焦点——
    /// 菜单关掉后必须回到根，否则 ⌘K 等全局快捷键仍然不响应。
    pub(super) fn close_all_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had = self.open_menu().is_some();
        self.toolbar_menu = None;
        self.object_menu_open = None;
        self.object_menu_at = None;
        self.object_menu_targets.clear();
        self.breadcrumb_menu_open = false;
        self.page_limit_menu_open = false;
        self.menu_highlight = None;
        if had {
            self.restore_workspace_focus(window, cx);
            cx.notify();
        }
    }

    /// 当前菜单各条目的可用性（顺序与渲染顺序一致）。
    fn menu_enabled(&self) -> Option<Vec<bool>> {
        match self.open_menu()? {
            OpenMenu::Object => Some(all_enabled(object_menu_items().len())),
            OpenMenu::Toolbar => match self.toolbar_menu {
                Some(ToolbarMenu::Upload) => {
                    let enabled = self.selected_bucket.is_some() && !self.uploading;
                    Some(
                        all_enabled(upload_menu_items().len())
                            .into_iter()
                            .map(|_| enabled)
                            .collect(),
                    )
                }
                _ => {
                    // 「新建目录…」永远可用；其后的复制到 / 移动到 / 删除都依赖选中对象。
                    let has_selection = !self.selected_object_keys_vec().is_empty();
                    Some(
                        top_more_menu_items()
                            .into_iter()
                            .map(|item| has_selection || item == TopMoreMenuItem::CreateFolder)
                            .collect(),
                    )
                }
            },
            OpenMenu::Breadcrumb => Some(all_enabled(self.breadcrumb_hidden_segments().len())),
            OpenMenu::PageLimit => Some(all_enabled(PAGE_LIMIT_CHOICES.len())),
        }
    }

    /// 弹出菜单的键盘导航（↑ / ↓）。返回是否有菜单处理了这次按键。
    pub(super) fn menu_move_highlight(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(enabled) = self.menu_enabled() else {
            return false;
        };
        self.menu_highlight = next_highlight(self.menu_highlight, enabled.len(), down, &enabled);
        cx.notify();
        true
    }

    /// 弹出菜单的 `Enter`：触发当前高亮项。返回是否有菜单处理了这次按键。
    pub(super) fn menu_confirm_highlight(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(ix) = self.menu_highlight else {
            return self.open_menu().is_some();
        };
        match self.open_menu() {
            Some(OpenMenu::Object) => {
                let Some(item) = object_menu_items().get(ix).copied() else {
                    return true;
                };
                self.handle_object_menu_item(item, window, cx);
                true
            }
            Some(OpenMenu::Toolbar) => match self.toolbar_menu {
                Some(ToolbarMenu::Upload) => {
                    let Some(item) = upload_menu_items().get(ix).copied() else {
                        return true;
                    };
                    self.handle_upload_menu_item(item, window, cx);
                    true
                }
                _ => {
                    let Some(item) = top_more_menu_items().get(ix).copied() else {
                        return true;
                    };
                    // 无选中时「复制到 / 移动到 / 删除」全为禁用态，Enter 不动作
                    // （高亮本身已被 `next_highlight` 挡在禁用项之外）。
                    if item != TopMoreMenuItem::CreateFolder
                        && self.selected_object_keys_vec().is_empty()
                    {
                        return true;
                    }
                    self.handle_top_more_menu_item(item, window, cx);
                    true
                }
            },
            Some(OpenMenu::Breadcrumb) => {
                let Some((_, prefix)) = self.breadcrumb_hidden_segments().get(ix).cloned() else {
                    return true;
                };
                self.breadcrumb_menu_open = false;
                self.menu_highlight = None;
                self.open_prefix(prefix, cx);
                true
            }
            Some(OpenMenu::PageLimit) => {
                let Some(limit) = PAGE_LIMIT_CHOICES.get(ix).copied() else {
                    return true;
                };
                self.page_limit_menu_open = false;
                self.menu_highlight = None;
                self.set_page_limit(limit, cx);
                true
            }
            None => false,
        }
    }

    /// 面包屑 `…` 菜单里列出的是「被折叠的上级段」（与 `render_breadcrumb_ellipsis`
    /// 传入的同一份数据），键盘导航与渲染共用，保证高亮序号一一对应。
    pub(super) fn breadcrumb_hidden_segments(&self) -> Vec<(String, String)> {
        let segments = breadcrumb_prefixes(self.current_prefix.as_deref());
        collapse_breadcrumb(&segments)
            .map(|(hidden, _)| hidden)
            .unwrap_or_default()
    }

    pub(super) fn handle_menu_select_prev(
        &mut self,
        _: &MenuSelectPrev,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.menu_move_highlight(false, cx) {
            // 没有菜单时把方向键交还列表（“没有菜单就当作没收到”）。
            cx.propagate();
        }
    }

    pub(super) fn handle_menu_select_next(
        &mut self,
        _: &MenuSelectNext,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.menu_move_highlight(true, cx) {
            cx.propagate();
        }
    }

    pub(super) fn handle_menu_confirm(
        &mut self,
        _: &MenuConfirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.menu_confirm_highlight(window, cx) {
            cx.propagate();
        }
    }

    pub(super) fn handle_menu_dismiss(
        &mut self,
        _: &MenuDismiss,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_menu().is_none() {
            cx.propagate();
            return;
        }
        self.close_all_menus(window, cx);
    }

    pub(super) fn render_upload_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let has_bucket = self.selected_bucket.is_some();
        let mut menu = ui::menu::popup(theme);
        for (item_ix, item) in upload_menu_items().into_iter().enumerate() {
            let disabled = !has_bucket || self.uploading;
            let icon = match item {
                UploadMenuItem::Files => ui::upload_icon(),
                UploadMenuItem::Folder => Icon::new(IconName::Folder),
            };
            let shortcut = matches!(item, UploadMenuItem::Files).then_some("⌘U");
            menu = menu.child(
                ui::menu::item_highlighted(
                    theme,
                    ("upload-menu-item", item_ix),
                    Some(icon),
                    upload_menu_item_label(item),
                    shortcut,
                    !disabled,
                    self.menu_highlight == Some(item_ix),
                )
                .when(!disabled, |row| {
                    row.on_click(cx.listener(move |this, _, window, cx| {
                        this.handle_upload_menu_item(item, window, cx)
                    }))
                }),
            );
        }
        overlay::fade_in("upload-menu", menu).into_any_element()
    }

    pub(super) fn handle_upload_menu_item(
        &mut self,
        item: UploadMenuItem,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_toolbar_menu();
        match item {
            UploadMenuItem::Files => self.start_files_upload(cx),
            UploadMenuItem::Folder => self.start_folder_upload(cx),
        }
        cx.notify();
    }

    pub(super) fn open_details_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_cloud_object().is_none() {
            return;
        }
        self.object_menu_open = None;
        self.preview_overlay_open = false;
        self.details_overlay_open = true;
        window.focus(&self.overlay_focus, cx);
        cx.notify();
    }

    pub(super) fn close_details_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.details_overlay_open = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn handle_object_menu_item(
        &mut self,
        item: ObjectMenuItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.object_menu_open = None;
        match item {
            ObjectMenuItem::Details => self.open_details_overlay(window, cx),
            ObjectMenuItem::CopyUrl => self.copy_object_url(cx),
            ObjectMenuItem::Download => self.start_object_download(window, cx),
            ObjectMenuItem::Rename => self.handle_rename_object(&RenameObject, window, cx),
            ObjectMenuItem::CopyTo => self.open_copy_move_overlay(CopyMoveMode::Copy, window, cx),
            ObjectMenuItem::MoveTo => self.open_copy_move_overlay(CopyMoveMode::Move, window, cx),
            ObjectMenuItem::Delete => self.confirm_and_delete_object(window, cx),
        }
        cx.notify();
    }

    pub(super) fn handle_top_more_menu_item(
        &mut self,
        item: TopMoreMenuItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_toolbar_menu();
        match item {
            TopMoreMenuItem::CreateFolder => self.open_create_folder_overlay(window, cx),
            TopMoreMenuItem::CopyTo => self.open_copy_move_overlay(CopyMoveMode::Copy, window, cx),
            TopMoreMenuItem::MoveTo => self.open_copy_move_overlay(CopyMoveMode::Move, window, cx),
            TopMoreMenuItem::Delete => self.confirm_and_delete_object(window, cx),
        }
        cx.notify();
    }

    /// 对象右键菜单（`.menu` 208px）：顶部文件名 / 「已选 N 个对象」+ 固定 7 项 → 删除置底。
    pub(super) fn render_object_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let header_text = if self.object_menu_targets.len() > 1 {
            format!("已选 {} 个对象", self.object_menu_targets.len())
        } else {
            self.object_menu_targets
                .first()
                .map(|key| display_name(key).to_string())
                .or_else(|| {
                    self.object_menu_open
                        .as_deref()
                        .map(|key| display_name(key).to_string())
                })
                .unwrap_or_else(|| "对象".into())
        };
        let mut menu =
            ui::menu::popup_with_width(theme, px(208.)).child(ui::menu::header(theme, header_text));
        for (item_ix, item) in object_menu_items().into_iter().enumerate() {
            let shortcut = object_menu_item_shortcut(item);
            let icon = Some(Icon::new(object_menu_item_icon(item)));
            if item == ObjectMenuItem::Delete {
                menu = menu.child(ui::menu::separator(theme));
                menu = menu.child(
                    ui::menu::danger_item_highlighted(
                        theme,
                        ("object-menu-item", item_ix),
                        icon,
                        object_menu_item_label(item),
                        shortcut,
                        true,
                        self.menu_highlight == Some(item_ix),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.handle_object_menu_item(item, window, cx)
                    })),
                );
            } else {
                menu = menu.child(
                    ui::menu::item_highlighted(
                        theme,
                        ("object-menu-item", item_ix),
                        icon,
                        object_menu_item_label(item),
                        shortcut,
                        true,
                        self.menu_highlight == Some(item_ix),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.handle_object_menu_item(item, window, cx)
                    })),
                );
            }
        }
        overlay::fade_in("object-context-menu", menu).into_any_element()
    }

    /// 工具栏「更多 ▾」：新建目录… → 分隔 → 复制到…/移动到… → 分隔 → 删除（无选中禁用）。
    pub(super) fn render_top_more_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let has_selection = !self.selected_object_keys_vec().is_empty();
        let has_bucket = self.selected_bucket.is_some();
        let mut menu = ui::menu::popup(theme);
        for (item_ix, item) in top_more_menu_items().into_iter().enumerate() {
            if item_ix == 1 || item == TopMoreMenuItem::Delete {
                menu = menu.child(ui::menu::separator(theme));
            }
            let disabled = match item {
                TopMoreMenuItem::CreateFolder => !has_bucket || self.creating_folder,
                TopMoreMenuItem::CopyTo | TopMoreMenuItem::MoveTo | TopMoreMenuItem::Delete => {
                    !has_selection
                }
            };
            let icon = match item {
                TopMoreMenuItem::CreateFolder => ui::folder_plus_icon(),
                TopMoreMenuItem::CopyTo => Icon::new(IconName::Copy),
                TopMoreMenuItem::MoveTo => Icon::new(IconName::Folder),
                TopMoreMenuItem::Delete => Icon::new(IconName::Delete),
            };
            let highlighted = self.menu_highlight == Some(item_ix);
            let row = if item == TopMoreMenuItem::Delete {
                ui::menu::danger_item_highlighted(
                    theme,
                    ("top-more-menu-item", item_ix),
                    Some(icon),
                    top_more_menu_item_label(item),
                    top_more_menu_item_shortcut(item),
                    !disabled,
                    highlighted,
                )
            } else {
                ui::menu::item_highlighted(
                    theme,
                    ("top-more-menu-item", item_ix),
                    Some(icon),
                    top_more_menu_item_label(item),
                    top_more_menu_item_shortcut(item),
                    !disabled,
                    highlighted,
                )
            };
            menu = menu.child(row.when(!disabled, |row| {
                row.on_click(cx.listener(move |this, _, window, cx| {
                    this.handle_top_more_menu_item(item, window, cx)
                }))
            }));
        }
        overlay::fade_in("top-more-menu", menu).into_any_element()
    }

    /// 对象详情弹层（520px）：只读键值表 + 统一 Modal 骨架。
    pub(super) fn render_details_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(object) = self.selected_cloud_object() else {
            return div().into_any_element();
        };
        let c = crate::theme::app_colors(theme.mode);
        let rows = [
            ("名称", display_name(&object.key).to_string(), false),
            ("对象 Key", object.key.clone(), true),
            ("大小", format_size(object.size), false),
            (
                "文件类型",
                object
                    .mime_type
                    .clone()
                    .unwrap_or_else(|| "未知类型".into()),
                false,
            ),
            (
                "ETag",
                object.etag.clone().unwrap_or_else(|| "-".into()),
                true,
            ),
            ("上传时间", format_time(object.put_time_millis), false),
        ];

        let mut content = v_flex().w_full().px(px(18.)).pb(px(18.));
        for (ix, (label, value, mono)) in rows.into_iter().enumerate() {
            let mut value_el = div().flex_1().min_w_0().truncate().child(value);
            if mono {
                value_el = value_el
                    .font_family(theme.mono_font_family.clone())
                    .text_size(theme.mono_font_size);
            }
            content = content.child(
                h_flex()
                    .py(px(10.))
                    .gap_4()
                    .items_start()
                    .when(ix > 0, |row| row.border_t_1().border_color(c.border))
                    .text_size(tokens::body())
                    .child(
                        div()
                            .w(tokens::text(96.))
                            .flex_shrink_0()
                            .text_color(c.muted_foreground)
                            .child(label),
                    )
                    .child(value_el),
            );
        }

        let close = ui::icon_button("close-details-overlay", Icon::new(IconName::Close), "关闭")
            .on_click(cx.listener(|this, _, window, cx| this.close_details_overlay(window, cx)));
        let mask = overlay::mask(theme)
            .occlude()
            .key_context("Overlay")
            .track_focus(&self.overlay_focus)
            .on_action(cx.listener(|this, _: &UnifiedDismiss, window, cx| {
                this.close_details_overlay(window, cx)
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.close_details_overlay(window, cx)
                }),
            )
            .child(
                overlay::surface(theme)
                    .w_full()
                    .max_w(px(520.))
                    .overflow_hidden()
                    .child(ui::modal_header(theme, "对象详情", close))
                    .child(content),
            );
        overlay::fade_in("details-overlay", mask).into_any_element()
    }

    /// 打开「关于」：调用 macOS 原生面板。
    pub(super) fn handle_open_about(
        &mut self,
        _: &OpenAbout,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_prompt.is_some()
            || self.palette.is_some()
            || self.account_modal.is_some()
            || self.settings_modal.is_some()
        {
            return;
        }
        if let Err(error) = object_storage_macos::show_about_panel(
            "CloudStorage",
            env!("CARGO_PKG_VERSION"),
            Some(crate::APP_ICON_PNG),
        ) {
            self.download_message = Some(DownloadMessage {
                is_error: true,
                text: format!("无法打开「关于」面板：{error}"),
            });
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esc_closes_the_topmost_menu_first() {
        // 走查 P1-3：多个菜单理论上互斥，但状态机必须定义清楚「先关谁」。
        assert_eq!(topmost_menu(true, true, true, true), Some(OpenMenu::Object));
        assert_eq!(
            topmost_menu(false, true, true, true),
            Some(OpenMenu::Toolbar)
        );
        assert_eq!(
            topmost_menu(false, false, true, true),
            Some(OpenMenu::Breadcrumb)
        );
        assert_eq!(
            topmost_menu(false, false, false, true),
            Some(OpenMenu::PageLimit)
        );
        assert_eq!(topmost_menu(false, false, false, false), None);
    }

    #[test]
    fn arrow_keys_cycle_the_highlight() {
        let on = all_enabled(7);
        // 无高亮：↓ 从第一项开始，↑ 从最后一项开始。
        assert_eq!(next_highlight(None, 7, true, &on), Some(0));
        assert_eq!(next_highlight(None, 7, false, &on), Some(6));
        // 循环：末尾再 ↓ 回到第一项，首项再 ↑ 回到末尾。
        assert_eq!(next_highlight(Some(6), 7, true, &on), Some(0));
        assert_eq!(next_highlight(Some(0), 7, false, &on), Some(6));
        assert_eq!(next_highlight(Some(2), 7, true, &on), Some(3));
        assert_eq!(next_highlight(Some(2), 7, false, &on), Some(1));
        // 空菜单 / 可用性表长度不符：不产生高亮。
        assert_eq!(next_highlight(None, 0, true, &[]), None);
        assert_eq!(next_highlight(Some(3), 0, false, &[]), None);
        assert_eq!(next_highlight(None, 3, true, &[true]), None);
    }

    #[test]
    fn arrow_keys_skip_disabled_entries() {
        // 「更多 ▾」无选中对象时只有「新建目录…」(下标 0) 可用：
        // 反复按 ↓ / ↑ 必须停在它上面，而不是落到 disabled 项上「高亮消失」（走查 2b）。
        let enabled = [true, false, false, false];
        assert_eq!(next_highlight(None, 4, true, &enabled), Some(0));
        assert_eq!(next_highlight(Some(0), 4, true, &enabled), Some(0));
        assert_eq!(next_highlight(Some(0), 4, false, &enabled), Some(0));

        // 首尾禁用：↓ 从首跳到第一个可用项；↑ 从尾出发先试尾部（禁用）→ 回绕到可用项。
        // 这里反映的是「从末项起点向前找」的既有语义：起点在末尾时，跨过 0 之后
        // 命中的是第一个可用项，而不是它的前一个。
        let tail_disabled = [false, true, true, false];
        assert_eq!(next_highlight(None, 4, true, &tail_disabled), Some(1));
        assert_eq!(next_highlight(None, 4, false, &tail_disabled), Some(1));
        // 已在可用项上时，同向/反向走一格都落到另一个可用项（不会停在禁用项）。
        assert_eq!(next_highlight(Some(1), 4, true, &tail_disabled), Some(2));
        assert_eq!(next_highlight(Some(2), 4, false, &tail_disabled), Some(1));

        // 全部禁用：没有可高亮项（视觉上不高亮比高亮到禁用项更正确）。
        assert_eq!(next_highlight(None, 3, true, &[false, false, false]), None);
    }

    #[test]
    fn upload_menu_highlights_every_entry() {
        let len = upload_menu_items().len();
        assert_eq!(len, 2);
        let on = all_enabled(len);
        let mut highlight = None;
        for _ in 0..len {
            highlight = next_highlight(highlight, len, true, &on);
        }
        assert_eq!(highlight, Some(len - 1));
    }

    #[test]
    fn object_menu_has_seven_entries_with_delete_last() {
        // 菜单是「可靠导航」的前提：↑↓ 的范围由它决定，少一项就点不到。
        let items = object_menu_items();
        assert_eq!(items.len(), 7);
        assert_eq!(items.last(), Some(&ObjectMenuItem::Delete));
    }
}
