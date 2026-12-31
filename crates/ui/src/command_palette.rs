//! 命令面板（⌘K）。
//!
//! 过滤、虚拟列表、键盘导航与无障碍语义由 GPUI Kit `Command` 提供；
//! 本层只保留应用命令及动态 Bucket 跳转的编排。

use std::rc::Rc;

use gpui::{
    Action, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Window,
    deferred, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, IndexPath, Sizable as _, Size, command::Command,
    command::CommandGroup, command::CommandItem, command::CommandState, h_flex, kbd::Kbd, v_flex,
};

use crate::actions::{
    AddAccount, AddFavorite, AdvancedSearch, CdnHistory, CheckForUpdates, CloseWindow,
    CopyMarkdown, CopyObjectKey, CopyObjectUrl, CopyOtherLink, DeleteObject, DismissCommandPalette,
    DownloadObject, EditAccount, FocusPath, LocateObject, NavigateBack, NavigateForward,
    ObjectDetails, OpenAbout, OpenObject, OpenReleaseNotes, OpenSettings, OpenTransferDrawer,
    PasteScreenshot, PauseAllTransfers, PreviewObject, Quit, Refresh, RefreshCdn, RenameObject,
    ResumeAllTransfers, RevealInFinder, SaveTextObject, SelectObjectAll, ShareDomains,
    ToggleSidebar, UploadFiles, UploadFolder,
};
use crate::theme;
use crate::tokens;

/// 卡片的最大宽度。
const CARD_WIDTH: f32 = 580.;
/// 窄窗口下卡片距窗口左右边缘的最小留白。
const CARD_GUTTER: f32 = 24.;
/// 行首图标的基准尺寸。
const ROW_ICON: f32 = 15.;

/// 自定义命令处理器（用于动态 Bucket 跳转，无键位提示）。
pub type PaletteHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// 命令种类：分发共享 gpui Action，或直接执行动态闭包。
pub enum CommandKind {
    Action(Box<dyn Action>),
    Handler(PaletteHandler),
}

pub struct PaletteCommand {
    pub title: SharedString,
    pub keywords: Vec<SharedString>,
    pub kind: CommandKind,
    /// 行首语义图标（`None` 时该行无图标）。
    icon: Option<Icon>,
}

impl PaletteCommand {
    pub fn action(title: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        Self {
            title: title.into(),
            keywords: Vec::new(),
            kind: CommandKind::Action(action),
            icon: None,
        }
    }

    pub fn handler<F>(title: impl Into<SharedString>, handler: F) -> Self
    where
        F: Fn(&mut Window, &mut App) + 'static,
    {
        Self {
            title: title.into(),
            keywords: Vec::new(),
            kind: CommandKind::Handler(Rc::new(handler)),
            icon: None,
        }
    }

    pub fn keywords(mut self, keywords: &'static [&'static str]) -> Self {
        self.keywords = keywords.iter().map(|keyword| (*keyword).into()).collect();
        self
    }

    /// 行首图标；尺寸与颜色由行模板统一给（见 `command_row`）。
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
}

pub struct CommandPaletteView {
    state: Entity<CommandState>,
    /// 前 `action_count` 项归「命令」组，其余为「空间」组（动态 Bucket 跳转）。
    commands: Vec<PaletteCommand>,
    action_count: usize,
    query: String,
    open: bool,
}

fn named_icon(name: IconName) -> Icon {
    Icon::new(name)
}

/// 单行模板：图标（15px muted）+ 标题（13px）+ 右侧快捷键 `Kbd`
/// （动态 Bucket 跳转无键位，改显 `Bucket` 提示）。
fn command_row(
    icon: Option<Icon>,
    title: SharedString,
    is_handler: bool,
    binding: Option<Kbd>,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let faint = crate::theme::faint_foreground(theme);
    h_flex()
        .w_full()
        .h(px(31.))
        .items_center()
        .gap(tokens::gap_item())
        .children(icon.map(|icon| icon.size(tokens::text(ROW_ICON)).text_color(muted)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(tokens::body())
                .line_height(px(20.))
                .child(title),
        )
        .when(is_handler, |row| {
            row.child(
                div()
                    .text_size(tokens::caption())
                    .text_color(faint)
                    .child("Bucket"),
            )
        })
        .children(binding.map(|kbd| kbd.outline().text_size(tokens::caption())))
}

fn empty_state(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let faint = crate::theme::faint_foreground(theme);
    v_flex()
        .w_full()
        .items_center()
        .justify_center()
        .gap(tokens::gap_tight())
        .py(tokens::pad_stage())
        .child(
            Icon::new(IconName::Search)
                .size(tokens::text(14.))
                .text_color(faint),
        )
        .child(
            div()
                .text_size(tokens::body())
                .text_color(theme.muted_foreground)
                .child("无匹配命令"),
        )
        .child(
            div()
                .text_size(tokens::label())
                .text_color(faint)
                .child("试试输入「上传」「空间」「设置」"),
        )
}

fn footer(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    let c = crate::theme::app_colors(theme.mode);
    h_flex()
        .w_full()
        .justify_end()
        .items_center()
        .gap(tokens::gap_group())
        .px(tokens::pad_card())
        .py(tokens::pad_ctrl_sm())
        .bg(c.surface_subtle)
        .border_t_1()
        .border_color(c.border)
        // 底圆角显式给（走查 P2-2）：否则底部提示条的两个直角会盖住卡片的 10px 圆角。
        .rounded_bl(tokens::radius_lg())
        .rounded_br(tokens::radius_lg())
        .text_size(tokens::caption())
        .text_color(c.faint_foreground)
        .child("↑↓ 选择 · ↵ 执行 · Esc 关闭")
}

/// 命令面板条目在分组模型中的位置：section 0 =「命令」，section 1 =「空间」。
fn flat_index(action_count: usize, total: usize, index: IndexPath) -> Option<usize> {
    match index.section {
        0 if index.row < action_count => Some(index.row),
        1 if total > action_count && index.row < total - action_count => {
            Some(action_count + index.row)
        }
        _ => None,
    }
}

/// 非空查询时在分组标题后追加组内匹配数（与 `Command` 的标题/关键词匹配一致）。
fn group_heading(label: &str, commands: &[PaletteCommand], query_lower: &str) -> String {
    if query_lower.is_empty() {
        return label.to_string();
    }
    let count = commands
        .iter()
        .filter(|command| command_matches(command, query_lower))
        .count();
    format!("{label} · {count} 项匹配")
}

fn command_matches(command: &PaletteCommand, query_lower: &str) -> bool {
    command.title.to_lowercase().contains(query_lower)
        || command
            .keywords
            .iter()
            .any(|keyword| keyword.to_lowercase().contains(query_lower))
}

impl CommandPaletteView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>, extra: Vec<PaletteCommand>) -> Self {
        Self::for_workspace(window, cx, extra, false)
    }

    pub(crate) fn for_workspace(
        window: &mut Window,
        cx: &mut Context<Self>,
        extra: Vec<PaletteCommand>,
        expanded: bool,
    ) -> Self {
        let transfer = PaletteCommand::action(
            crate::app_menu::transfer_drawer_label(expanded),
            Box::new(OpenTransferDrawer),
        )
        .keywords(&["transfer", "传输", "任务", "队列"])
        .icon(crate::ui::transfer_icon());
        let mut commands = if expanded {
            vec![
                transfer,
                PaletteCommand::action("暂停全部传输", Box::new(PauseAllTransfers))
                    .keywords(&["pause"]),
                PaletteCommand::action("继续全部传输", Box::new(ResumeAllTransfers))
                    .keywords(&["resume"]),
            ]
        } else {
            let mut commands = Self::default_commands();
            commands.push(transfer);
            commands
        };
        let action_count = commands.len();
        if !expanded {
            commands.extend(extra);
        }
        Self {
            state: cx.new(|cx| CommandState::new(window, cx)),
            commands,
            action_count,
            query: String::new(),
            open: true,
        }
    }

    fn default_commands() -> Vec<PaletteCommand> {
        vec![
            PaletteCommand::action("切换边栏", Box::new(ToggleSidebar))
                .keywords(&["sidebar", "panel"])
                .icon(named_icon(IconName::PanelLeft)),
            PaletteCommand::action("关闭窗口", Box::new(CloseWindow))
                .keywords(&["close", "window"])
                .icon(named_icon(IconName::Close)),
            PaletteCommand::action("退出 Stratum", Box::new(Quit))
                .keywords(&["quit", "exit"])
                .icon(named_icon(IconName::ArrowRight)),
            PaletteCommand::action("添加账号", Box::new(AddAccount))
                .keywords(&["account", "add", "qiniu", "aliyun", "tencent", "cos"])
                .icon(named_icon(IconName::Plus)),
            PaletteCommand::action("修改账号信息…", Box::new(EditAccount))
                .keywords(&["account", "edit", "rename", "modify"])
                .icon(crate::ui::pencil_icon()),
            PaletteCommand::action("关于 Stratum", Box::new(OpenAbout))
                .keywords(&["about", "version", "license"])
                .icon(named_icon(IconName::Info)),
            PaletteCommand::action("本版本更新内容", Box::new(OpenReleaseNotes))
                .keywords(&["版本", "changelog", "release notes"])
                .icon(named_icon(IconName::Info)),
            PaletteCommand::action("检查更新", Box::new(CheckForUpdates))
                .keywords(&["update", "upgrade", "version", "release"])
                .icon(named_icon(IconName::RefreshCw)),
            PaletteCommand::action("设置…", Box::new(OpenSettings))
                .keywords(&["settings", "preferences", "ttl", "clipboard"])
                .icon(named_icon(IconName::Settings)),
            PaletteCommand::action("下载对象…", Box::new(DownloadObject))
                .keywords(&["download", "object"])
                .icon(crate::ui::download_icon()),
            PaletteCommand::action("用默认应用打开", Box::new(OpenObject))
                .keywords(&["open", "with", "launch"])
                .icon(crate::ui::link_icon()),
            PaletteCommand::action("在 Finder 中显示", Box::new(RevealInFinder))
                .keywords(&["finder", "show", "reveal", "folder"])
                .icon(named_icon(IconName::FolderOpen)),
            PaletteCommand::action("上传文件…", Box::new(UploadFiles))
                .keywords(&["upload", "file"])
                .icon(crate::ui::upload_icon()),
            PaletteCommand::action("上传文件夹…", Box::new(UploadFolder))
                .keywords(&["upload", "folder", "directory"])
                .icon(crate::ui::folder_plus_icon()),
            PaletteCommand::action("粘贴截图上传…", Box::new(PasteScreenshot))
                .keywords(&["paste", "screenshot", "image", "upload", "粘贴", "截图"])
                .icon(crate::ui::upload_icon()),
            PaletteCommand::action("刷新", Box::new(Refresh))
                .keywords(&["refresh", "reload"])
                .icon(named_icon(IconName::RefreshCw)),
            PaletteCommand::action("全选对象", Box::new(SelectObjectAll))
                .keywords(&["select", "all", "objects"])
                .icon(named_icon(IconName::Check)),
            PaletteCommand::action("重命名…", Box::new(RenameObject))
                .keywords(&["rename", "modify", "name"])
                .icon(crate::ui::pencil_icon()),
            PaletteCommand::action("删除对象…", Box::new(DeleteObject))
                .keywords(&["delete", "remove"])
                .icon(named_icon(IconName::Delete)),
            PaletteCommand::action("预览对象", Box::new(PreviewObject))
                .keywords(&["preview", "quick look"])
                .icon(named_icon(IconName::Eye)),
            PaletteCommand::action("详情", Box::new(ObjectDetails))
                .keywords(&["details", "info", "properties", "metadata", "对象详情"])
                .icon(named_icon(IconName::Info)),
            PaletteCommand::action("在云端显示", Box::new(LocateObject))
                .keywords(&["locate", "reveal", "cloud", "show", "云端", "定位"])
                .icon(named_icon(IconName::FolderOpen)),
            PaletteCommand::action("复制链接", Box::new(CopyObjectUrl))
                .keywords(&["copy", "url", "link", "share"])
                .icon(named_icon(IconName::Copy)),
            PaletteCommand::action("复制其他链接…", Box::new(CopyOtherLink))
                .keywords(&["copy", "other", "link", "ttl", "temporary", "链接"])
                .icon(named_icon(IconName::Copy)),
            PaletteCommand::action("复制对象 Key", Box::new(CopyObjectKey))
                .keywords(&["copy", "key", "object", "path", "对象"])
                .icon(named_icon(IconName::Copy)),
            PaletteCommand::action("复制为 Markdown", Box::new(CopyMarkdown))
                .keywords(&["copy", "markdown", "md", "link"])
                .icon(named_icon(IconName::File)),
            PaletteCommand::action("刷新 CDN 缓存…", Box::new(RefreshCdn))
                .keywords(&["cdn", "refresh", "cache", "purge", "缓存"])
                .icon(named_icon(IconName::RefreshCw)),
            PaletteCommand::action("保存并上传", Box::new(SaveTextObject))
                .keywords(&["save", "upload", "edit"])
                .icon(named_icon(IconName::CircleCheck)),
            PaletteCommand::action("收藏当前目录", Box::new(AddFavorite))
                .keywords(&["favorite", "star", "bookmark", "add", "收藏"])
                .icon(named_icon(IconName::Plus)),
            PaletteCommand::action("分享域名…", Box::new(ShareDomains))
                .keywords(&["domain", "share", "cdn", "host", "域名", "分享"])
                .icon(named_icon(IconName::Globe)),
            PaletteCommand::action("高级搜索…", Box::new(AdvancedSearch))
                .keywords(&["search", "advanced", "filter", "query", "筛选"])
                .icon(named_icon(IconName::Search)),
            PaletteCommand::action("查看 CDN 刷新记录", Box::new(CdnHistory))
                .keywords(&["cdn", "history", "refresh", "record", "任务", "历史"])
                .icon(named_icon(IconName::RefreshCw)),
            PaletteCommand::action("导航：后退", Box::new(NavigateBack))
                .keywords(&["back", "navigate", "history"])
                .icon(named_icon(IconName::ArrowLeft)),
            PaletteCommand::action("导航：前进", Box::new(NavigateForward))
                .keywords(&["forward", "navigate", "history"])
                .icon(named_icon(IconName::ArrowRight)),
            PaletteCommand::action("跳转路径…", Box::new(FocusPath))
                .keywords(&["go", "path", "jump", "prefix"])
                .icon(named_icon(IconName::ChevronRight)),
        ]
    }

    pub fn open(&self) -> bool {
        self.open
    }

    pub fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.focus_handle(cx).focus(window, cx);
    }

    pub fn close(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn execute(&mut self, index: IndexPath, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = flat_index(self.action_count, self.commands.len(), index) else {
            return;
        };
        let Some(command) = self.commands.get(index) else {
            return;
        };
        let command = match &command.kind {
            CommandKind::Action(action) => CommandKind::Action(action.boxed_clone()),
            CommandKind::Handler(handler) => CommandKind::Handler(handler.clone()),
        };

        self.close(window, cx);
        match command {
            CommandKind::Action(action) => window.dispatch_action(action, cx),
            CommandKind::Handler(handler) => handler(window, cx),
        }
    }

    fn command_items(&self, range: std::ops::Range<usize>) -> Vec<CommandItem> {
        self.commands[range]
            .iter()
            .map(|command| {
                let item = CommandItem::new()
                    .label(command.title.clone())
                    .keywords(command.keywords.clone());
                let action = match &command.kind {
                    CommandKind::Action(action) => Some(action.boxed_clone()),
                    CommandKind::Handler(_) => None,
                };
                let is_handler = action.is_none();
                let icon = command.icon.clone();
                let title = command.title.clone();
                item.child(move |window, cx| {
                    let binding = action
                        .as_ref()
                        .and_then(|action| Kbd::binding_for_action(action.as_ref(), None, window));
                    command_row(icon.clone(), title.clone(), is_handler, binding, cx)
                })
            })
            .collect()
    }
}

impl Render for CommandPaletteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let card_width = px(CARD_WIDTH).min((viewport.width - px(CARD_GUTTER * 2.)).max(px(0.)));
        let left = (viewport.width - card_width) / 2.;
        let top = px(96.);
        let max_card_h = (viewport.height - top - tokens::pad_stage()).max(px(180.));
        let list_max_h = px(320.).min((max_card_h - px(112.)).max(px(120.)));
        let confirm_owner = cx.weak_entity();
        let cancel_owner = cx.weak_entity();

        let actions = self.command_items(0..self.action_count);
        let spaces = self.command_items(self.action_count..self.commands.len());
        let query_lower = self.query.trim().to_lowercase();
        let mut command = Command::new(&self.state).group(
            CommandGroup::new()
                .label(group_heading(
                    "命令",
                    &self.commands[..self.action_count],
                    &query_lower,
                ))
                .items(actions),
        );
        if !spaces.is_empty() {
            command = command.group(
                CommandGroup::new()
                    .label(group_heading(
                        "空间",
                        &self.commands[self.action_count..],
                        &query_lower,
                    ))
                    .items(spaces),
            );
        }
        let query_owner = cx.weak_entity();
        let command = command
            .with_size(Size::Large)
            .placeholder("搜索命令…")
            .max_h(list_max_h)
            .empty(|_, _, cx| empty_state(cx))
            .footer(|_, _, cx| footer(cx))
            .on_query(move |query, _window, cx| {
                _ = query_owner.update(cx, |palette, cx| {
                    if palette.query.as_str() == query {
                        return;
                    }
                    palette.query = query.to_string();
                    cx.notify();
                });
            })
            .on_confirm(move |index, window, cx| {
                _ = confirm_owner.update(cx, |palette, cx| {
                    palette.execute(index, window, cx);
                });
            })
            .on_cancel(move |window, cx| {
                _ = cancel_owner.update(cx, |palette, cx| palette.close(window, cx));
            });

        let c = crate::theme::app_colors(cx.theme().mode);
        v_flex()
            .debug_selector(|| "command-palette-card".into())
            .absolute()
            .left(left)
            .top(top)
            .w(card_width)
            .max_h(max_card_h)
            .overflow_hidden()
            .rounded(tokens::radius_lg())
            .shadow(theme::modal_shadow(cx.theme().mode))
            .bg(c.popover)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_action(
                cx.listener(|palette, _: &DismissCommandPalette, window, cx| {
                    palette.close(window, cx);
                }),
            )
            .child(
                div().relative().w_full().child(command).child(deferred(
                    div()
                        .absolute()
                        .top(px(14.))
                        .right(px(14.))
                        .child(Kbd::label("Esc").outline().text_size(tokens::caption())),
                )),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn native_command_filters_and_confirms_dynamic_items(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });

        let confirmations = Rc::new(Cell::new(0));
        let confirmations_for_handler = confirmations.clone();
        let (palette, cx) = cx.add_window_view(move |window, cx| {
            CommandPaletteView::new(
                window,
                cx,
                vec![
                    PaletteCommand::handler("唯一动态命令", move |_, _| {
                        confirmations_for_handler.set(confirmations_for_handler.get() + 1);
                    })
                    .keywords(&["needle-unique"]),
                ],
            )
        });

        cx.run_until_parked();
        let state = cx.update(|window, cx| {
            _ = window.draw(cx);
            palette.read(cx).state.clone()
        });
        cx.update(|window, cx| {
            state.update(cx, |state, cx| {
                state.set_query("needle-unique", window, cx);
                assert_eq!(state.matched_count(), 1);
                state.focus(window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();

        assert_eq!(confirmations.get(), 1);
        assert!(!palette.read_with(cx, |palette, _| palette.open()));
    }

    #[test]
    fn grouped_headings_count_matches_and_index_follows_section() {
        let action =
            PaletteCommand::action("上传文件…", Box::new(UploadFiles)).keywords(&["upload"]);
        let jump = PaletteCommand::handler("跳转：bucket", |_, _| {}).keywords(&["空间"]);
        let actions = [action];
        let spaces = [jump];

        assert_eq!(group_heading("命令", &actions, ""), "命令");
        assert_eq!(group_heading("命令", &actions, "up"), "命令 · 1 项匹配");
        assert_eq!(group_heading("空间", &spaces, "空间"), "空间 · 1 项匹配");
        assert_eq!(group_heading("空间", &spaces, "upload"), "空间 · 0 项匹配");

        assert_eq!(flat_index(1, 2, IndexPath::new(0).section(0)), Some(0));
        assert_eq!(flat_index(1, 2, IndexPath::new(0).section(1)), Some(1));
        assert_eq!(flat_index(1, 2, IndexPath::new(1).section(1)), None);
        assert_eq!(flat_index(1, 1, IndexPath::new(0).section(1)), None);
    }

    #[test]
    fn default_commands_include_new_object_and_bucket_actions() {
        let commands = CommandPaletteView::default_commands();
        let titles: Vec<&str> = commands.iter().map(|c| c.title.as_ref()).collect();
        let expected = [
            "粘贴截图上传…",
            "详情",
            "在云端显示",
            "复制链接",
            "复制其他链接…",
            "复制对象 Key",
            "复制为 Markdown",
            "刷新 CDN 缓存…",
            "收藏当前目录",
            "分享域名…",
            "高级搜索…",
            "查看 CDN 刷新记录",
        ];
        for title in expected {
            let command = commands
                .iter()
                .find(|command| command.title.as_ref() == title)
                .unwrap_or_else(|| panic!("命令面板缺少「{title}」"));
            assert!(matches!(&command.kind, CommandKind::Action(_)));
        }

        let index_of = |title: &str| titles.iter().position(|t| *t == title).unwrap();
        let copy_link = index_of("复制链接");
        assert!(index_of("复制其他链接…") > copy_link);
        assert!(index_of("复制对象 Key") > copy_link);
        assert!(index_of("复制为 Markdown") > copy_link);
        assert!(index_of("刷新 CDN 缓存…") > copy_link);

        for (query, title) in [
            ("screenshot", "粘贴截图上传…"),
            ("markdown", "复制为 Markdown"),
            ("key", "复制对象 Key"),
            ("cdn", "刷新 CDN 缓存…"),
            ("cdn", "查看 CDN 刷新记录"),
            ("domain", "分享域名…"),
            ("favorite", "收藏当前目录"),
            ("filter", "高级搜索…"),
        ] {
            let command = commands
                .iter()
                .find(|command| command.title.as_ref() == title)
                .unwrap_or_else(|| panic!("命令面板缺少「{title}」"));
            assert!(command_matches(command, query));
        }
    }

    #[gpui::test]
    fn escape_closes_even_with_a_nonempty_query(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let (palette, cx) =
            cx.add_window_view(|window, cx| CommandPaletteView::new(window, cx, Vec::new()));

        cx.run_until_parked();
        let state = cx.update(|window, cx| {
            _ = window.draw(cx);
            let state = palette.read(cx).state.clone();
            state.update(cx, |state, cx| {
                state.set_query("refresh", window, cx);
                state.focus(window, cx);
            });
            state
        });
        assert!(state.read_with(cx, |state, cx| !state.query(cx).is_empty()));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();

        assert!(!palette.read_with(cx, |palette, _| palette.open()));
    }
}
