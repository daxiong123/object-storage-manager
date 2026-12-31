//! 主窗口 Workspace。
//!
//! 主窗口采用贯通侧栏和内容区两列布局。
//! - 统一标题栏提供导航、当前位置、版本更新与传输入口。
//! - 对象区的操作（上传 / 更多 / 过滤）在**表格正上方**的工具栏里（`object_list.rs` 的
//!   `render_object_toolbar`，操作在左、搜索在右）：它们作用于对象列表而非窗口，放在表格
//!   正上方更贴近作用范围，也不必和标题栏的窗口拖拽区抢位置。
//! - 自建侧栏通过 `RAIL_WIDTH` 定义折叠宽度，
//!   避免受库组件固定宽度限制。
//! - Sidebar 宽度用 gpui-component Resizable；折叠/展开切换布局变体（不同的 resizable group id），
//!   使每种变体各自记住拖拽后的宽度。
//! - Action 处理见 `crate::actions`：⌘⌥S / ⌘W / ⌘Q 与菜单共享同一 Action。
//!
//! 数据接线（里程碑 c）：Sidebar 渲染真实账号/空间，Content 渲染选中 Bucket 的
//! 对象列表。所有 IO（SQLite/Keychain/网络）经 `AppServices` 的阻塞方法丢进 gpui
//! 后台执行器（`background_executor().spawn`），窗口显示永不被 IO 阻塞；
//! UI 状态更新统一回主线程 `this.update` + `cx.notify()`。
//!
//! 串台防护：每次异步加载携带自增代号（generation）。用户快速切换账号/桶时，
//! 过期任务的结果因代号不匹配被丢弃，不会覆盖新选中项的状态。

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use gpui::Subscription;
use gpui::{
    Anchor, AnchoredPositionMode, AnyElement, App, AppContext as _, ClickEvent, Context, Entity,
    ExternalPaths, FocusHandle, Img, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, ObjectFit, ParentElement as _, PathPromptOptions, Pixels, Point, Render,
    ScrollStrategy, SharedString, StatefulInteractiveElement as _, Styled, StyledImage as _,
    UniformListScrollHandle, Window, anchored, deferred, div, img, point, prelude::FluentBuilder,
    px, uniform_list,
};
use gpui_component::{
    ActiveTheme, Disableable as _, FocusTrapElement as _, Icon, IconName, Sizable, Size, Theme,
    button::Button, button::ButtonVariants as _, checkbox::Checkbox, h_flex, input::Editor,
    input::EditorState, input::Input, input::InputEvent, input::InputState, resizable::h_resizable,
    resizable::resizable_panel, spinner::Spinner, v_flex,
};

use object_storage_app::AppServices;
use object_storage_core::ByteProgress;
use object_storage_domain::{
    Account, Bucket, CloudObject, ListObjectsRequest, ListingEntry, ProviderKind,
};
use object_storage_transfer::{
    TaskRunner, TransferEngine, TransferKind, TransferOp, TransferRequest, TransferState,
    TransferTask,
};

use crate::PaletteCommand;
use crate::account_modal::AccountModal;
use crate::actions::{
    AddAccount, CheckForUpdates, CloseWindow, CopyObjectUrl, DeleteObject, DismissFilter,
    DismissPrompt, DismissRename, DownloadObject, EditAccount, FocusObjectSearch, FocusPath,
    FormatCode, HideApp, HideOtherApps, MenuConfirm, MenuDismiss, MenuSelectNext, MenuSelectPrev,
    MinimizeWindow, NavigateBack, NavigateForward, OpenAbout, OpenCommandPalette, OpenObject,
    OpenSettings, OpenTransferDrawer, PauseAllTransfers, PreviewObject, Quit, Refresh,
    RenameObject, ResumeAllTransfers, RevealInFinder, SaveTextObject, SelectBucketByName,
    SelectObjectAll, SelectObjectNext, SelectObjectNextRange, SelectObjectPrev,
    SelectObjectPrevRange, ShowAllApps, ToggleSidebar, UnifiedDismiss, UploadFiles, UploadFolder,
    ZoomWindow,
};
use crate::command_palette::CommandPaletteView;
use crate::settings_modal::SettingsModal;
use crate::tokens;
use crate::ui;
use crate::ui::overlay;

// 各 feature 模块（对齐 waku 的 src/app/* 分层）。子模块以 `use super::*;` 取用
// 本模块的类型与 import；这里把它们的条目 glob 回来，使整棵模块树看到的名称与拆分前
// 单文件一致，拆分因此是纯搬运而非重写。只含 `impl` 方法的模块不需要 glob——
// 固有方法随类型可见，import 它只会得到一条 unused_imports。

mod accounts;
mod advanced_search;
mod app_menus;
mod buckets;
mod code_format;
mod copy_move;
mod delete;
mod details;
mod download;
mod favorites;
mod folder;
mod format;
mod menus;
mod object_list;
mod objects;
mod palette;
mod preview;
mod prompt;
mod quit;
mod remote_navigation;
mod rename;
pub use rename::inline_rename_field;
mod selection;
mod settings;
mod sharing;
use self::sharing::{ShareAction, Sharing};
mod sidebar;
mod sort;
mod titlebar;
mod transfers;
mod update;
mod upload;

#[cfg(test)]
pub(crate) mod test_ui;
#[cfg(test)]
mod tests;

use self::code_format::*;
use self::format::*;
// 菜单模型（ToolbarMenu / TopMoreMenuItem / UploadMenuItem 等）定义在 menus.rs，
// 但状态字段在 mod.rs —— 所以这里要把它 glob 进来。
use self::menus::*;
use self::objects::*;
use self::preview::*;
use self::prompt::*;
use self::rename::*;
use self::selection::*;
// 面包屑的分段/折叠是纯函数（键盘导航与渲染共用同一条规则）。
use self::sort::*;
use self::titlebar::{breadcrumb_prefixes, collapse_breadcrumb};
use self::transfers::*;
use self::update::UpdateState;

/// 侧栏折叠为图标栏时的宽度。
pub(super) const RAIL_WIDTH: Pixels = px(52.);

/// 侧栏首次展开时的默认宽度。
pub(super) const SIDEBAR_DEFAULT: Pixels = px(226.);

pub(super) const SIDEBAR_MIN: Pixels = px(180.);

pub(super) const SIDEBAR_MAX: Pixels = px(360.);

/// 对象列表单页条数。三家 provider 的单页上限都是 1000（`PAGE_LIMIT_CHOICES`
/// 全部落在其内；COS 与七牛都按 1..=1000 校验）。列宽在 tokens.rs
/// （`col_size_width` / `col_time_width`，随字号缩放；表头与行共用保证对齐）。
pub(super) const OBJECTS_PAGE_LIMIT: u32 = 100;

/// 「每页条数」可选档位（参照实现底栏右下角那个选择器）。服务端列举本来就是
/// **单页条数上限**语义（`ListObjectsRequest::limit`），所以这一项做得到真值，
/// 不像页码那样只能编。
pub(super) const PAGE_LIMIT_CHOICES: [u32; 4] = [50, 100, 200, 500];

// 签名链接 TTL / 剪贴板清除秒数不再用编译期常量：运行时取 self.settings
// （settings.json，⌘, 可改；默认值见 object-storage-persistence）。
/// 侧栏/内容区的异步加载状态。`Loaded` 不单独建模——数据非空且 state==Idle 即加载完成。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AsyncState {
    Idle,
    Loading,
    Failed(String),
}

/// 下载结果提示（成功/失败一次一笇）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DownloadMessage {
    is_error: bool,
    text: String,
}

/// 侧栏手风琴树里单个账号节点的展开/懒加载缓存（按 `account_id` 独立维护）。
///
/// 支持多账号同时展开；`state == Idle && loaded` 表示 buckets 已取回。
pub(super) struct AccountNode {
    pub expanded: bool,
    pub buckets: Vec<Bucket>,
    pub state: AsyncState,
    /// 是否已经发出过加载（失败后由「点击重试」复位）
    pub loaded: bool,
}

impl Default for AccountNode {
    fn default() -> Self {
        Self {
            expanded: false,
            buckets: Vec::new(),
            state: AsyncState::Idle,
            loaded: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PreviewKind {
    Image,
    Text,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObjectMenuItem {
    Details,
    CopyUrl,
    OtherLink,
    CopyKey,
    Markdown,
    Purge,
    Locate,
    Favorite,
    Download,
    Rename,
    CopyTo,
    MoveTo,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TopMoreMenuItem {
    CreateFolder,
    Favorite,
    ShareDomains,
    CdnHistory,
    CopyTo,
    MoveTo,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CopyMoveMode {
    Copy,
    Move,
}

pub(super) struct CopyMoveState {
    mode: CopyMoveMode,
    source_keys: Vec<String>,
    owner: Account,
    space: Bucket,
    sources: HashMap<String, CloudObject>,
    target_prefix: String,
    filter: Entity<InputState>,
    entries: Vec<ListingEntry>,
    state: AsyncState,
}

pub struct WorkspaceView {
    focus_handle: FocusHandle,
    object_list_active: bool,
    /// 无输入框弹层（预览/详情/关于）的焦点句柄：打开时聚焦，Esc 经
    /// context "Overlay" 沿焦点链派发到弹层的 UnifiedDismiss handler，
    /// 关闭后归还 Workspace 根。
    overlay_focus: FocusHandle,
    /// 应用内确认层的焦点句柄（Esc → UnifiedDismiss → 取消）。
    prompt_focus: FocusHandle,
    /// 当前待确认的应用内 sheet（替代 window.prompt）。
    pending_prompt: Option<PendingPrompt>,
    sidebar_collapsed: bool,
    /// 当前打开的命令面板（⌘K）。Some 时在根容器上渲染模态遮罩层；
    /// 面板关闭（open=false）后由此处置 None 并归还焦点。
    palette: Option<Entity<CommandPaletteView>>,
    /// 当前打开的账号模态（添加 / 修改账号信息，overlay 与命令面板同机制）。
    account_modal: Option<Entity<AccountModal>>,

    /// 组装好的应用服务（SQLite + Keychain + tokio 运行时），后台任务共享。
    services: Arc<AppServices>,

    // ---- 账号（Sidebar 上段） ----
    accounts: Vec<Account>,
    accounts_state: AsyncState,
    selected_account_id: Option<String>,
    /// 账号行单击/双击仲裁代数：单击延迟提交，双击或后续点击递增使其失效。
    account_click_gen: u64,
    /// 侧栏手风琴树：每个账号独立的展开态与空间懒加载缓存。
    account_nodes: HashMap<String, AccountNode>,
    /// 账号空间懒加载代号（每次请求自增，结果回来核对）。
    account_load_seq: u64,
    // ---- 空间（当前活动账号镜像；每个账号的完整缓存见 `account_nodes`） ----
    buckets: Vec<Bucket>,
    buckets_state: AsyncState,
    selected_bucket: Option<String>,

    // ---- 对象列表（Content；跟随选中桶异步加载，支持翻页与前缀下钻） ----
    entries: Vec<ListingEntry>,
    objects_state: AsyncState,
    /// 「加载更多」进行中（不影响整表状态，避免整表闪回加载态）
    loading_more: bool,
    /// 下一页标记；None 或空 = 没有更多
    next_marker: Option<String>,
    /// 当前浏览目录。目录以前缀表示，以 `/` 结尾。
    current_prefix: Option<String>,
    /// 桶内的回退栈和前进栈分别响应 ⌘[ 和 ⌘]。
    /// 历史项为浏览目录（None 表示根目录）。跳转会清空前进栈。
    /// 跳桶清空全部（历史只在桶内有意义）。
    nav_back: Vec<Option<String>>,
    nav_forward: Vec<Option<String>>,
    /// 当前预览/详情对象 Key（entries 内查找）
    selected_object_key: Option<String>,
    /// 文件选择集合按插入顺序去重。
    /// 目录仅作为下载目标，不加入批量文件操作。
    selected_object_keys: indexmap::IndexSet<String>,
    /// 范围选择锚点（对象序号；上次普通/⌘点击的对象，不含目录前缀）。
    selection_anchor: Option<usize>,
    /// 行内重命名进行中：(对象 key，输入框)。
    renaming: Option<(String, Entity<InputState>)>,
    /// rename 后台执行中（防重入）。
    renaming_busy: bool,
    /// 行内重命名的校验与提交错误。
    rename_error: Option<String>,
    /// 行内重命名期间监听工作区重新获焦，用于处理窗口切回同帧直接点到其他控件的取消。
    rename_focus_sub: Option<gpui::Subscription>,
    /// 工具栏的**前缀搜索**框（参照实现叫「文件前缀搜索」）。
    ///
    /// 懒创建：`WorkspaceView::new` 拿不到 `Window`，所以在首次渲染时建（同
    /// `ensure_preview_text_editor`）。它是工具栏的常驻控件，不再是 ⌘F 开关的浮层。
    ///
    /// 语义与服务端一致：提交时把输入值作为 `ListObjectsRequest::prefix` **重新列举**，
    /// 因此能查到「还没加载出来」的对象；本地过滤做不到这点。
    search_input: Option<Entity<InputState>>,
    /// 已提交的空间内搜索前缀。编辑搜索框时继续显示这一前缀的结果。
    search_prefix: Option<String>,
    /// ⌘L 路径跳转输入框（Some = 打开中；回车跳转，Esc 经 DismissFilter 关闭）。
    path_input: Option<Entity<InputState>>,
    /// 面包屑 `…` 菜单是否展开。菜单列出被折叠的上级目录。
    breadcrumb_menu_open: bool,
    /// 复制路径按钮的短暂勾选反馈（1.3s 后由 `breadcrumb_copy_gen` 校验回落）。
    breadcrumb_copied: bool,
    /// 复制反馈定时器代号：重复点击时旧定时器不得提前熄掉新反馈。
    breadcrumb_copy_gen: u64,
    /// 对象列表排序方式（工具栏循环切换；Natural = 列举原序）。
    object_sort: ObjectSort,
    /// 当前帧的显示顺序（`entries` 下标序列，已应用排序与过滤）。
    ///
    /// 每帧在 `render_object_list` 里重算一次并存到这里，而不是让行渲染闭包
    /// 各自去算：闭包每被调用一次就重排+重过滤一遍是 O(行数 log 行数)，
    /// 每帧会跑多次。存**下标**而不是克隆条目：既省掉 clone，也让「缓存过期」
    /// 只可能表现为下标越界，由取用处的 `get()` 兜住（不会渲染出错行）。
    display_order: Vec<usize>,
    /// 对象列表的虚拟滚动句柄（`uniform_list` 绑定；键盘导航用它把选中行滚进视野）。
    object_list_scroll: UniformListScrollHandle,
    upload_sync: objects::upload_sync::UploadSync,
    browse_generation: u64,
    failed_location: Option<remote_navigation::RemoteLocation>,
    advanced_search: Option<advanced_search::AdvancedSearch>,
    search_form: Option<advanced_search::SearchForm>,
    favorites: favorites::Favorites,
    search_restore_selection: Option<(
        indexmap::IndexSet<String>,
        Option<String>,
        UniformListScrollHandle,
    )>,
    /// 每页条数（底栏右下角选择器；默认 `OBJECTS_PAGE_LIMIT`）。
    page_limit: u32,
    /// 「每页条数」菜单是否展开，以及触发点的窗口坐标。
    page_limit_menu_open: bool,
    page_limit_menu_at: Option<Point<Pixels>>,
    /// 应用设置（settings.json 快照；⌘, 可改）。
    settings: object_storage_persistence::Settings,
    /// 设置文件的读写路径。
    settings_path: PathBuf,
    /// 唯一设置窗口的编辑状态，供通知与退出检查共享。
    settings_modal: Option<Entity<SettingsModal>>,
    settings_window: settings::SettingsWindow,
    /// 系统外观变化的订阅。**必须持有到视图销毁**：gpui 的 `Subscription` 是
    /// RAII，drop 即退订（`subscription.rs` 的 `Drop` 直接调 `unsubscribe()`）。
    /// 曾经把它绑成窗口创建闭包里的局部变量，于是闭包返回时订阅就被取消，
    /// 系统切亮/暗再也不通知本 App（主题只在启动和保存设置时更新过）。
    appearance_subscription: Option<Subscription>,
    /// 对象下载进行中（按钮置灰防重入）
    downloading: bool,
    /// 上传选文件面板打开中（防重入）
    uploading: bool,
    upload_scans: usize,
    /// 远端删除进行中
    deleting: bool,
    /// 预览对象下载/打开进行中
    previewing: bool,
    /// 已下载到本地缓存、供 GPUI img 直接渲染的预览路径
    preview_path: Option<PathBuf>,
    /// `preview_path` 所属对象（`account\0bucket\0key`）。只靠文件名后缀匹配会把 `a/x.txt`
    /// 的副本当成 `b/x.txt` 打开；复用缓存必须同时核对归属。
    preview_path_owner: Option<String>,
    /// 文本预览内容；编辑器使用 GPUI Kit EditorState，不自建 WebView
    preview_text: Option<String>,
    text_editor: Option<Entity<EditorState>>,
    /// 文本对象超过 `TEXT_PREVIEW_MAX_BYTES`：不给编辑器，浮层只提供「用系统应用打开」
    preview_oversized: bool,
    /// 图片预览缩放（0.5–2.0；100% = 1.0）。
    preview_picture: preview::PictureTransform,
    preview_edit: preview::TextPreview,
    /// 图片预览透明棋盘格开关（透明 PNG 默认开启）。
    preview_checker: bool,
    /// 文本编辑器自动换行（默认开启）。
    preview_wrap: bool,
    /// 复制全文的成功反馈（1.3s 后由 `preview_copy_gen` 校验回落）。
    preview_copied: bool,
    preview_copy_gen: u64,
    /// 最近一次格式化/压缩的内联诊断（解析失败时展示，不丢编辑内容）。
    preview_diagnostic: Option<CodeDiagnostic>,
    /// 最近一次格式化/压缩成功（显示「● 已格式化 · 未保存」）。
    preview_formatted: bool,
    /// 图片解码宽高（PNG/JPEG/GIF/WEBP 头解析所得；未知为 None）。
    preview_image_dims: Option<(u32, u32)>,
    /// 文件名/预览按钮触发的应用内预览弹层。
    preview_overlay_open: bool,
    /// 打开预览时置位：焦点必须在弹层元素**渲染挂载后**再设置——
    /// 在 on_mouse_down 处理器里立即 window.focus() 会被同一次点击的
    /// 后续处理覆盖（焦点回到 workspace 根），Esc 派发不到 Overlay context。
    preview_needs_focus: bool,
    /// 当前打开对象菜单的 object key。
    object_menu_open: Option<String>,
    /// 打开对象菜单时右键的**窗口坐标**（`MouseDownEvent.position`）。
    ///
    /// 菜单位置必须按这个点算，不能靠 `anchored()` 的默认锚定（它拿锚定元素
    /// 所在容器的原点当锚点，而行在滚动容器里、坐标空间与视口不一致，菜单会
    /// 跑到侧栏上）。右键位置是唯一不依赖容器/滚动坐标系的锚。
    object_menu_at: Option<Point<Pixels>>,
    /// 顶部「更多」菜单是否打开。
    /// 工具栏下拉菜单（上传 / 更多）：同一时刻只可能开一个，所以用枚举而不是
    /// 两个 bool——省掉「两个菜单同时开着」的不可能状态。
    toolbar_menu: Option<ToolbarMenu>,
    /// 触发「更多」菜单时的**窗口坐标**（点击点）。锚定必须用它，不能靠
    /// 「锚定元素所在容器的原点」——那个原点会随按钮所在的容器变化（按钮从
    /// 标题栏挪到内容区工具栏后就偏了），而窗口坐标与容器无关。
    toolbar_menu_at: Option<Point<Pixels>>,
    /// 对象菜单打开时记录的**动作目标集合**（见 `menu_targets_for`）。
    /// 菜单关闭后清空；清空后动作回落为普通选择集。
    object_menu_targets: Vec<String>,
    /// 上一次推给平台的菜单状态：与 `AppMenuState` 判等，只有变化才 `set_menus`。
    last_app_menu_state: Option<crate::app_menu::AppMenuState>,
    /// 弹出菜单的键盘高亮（对象右键 / 上传 / 更多）：`None` = 无高亮。
    ///
    /// 只覆盖带键盘导航的菜单；面包屑折叠菜单是一次性跳转、每页条数菜单是
    /// 单选即关，都不需要高亮态。
    menu_highlight: Option<usize>,
    /// 传输面板是否展开（显示每任务明细）。收起态仅显示一行汇总。
    transfers_expanded: bool,
    transfer_panel: TransferPanelState,
    exit_busy: bool,
    /// 当前是否显示对象详情弹层。
    details_overlay_open: bool,
    details: details::DetailsState,
    /// 当前是否显示「关于」弹层（独立于设置模态）。
    /// 删除确认 sheet 已弹出（gpui 禁止重入 prompt）
    delete_prompt_open: bool,
    /// 文本保存覆盖确认 sheet 已弹出
    save_prompt_open: bool,
    /// 正在生成并复制签名链接
    sharing: Sharing,
    /// 新建目录弹窗输入。
    create_folder_input: Option<Entity<InputState>>,
    create_folder_target: Option<folder::FolderTarget>,
    create_folder_error: Option<String>,
    /// 新建目录上传占位对象中。
    creating_folder: bool,
    /// 复制/移动目标选择弹窗。
    copy_move: Option<CopyMoveState>,
    /// 复制/移动执行中。
    copy_move_busy: bool,
    copy_move_gen: u64,
    /// 最近一次下载结果提示（入队确认/失败；失败用 danger 色）
    download_message: Option<DownloadMessage>,
    /// 传输引擎：下载入队，状态经 watch 令牌事件驱动回填 `transfers`（不轮询）
    engine: Arc<TransferEngine>,
    /// 引擎任务快照（watch 订阅任务回填；取消/继续/重试直接作用于引擎）
    transfers: Vec<TransferTask>,
    /// ⌘Q 确认面板（ConfirmSheet）已弹出：避免重入，二次 ⌘Q 直接忽略
    quit_prompt_open: bool,
    /// 自动更新状态（检查 / 下载 / 已就绪 / 手动检查结果）。
    update_state: UpdateState,
    /// 更新检查、安装和已安装版本说明使用同一个上层弹窗。
    release: update::ReleasePanel,

    // ---- 串台防护：账号/对象/预览各自的自增代号 ----
    bucket_gen: u64,
    object_gen: u64,
    preview_gen: u64,
}

/// 鼠标和键盘共用的选择意图。
///
/// 修饰键决定替换、切换或扩展选区。双击打开由行激活逻辑单独处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObjectSelectionIntent {
    /// ⌘Click：切换点击项的选中态（不改变其它项）。
    pub command: bool,
    /// ⇧Click：从锚点到点击项的范围选择（⌘⇧ 同理，增量）。
    pub shift: bool,
    /// ⌘A：全选当前列表可见对象。
    pub select_all: bool,
    /// 点击对象在 ordered_keys（不含目录前缀）中的下标；⌘A / 无命中项时为 None。
    /// 空白点击清空选择不在这里表达——它由列表容器直接调
    /// `clear_object_selection`（还要一并关菜单/弹层，纯函数表达不了）。
    pub clicked_index: Option<usize>,
}

/// 点击命中的条目类型。文件可多选，目录只可单选下载，双击进入。
pub(crate) enum ClickedEntry {
    Object(String),
    CommonPrefix(String),
    None,
}

/// 键盘移动方向（对象列表 / 预览）。到边界停止，不循环。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObjectNavDirection {
    Prev,
    Next,
}

/// 长路径折叠：中段收起为 `…`（点击直达被收起的最深一层），保留首段与
/// 最后 2 段（父目录 + 当前目录）。折叠后可见项数与 BREADCRUMB_MAX_VISIBLE
/// 一致（首段 + … + 尾 2 段 = 4）。折叠决策在纯函数（单测锁死），渲染层
/// 只消费结果。
///
/// 返回 `Option`：`None` = 未折叠（渲染完整路径）；
/// `Some((collapsed_prefix, tail))` = 首段后插入省略项，点击直达
/// `collapsed_prefix`（被收起段中最深一层的前缀），`tail` 为保留的尾段。
pub(super) const BREADCRUMB_MAX_VISIBLE: usize = 4;

/// 目录上传的一条文件：本地路径 + 云端相对 key（`/` 分隔，含顶层目录名）+ 字节数。
///
/// `size` 在后台目录递归时一并取得（`entry.metadata()`），供上传大小上限在
/// **入队前**筛选，避免为了判断大小再回 UI 线程 stat 一遍。
#[derive(Debug, Clone)]
pub(super) struct FolderUploadFile {
    source: PathBuf,
    metadata: std::fs::Metadata,
    relative_key: String,
    display_name: String,
    size: u64,
}

impl gpui::Focusable for WorkspaceView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_pending_notification(window, cx);
        self.ensure_preview_text_editor(window, cx);
        // 原生菜单栏跟随状态（隐藏/显示边栏、传输面板、各项 disabled）。
        // `sync_app_menus` 内部判等，状态没变就什么都不做。
        self.sync_app_menus(cx);
        // 前缀搜索框是工具栏常驻控件：懒创建（new() 拿不到 Window）
        self.ensure_search_input(window, cx);
        let theme = cx.theme().clone();
        let mut root = h_flex()
            .id("workspace")
            .relative() // 模态遮罩层的定位基准
            .size_full()
            .min_h_0()
            .key_context(
                if self.sharing.open()
                    || self.advanced_search_overlay_open()
                    || self.pending_prompt.is_some()
                    || self.transfers_expanded
                    || self.release.open()
                    || self.exit_busy
                {
                    "PromptRoot"
                } else if self.object_list_active
                    && self.selected_bucket.is_some()
                    && !self.any_overlay_open()
                {
                    "Workspace ObjectBrowser"
                } else {
                    "Workspace"
                },
            )
            .track_focus(&self.focus_handle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.open_menu().is_some() {
                        this.close_all_menus(window, cx);
                    }
                    // 从外部应用点回本窗口非输入区（first_mouse）时只激活窗口，
                    // 阻止事件继续冒泡到根节点 track_focus 抢走正在进行的行内重命名焦点。
                    if event.first_mouse && this.renaming.is_some() {
                        window.prevent_default();
                    }
                }),
            )
            .on_action(cx.listener(Self::handle_quit))
            .on_action(cx.listener(Self::handle_close_window))
            .on_action(cx.listener(Self::handle_open_settings))
            .on_action(cx.listener(Self::handle_hide_app))
            .on_action(cx.listener(Self::handle_hide_other_apps))
            .on_action(cx.listener(Self::handle_show_all_apps))
            .on_action(cx.listener(Self::handle_minimize_window))
            .on_action(cx.listener(Self::handle_zoom_window))
            .when(
                !self.sharing.open()
                    && !self.advanced_search_overlay_open()
                    && !self.exit_busy
                    && !self.release.open()
                    && self.pending_prompt.is_none(),
                |root| {
                    root.on_action(cx.listener(Self::handle_open_command_palette))
                        .on_action(cx.listener(Self::handle_open_transfer_drawer))
                        .on_action(cx.listener(Self::handle_pause_all_transfers))
                        .on_action(cx.listener(Self::handle_resume_all_transfers))
                },
            )
            .when(
                !self.exit_busy
                    && !self.sharing.open()
                    && !self.advanced_search_overlay_open()
                    && !self.transfers_expanded
                    && !self.release.open()
                    && self.pending_prompt.is_none(),
                |root| {
                    root.on_action(cx.listener(Self::handle_menu_select_prev))
                        .on_action(cx.listener(Self::handle_menu_select_next))
                        .on_action(cx.listener(Self::handle_menu_confirm))
                        .on_action(cx.listener(Self::handle_menu_dismiss))
                        .on_action(cx.listener(Self::handle_toggle_sidebar))
                        .on_action(cx.listener(Self::handle_open_add_modal))
                        .on_action(cx.listener(Self::handle_open_edit_account))
                        .on_action(cx.listener(Self::handle_download_object))
                        .on_action(cx.listener(Self::handle_preview_object))
                        .on_action(cx.listener(Self::handle_upload_files))
                        .on_action(cx.listener(Self::handle_upload_folder))
                        .on_action(cx.listener(Self::handle_refresh))
                        .on_action(cx.listener(Self::handle_delete_object))
                        .on_action(
                            cx.listener(|this, _: &crate::actions::CopyOtherLink, w, cx| {
                                if !this.any_overlay_open() {
                                    this.share_selected(ShareAction::Other, w, cx)
                                }
                            }),
                        )
                        .on_action(
                            cx.listener(|this, _: &crate::actions::CopyObjectKey, w, cx| {
                                if !this.any_overlay_open() {
                                    this.share_selected(ShareAction::Key, w, cx)
                                }
                            }),
                        )
                        .on_action(cx.listener(|this, _: &crate::actions::RefreshCdn, w, cx| {
                            if !this.any_overlay_open() {
                                this.share_selected(ShareAction::Purge, w, cx)
                            }
                        }))
                        .on_action(
                            cx.listener(|this, _: &crate::actions::CopyMarkdown, w, cx| {
                                if !this.any_overlay_open() {
                                    this.share_selected(ShareAction::Markdown, w, cx)
                                }
                            }),
                        )
                        .on_action(
                            cx.listener(|this, _: &crate::actions::ObjectDetails, w, cx| {
                                if !this.any_overlay_open() {
                                    this.open_details_overlay(w, cx)
                                }
                            }),
                        )
                        .on_action(
                            cx.listener(|this, _: &crate::actions::LocateObject, w, cx| {
                                if !this.any_overlay_open() {
                                    this.locate_selected_remote_object(w, cx)
                                }
                            }),
                        )
                        .on_action(
                            cx.listener(|this, _: &crate::actions::ShareDomains, w, cx| {
                                if !this.any_overlay_open() {
                                    this.manage_share_domains(w, cx)
                                }
                            }),
                        )
                        .on_action(cx.listener(|this, _: &crate::actions::AddFavorite, w, cx| {
                            if !this.any_overlay_open() {
                                this.add_current_favorite(w, cx)
                            }
                        }))
                        .on_action(cx.listener(|this, _: &crate::actions::CdnHistory, w, cx| {
                            if !this.any_overlay_open() {
                                this.open_cdn_history(w, cx)
                            }
                        }))
                        .on_action(cx.listener(
                            |this, _: &crate::actions::AdvancedSearch, w, cx| {
                                if !this.any_overlay_open() {
                                    this.open_advanced_search(w, cx)
                                }
                            },
                        ))
                        .on_action(cx.listener(
                            |this, _: &crate::actions::PasteScreenshot, w, cx| {
                                if !this.any_overlay_open() {
                                    this.paste_screenshot(w, cx)
                                }
                            },
                        ))
                        .on_action(cx.listener(Self::handle_copy_object_url))
                        .on_action(cx.listener(Self::handle_save_text_object))
                        .on_action(cx.listener(Self::handle_format_code))
                        .on_action(cx.listener(Self::handle_select_all))
                        .on_action(cx.listener(Self::handle_select_object_prev))
                        .on_action(cx.listener(Self::handle_select_object_next))
                        .on_action(cx.listener(Self::handle_select_object_prev_range))
                        .on_action(cx.listener(Self::handle_select_object_next_range))
                        .on_action(cx.listener(Self::handle_rename_object))
                        .on_action(cx.listener(Self::handle_dismiss_rename))
                        .on_action(cx.listener(Self::handle_focus_object_search))
                        .on_action(cx.listener(Self::handle_dismiss_filter))
                        .on_action(cx.listener(Self::handle_select_bucket_by_name))
                        .on_action(cx.listener(Self::handle_open_about))
                        .on_action(cx.listener(Self::handle_check_for_updates))
                        .on_action(cx.listener(Self::handle_open_release_notes))
                        .on_action(cx.listener(Self::handle_open_object))
                        .on_action(cx.listener(Self::handle_reveal_in_finder))
                        .on_action(cx.listener(Self::handle_navigate_back))
                        .on_action(cx.listener(Self::handle_navigate_forward))
                        .on_action(cx.listener(Self::handle_focus_path))
                },
            )
            .bg(theme.background)
            .text_color(theme.foreground)
            // Full-Height 贯通侧栏 + 内容列（顶栏 / 工具栏 / 列表 / 状态条）。
            .child(self.render_body(&theme, cx));

        if self.transfers_expanded {
            root = root.child(self.render_transfer_panel(&theme, window, cx));
        }
        // 模态遮罩层（先渲染 → 在下层），命令面板后渲染盖在其上。
        if let Some(modal) = self.account_modal.clone() {
            root = root.child(self.render_account_modal_overlay(&modal, &theme, cx));
        }
        if self.details_overlay_open && !self.sharing.open() {
            root = root.child(self.render_details_overlay(&theme, cx));
        }
        if self.preview_overlay_open && !self.sharing.open() {
            // 焦点在弹层元素挂载后设置（mouse_down 里设置会被同一点击覆盖）
            if self.preview_needs_focus {
                self.preview_needs_focus = false;
                window.focus(&self.overlay_focus, cx);
            }
            root = root.child(self.render_preview_overlay(&theme, cx));
        }
        if self.create_folder_input.is_some() {
            root = root.child(self.render_create_folder_overlay(&theme, cx));
        }
        if self.copy_move.is_some() {
            root = root.child(self.render_copy_move_overlay(&theme, cx));
        }
        if let Some(palette) = self.palette.clone() {
            root = root.child(self.render_palette_overlay(&palette, &theme, cx));
        }
        if self.release.open() {
            root = root.child(self.render_release(&theme, window, cx));
        } else if self.release.installed && !self.any_overlay_open() {
            root = root.child(self.render_installed_notice(&theme, cx));
        }
        if self.advanced_search_overlay_open() {
            root = root.child(self.render_advanced_search_overlay(&theme, cx));
        }
        if self.sharing.open() {
            root = root.child(self.render_sharing(&theme, cx));
        }
        if self.pending_prompt.is_some() {
            root = root.child(self.render_prompt_overlay(&theme, cx));
        }
        if self.exit_busy {
            root = root.child(
                overlay::mask(&theme).occlude().child(
                    overlay::surface(&theme).p(tokens::pad_sheet()).child(
                        h_flex()
                            .items_center()
                            .gap(tokens::gap_group())
                            .child(Spinner::new().with_size(Size::Small))
                            .child(if self.release.open() {
                                "正在保存队列并准备安装…"
                            } else {
                                "正在准备退出…"
                            }),
                    ),
                ),
            );
        }
        root
    }
}

/// 输入框是否处于 IME 组合态（存在未确认的预编辑文本）。
///
/// macOS 原生拼音下 AppKit 通常会先拦截组合态回车，但第三方输入法回流或测试
/// 派发仍可能让单行 `InputState::enter` 直接发射 `InputEvent::PressEnter`；在
/// 业务提交入口再检查 `marked_text_range`，避免选词回车误触发远端操作或跳转。
pub(super) fn input_is_ime_composing(
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    input.update(cx, |state, cx| {
        gpui::EntityInputHandler::marked_text_range(state, window, cx).is_some()
    })
}

impl WorkspaceView {
    pub fn new(services: Arc<AppServices>, cx: &mut Context<Self>) -> Self {
        let path = object_storage_persistence::settings_path()
            .expect("无法定位设置文件目录（Application Support）");
        Self::with_settings_path(services, path, cx)
    }

    /// 测试也走同一条设置读写路径，但不读取或写入使用者的应用目录。
    #[cfg(test)]
    fn for_test(services: Arc<AppServices>, cx: &mut Context<Self>) -> Self {
        let directory = tempfile::tempdir().expect("测试设置目录");
        let path = directory.path().join("settings.json");
        cx.on_release(move |_, _| drop(directory)).detach();
        Self::with_settings_path(services, path, cx)
    }

    fn with_settings_path(
        services: Arc<AppServices>,
        settings_path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        // 设置损坏必须显式报错，与数据库打不开同级，不能静默重置。
        let settings = object_storage_persistence::Settings::load_at(settings_path.clone())
            .unwrap_or_else(|error| panic!("设置文件损坏或不可读（{settings_path:?}）：{error}"));
        crate::theme::apply_settings(&settings, None, cx);
        // 传输引擎：任务执行体注入 AppServices 下载（provider 构建即锁即放），
        // 引擎把 future spawn 到 AppServices 的 tokio 运行时上（abort 即断流）。
        let runner: TaskRunner = {
            let services = Arc::clone(&services);
            Arc::new(move |request: TransferRequest| {
                let services = Arc::clone(&services);
                Box::pin(async move {
                    let (account, provider) = services
                        .build_transfer_provider(&request)
                        .await
                        .map_err(|e| e.to_string())?;
                    let progress = request.progress.clone();
                    let cb: ByteProgress =
                        Arc::new(move |done, total| progress.report(done, total));
                    match request.op {
                        TransferOp::Download => {
                            request.progress.begin_io()?;
                            download::run_download(&provider, &request, cb).await
                        }
                        TransferOp::Upload => {
                            if request.is_text_save {
                                preview::verify_text_save_source(
                                    &provider,
                                    &request.bucket,
                                    &request.key,
                                    &request.dest,
                                )
                                .await?;
                            }
                            let file = services.open_upload_source(&request).await?;
                            let progress = request.progress.clone();
                            let source = request.dest.clone();
                            request.progress.begin_io()?;
                            let started = std::time::Instant::now();
                            let result = provider
                                .upload_open_file(
                                    &request.bucket,
                                    &request.key,
                                    file,
                                    !request.is_text_save,
                                    Some(cb),
                                    Arc::new(move |identity| {
                                        progress.validate_upload_handle(identity)?;
                                        identity.verify_path(&source).map_err(|reason| {
                                            format!("提交前无法核对源文件：{reason}，请核对后重新提交")
                                        })?;
                                        progress.begin_upload_commit()?;
                                        if started.elapsed().as_secs() >= 1 {
                                            eprintln!("[transfer] event=upload_last_chunk attempt={progress:?} bytes={} elapsed_ms={}",
                                                identity.len(), started.elapsed().as_millis());
                                        }
                                        Ok(())
                                    }),
                                )
                                .await
                                .map_err(|e| services.record_upload_error(account.provider, &request, e));
                            if result.is_err() || started.elapsed().as_secs() >= 1 {
                                eprintln!(
                                    "[transfer] event=upload_finished attempt={:?} ok={} elapsed_ms={}",
                                    request.progress,
                                    result.is_ok(),
                                    started.elapsed().as_millis()
                                );
                            }
                            result
                        }
                    }
                })
            })
        };
        let engine = Arc::new(TransferEngine::new(
            services.runtime_handle(),
            runner,
            settings.transfer_concurrency as usize,
        ));

        engine.set_bandwidth(settings.upload_limit_kib, settings.download_limit_kib);

        // GPUI 的测试调度器只能在测试线程上被唤醒，真实的系统回调在其他线程运行。
        if !cfg!(test) {
            Self::install_transfer_monitors(&engine);
        }

        let mut this = Self {
            focus_handle: cx.focus_handle(),
            object_list_active: true,
            overlay_focus: cx.focus_handle(),
            prompt_focus: cx.focus_handle(),
            pending_prompt: None,
            sidebar_collapsed: false,
            palette: None,
            account_modal: None,
            services,
            accounts: Vec::new(),
            accounts_state: AsyncState::Idle,
            selected_account_id: None,
            account_click_gen: 0,
            account_nodes: HashMap::new(),
            account_load_seq: 0,
            buckets: Vec::new(),
            buckets_state: AsyncState::Idle,
            selected_bucket: None,
            entries: Vec::new(),
            objects_state: AsyncState::Idle,
            loading_more: false,
            next_marker: None,
            current_prefix: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            selected_object_key: None,
            selected_object_keys: indexmap::IndexSet::new(),
            selection_anchor: None,
            renaming: None,
            renaming_busy: false,
            rename_error: None,
            rename_focus_sub: None,
            search_input: None,
            search_prefix: None,
            path_input: None,
            object_sort: ObjectSort::default(),
            display_order: Vec::new(),
            object_list_scroll: UniformListScrollHandle::new(),
            upload_sync: Default::default(),
            browse_generation: 0,
            failed_location: None,
            advanced_search: None,
            search_form: None,
            favorites: Default::default(),
            search_restore_selection: None,
            page_limit: OBJECTS_PAGE_LIMIT,
            page_limit_menu_open: false,
            page_limit_menu_at: None,
            settings,
            settings_path,
            settings_modal: None,
            settings_window: settings::SettingsWindow::default(),
            appearance_subscription: None,
            downloading: false,
            uploading: false,
            upload_scans: 0,
            deleting: false,
            previewing: false,
            preview_path: None,
            preview_path_owner: None,
            preview_text: None,
            text_editor: None,
            preview_oversized: false,
            preview_picture: preview::PictureTransform::default(),
            preview_edit: preview::TextPreview::default(),
            preview_checker: false,
            preview_wrap: true,
            preview_copied: false,
            preview_copy_gen: 0,
            preview_diagnostic: None,
            preview_formatted: false,
            preview_image_dims: None,
            preview_overlay_open: false,
            preview_needs_focus: false,
            object_menu_open: None,
            object_menu_at: None,
            toolbar_menu: None,
            toolbar_menu_at: None,
            object_menu_targets: Vec::new(),
            menu_highlight: None,
            last_app_menu_state: None,
            transfers_expanded: false,
            transfer_panel: TransferPanelState::new(cx.focus_handle()),
            exit_busy: false,
            details_overlay_open: false,
            details: Default::default(),
            delete_prompt_open: false,
            save_prompt_open: false,
            sharing: Sharing::new(cx.focus_handle()),
            create_folder_input: None,
            create_folder_target: None,
            create_folder_error: None,
            creating_folder: false,
            copy_move: None,
            copy_move_busy: false,
            copy_move_gen: 0,
            download_message: None,
            engine: Arc::clone(&engine),
            transfers: Vec::new(),
            quit_prompt_open: false,
            update_state: UpdateState::Idle,
            release: update::ReleasePanel::new(cx.focus_handle()),
            bucket_gen: 0,
            object_gen: 0,
            preview_gen: 0,
            breadcrumb_menu_open: false,
            breadcrumb_copied: false,
            breadcrumb_copy_gen: 0,
        };
        this.load_accounts(cx);
        Self::subscribe_transfers(engine, cx);
        this.restore_persisted_transfers(cx);
        this
    }

    fn install_transfer_monitors(engine: &Arc<TransferEngine>) {
        // 将系统睡眠、唤醒与网络路径变化交给传输引擎。
        // - 睡眠 → suspend_all
        // - 网络断开（NWPathMonitor 非 satisfied）→ suspend_all
        // - 网络恢复（satisfied）→ resume_all
        // - 唤醒不立即 resume（唤醒瞬间网络常未就绪）；2s 后若路径状态仍
        //   satisfied 且没有新睡眠/断网事件则 resume_all。这样睡眠期间路径
        //   状态不变（NWPathMonitor 不再回调）时也不会永远停在 Waiting。
        // 回调只碰引擎（Send+Sync，无 gpui 实体），UI 经 watch 订阅自动刷新。
        // 约束：WorkspaceView 单窗口一次性创建，重复 new 会叠加监视器。
        let engine_sleep = Arc::clone(engine);
        let engine_down = Arc::clone(engine);
        let engine_up = Arc::clone(engine);
        let engine_wake = Arc::clone(engine);
        let path_available = Arc::new(AtomicBool::new(true));
        let wake_epoch = Arc::new(AtomicU64::new(0));
        let path_available_down = Arc::clone(&path_available);
        let path_available_up = Arc::clone(&path_available);
        let path_available_wake = Arc::clone(&path_available);
        let epoch_sleep = Arc::clone(&wake_epoch);
        let epoch_wake = Arc::clone(&wake_epoch);
        object_storage_macos::start_sleep_wake_monitor(
            Box::new(move || {
                epoch_sleep.fetch_add(1, Ordering::SeqCst);
                engine_sleep.suspend_all();
            }),
            Box::new(move || {
                let epoch = epoch_wake.fetch_add(1, Ordering::SeqCst) + 1;
                let engine = Arc::clone(&engine_wake);
                let available = Arc::clone(&path_available_wake);
                let epochs = Arc::clone(&epoch_wake);
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    if epochs.load(Ordering::SeqCst) == epoch && available.load(Ordering::SeqCst) {
                        engine.resume_all();
                    }
                });
            }),
        );
        object_storage_macos::start_network_monitor(
            Box::new(move || {
                path_available_down.store(false, Ordering::SeqCst);
                engine_down.suspend_all();
            }),
            Box::new(move || {
                path_available_up.store(true, Ordering::SeqCst);
                engine_up.resume_all();
            }),
        );
    }

    /// 订阅系统外观变化，把亮/暗同步到主题（窗口创建后调用一次）。
    ///
    /// 订阅被存进 `appearance_subscription` 字段——**这不是可选的**：
    /// gpui 的 `Subscription` 析构即退订，绑成局部变量会让订阅在函数返回时
    /// 立刻失效（这正是「系统切主题 App 不跟着切」的根因，见字段注释）。
    /// 视图与窗口同生命周期，所以存在视图上就等于订阅活到窗口关闭。
    pub fn watch_window_appearance(&mut self, window: &Window) {
        // 重复武装时先退掉旧的，避免同一窗口叠多个订阅
        self.appearance_subscription = Some(window.observe_window_appearance(|window, cx| {
            crate::theme::observe_appearance(window, cx);
        }));
    }

    /// 弹层 / 菜单都关掉之后，把焦点还给工作区根。
    ///
    /// 实机缺陷（走查 P1-2）：弹层里的 `Input` 关闭卸载后，gpui 不会自动把焦点
    /// 还给任何元素，于是 `⌘K` 之类的 Workspace 绑定全部失效，必须先用鼠标点一下
    /// 主区才恢复。所有弹层关闭路径统一调用本函数——**若还有别的弹层开着就不抢
    /// 焦点**（例如设置弹层里再弹删除确认）。
    pub(super) fn restore_workspace_focus(&self, window: &mut Window, cx: &mut App) {
        if self.any_overlay_open() {
            return;
        }
        window.focus(&self.focus_handle, cx);
    }

    /// 弹出菜单出现时把焦点拉到工作区根：菜单自己的键盘导航（↑ / ↓ / Enter / Esc）
    /// 绑定在 Workspace context 上，只有根持有焦点才会派发到它。
    ///
    /// 这是 P1-3 的关键一环：此前菜单打开时焦点仍可能停在搜索框（`ObjectFilter`
    /// context），Esc 走的是输入框的 `DismissFilter`，菜单自然关不掉。
    pub(super) fn focus_menu_root(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    /// 是否有任何会接管焦点的弹层/面板还开着（菜单不算：菜单不抢焦点）。
    pub(super) fn any_overlay_open(&self) -> bool {
        self.sharing.open()
            || self.advanced_search_overlay_open()
            || self.transfers_expanded
            || self.release.open()
            || self.exit_busy
            || self.preview_overlay_open
            || self.details_overlay_open
            || self.create_folder_input.is_some()
            || self.renaming.is_some()
            || self.copy_move.is_some()
            || self.account_modal.is_some()
            || self.palette.is_some()
            || self.pending_prompt.is_some()
    }

    pub(super) fn render_body(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // Full-Height 贯通侧栏：侧栏顶到窗口上缘（承载红黄绿灯与折叠按钮），
        // 右侧内容列自上而下 = 44px 顶栏 → 40px 轻量工具栏 → 列表 → 状态条。
        let sidebar = if self.sidebar_collapsed {
            // 折叠态 = 52px Rail + 1px 竖分隔线 + 内容列。**内容列不能不画**：
            // 走查 P1-1 的「⌘⌥S 后整块白屏」就是这里漏了 `render_content_column`，
            // 折叠分支只剩一个 Rail，剩下的宽度是空的。
            // `.size_full().min_w_0()` 不能少：只用 `h_full()` 时这个 h_flex 按内容
            // 自然宽度收缩，展开态 `h_resizable` 能撑满、折叠态却只铺到 ~672px，
            // 右半屏留白（走查 P1-1 残留）。
            h_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(self.render_sidebar_rail(theme, cx))
                .child(
                    div()
                        .w(px(1.))
                        .h_full()
                        .bg(crate::theme::app_colors(theme.mode).border),
                )
                .child(self.render_content_column(theme, cx))
                .into_any_element()
        } else {
            // 每种布局变体独立 group id：折叠态互不串宽。
            let group_id: &'static str = "workspace-layout-fullheight";
            h_resizable(group_id)
                .child(
                    resizable_panel()
                        .size(SIDEBAR_DEFAULT)
                        .size_range(SIDEBAR_MIN..SIDEBAR_MAX)
                        .child(self.render_sidebar(theme, cx).into_any_element()),
                )
                .child(self.render_content_column(theme, cx).into_any_element())
                .into_any_element()
        };
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .child(sidebar)
    }

    /// 右侧内容列：44px 顶栏 + render_content（工具栏/列表/状态条）。传输浮层不参与这里的布局。
    fn render_content_column(&mut self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(theme.background)
            .child(self.render_title_bar(theme, cx))
            .child(self.render_content(theme, cx))
    }
}

#[cfg(test)]
mod render_body_tests {
    /// 回归（走查 P1-1）：折叠侧栏时内容列必须一起画出来。
    ///
    /// 此前折叠分支只 push 了 `render_sidebar_rail`，右侧内容列整块消失，
    /// 表现为「⌘⌥S 后一片白屏」。这条断言直接锁住折叠分支里的两个 selectors。
    #[test]
    fn collapsed_sidebar_keeps_the_content_column() {
        let source = include_str!("mod.rs");
        let body = source
            .split("pub(super) fn render_body")
            .nth(1)
            .and_then(|tail| tail.split("fn render_content_column").next())
            .expect("找不到 render_body");
        let collapsed = body
            .split("if self.sidebar_collapsed {")
            .nth(1)
            .and_then(|tail| tail.split("} else {").next())
            .expect("找不到折叠分支");
        assert!(collapsed.contains("render_sidebar_rail"));
        assert!(
            collapsed.contains("render_content_column"),
            "折叠分支必须同时渲染右侧内容列"
        );
        assert!(
            collapsed.contains("h_flex()"),
            "折叠分支是横向布局：Rail + 分隔线 + 内容列"
        );
    }
}
