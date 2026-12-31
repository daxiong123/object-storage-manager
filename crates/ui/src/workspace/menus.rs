//! 菜单类浮层：对象右键菜单、上传 / 更多下拉菜单、对象详情弹层、关于入口。

use super::*;

pub(super) fn object_menu_items() -> Vec<ObjectMenuItem> {
    vec![
        ObjectMenuItem::Details,
        ObjectMenuItem::CopyUrl,
        ObjectMenuItem::OtherLink,
        ObjectMenuItem::CopyKey,
        ObjectMenuItem::Markdown,
        ObjectMenuItem::Purge,
        ObjectMenuItem::Locate,
        ObjectMenuItem::Favorite,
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
    // 初次打开保留首尾起点的选择规则。已有高亮后，跨过隐藏项时继续沿按键方向找。
    (0..len)
        .map(|step| {
            if !down && highlight.is_some() {
                (start + len - step) % len
            } else {
                (start + step) % len
            }
        })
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
        TopMoreMenuItem::Favorite,
        TopMoreMenuItem::ShareDomains,
        TopMoreMenuItem::CdnHistory,
        TopMoreMenuItem::CopyTo,
        TopMoreMenuItem::MoveTo,
        TopMoreMenuItem::Delete,
    ]
}

pub(super) fn object_menu_item_label(item: ObjectMenuItem) -> &'static str {
    match item {
        ObjectMenuItem::Details => "详情",
        ObjectMenuItem::CopyUrl => "复制链接",
        ObjectMenuItem::OtherLink => "复制其他链接…",
        ObjectMenuItem::CopyKey => "复制对象 Key",
        ObjectMenuItem::Markdown => "复制为 Markdown",
        ObjectMenuItem::Purge => "刷新 CDN 缓存…",
        ObjectMenuItem::Locate => "在云端显示",
        ObjectMenuItem::Favorite => "添加到收藏",
        ObjectMenuItem::Download => "下载…",
        ObjectMenuItem::Rename => "重命名…",
        ObjectMenuItem::CopyTo => "复制到…",
        ObjectMenuItem::MoveTo => "移动到…",
        ObjectMenuItem::Delete => "删除…",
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
        TopMoreMenuItem::Favorite => "收藏当前目录",
        TopMoreMenuItem::ShareDomains => "分享域名…",
        TopMoreMenuItem::CdnHistory => "CDN 刷新记录",
        TopMoreMenuItem::CopyTo => "复制到…",
        TopMoreMenuItem::MoveTo => "移动到…",
        TopMoreMenuItem::Delete => "删除…",
    }
}

/// 菜单与工具栏为同一动作使用相同字形。
/// 复制链接 = `link`、下载 = `download`、重命名 = `pencil`、移动到 = `ArrowRight`。
pub(super) fn object_menu_item_icon(item: ObjectMenuItem) -> gpui_component::Icon {
    match item {
        ObjectMenuItem::Details => Icon::new(IconName::Info),
        ObjectMenuItem::CopyUrl | ObjectMenuItem::OtherLink => ui::link_icon(),
        ObjectMenuItem::CopyKey | ObjectMenuItem::Markdown => Icon::new(IconName::Copy),
        ObjectMenuItem::Purge => Icon::new(IconName::RefreshCw),
        ObjectMenuItem::Locate => Icon::new(IconName::Folder),
        ObjectMenuItem::Favorite => Icon::new(IconName::Star),
        ObjectMenuItem::Download => ui::download_icon(),
        ObjectMenuItem::Rename => ui::pencil_icon(),
        ObjectMenuItem::CopyTo => Icon::new(IconName::Copy),
        ObjectMenuItem::MoveTo => Icon::new(IconName::ArrowRight),
        ObjectMenuItem::Delete => Icon::new(IconName::Delete),
    }
}

/// 右键菜单当前目标里是否包含目录（前缀项）。
fn target_is_directory(entries: &[ListingEntry], key: &str) -> bool {
    if key.ends_with('/') {
        return true;
    }
    entries.iter().any(|entry| match entry {
        ListingEntry::CommonPrefix(prefix) => prefix == key,
        ListingEntry::Object(_) => false,
    })
}

/// 对象右键菜单各条目的可用性（纯函数，单测锁死）。顺序与 `object_menu_items()` 一致。
///
/// 文件夹不是普通对象，只有存在于当前列表的单一目录允许下载。
/// 与菜单渲染、键盘高亮和确认共用同一份结果。
pub(super) fn object_menu_enabled(targets: &[String], entries: &[ListingEntry]) -> Vec<bool> {
    let files = !targets.is_empty() && !targets.iter().any(|key| target_is_directory(entries, key));
    let folder = matches!(targets,[key] if key.ends_with('/') && entries.iter().any(|e|matches!(e,ListingEntry::CommonPrefix(prefix) if prefix==key)));
    object_menu_items()
        .into_iter()
        .map(|item| match item {
            ObjectMenuItem::Favorite => folder,
            ObjectMenuItem::CopyUrl
            | ObjectMenuItem::OtherLink
            | ObjectMenuItem::CopyKey
            | ObjectMenuItem::Purge => files,
            ObjectMenuItem::Details
            | ObjectMenuItem::Locate
            | ObjectMenuItem::Markdown
            | ObjectMenuItem::Rename => files && targets.len() == 1,
            ObjectMenuItem::Download => files || folder,
            ObjectMenuItem::CopyTo | ObjectMenuItem::MoveTo | ObjectMenuItem::Delete => files,
        })
        .collect()
}

/// 过滤后只在相邻的非空分组之间加分隔线，布尔值表示该行之前应分组。
fn visible_object_menu_items(enabled: &[bool]) -> Vec<(usize, ObjectMenuItem, bool)> {
    let mut previous = None;
    object_menu_items()
        .into_iter()
        .enumerate()
        .filter(|(ix, _)| enabled[*ix])
        .map(|(ix, item)| {
            let group = match item {
                ObjectMenuItem::Details => 0,
                ObjectMenuItem::CopyUrl
                | ObjectMenuItem::OtherLink
                | ObjectMenuItem::CopyKey
                | ObjectMenuItem::Markdown
                | ObjectMenuItem::Purge
                | ObjectMenuItem::Locate
                | ObjectMenuItem::Favorite
                | ObjectMenuItem::Download => 1,
                ObjectMenuItem::Rename | ObjectMenuItem::CopyTo | ObjectMenuItem::MoveTo => 2,
                ObjectMenuItem::Delete => 3,
            };
            let separate = previous.replace(group).is_some_and(|p| p != group);
            (ix, item, separate)
        })
        .collect()
}

/// 菜单动作的目标集合（纯函数，单测锁死）。
///
/// 右键未选中行时调用方已把集合收敛为 `{key}`，所以正常情况下两条分支都返回
/// `[key]` 或多选全集。**兜底**：`selection` 为空时（任何调用路径）必须回落成
/// `[key]`，绝不允许返回空表——空目标会让 `object_menu_enabled` 把 7 项全置灰。
pub(super) fn menu_targets_for(
    key: &str,
    selection: &indexmap::IndexSet<String>,
    keep_selection: bool,
) -> Vec<String> {
    if selection.is_empty() {
        return vec![key.to_string()];
    }
    if keep_selection || selection.contains(key) {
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
        if self.renaming_busy {
            return;
        }
        self.discard_rename();
        if target_is_directory(&self.entries, key) {
            // 不向 action_target_keys 暴露前缀，防止菜单打开时快捷键误删目录占位符。
            self.select_download_directory(key, cx);
        } else {
            if !self.selected_object_keys.contains(key) {
                self.select_object_for_row_action(key);
            }
            self.object_menu_targets = menu_targets_for(key, &self.selected_object_keys, false);
        }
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
            self.close_all_menus(window, cx);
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

    fn top_more_enabled(&self, item: TopMoreMenuItem) -> bool {
        self.selected_bucket.is_some()
            && match item {
                TopMoreMenuItem::CreateFolder => !self.creating_folder,
                TopMoreMenuItem::Favorite
                | TopMoreMenuItem::ShareDomains
                | TopMoreMenuItem::CdnHistory => true,
                TopMoreMenuItem::CopyTo | TopMoreMenuItem::MoveTo | TopMoreMenuItem::Delete => {
                    self.selected_object_key.is_some() || !self.selected_object_keys.is_empty()
                }
            }
    }

    /// 当前菜单各条目的可用性（顺序与渲染顺序一致）。
    fn menu_enabled(&self) -> Option<Vec<bool>> {
        match self.open_menu()? {
            OpenMenu::Object => Some(self.object_menu_enabled_now()),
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
                _ => Some(
                    top_more_menu_items()
                        .into_iter()
                        .map(|item| self.top_more_enabled(item))
                        .collect(),
                ),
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
                // 禁用项永远不进高亮（`next_highlight` 已跳过），这里再兜一层：
                // 鼠标悬停可能把高亮放到刚被别处改脏的条上。
                if !self
                    .object_menu_enabled_now()
                    .get(ix)
                    .copied()
                    .unwrap_or(false)
                {
                    return true;
                }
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
                    if !self.top_more_enabled(item) {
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
                UploadMenuItem::Folder => ui::folder_plus_icon(),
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
                    !disabled && self.menu_highlight == Some(item_ix),
                )
                .when(!disabled, |row| {
                    row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        this.set_menu_hover(item_ix, *hovered, cx);
                    }))
                })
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
        if self.selected_cloud_object().is_none() || self.selected_object_keys_vec().len() != 1 {
            return;
        }
        self.details.reset_for_open();
        self.details.previous_focus = window.focused(cx);
        self.object_menu_open = None;
        self.preview_overlay_open = false;
        self.details_overlay_open = true;
        window.focus(&self.overlay_focus, cx);
        self.load_selected_object_details(cx);
        cx.notify();
    }

    pub(super) fn close_details_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.details_overlay_open = false;
        if let Some(focus) = self.details.previous_focus.take() {
            window.focus(&focus, cx);
        } else {
            self.restore_workspace_focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn handle_object_menu_item(
        &mut self,
        item: ObjectMenuItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.object_menu_open.clone();
        self.close_all_menus(window, cx);
        match item {
            ObjectMenuItem::Details => self.open_details_overlay(window, cx),
            ObjectMenuItem::CopyUrl => self.share_selected(ShareAction::Copy, window, cx),
            ObjectMenuItem::OtherLink => self.share_selected(ShareAction::Other, window, cx),
            ObjectMenuItem::CopyKey => self.share_selected(ShareAction::Key, window, cx),
            ObjectMenuItem::Markdown => self.share_selected(ShareAction::Markdown, window, cx),
            ObjectMenuItem::Purge => self.share_selected(ShareAction::Purge, window, cx),
            ObjectMenuItem::Locate => self.locate_selected_remote_object(window, cx),
            ObjectMenuItem::Favorite => {
                if let Some(prefix) = target {
                    self.add_folder_favorite(prefix, window, cx)
                }
            }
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
            TopMoreMenuItem::Favorite => self.add_current_favorite(window, cx),
            TopMoreMenuItem::ShareDomains => self.manage_share_domains(window, cx),
            TopMoreMenuItem::CdnHistory => self.open_cdn_history(window, cx),
            TopMoreMenuItem::CopyTo => self.open_copy_move_overlay(CopyMoveMode::Copy, window, cx),
            TopMoreMenuItem::MoveTo => self.open_copy_move_overlay(CopyMoveMode::Move, window, cx),
            TopMoreMenuItem::Delete => self.confirm_and_delete_object(window, cx),
        }
        cx.notify();
    }

    /// 优先使用原始命令索引，高亮、鼠标与键盘执行不会因隐藏菜单项而错位。
    pub(super) fn render_object_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.object_menu_enabled_now();
        let mut menu = ui::menu::popup_with_width(theme, px(252.));
        for (item_ix, item, separate) in visible_object_menu_items(&enabled) {
            if separate {
                menu = menu.child(ui::menu::separator(theme));
            }
            let label = if item == ObjectMenuItem::Download
                && self
                    .object_menu_open
                    .as_deref()
                    .is_some_and(|key| key.ends_with('/'))
            {
                "下载文件夹…"
            } else {
                object_menu_item_label(item)
            };
            let row = ui::menu::item_highlighted(
                theme,
                ("object-menu-item", item_ix),
                Some(object_menu_item_icon(item)),
                if matches!(item, ObjectMenuItem::CopyUrl | ObjectMenuItem::CopyKey) {
                    crate::app_menu::with_selection_count(label, self.object_menu_targets.len())
                } else {
                    label.into()
                },
                None,
                true,
                self.menu_highlight == Some(item_ix),
            )
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.set_menu_hover(item_ix, *hovered, cx);
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.open_menu() == Some(OpenMenu::Object)
                    && this.object_menu_enabled_now()[item_ix]
                {
                    this.handle_object_menu_item(item, window, cx)
                }
            }));
            menu = menu.child(row);
        }
        overlay::fade_in("object-context-menu", menu).into_any_element()
    }

    /// 当前右键菜单目标的可用性（渲染、`menu_enabled`、`Enter` 三处共用）。
    pub(super) fn object_menu_enabled_now(&self) -> Vec<bool> {
        if let Some(key) = self
            .object_menu_open
            .as_ref()
            .filter(|key| key.ends_with('/'))
        {
            return object_menu_enabled(std::slice::from_ref(key), &self.entries);
        }
        object_menu_enabled(&self.object_menu_targets, &self.entries)
    }

    /// 鼠标悬停 → 键盘高亮的**单一**焦点来源（Apple HIG：任何时刻至多一行高亮）。
    ///
    /// 条目不挂自己的 `:hover` 底色，所以悬停与 `↑ / ↓` 不会同时亮两行。
    pub(super) fn set_menu_hover(&mut self, item_ix: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            if self.menu_highlight != Some(item_ix) {
                self.menu_highlight = Some(item_ix);
                cx.notify();
            }
        } else if self.menu_highlight == Some(item_ix) {
            self.menu_highlight = None;
            cx.notify();
        }
    }

    /// 当前空间、选中文件和删除操作分组展示。
    pub(super) fn render_top_more_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let mut menu = ui::menu::popup_with_width(theme, px(224.));
        for (item_ix, item) in top_more_menu_items().into_iter().enumerate() {
            if item == TopMoreMenuItem::CopyTo || item == TopMoreMenuItem::Delete {
                menu = menu.child(ui::menu::separator(theme));
            }
            let disabled = !self.top_more_enabled(item);
            let icon = match item {
                TopMoreMenuItem::CreateFolder => ui::folder_plus_icon(),
                TopMoreMenuItem::Favorite => Icon::new(IconName::Star),
                TopMoreMenuItem::ShareDomains => Icon::new(IconName::Globe),
                TopMoreMenuItem::CdnHistory => Icon::new(IconName::RefreshCw),
                TopMoreMenuItem::CopyTo => Icon::new(IconName::Copy),
                TopMoreMenuItem::MoveTo => Icon::new(IconName::Folder),
                TopMoreMenuItem::Delete => Icon::new(IconName::Delete),
            };
            let highlighted = !disabled && self.menu_highlight == Some(item_ix);
            let row = ui::menu::item_highlighted(
                theme,
                ("top-more-menu-item", item_ix),
                Some(icon),
                top_more_menu_item_label(item),
                top_more_menu_item_shortcut(item),
                !disabled,
                highlighted,
            );
            menu = menu.child(row.when(!disabled, |row| {
                row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    this.set_menu_hover(item_ix, *hovered, cx);
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.handle_top_more_menu_item(item, window, cx)
                }))
            }));
        }
        overlay::fade_in("top-more-menu", menu).into_any_element()
    }

    /// 对象详情弹层（520px）：只读键值表 + 固定页脚。
    pub(super) fn render_details_overlay(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = self.render_object_detail_body(theme, cx);
        let footer = self.render_object_detail_footer(theme, cx);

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
                    .debug_selector(|| "details-card".into())
                    .w_full()
                    .max_w(px(520.))
                    .overflow_hidden()
                    .child(ui::modal_header(theme, "对象详情", close))
                    .child(content)
                    .child(footer),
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
        if self.pending_prompt.is_some() || self.palette.is_some() || self.account_modal.is_some() {
            return;
        }
        let is_dark = cx.theme().mode.is_dark();
        if let Err(error) = object_storage_macos::show_about_panel(
            crate::app_menu::APP_NAME,
            env!("CARGO_PKG_VERSION"),
            Some(crate::app_icon_png(is_dark)),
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

    #[gpui::test]
    fn object_context_groups_preserve_keyboard_indices_and_hide_empty_groups(
        cx: &mut gpui::TestAppContext,
    ) {
        use ObjectMenuItem::*;
        let shape = |keys: &[&str]| {
            let targets: Vec<String> = keys.iter().map(|key| key.to_string()).collect();
            visible_object_menu_items(&object_menu_enabled(
                &targets,
                &[ListingEntry::CommonPrefix("archive/".into())],
            ))
        };
        assert!(shape(&[]).is_empty());
        assert_eq!(
            shape(&["archive/"]),
            [(7, Favorite, false), (8, Download, false)]
        );
        assert_eq!(
            shape(&["a.jpg", "b.jpg"]),
            [
                (1, CopyUrl, false),
                (2, OtherLink, false),
                (3, CopyKey, false),
                (5, Purge, false),
                (8, Download, false),
                (10, CopyTo, true),
                (11, MoveTo, false),
                (12, Delete, true)
            ]
        );
        assert_eq!(
            shape(&["a.jpg"]),
            [
                (0, Details, false),
                (1, CopyUrl, true),
                (2, OtherLink, false),
                (3, CopyKey, false),
                (4, Markdown, false),
                (5, Purge, false),
                (6, Locate, false),
                (8, Download, false),
                (9, Rename, true),
                (10, CopyTo, false),
                (11, MoveTo, false),
                (12, Delete, true)
            ]
        );
        use crate::workspace::test_ui as harness;
        let (workspace, cx) = harness::setup(cx, 1.);
        let icons = harness::icons(cx);
        let cloud = crate::workspace::advanced_search::write_fixture::SearchCloud::new(&["a.jpg"]);
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                cloud.setup(v, &[], cx);
                v.advanced_search = None;
                v.entries = vec![ListingEntry::CommonPrefix("archive/".into())];
                v.toggle_object_context_menu("archive/", point(px(280.), px(120.)), w, cx);
            })
        });
        harness::draw(cx);
        assert!(
            icons.borrow().iter().any(|p| p.ends_with("/star.svg")),
            "{:?}",
            icons.borrow()
        );
        cx.update(|w, cx| {
            workspace.update(cx, |v, cx| {
                v.close_all_menus(w, cx);
                v.entries = vec![ListingEntry::Object(CloudObject {
                    key: "a.jpg".into(),
                    size: 1,
                    mime_type: None,
                    etag: None,
                    put_time_millis: 0,
                })];
                v.select_object_for_row_action("a.jpg");
                v.toggle_object_context_menu("a.jpg", point(px(280.), px(120.)), w, cx);
                v.menu_highlight = Some(6);
                assert!(v.menu_move_highlight(true, cx));
                assert_eq!(v.menu_highlight, Some(8));
                assert!(v.menu_move_highlight(false, cx));
                assert_eq!(v.menu_highlight, Some(6));
                for _ in 0..3 {
                    assert!(v.menu_move_highlight(false, cx));
                }
                assert_eq!(v.menu_highlight, Some(3));
                assert!(v.menu_confirm_highlight(w, cx));
                assert!(v.object_menu_open.is_none());
                assert_eq!(v.test_board_snapshot(), (1, "a.jpg".into(), 1));
            })
        });
        assert!(cloud.server.take_requests().is_empty());
    }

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
    fn object_menu_keeps_delete_last() {
        // 菜单是「可靠导航」的前提：↑↓ 的范围由它决定，少一项就点不到。
        let items = object_menu_items();
        assert_eq!(items.len(), 13);
        assert_eq!(items.last(), Some(&ObjectMenuItem::Delete));
    }
}

#[cfg(test)]
mod object_menu_enabled_tests {
    use super::*;
    use object_storage_domain::{CloudObject, ListingEntry};

    fn object(key: &str) -> ListingEntry {
        ListingEntry::Object(CloudObject {
            key: key.to_string(),
            size: 1,
            mime_type: None,
            etag: None,
            put_time_millis: 0,
        })
    }

    fn by_item(enabled: &[bool]) -> Vec<(ObjectMenuItem, bool)> {
        object_menu_items()
            .into_iter()
            .zip(enabled.iter().copied())
            .collect()
    }

    #[test]
    fn single_file_enables_everything() {
        let entries = vec![object("a/b.png")];
        let enabled = by_item(&object_menu_enabled(&["a/b.png".into()], &entries));
        assert!(
            enabled
                .iter()
                .all(|(item, on)| *on == (*item != ObjectMenuItem::Favorite)),
            "单个文件时隐藏目录收藏：{enabled:?}"
        );
    }

    #[test]
    fn multiple_selection_disables_single_target_items() {
        let entries = vec![object("a/1.png"), object("a/2.png")];
        let targets = vec!["a/1.png".to_string(), "a/2.png".to_string()];
        let enabled = by_item(&object_menu_enabled(&targets, &entries));
        for (item, on) in enabled {
            // 多选文件：批量下载合法，详情/定位/重命名仍禁用。
            let expected = matches!(
                item,
                ObjectMenuItem::Download
                    | ObjectMenuItem::CopyUrl
                    | ObjectMenuItem::CopyKey
                    | ObjectMenuItem::OtherLink
                    | ObjectMenuItem::Purge
                    | ObjectMenuItem::CopyTo
                    | ObjectMenuItem::MoveTo
                    | ObjectMenuItem::Delete
            );
            assert_eq!(on, expected, "{item:?} 在多选时的可用性不符");
        }
    }

    #[test]
    fn directory_disables_file_only_items() {
        // commonPrefix 形态的目录（条目里没有对象）。
        let entries = vec![ListingEntry::CommonPrefix("photos/".into())];
        let enabled = by_item(&object_menu_enabled(&["photos/".into()], &entries));
        for (item, on) in enabled {
            let expected = matches!(item, ObjectMenuItem::Download | ObjectMenuItem::Favorite);
            assert_eq!(on, expected, "{item:?} 在目录目标上的可用性不符");
        }

        // 以 `/` 结尾但条目缺失（列表刚刷新）也必须按目录处理。
        let enabled = by_item(&object_menu_enabled(&["logs/".into()], &[]));
        assert_eq!(
            enabled
                .iter()
                .find(|(item, _)| *item == ObjectMenuItem::Download)
                .map(|(_, on)| *on),
            Some(false)
        );
    }

    #[test]
    fn mixed_download_selection_never_exposes_directory_to_file_actions() {
        let entries = vec![
            object("x.png"),
            ListingEntry::CommonPrefix("a/".into()),
            ListingEntry::CommonPrefix("b/".into()),
        ];
        for targets in [["x.png", "a/"], ["a/", "x.png"], ["a/", "b/"]] {
            let targets = targets.map(str::to_string);
            assert!(
                object_menu_enabled(&targets, &entries)
                    .iter()
                    .all(|enabled| !*enabled)
            );
        }
    }

    #[test]
    fn batch_download_stays_available_for_multiple_files() {
        let entries = vec![object("a/1.png"), object("a/2.png")];
        let targets = vec!["a/1.png".to_string(), "a/2.png".to_string()];
        let enabled = by_item(&object_menu_enabled(&targets, &entries));
        let on = |item: ObjectMenuItem| {
            enabled
                .iter()
                .find(|(candidate, _)| *candidate == item)
                .map(|(_, on)| *on)
                .unwrap()
        };
        assert!(on(ObjectMenuItem::Download), "多选文件必须可批量下载");
        assert!(!on(ObjectMenuItem::Details));
        assert!(on(ObjectMenuItem::CopyUrl));
        assert!(!on(ObjectMenuItem::Rename));

        // 纯目录：没有可下载的对象。
        let dirs = vec!["a/".into(), "b/".into()];
        let directory_enabled = by_item(&object_menu_enabled(&dirs, &[]));
        let dir_download = directory_enabled
            .iter()
            .find(|(candidate, _)| *candidate == ObjectMenuItem::Download)
            .map(|(_, on)| *on);
        assert_eq!(dir_download, Some(false), "纯目录目标不允许「下载…」");
    }

    #[test]
    fn no_target_disables_everything() {
        let enabled = object_menu_enabled(&[], &[]);
        assert_eq!(enabled.len(), object_menu_items().len());
        assert!(enabled.iter().all(|on| !on));
    }

    #[test]
    fn disabled_items_are_skipped_by_keyboard_navigation() {
        // 多选：高亮只能在「下载… / 复制到… / 移动到… / 删除…」之间循环。
        // （`seen` 里出现 0 就说明「详情」在禁用态被抓进了高亮）
        let entries = vec![object("a/1.png"), object("a/2.png")];
        let targets = vec!["a/1.png".to_string(), "a/2.png".to_string()];
        let enabled = object_menu_enabled(&targets, &entries);
        let mut highlight = None;
        let mut seen = Vec::new();
        for _ in 0..enabled.len() {
            highlight = next_highlight(highlight, enabled.len(), true, &enabled);
            seen.push(highlight.expect("至少要有一个可用项"));
        }
        assert!(
            seen.iter().all(|ix| enabled[*ix]),
            "高亮落在禁用项上：{seen:?}"
        );
        assert!(!seen.contains(&0), "「详情」在禁用时不允许被高亮选中");
    }

    #[test]
    fn labels_follow_the_ellipsis_rule() {
        // 需要输入/二次确认的动作带 …；「详情」「复制链接」立即执行，不带。
        assert_eq!(object_menu_item_label(ObjectMenuItem::Details), "详情");
        assert_eq!(object_menu_item_label(ObjectMenuItem::CopyUrl), "复制链接");
        for item in [
            ObjectMenuItem::Download,
            ObjectMenuItem::Rename,
            ObjectMenuItem::CopyTo,
            ObjectMenuItem::MoveTo,
            ObjectMenuItem::Delete,
        ] {
            assert!(
                object_menu_item_label(item).ends_with('…'),
                "{item:?} 缺少省略号"
            );
        }
        for item in [
            TopMoreMenuItem::CreateFolder,
            TopMoreMenuItem::CopyTo,
            TopMoreMenuItem::MoveTo,
            TopMoreMenuItem::Delete,
        ] {
            assert!(
                top_more_menu_item_label(item).ends_with('…'),
                "{item:?} 缺少省略号"
            );
        }
    }
}
