//! 设置窗口在所有分组间共用一份草稿，只有成功保存后才把新配置交给工作区。

use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, PromptButton, PromptLevel, Render,
    StatefulInteractiveElement as _, Styled, Window, div, px,
};
use gpui_component::{
    ActiveTheme, Disableable as _, Icon, IconName, IndexPath, Sizable as _, Size, ThemeMode,
    button::Button, button::ButtonCustomVariant, button::ButtonVariants as _, checkbox::Checkbox,
    h_flex, input::Input, input::InputEvent, input::InputState, input::MaskPattern,
    input::NumberInput, input::NumberInputEvent, input::NumberStep, input::StepAction,
    select::Select, select::SelectEvent, select::SelectState, v_flex,
};

use object_storage_persistence::{
    AppearanceMode, CODE_FONT_SIZE_DEFAULT, Settings, SettingsField, TRANSFER_CONCURRENCY_DEFAULT,
    TransferNotifications,
};

use crate::actions::{CloseWindow, DismissModal, OpenSettings, SaveSettings};
use crate::tokens;
use crate::ui;

fn optional_text(value: String) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_field<T: std::str::FromStr>(
    field: SettingsField,
    value: &str,
    message: &str,
) -> Result<T, (SettingsField, String)> {
    value
        .trim()
        .parse()
        .map_err(|_| (field, message.to_owned()))
}

const UI_FONT_SCALE_PERCENT_MIN: f64 = 85.0;
const UI_FONT_SCALE_PERCENT_MAX: f64 = 140.0;
const UI_FONT_SCALE_PERCENT_LABEL: &str = "界面字号缩放（百分比）";
const UI_FONT_SCALE_PERCENT_ERROR: &str = "界面字号缩放必须是 85% 到 140% 之间的百分比数字";

fn ui_font_scale_percent_error() -> (SettingsField, String) {
    (
        SettingsField::UiFontScale,
        UI_FONT_SCALE_PERCENT_ERROR.to_owned(),
    )
}

/// 将 f32 倍率格式化为不丢失原始精度的百分比文本。
fn format_ui_font_scale_percent(scale: f32) -> String {
    let percent = f64::from(scale) * 100.0;
    for decimals in 0..=6 {
        let text = format!("{percent:.decimals$}");
        if let Ok(parsed) = text.parse::<f64>()
            && (parsed / 100.0) as f32 == scale
        {
            return text;
        }
    }
    format!("{percent:.6}")
}

/// 解析百分比数字（允许尾部 ASCII `%`），返回百分比原值。
fn parse_ui_font_scale_percent(value: &str) -> Result<f64, (SettingsField, String)> {
    let trimmed = value.trim();
    let numeric = trimmed.strip_suffix('%').map_or(trimmed, str::trim_end);
    let percent = numeric
        .parse::<f64>()
        .map_err(|_| ui_font_scale_percent_error())?;
    if !percent.is_finite()
        || !(UI_FONT_SCALE_PERCENT_MIN..=UI_FONT_SCALE_PERCENT_MAX).contains(&percent)
    {
        return Err(ui_font_scale_percent_error());
    }
    Ok(percent)
}

/// 将百分比输入换算为 settings.json 使用的 f32 倍率。
fn parse_ui_font_scale(value: &str) -> Result<f32, (SettingsField, String)> {
    let percent = parse_ui_font_scale_percent(value)?;
    let scale = (percent / 100.0) as f32;
    if !scale.is_finite() || !(0.85..=1.40).contains(&scale) {
        return Err(ui_font_scale_percent_error());
    }
    Ok(scale)
}

/// 单步 1 个百分点并限制在 85–140；无效输入保持原值并返回错误。
fn step_ui_font_scale_percent(
    value: &str,
    action: StepAction,
) -> Result<Option<String>, (SettingsField, String)> {
    let current = parse_ui_font_scale_percent(value)?;
    let next = match action {
        StepAction::Increment => (current + 1.0).min(UI_FONT_SCALE_PERCENT_MAX),
        StepAction::Decrement => (current - 1.0).max(UI_FONT_SCALE_PERCENT_MIN),
    };
    if next == current {
        Ok(None)
    } else {
        Ok(Some(next.to_string()))
    }
}

/// 传输总限速编辑模式：不限速落盘 0，自定义为正整数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransferLimitMode {
    Unlimited,
    Custom,
}

/// 传输总限速输入单位；落盘统一换算为 KiB/s。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransferLimitUnit {
    KiBps,
    MiBps,
}

impl TransferLimitUnit {
    fn multiplier(self) -> u64 {
        match self {
            Self::KiBps => 1,
            Self::MiBps => 1024,
        }
    }
}

/// 区分上传与下载两组限速状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransferLimitKind {
    Upload,
    Download,
}

impl TransferLimitKind {
    fn field(self) -> SettingsField {
        match self {
            Self::Upload => SettingsField::UploadLimit,
            Self::Download => SettingsField::DownloadLimit,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Upload => "上传总限速",
            Self::Download => "下载总限速",
        }
    }
}

/// 1024 MiB/s，以 KiB/s 计。
const TRANSFER_LIMIT_KIB_MAX: u64 = Settings::TRANSFER_LIMIT_KIB_MAX as u64;
const TRANSFER_LIMIT_MIB_MAX: u64 = TRANSFER_LIMIT_KIB_MAX / 1024;
const TRANSFER_LIMIT_DEFAULT_TEXT: &str = "1024";

fn transfer_limit_error(kind: TransferLimitKind) -> (SettingsField, String) {
    (
        kind.field(),
        format!(
            "{}必须是 1 KiB/s 到 {TRANSFER_LIMIT_MIB_MAX} MiB/s 之间的正整数",
            kind.label()
        ),
    )
}

/// 把表单输入换算为 KiB/s。不限速恒为 0；自定义拒绝 0、负数、小数、溢出和超限。
fn parse_transfer_limit(
    kind: TransferLimitKind,
    mode: TransferLimitMode,
    unit: TransferLimitUnit,
    value: &str,
) -> Result<u32, (SettingsField, String)> {
    if mode == TransferLimitMode::Unlimited {
        return Ok(0);
    }
    let error = || transfer_limit_error(kind);
    let value: u64 = value.trim().parse().map_err(|_| error())?;
    if value == 0 {
        return Err(error());
    }
    let kib = value.checked_mul(unit.multiplier()).ok_or_else(&error)?;
    if kib > TRANSFER_LIMIT_KIB_MAX {
        return Err(error());
    }
    Ok(kib as u32)
}

/// 已保存的 KiB/s 值回填到模式、单位与输入框；能被 1024 整除时显示为 MiB/s。
fn transfer_limit_initial(value_kib: u32) -> (TransferLimitMode, TransferLimitUnit, String) {
    if value_kib == 0 {
        return (
            TransferLimitMode::Unlimited,
            TransferLimitUnit::KiBps,
            TRANSFER_LIMIT_DEFAULT_TEXT.to_string(),
        );
    }
    if value_kib.is_multiple_of(1024) {
        (
            TransferLimitMode::Custom,
            TransferLimitUnit::MiBps,
            (value_kib / 1024).to_string(),
        )
    } else {
        (
            TransferLimitMode::Custom,
            TransferLimitUnit::KiBps,
            value_kib.to_string(),
        )
    }
}

/// 顶部工具栏的固定分组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    General,
    Appearance,
    CodeFont,
    Transfer,
}

impl SettingsSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Appearance => "外观",
            Self::CodeFont => "代码字体",
            Self::Transfer => "传输与下载",
        }
    }

    pub fn window_size(self) -> gpui::Size<gpui::Pixels> {
        let height = match self {
            Self::General => 530.,
            Self::Appearance => 418.,
            Self::CodeFont => 358.,
            Self::Transfer => 758.,
        };
        gpui::size(
            tokens::text(566.).max(px(540.)),
            (tokens::text(height) + SETTINGS_TITLEBAR_HEIGHT).min(px(690.)),
        )
    }

    fn icon(self) -> Icon {
        match self {
            Self::General => Icon::default().data(include_bytes!(
                "../assets/icons/lucide-sliders-vertical.svg"
            )),
            Self::Appearance => {
                Icon::default().data(include_bytes!("../assets/icons/lucide-sun.svg"))
            }
            Self::CodeFont => {
                Icon::default().data(include_bytes!("../assets/icons/lucide-code.svg"))
            }
            // 传输统一用 Lucide `arrow-up-down`（与标题栏入口同一字形）。
            Self::Transfer => crate::ui::transfer_icon(),
        }
    }

    const ALL: [Self; 4] = [
        Self::General,
        Self::Appearance,
        Self::CodeFont,
        Self::Transfer,
    ];
}

/// 工作区负责系统跳转和更新检查。这些命令不得提交窗口内的草稿。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsCommand {
    NotificationSettings,
    CheckUpdate,
    ReleaseNotes,
    Migration,
}

/// 独立设置窗口的根视图。
pub struct SettingsModal {
    initial: Settings,
    ttl: Entity<InputState>,
    clipboard: Entity<InputState>,
    appearance_mode: AppearanceMode,
    /// 传输通知偏好（草稿；随「保存」落盘）。
    transfer_notifications: TransferNotifications,
    /// 传输面板内一次性通知引导是否已处理/忽略（主动选择模式时置 true）。
    notification_offer_dismissed: bool,
    /// 系统通知授权状态展示文案（由 WorkspaceView 经 `set_notification_status` 写入）。
    notification_status: String,
    /// 系统通知授权被拒/关闭：展示「打开系统设置…」入口。
    notification_blocked: bool,
    /// 待 WorkspaceView 消费的命令（观察者 `take_command` 取走）。
    pending_command: Option<SettingsCommand>,
    /// 界面字体下拉（含自定义字体名；None 选项 = 系统默认）
    ui_font_select: Entity<SelectState<Vec<FontOption>>>,
    ui_font_scale: Entity<InputState>,
    /// 代码字体下拉
    code_font_select: Entity<SelectState<Vec<FontOption>>>,
    code_font_size: Entity<InputState>,
    transfer_concurrency: Entity<InputState>,
    max_upload_size_mb: Entity<InputState>,
    /// 是否在菜单栏显示传输状态（草稿）。
    show_transfer_status: bool,
    upload_limit_mode: TransferLimitMode,
    upload_limit_unit: TransferLimitUnit,
    upload_limit_value: Entity<InputState>,
    download_limit_mode: TransferLimitMode,
    download_limit_unit: TransferLimitUnit,
    download_limit_value: Entity<InputState>,
    default_download_dir: Option<PathBuf>,
    /// 当前工具栏分组
    active_section: SettingsSection,
    /// 保存请求已发出、后台任务未返回
    saving: bool,
    error: Option<String>,
    /// 保存成功后的就地提示（footer 左侧；弹窗不关，验收反馈）
    saved_note: Option<String>,
    /// 待 WorkspaceView 应用的新设置（观察者 take_saved 取走）
    pending_saved: Option<(Settings, bool)>,
    /// 已确认关闭，交由工作区移除窗口。
    closed: bool,
    /// 保存时的目标路径（后台任务要用；从 load 时的路径推导）
    settings_path: PathBuf,
    focus: FocusHandle,
    directory_focus: FocusHandle,
    closing: bool,
    foreground: bool,
}

impl SettingsModal {
    pub fn new(
        settings: Settings,
        settings_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ttl = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("3600")
                .default_value(settings.signed_url_ttl_secs.to_string())
        });
        let clipboard = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("60")
                .default_value(settings.clipboard_clear_secs.to_string())
        });
        // 字体下拉选项：空串 = 系统默认 + 预设 + 当前自定义值（保证预选中命中）。
        let ui_font_items: Vec<FontOption> =
            font_select_items(UI_FONT_PRESETS, settings.ui_font_family.as_deref())
                .into_iter()
                .map(FontOption)
                .collect();
        let ui_font_select = cx.new(|cx| {
            SelectState::new(
                ui_font_items,
                selected_font_index(
                    &font_select_items(UI_FONT_PRESETS, settings.ui_font_family.as_deref()),
                    settings.ui_font_family.as_deref(),
                ),
                window,
                cx,
            )
        });
        let ui_font_scale = cx.new(|cx| {
            InputState::new(window, cx)
                .mask_pattern(MaskPattern::None)
                .placeholder("100")
                .default_value(format_ui_font_scale_percent(settings.ui_font_scale))
        });
        ui_font_scale.update(cx, |input, cx| {
            input.set_step(None::<NumberStep>, window, cx)
        });
        let code_font_items: Vec<FontOption> =
            font_select_items(CODE_FONT_PRESETS, settings.code_font_family.as_deref())
                .into_iter()
                .map(FontOption)
                .collect();
        let code_font_select = cx.new(|cx| {
            SelectState::new(
                code_font_items,
                selected_font_index(
                    &font_select_items(CODE_FONT_PRESETS, settings.code_font_family.as_deref()),
                    settings.code_font_family.as_deref(),
                ),
                window,
                cx,
            )
        });
        let code_font_size = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(CODE_FONT_SIZE_DEFAULT.to_string())
                .default_value(settings.code_font_size.to_string())
        });
        let transfer_concurrency = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TRANSFER_CONCURRENCY_DEFAULT.to_string())
                .default_value(settings.transfer_concurrency.to_string())
        });
        // 纯 Input（不挂 NumberInput 步进）：0 – 5119 这种宽范围直接打字，
        // 与同为宽范围的「签名链接有效期」一致；步进控件只配 10..24 / 1..8 那种小范围。
        let max_upload_size_mb = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .default_value(settings.max_upload_size_mb.to_string())
        });
        let (upload_limit_mode, upload_limit_unit, upload_limit_text) =
            transfer_limit_initial(settings.upload_limit_kib);
        let upload_limit_value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TRANSFER_LIMIT_DEFAULT_TEXT)
                .default_value(upload_limit_text)
        });
        let (download_limit_mode, download_limit_unit, download_limit_text) =
            transfer_limit_initial(settings.download_limit_kib);
        let download_limit_value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TRANSFER_LIMIT_DEFAULT_TEXT)
                .default_value(download_limit_text)
        });
        let default_download_dir = settings.default_download_dir.clone();
        // 字体选择确认后清掉过期的「已保存」提示（值已变化）。
        cx.subscribe_in(
            &ui_font_select,
            window,
            |this, _, _: &SelectEvent<_>, _, cx| {
                this.saved_note = None;
                cx.notify();
            },
        )
        .detach();
        cx.subscribe_in(
            &code_font_select,
            window,
            |this, _, _: &SelectEvent<_>, _, cx| {
                this.saved_note = None;
                cx.notify();
            },
        )
        .detach();
        for input in [
            &ttl,
            &clipboard,
            &ui_font_scale,
            &code_font_size,
            &transfer_concurrency,
            &max_upload_size_mb,
            &upload_limit_value,
            &download_limit_value,
        ] {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.saved_note = None;
                    this.error = None;
                    cx.notify();
                }
            })
            .detach();
        }
        // NumberInput 的 +/− 按钮只 emit Step 事件，数值写回由订阅方完成——
        // 不订阅则加减无效（验收问题）。步长 1；缩放字段按 f32 走独立订阅。
        let subscribe_step_u32 = |state: &Entity<InputState>,
                                  min: u32,
                                  max: u32,
                                  window: &mut Window,
                                  cx: &mut Context<Self>| {
            cx.subscribe_in(
                state,
                window,
                move |_, input: &Entity<InputState>, event: &NumberInputEvent, window, cx| {
                    input.update(cx, |input, cx| {
                        let value: u32 = input.value().trim().parse().unwrap_or(0);
                        let next = match event {
                            NumberInputEvent::Step(StepAction::Increment) => {
                                value.saturating_add(1)
                            }
                            NumberInputEvent::Step(StepAction::Decrement) => {
                                value.saturating_sub(1)
                            }
                        };
                        input.set_value(next.clamp(min, max).to_string(), window, cx);
                    });
                },
            )
            .detach();
        };
        subscribe_step_u32(&code_font_size, 10, 24, window, cx);
        subscribe_step_u32(&transfer_concurrency, 1, 8, window, cx);
        {
            // 界面字号缩放以百分比编辑：单步 1 个百分点，范围 85–140；
            // 无效输入保持原值并提示，不用默认 100 覆盖。
            cx.subscribe_in(
                &ui_font_scale,
                window,
                |this, input: &Entity<InputState>, event: &NumberInputEvent, window, cx| {
                    let value = input.read(cx).value();
                    let action = match event {
                        NumberInputEvent::Step(action) => *action,
                    };
                    match step_ui_font_scale_percent(&value, action) {
                        Ok(Some(next)) => {
                            input.update(cx, |input, cx| {
                                input.set_value(next, window, cx);
                            });
                            this.error = None;
                            this.saved_note = None;
                            cx.notify();
                        }
                        Ok(None) => {}
                        Err((_, message)) => {
                            this.error = Some(message);
                            this.saved_note = None;
                            cx.notify();
                        }
                    }
                },
            )
            .detach();
        }
        Self {
            initial: settings.clone(),
            ttl,
            clipboard,
            appearance_mode: settings.appearance_mode,
            transfer_notifications: settings.transfer_notifications,
            notification_offer_dismissed: settings.notification_offer_dismissed,
            notification_status: "正在检查系统授权…".into(),
            notification_blocked: false,
            pending_command: None,
            ui_font_select,
            ui_font_scale,
            code_font_select,
            code_font_size,
            transfer_concurrency,
            max_upload_size_mb,
            show_transfer_status: settings.show_transfer_status,
            upload_limit_mode,
            upload_limit_unit,
            upload_limit_value,
            download_limit_mode,
            download_limit_unit,
            download_limit_value,
            default_download_dir,
            active_section: SettingsSection::General,
            saving: false,
            error: None,
            saved_note: None,
            pending_saved: None,
            closed: false,
            settings_path,
            focus: cx.focus_handle(),
            directory_focus: cx.focus_handle(),
            closing: false,
            foreground: window.is_window_active() && window.is_visible(),
        }
    }

    pub(crate) fn attach(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_section = section;
        window.focus(&self.focus, cx);
        let form = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            let form = form.clone();
            // 原生回调返回后，平台还要把关闭处理器挂回窗口。等下一轮再移除窗口。
            window
                .spawn(cx, async move |cx| {
                    if let Err(error) =
                        form.update_in(cx, |this, window, cx| this.request_close(window, cx))
                    {
                        eprintln!("[设置] 无法响应关闭请求：{error}");
                    }
                })
                .detach();
            false
        });
        cx.observe_window_activation(window, |this, w, cx| {
            this.foreground = w.is_window_active() && w.is_visible();
            cx.notify();
        })
        .detach();
        cx.observe_window_visibility(window, |this, visibility, w, cx| {
            this.foreground = w.is_window_active() && visibility.is_visible();
            cx.notify();
        })
        .detach();
    }

    pub(crate) fn section(&self) -> SettingsSection {
        self.active_section
    }

    pub(crate) fn foreground(&self) -> bool {
        self.foreground
    }

    pub(crate) fn switch_section(
        &mut self,
        section: SettingsSection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_section == section {
            return;
        }
        self.active_section = section;
        window.set_window_title(section.title());
        window.resize(section.window_size());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// 离屏预览用：直接切到指定分组（不改变任何设置值）。
    pub fn preview_section(&mut self, section: SettingsSection) {
        self.active_section = section;
    }

    /// 取出「已保存但尚未被 WorkspaceView 应用」的设置（观察者每次保存
    /// 后调用一次；弹窗保持打开，就地提示见 saved_note）。
    pub fn take_saved(&mut self) -> Option<(Settings, bool)> {
        self.pending_saved.take()
    }

    /// 取出按钮写入的待执行命令（WorkspaceView 观察者每次通知后调用一次）。
    pub(crate) fn take_command(&mut self) -> Option<SettingsCommand> {
        self.pending_command.take()
    }

    /// 展示系统通知授权状态；`blocked` 为真时提供「打开系统设置…」入口。
    pub(crate) fn set_notification_status(
        &mut self,
        label: String,
        blocked: bool,
        cx: &mut Context<Self>,
    ) {
        self.notification_status = label;
        self.notification_blocked = blocked;
        cx.notify();
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    /// 在 Finder 中显示 settings.json（nav 底部「打开配置文件」入口）。
    /// 文件可能尚不存在（从未保存过）：先落一份当前值再显示。
    fn reveal_settings_file(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let path = self.settings_path.clone();
        if !path.exists()
            && let Err(error) = self.initial.save_at(path.clone())
        {
            self.error = Some(format!("创建配置文件失败：{error}"));
            self.saved_note = None;
            cx.notify();
            return;
        }
        cx.reveal_path(&path);
    }

    fn choose_default_download_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择默认下载目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let outcome = match receiver.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| {
                        this.error = Some(format!("无法打开目录选择器：{error}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => {
                    this.update(cx, |this, cx| {
                        this.error = Some("目录选择器结果通道已关闭".into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            if let Some(path) = outcome {
                this.update(cx, |this, cx| {
                    this.default_download_dir = Some(path);
                    this.error = None;
                    this.saved_note = None;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn clear_default_download_dir(&mut self, cx: &mut Context<Self>) {
        self.default_download_dir = None;
        self.saved_note = None;
        cx.notify();
    }

    fn set_appearance_mode(&mut self, mode: AppearanceMode, cx: &mut Context<Self>) {
        self.appearance_mode = mode;
        self.saved_note = None;
        cx.notify();
    }

    /// 只改草稿：点选通知模式不立即保存、不申请授权（保存后由 WorkspaceView 接管）。
    fn set_transfer_notifications(&mut self, mode: TransferNotifications, cx: &mut Context<Self>) {
        self.transfer_notifications = mode;
        self.notification_offer_dismissed = true;
        self.saved_note = None;
        cx.notify();
    }

    fn set_show_transfer_status(&mut self, show: bool, cx: &mut Context<Self>) {
        self.show_transfer_status = show;
        self.error = None;
        self.saved_note = None;
        cx.notify();
    }

    fn set_transfer_limit_mode(
        &mut self,
        kind: TransferLimitKind,
        mode: TransferLimitMode,
        cx: &mut Context<Self>,
    ) {
        match kind {
            TransferLimitKind::Upload => self.upload_limit_mode = mode,
            TransferLimitKind::Download => self.download_limit_mode = mode,
        }
        self.error = None;
        self.saved_note = None;
        cx.notify();
    }

    fn set_transfer_limit_unit(
        &mut self,
        kind: TransferLimitKind,
        unit: TransferLimitUnit,
        cx: &mut Context<Self>,
    ) {
        match kind {
            TransferLimitKind::Upload => self.upload_limit_unit = unit,
            TransferLimitKind::Download => self.download_limit_unit = unit,
        }
        self.error = None;
        self.saved_note = None;
        cx.notify();
    }

    /// 记录待执行命令并唤醒观察者；不关闭、不保存、不执行任何系统动作。
    pub(crate) fn request_command(&mut self, command: SettingsCommand, cx: &mut Context<Self>) {
        self.error = None;
        self.pending_command = Some(command);
        cx.notify();
    }

    pub(crate) fn command_blocked(&mut self, cx: &mut Context<Self>) {
        self.error = Some("请先完成或关闭主窗口中的操作。".into());
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Result<Settings, (SettingsField, String)> {
        let ttl = parse_field(
            SettingsField::SignedUrlTtl,
            &self.ttl.read(cx).value(),
            "签名链接有效期必须是正整数（秒）",
        )?;
        let clipboard = parse_field(
            SettingsField::ClipboardClear,
            &self.clipboard.read(cx).value(),
            "剪贴板自动清除必须是非负整数（秒，0 = 关闭）",
        )?;
        let ui_font_scale = parse_ui_font_scale(&self.ui_font_scale.read(cx).value())?;
        let code_font_size = parse_field(
            SettingsField::CodeFontSize,
            &self.code_font_size.read(cx).value(),
            "代码字体字号必须是整数",
        )?;
        let transfer_concurrency = parse_field(
            SettingsField::TransferConcurrency,
            &self.transfer_concurrency.read(cx).value(),
            "传输并发数必须是整数",
        )?;
        let max_upload_size_mb = parse_field(
            SettingsField::MaxUploadSize,
            &self.max_upload_size_mb.read(cx).value(),
            "上传大小上限必须是非负整数（MB，0 = 不限制）",
        )?;
        let upload_limit_kib = parse_transfer_limit(
            TransferLimitKind::Upload,
            self.upload_limit_mode,
            self.upload_limit_unit,
            &self.upload_limit_value.read(cx).value(),
        )?;
        let download_limit_kib = parse_transfer_limit(
            TransferLimitKind::Download,
            self.download_limit_mode,
            self.download_limit_unit,
            &self.download_limit_value.read(cx).value(),
        )?;
        let font_value = |state: &Entity<SelectState<Vec<FontOption>>>| {
            state.read(cx).selected_value().cloned().unwrap_or_default()
        };
        let ui_font_family = font_value(&self.ui_font_select);
        let ui_font_family = optional_text(ui_font_family);
        let code_font_family = font_value(&self.code_font_select);
        let code_font_family = optional_text(code_font_family);
        let settings = Settings {
            signed_url_ttl_secs: ttl,
            clipboard_clear_secs: clipboard,
            appearance_mode: self.appearance_mode,
            ui_font_family,
            ui_font_scale,
            code_font_family,
            code_font_size,
            transfer_concurrency,
            default_download_dir: self.default_download_dir.clone(),
            max_upload_size_mb,
            show_transfer_status: self.show_transfer_status,
            upload_limit_kib,
            download_limit_kib,
            transfer_notifications: self.transfer_notifications,
            notification_offer_dismissed: self.notification_offer_dismissed,
        };
        Ok(settings)
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub(crate) fn has_changes(&self, cx: &App) -> bool {
        // 仅解析表单。目录存在性校验涉及文件访问，留在用户提交时执行。
        self.draft(cx).as_ref() != Ok(&self.initial)
    }

    fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closed || self.closing || self.saving {
            return;
        }
        if !self.has_changes(cx) {
            self.closed = true;
            cx.notify();
            return;
        }
        self.closing = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "要保存对设置的更改吗？",
            Some("放弃后，所有分组中的未保存更改都会丢失。"),
            &[
                PromptButton::ok("保存并关闭"),
                PromptButton::cancel("取消"),
                PromptButton::new("放弃更改"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            if let Err(error) = this.update_in(cx, |this, window, cx| {
                this.closing = false;
                match answer {
                    Ok(0) => this.save(true, window, cx),
                    Ok(1) => {}
                    Ok(2) => this.closed = true,
                    _ => this.error = Some("没有收到关闭确认，已保留更改。".into()),
                }
                cx.notify();
            }) {
                eprintln!("[设置] 无法处理关闭确认：{error}");
            }
        })
        .detach();
    }

    fn handle_cancel(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(window, cx);
    }

    fn handle_save(&mut self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.save(false, window, cx);
    }

    fn focus_error(&mut self, field: SettingsField, window: &mut Window, cx: &mut Context<Self>) {
        let (section, focus) = match field {
            SettingsField::SignedUrlTtl => (SettingsSection::General, self.ttl.focus_handle(cx)),
            SettingsField::ClipboardClear => {
                (SettingsSection::General, self.clipboard.focus_handle(cx))
            }
            SettingsField::UiFontScale => (
                SettingsSection::Appearance,
                self.ui_font_scale.focus_handle(cx),
            ),
            SettingsField::CodeFontSize => (
                SettingsSection::CodeFont,
                self.code_font_size.focus_handle(cx),
            ),
            SettingsField::TransferConcurrency => (
                SettingsSection::Transfer,
                self.transfer_concurrency.focus_handle(cx),
            ),
            SettingsField::MaxUploadSize => (
                SettingsSection::Transfer,
                self.max_upload_size_mb.focus_handle(cx),
            ),
            SettingsField::UploadLimit => (
                SettingsSection::Transfer,
                self.upload_limit_value.focus_handle(cx),
            ),
            SettingsField::DownloadLimit => (
                SettingsSection::Transfer,
                self.download_limit_value.focus_handle(cx),
            ),
            SettingsField::DefaultDownloadDir => {
                (SettingsSection::Transfer, self.directory_focus.clone())
            }
        };
        self.switch_section(section, window, cx);
        window.focus(&focus, cx);
    }

    fn save(&mut self, close_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.closing || self.closed {
            return;
        }
        let settings = match self.draft(cx).and_then(|settings| {
            settings.validate_fields()?;
            Ok(settings)
        }) {
            Ok(settings) => settings,
            Err((field, message)) => {
                self.focus_error(field, window, cx);
                self.error = Some(message);
                self.saved_note = None;
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.error = None;
        self.saved_note = None;
        let path = self.settings_path.clone();
        let save_result = settings.save_at(path);
        self.saving = false;
        match save_result {
            Ok(()) => {
                let changed = settings != self.initial;
                let scale_text = format_ui_font_scale_percent(settings.ui_font_scale);
                if self.ui_font_scale.read(cx).value().as_ref() != scale_text {
                    self.ui_font_scale
                        .update(cx, |input, cx| input.set_value(scale_text, window, cx));
                }
                self.initial = settings.clone();
                self.pending_saved = Some((settings, changed));
                self.closed = close_after;
                self.saved_note = Some("已保存，立即生效".into());
                self.error = None;
            }
            Err(error) => {
                self.error = Some(format!("保存设置失败：{error}"));
            }
        }
        cx.notify();
    }
}

impl Render for SettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let c = crate::theme::app_colors(theme.mode);
        let dirty = self.has_changes(cx);
        v_flex()
            .size_full()
            .bg(c.sidebar)
            .text_color(c.foreground)
            .key_context("SettingsModal")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &DismissModal, w, cx| this.request_close(w, cx)))
            .on_action(cx.listener(|this, _: &CloseWindow, w, cx| this.request_close(w, cx)))
            .on_action(cx.listener(|this, _: &SaveSettings, w, cx| this.save(false, w, cx)))
            .on_action(cx.listener(|_, _: &OpenSettings, w, _| w.activate_window()))
            .child(self.render_titlebar(&theme))
            .child(self.render_nav(&theme, cx))
            .child(self.render_page(self.active_section, &theme, window, cx))
            .child(self.render_footer(&theme, dirty, cx))
    }
}

const SETTINGS_TITLEBAR_HEIGHT: gpui::Pixels = px(32.);

impl SettingsModal {
    fn render_titlebar(&self, theme: &gpui_component::Theme) -> impl IntoElement {
        ui::window_drag_area(
            "settings-window-title",
            h_flex()
                .debug_selector(|| "settings-window-title".into())
                .w_full()
                .h(SETTINGS_TITLEBAR_HEIGHT)
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .bg(theme.background)
                .text_size(tokens::body())
                .text_color(theme.foreground)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(self.active_section.title()),
        )
    }

    fn render_nav(
        &self,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        h_flex()
            .w_full()
            .justify_center()
            .gap(tokens::gap_tight())
            .flex_shrink_0()
            .py(tokens::pad_ctrl_sm())
            .border_b_1()
            .border_color(c.border)
            .children(SettingsSection::ALL.map(|section| {
                let selected = self.active_section == section;
                let color = if selected {
                    c.accent
                } else {
                    c.muted_foreground
                };
                Button::new(match section {
                    SettingsSection::General => "settings-nav-general",
                    SettingsSection::Appearance => "settings-nav-appearance",
                    SettingsSection::CodeFont => "settings-nav-code-font",
                    SettingsSection::Transfer => "settings-nav-transfer",
                })
                .ghost()
                .border_0()
                .rounded(tokens::radius_menu())
                .accessibility_label(section.title())
                .aria_selected(selected)
                .h(tokens::text(52.))
                .px(tokens::pad_ctrl())
                .min_w(tokens::text(66.))
                .when(selected, |b| b.bg(c.accent_soft))
                .child(
                    v_flex()
                        .items_center()
                        .justify_center()
                        .gap(tokens::gap_tight())
                        .child(
                            section
                                .icon()
                                .with_size(tokens::text(20.))
                                .text_color(color),
                        )
                        .child(
                            div()
                                .text_color(if selected { c.foreground } else { color })
                                .text_size(tokens::label())
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .child(section.title()),
                        ),
                )
                .on_click(cx.listener(move |this, _, w, cx| this.switch_section(section, w, cx)))
            }))
    }

    fn render_page(
        &self,
        section: SettingsSection,
        theme: &gpui_component::Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (mut rows, split) = match section {
            SettingsSection::General => (self.render_general_section(theme, cx), 3),
            SettingsSection::Appearance => (self.render_appearance_section(theme, window, cx), 1),
            SettingsSection::CodeFont => (self.render_code_font_section(theme, window, cx), 2),
            SettingsSection::Transfer => (self.render_transfer_section(theme, cx), 5),
        };
        let second = rows.split_off(split);
        v_flex()
            .id(("settings-page", section as usize))
            .debug_selector(|| "settings-scroll".into())
            .gap(tokens::sec_md())
            .flex_1()
            .min_h_0()
            .px(tokens::pad_sheet())
            .py(tokens::pad_card())
            .overflow_y_scroll()
            .children(
                [rows, second]
                    .into_iter()
                    .filter(|rows| !rows.is_empty())
                    .map(|rows| {
                        v_flex()
                            .w_full()
                            .flex_shrink_0()
                            .bg(theme.background)
                            .border_1()
                            .border_color(theme.border)
                            .rounded(tokens::radius_lg())
                            .overflow_hidden()
                            .children(rows)
                    }),
            )
    }

    // ---- 各页 Section（分隔线 + FieldRow 左标签右控件） ----

    fn render_general_section(
        &self,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let command = |id: &'static str, label: &'static str, command| {
            ui::btn_text_link(cx, id, label)
                .on_click(cx.listener(move |this, _, _, cx| this.request_command(command, cx)))
        };
        vec![
            section_divider(theme)
                .child(field_row(
                    "签名链接有效期",
                    Some("适用于新复制的签名链接。"),
                    h_flex()
                        .gap(tokens::gap_item())
                        .child(field_input(Input::new(&self.ttl)))
                        .child("秒"),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "自动清除剪贴板",
                    Some("复制签名链接后计时，0 表示不清除。"),
                    h_flex()
                        .gap(tokens::gap_item())
                        .child(field_input(Input::new(&self.clipboard)))
                        .child("秒"),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "在菜单栏显示传输状态",
                    Some("开启后在菜单栏显示当前传输状态，保存后生效。"),
                    Checkbox::new("settings-show-transfer-status")
                        .label("启用")
                        .checked(self.show_transfer_status)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.set_show_transfer_status(*checked, cx);
                        })),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "Stratum",
                    Some(concat!("已安装版本 ", env!("CARGO_PKG_VERSION"))),
                    ui::btn_secondary_sm(cx, "settings-check-update", "检查更新").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.request_command(SettingsCommand::CheckUpdate, cx)
                        }),
                    ),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "本版本更新内容",
                    None,
                    command(
                        "settings-release-notes",
                        "查看更新日志",
                        SettingsCommand::ReleaseNotes,
                    ),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "从 CloudStorage 迁移",
                    None,
                    command(
                        "settings-migration",
                        "查看迁移指南",
                        SettingsCommand::Migration,
                    ),
                    theme,
                ))
                .into_any_element(),
        ]
    }

    fn render_appearance_section(
        &self,
        theme: &gpui_component::Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        vec![
            section_divider(theme)
                .child(field_row(
                    "外观模式",
                    None,
                    self.render_appearance_picker(theme, cx),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "界面字体",
                    None,
                    font_select("ui-font", &self.ui_font_select, cx),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "界面字号缩放",
                    Some("调整范围 85% – 140%"),
                    percent_number_field_input(&self.ui_font_scale, cx),
                    theme,
                ))
                .into_any_element(),
        ]
    }

    /// 外观模式三态迷你窗口缩略图选择器（84×56、圆角 9px；纯 GPUI `div()` 绘制，
    /// 零外部图片资源；选中 = border accent + `2px` accent 外环 + 标签 500）。
    fn render_appearance_picker(
        &self,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let options = [
            (AppearanceMode::System, "跟随系统", "appearance-system"),
            (AppearanceMode::Light, "浅色", "appearance-light"),
            (AppearanceMode::Dark, "深色", "appearance-dark"),
        ];
        h_flex()
            .items_start()
            .gap(tokens::sec_md())
            .children(options.map(|(mode, label, id)| {
                let selected = self.appearance_mode == mode;
                let mut thumb = div()
                    .debug_selector(move || id.into())
                    .w(px(84.))
                    .h(px(56.))
                    .rounded(tokens::radius_menu())
                    .overflow_hidden()
                    .border_1()
                    .border_color(if selected { c.accent } else { c.border_strong });
                if selected {
                    thumb = thumb.shadow(vec![
                        gpui::BoxShadow::new(px(0.), px(0.), c.accent).spread_radius(px(2.)),
                    ]);
                }
                thumb = match mode {
                    // 左右半各自只圆外侧两个角（内侧拼缝必须是直角），
                    // 否则 GPUI 只按包围盒裁切，四角会露出方形色块（走查 P2-1）。
                    AppearanceMode::System => thumb.child(
                        h_flex()
                            .size_full()
                            .child(system_half(
                                theme,
                                ThemeMode::Light,
                                0.,
                                [true, false, true, false],
                            ))
                            .child(system_half(
                                theme,
                                ThemeMode::Dark,
                                -42.,
                                [false, true, false, true],
                            )),
                    ),
                    AppearanceMode::Light => thumb.child(mini_ui(
                        theme,
                        crate::theme::app_colors(ThemeMode::Light),
                        ThemeMode::Light,
                    )),
                    AppearanceMode::Dark => thumb.child(mini_ui(
                        theme,
                        crate::theme::app_colors(ThemeMode::Dark),
                        ThemeMode::Dark,
                    )),
                };
                Button::new(id)
                    .ghost()
                    .accessibility_label(label)
                    .aria_selected(selected)
                    .w(px(92.))
                    .h(px(88.))
                    .p(px(0.))
                    .border_0()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_appearance_mode(mode, cx)))
                    .child(
                        v_flex()
                            .items_center()
                            .gap(tokens::gap_compact())
                            .child(thumb)
                            .child(
                                div()
                                    .text_size(tokens::label())
                                    .when(selected, |el| {
                                        el.text_color(c.foreground)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                    })
                                    .when(!selected, |el| el.text_color(c.muted_foreground))
                                    .child(label),
                            ),
                    )
            }))
            .into_any_element()
    }

    fn render_code_font_section(
        &self,
        theme: &gpui_component::Theme,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let font = self
            .code_font_select
            .read(cx)
            .selected_value()
            .cloned()
            .and_then(optional_text)
            .unwrap_or_else(|| "Menlo".into());
        let size = self
            .code_font_size
            .read(cx)
            .value()
            .parse::<u32>()
            .ok()
            .filter(|v| (10..=24).contains(v));
        vec![
            section_divider(theme)
                .child(field_row(
                    "等宽字体",
                    None,
                    font_select("code-font", &self.code_font_select, cx),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "字号",
                    Some("用于文本预览与编辑。"),
                    number_field_input(&self.code_font_size),
                    theme,
                ))
                .into_any_element(),
            div()
                .px(tokens::pad_card())
                .py(tokens::pad_ctrl())
                .font_family(font)
                .text_size(px(size.unwrap_or(self.initial.code_font_size) as f32))
                .child(if size.is_some() {
                    "const files = [1, 2, 3];"
                } else {
                    "请输入 10 至 24 之间的字号"
                })
                .into_any_element(),
        ]
    }

    /// 三种通知偏好与服务商选择共用内凹底槽和抬起的滑块。
    fn render_notification_mode_picker(
        &self,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let options = [
            (TransferNotifications::All, "完成和异常", "notify-all"),
            (TransferNotifications::Problems, "仅异常", "notify-problems"),
            (TransferNotifications::Off, "关闭", "notify-off"),
        ];
        h_flex()
            .w_full()
            .max_w(tokens::text(CONTROL_WIDTH))
            .p(tokens::pad_slot())
            .gap(tokens::gap_micro())
            .rounded(px(8.))
            .bg(c.surface_inset)
            .border_1()
            .border_color(c.border)
            .children(options.map(|(mode, label, id)| {
                let selected = self.transfer_notifications == mode;
                let (hover_bg, active_bg) = if selected {
                    (c.thumb_bg, c.thumb_bg)
                } else {
                    (c.hover, c.active)
                };
                let variant = ButtonCustomVariant::new(cx)
                    .color(gpui::transparent_black())
                    .foreground(c.muted_foreground)
                    .hover_foreground(c.foreground)
                    .hover(hover_bg)
                    .active(active_bg);
                let mut button = Button::new(id)
                    .custom(variant)
                    .accessibility_label(label)
                    .aria_selected(selected)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(tokens::text(12.))
                            .when(selected, |el| {
                                el.text_color(c.foreground)
                                    .font_weight(gpui::FontWeight::MEDIUM)
                            })
                            .child(label),
                    )
                    .with_size(Size::Small)
                    .h(tokens::layout(26.).max(px(24.)))
                    .flex_1()
                    .min_w(tokens::layout(if mode == TransferNotifications::All {
                        88.
                    } else {
                        54.
                    }))
                    .px(tokens::pad_menu())
                    .rounded(px(6.))
                    .border_0();
                if selected {
                    button = button
                        .bg(c.thumb_bg)
                        .shadow(crate::theme::thumb_shadow(theme.mode))
                        .text_color(c.foreground);
                }
                button.on_click(cx.listener(move |this, _, _, cx| {
                    if this.transfer_notifications != mode {
                        this.set_transfer_notifications(mode, cx);
                    }
                }))
            }))
            .into_any_element()
    }

    fn render_transfer_limit_control(
        &self,
        kind: TransferLimitKind,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let c = crate::theme::app_colors(theme.mode);
        let (mode, unit, value_state) = match kind {
            TransferLimitKind::Upload => (
                self.upload_limit_mode,
                self.upload_limit_unit,
                &self.upload_limit_value,
            ),
            TransferLimitKind::Download => (
                self.download_limit_mode,
                self.download_limit_unit,
                &self.download_limit_value,
            ),
        };
        let (unlimited_id, custom_id, kib_id, mib_id) = match kind {
            TransferLimitKind::Upload => (
                "upload-limit-unlimited",
                "upload-limit-custom",
                "upload-limit-unit-kib",
                "upload-limit-unit-mib",
            ),
            TransferLimitKind::Download => (
                "download-limit-unlimited",
                "download-limit-custom",
                "download-limit-unit-kib",
                "download-limit-unit-mib",
            ),
        };
        let unlimited = mode == TransferLimitMode::Unlimited;
        let mode_picker = h_flex()
            .p(tokens::pad_slot())
            .gap(tokens::gap_micro())
            .rounded(px(8.))
            .bg(c.surface_inset)
            .border_1()
            .border_color(c.border)
            .child(segmented_option(
                cx,
                theme,
                unlimited_id,
                "不限速",
                unlimited,
                54.,
                false,
                move |this, cx| {
                    this.set_transfer_limit_mode(kind, TransferLimitMode::Unlimited, cx)
                },
            ))
            .child(segmented_option(
                cx,
                theme,
                custom_id,
                "自定义",
                !unlimited,
                54.,
                false,
                move |this, cx| this.set_transfer_limit_mode(kind, TransferLimitMode::Custom, cx),
            ));
        let unit_picker = h_flex()
            .debug_selector(move || format!("{mib_id}-box"))
            .p(tokens::pad_slot())
            .gap(tokens::gap_micro())
            .rounded(px(8.))
            .bg(c.surface_inset)
            .border_1()
            .border_color(c.border)
            .child(segmented_option(
                cx,
                theme,
                kib_id,
                "KiB/s",
                unit == TransferLimitUnit::KiBps,
                50.,
                unlimited,
                move |this, cx| this.set_transfer_limit_unit(kind, TransferLimitUnit::KiBps, cx),
            ))
            .child(segmented_option(
                cx,
                theme,
                mib_id,
                "MiB/s",
                unit == TransferLimitUnit::MiBps,
                50.,
                unlimited,
                move |this, cx| this.set_transfer_limit_unit(kind, TransferLimitUnit::MiBps, cx),
            ));
        // 数值与单位行常驻占位，切回不限速时仅禁用并降低不透明度，避免模式分段与后一项上下跳动。
        v_flex()
            .items_end()
            .gap(tokens::gap_item())
            .child(mode_picker)
            .child(
                h_flex()
                    .items_center()
                    .gap(tokens::gap_item())
                    .debug_selector(move || format!("{mib_id}-row"))
                    .when(unlimited, |el| el.opacity(0.48))
                    .child(field_input(Input::new(value_state).disabled(unlimited)))
                    .child(unit_picker),
            )
            .into_any_element()
    }

    fn render_transfer_section(
        &self,
        theme: &gpui_component::Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let c = crate::theme::app_colors(theme.mode);
        let download_dir = self
            .default_download_dir
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "未设置（使用用户主目录）".into());
        let status_color = if self.notification_blocked {
            c.warning
        } else {
            c.muted_foreground
        };
        vec![
            section_divider(theme)
                .child(field_row(
                    "传输并发数",
                    Some("可同时上传或下载 1 至 8 个文件。"),
                    number_field_input(&self.transfer_concurrency),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "上传大小上限（MB）",
                    Some("仅本地文件上传生效。0 = 不限制，最大 5119。"),
                    field_input(Input::new(&self.max_upload_size_mb)),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "上传总限速",
                    Some("全部上传任务合计，范围为 1 KiB/s 至 1024 MiB/s。"),
                    self.render_transfer_limit_control(TransferLimitKind::Upload, theme, cx),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "下载总限速",
                    Some("全部下载任务合计，范围为 1 KiB/s 至 1024 MiB/s。"),
                    self.render_transfer_limit_control(TransferLimitKind::Download, theme, cx),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .debug_selector(|| "download-dir-row".into())
                .child(field_row(
                    "默认下载目录",
                    Some("下载时先确认使用该目录，仍可另存。"),
                    v_flex()
                        .gap(tokens::gap_item())
                        .child(
                            // 目录框：只读展示，宽度随页面（上限 400）
                            h_flex()
                                .w_full()
                                .max_w(tokens::text(400.))
                                .h(tokens::text(32.))
                                .px(tokens::pad_ctrl_sm())
                                .gap(tokens::gap_item())
                                .rounded(tokens::radius())
                                .bg(theme.sidebar)
                                .border_1()
                                .border_color(theme.border)
                                .text_size(tokens::label())
                                .text_color(theme.muted_foreground)
                                .child(
                                    Icon::new(IconName::Folder).text_color(theme.muted_foreground),
                                )
                                .child(div().flex_1().min_w_0().truncate().child(download_dir)),
                        )
                        .child(
                            h_flex()
                                .gap(tokens::gap_compact())
                                .child(
                                    Button::new("settings-pick-download-dir")
                                        .track_focus(&self.directory_focus)
                                        .label("选择…")
                                        .outline()
                                        .with_size(Size::Small)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.choose_default_download_dir(cx);
                                        })),
                                )
                                .when(self.default_download_dir.is_some(), |el| {
                                    el.child(
                                        Button::new("settings-clear-download-dir")
                                            .label("清除")
                                            .ghost()
                                            .with_size(Size::Small)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.clear_default_download_dir(cx);
                                            })),
                                    )
                                }),
                        ),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "传输通知",
                    Some("每批累计传输满 30 秒，结束时窗口不在前台才提醒。"),
                    v_flex()
                        .gap(tokens::gap_item())
                        .child(self.render_notification_mode_picker(theme, cx)),
                    theme,
                ))
                .into_any_element(),
            section_divider(theme)
                .child(field_row(
                    "系统通知授权",
                    Some("获得授权后仅显示方向和数量。"),
                    v_flex()
                        .gap(tokens::gap_item())
                        .child(
                            h_flex()
                                .items_center()
                                .gap(tokens::gap_compact())
                                .child(ui::status_dot(status_color))
                                .child(
                                    div()
                                        .text_size(tokens::label())
                                        .text_color(if self.notification_blocked {
                                            c.warning
                                        } else {
                                            c.muted_foreground
                                        })
                                        .child(self.notification_status.clone()),
                                ),
                        )
                        .when(self.notification_blocked, |el| {
                            el.child(
                                Button::new("settings-open-notification-settings")
                                    .label("打开系统设置…")
                                    .outline()
                                    .with_size(Size::Small)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.request_command(
                                            SettingsCommand::NotificationSettings,
                                            cx,
                                        );
                                    })),
                            )
                        }),
                    theme,
                ))
                .into_any_element(),
        ]
    }

    fn render_footer(
        &self,
        theme: &gpui_component::Theme,
        dirty: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = crate::theme::app_colors(theme.mode);
        // 底部状态提示：6px 状态圆点 + 文案（错误优先于成功）。
        let note = match (&self.error, &self.saved_note) {
            (Some(error), _) => Some((c.danger, error.clone())),
            (None, _) if dirty => Some((c.muted_foreground, "尚未保存".into())),
            (None, Some(saved)) => Some((c.success, saved.clone())),
            (None, None) => None,
        };
        ui::modal_footer(theme)
            .flex_shrink_0()
            .min_h(px(52.))
            .child(
                ui::btn_text_link(cx, "settings-open-file", "打开配置文件")
                    .on_click(cx.listener(|this, _, w, cx| this.reveal_settings_file(w, cx))),
            )
            .justify_between()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .children(note.map(|(color, text)| ui::status_dot_label(theme, color, text))),
            )
            .child(
                h_flex()
                    .gap(tokens::gap_item())
                    .child(
                        // 关闭按钮与其他表单的次操作保持一致。
                        ui::btn_ghost(cx, "settings-cancel", "关闭")
                            .on_click(cx.listener(Self::handle_cancel)),
                    )
                    .child(
                        ui::btn_primary(cx, "settings-save", "保存")
                            .disabled(self.saving || !dirty)
                            .on_click(cx.listener(Self::handle_save)),
                    ),
            )
    }
}

/// 分段控件里的单个选项：与通知模式选择器共用内凹底槽与抬起滑块样式。
#[allow(clippy::too_many_arguments)]
fn segmented_option(
    cx: &mut Context<SettingsModal>,
    theme: &gpui_component::Theme,
    id: &'static str,
    label: &'static str,
    selected: bool,
    min_width: f32,
    disabled: bool,
    on_click: impl Fn(&mut SettingsModal, &mut Context<SettingsModal>) + 'static,
) -> gpui::AnyElement {
    let c = crate::theme::app_colors(theme.mode);
    let (hover_bg, active_bg) = if selected {
        (c.thumb_bg, c.thumb_bg)
    } else {
        (c.hover, c.active)
    };
    let variant = ButtonCustomVariant::new(cx)
        .color(gpui::transparent_black())
        .foreground(c.muted_foreground)
        .hover_foreground(c.foreground)
        .hover(hover_bg)
        .active(active_bg);
    let mut button = Button::new(id)
        .custom(variant)
        .disabled(disabled)
        .accessibility_label(label)
        .aria_selected(selected)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(tokens::text(12.))
                .when(selected, |el| {
                    el.text_color(c.foreground)
                        .font_weight(gpui::FontWeight::MEDIUM)
                })
                .child(label),
        )
        .with_size(Size::Small)
        .h(tokens::layout(26.).max(px(24.)))
        .min_w(tokens::layout(min_width))
        .px(tokens::pad_menu())
        .rounded(px(6.))
        .border_0();
    if selected {
        button = button
            .bg(c.thumb_bg)
            .shadow(crate::theme::thumb_shadow(theme.mode))
            .text_color(c.foreground);
    }
    button
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
        .into_any_element()
}

// ---- 外观缩略图（纯 div 绘制，零图片资源） ----

/// 「跟随系统」左/右半：完整 84×56 迷你窗口分别按 `left = 0 / -42` 裁切，
/// 将同一窗口的浅色左半和深色右半拼成一张缩略图。
///
/// `corners` = [左上, 右上, 左下, 右下] 是否圆角；内侧拼缝保持直角。
fn system_half(
    theme: &gpui_component::Theme,
    mode: ThemeMode,
    left_offset: f32,
    corners: [bool; 4],
) -> gpui::Div {
    let c = crate::theme::app_colors(mode);
    div()
        .w(px(42.))
        .h(px(56.))
        .rounded(px(8.))
        .when(corners[0], |el| el.rounded_tl(px(8.)))
        .when(corners[1], |el| el.rounded_tr(px(8.)))
        .when(corners[2], |el| el.rounded_bl(px(8.)))
        .when(corners[3], |el| el.rounded_br(px(8.)))
        .overflow_hidden()
        .relative()
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(left_offset))
                .w(px(84.))
                .h(px(56.))
                .child(mini_ui(theme, c, mode)),
        )
}

/// 单模迷你窗口（浅/深）：`.mini-ui` + `.mini-win` + 侧栏 + 对象列表三行。
fn mini_ui(
    _theme: &gpui_component::Theme,
    c: crate::theme::AppColors,
    _mode: ThemeMode,
) -> gpui::Div {
    let bar = |w: f32| div().h(px(2.)).w(px(w)).rounded(px(2.)).bg(c.border_strong);
    let row = |selected: bool, width: f32| {
        let icon_color = if selected { c.accent } else { c.folder };
        let line_color = if selected { c.accent } else { c.border_strong };
        h_flex()
            .w_full()
            .h(px(6.))
            .px(px(2.))
            .gap(px(3.))
            .items_center()
            .rounded(px(2.))
            .when(selected, |r| r.bg(c.selection))
            .child(
                div()
                    .w(px(4.))
                    .h(px(3.))
                    .rounded(px(1.))
                    .flex_shrink_0()
                    .bg(icon_color),
            )
            .child(div().h(px(2.)).w(px(width)).rounded(px(2.)).bg(line_color))
    };
    // 外层 8px 与外框 9px 同心：GPUI 的 overflow_hidden 只按矩形包围盒裁切，
    // 内层画布自己圆角才能让四角贴合（走查 P2-1）。
    div()
        .size_full()
        .p(px(5.))
        .rounded(px(8.))
        .bg(c.surface_inset)
        .child(
            h_flex()
                .size_full()
                .rounded(px(5.))
                .overflow_hidden()
                .bg(c.background)
                .border_1()
                .border_color(c.border)
                .child(
                    v_flex()
                        .w(px(21.))
                        .h_full()
                        .flex_shrink_0()
                        .bg(c.sidebar)
                        .border_r_1()
                        .border_color(c.border)
                        .p(px(4.))
                        .gap(px(3.))
                        .child(h_flex().gap(px(2.)).mb(px(2.)).children(
                            (0..3).map(|_| div().size(px(2.)).rounded_full().bg(c.border_strong)),
                        ))
                        .child(bar(14.))
                        .child(bar(11.))
                        .child(bar(12.)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .px(px(5.))
                        .py(px(4.))
                        .gap(px(3.))
                        .child(
                            h_flex()
                                .items_center()
                                .justify_between()
                                .pb(px(2.))
                                .border_b_1()
                                .border_color(c.border)
                                .child(
                                    div()
                                        .h(px(2.))
                                        .w(px(24.))
                                        .rounded(px(2.))
                                        .bg(c.foreground.opacity(0.55)),
                                )
                                .child(div().h(px(4.)).w(px(9.)).rounded(px(2.)).bg(c.primary)),
                        )
                        .child(row(false, 24.))
                        .child(row(true, 20.))
                        .child(row(false, 22.)),
                ),
        )
}

// ---- 布局原语（Section / FieldRow，对齐 OpenChamber 语义） ----

/// 字段行标签列宽度。
const LABEL_WIDTH: f32 = 165.;
/// 控件宽度：输入/选择 240，短输入/步进器 140。
const CONTROL_WIDTH: f32 = 240.;
const CONTROL_SHORT_WIDTH: f32 = 140.;

/// 同一组的字段之间使用细分隔线。
fn section_divider(theme: &gpui_component::Theme) -> gpui::Div {
    div()
        .w_full()
        .border_b_1()
        .border_color(theme.border)
        .bg(theme.background)
        .px(tokens::pad_card())
        .py(tokens::pad_ctrl())
        .flex_shrink_0()
}

/// 左侧说明和右侧控件垂直居中。
fn field_row(
    label_text: &'static str,
    helper: Option<&'static str>,
    control: impl IntoElement,
    theme: &gpui_component::Theme,
) -> gpui::Div {
    h_flex()
        .w_full()
        .items_center()
        .gap(tokens::gap_group())
        .child(
            v_flex()
                .w(tokens::text(LABEL_WIDTH))
                .flex_shrink_0()
                .gap(tokens::gap_micro())
                .child(
                    div()
                        .text_size(tokens::body())
                        .text_color(theme.foreground)
                        .child(label_text),
                )
                .children(helper.map(|text| {
                    div()
                        .text_size(tokens::label())
                        .text_color(theme.muted_foreground)
                        .child(text)
                })),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .text_size(tokens::body())
                .child(control.into_any_element()),
        )
}

/// 控件统一高度。
const CONTROL_HEIGHT: f32 = 28.;

/// 短输入（数字字段）：140px 宽、28px 高、13px 字。
/// `Styled::h` 需全限定：Input 自身的 `h` 是多行高度，会挡住 Styled 的同名方法。
fn field_input(input: Input) -> gpui::AnyElement {
    div()
        .w(tokens::text(CONTROL_SHORT_WIDTH))
        .child(Styled::h(input.small(), tokens::text(CONTROL_HEIGHT)).text_size(tokens::body()))
        .into_any_element()
}

/// 数值输入：输入框 + −/+（28px 高，输入区与步进按钮同高）。
/// 步进事件写回由 new 时的订阅完成；范围校验在保存时。
fn number_field_input(state: &Entity<InputState>) -> gpui::AnyElement {
    div()
        .w(tokens::text(CONTROL_SHORT_WIDTH))
        .child(
            NumberInput::new(state)
                .small()
                .h(tokens::text(CONTROL_HEIGHT)),
        )
        .into_any_element()
}

/// 百分比数值输入。粘贴的文本已有百分号时，直接显示输入内容。
fn percent_number_field_input(state: &Entity<InputState>, cx: &App) -> gpui::AnyElement {
    let needs_suffix = !state.read(cx).value().trim_end().ends_with('%');
    div()
        .w(tokens::text(CONTROL_SHORT_WIDTH))
        .child(
            NumberInput::new(state)
                .small()
                .h(tokens::text(CONTROL_HEIGHT))
                .when(needs_suffix, |input| input.suffix("%"))
                .accessibility_label(UI_FONT_SCALE_PERCENT_LABEL),
        )
        .into_any_element()
}

/// 字体下拉：固定宽度，选择即写回（SelectEvent::Confirm 在 new 时订阅）。
fn font_select(
    _id: &'static str,
    state: &Entity<SelectState<Vec<FontOption>>>,
    _cx: &mut Context<SettingsModal>,
) -> gpui::AnyElement {
    div()
        .w(tokens::text(CONTROL_WIDTH))
        .child(
            Select::new(state)
                .small()
                .h(tokens::text(CONTROL_HEIGHT))
                .text_size(tokens::body()),
        )
        .into_any_element()
}

/// 字体下拉选项：`""` = 系统默认占位显示 + 预设；若当前值不在其中则追加
/// （保证任意已有自定义字体都能预选中且可还原）。
fn font_select_items(presets: &[&'static str], current: Option<&str>) -> Vec<String> {
    let mut items: Vec<String> = std::iter::once(String::new())
        .chain(presets.iter().map(|p| p.to_string()))
        .collect();
    if let Some(value) = current
        && !value.is_empty()
        && !items.contains(&value.to_string())
    {
        items.push(value.to_string());
    }
    items
}

/// 选项索引：当前值（None 或 "" 视为系统默认）在 items 中的位置。
fn selected_font_index(items: &[String], current: Option<&str>) -> Option<IndexPath> {
    let target = current.unwrap_or("");
    items
        .iter()
        .position(|item| item == target)
        .map(IndexPath::new)
}

/// Select 显示标题：空串显示「系统默认」。
#[derive(Clone)]
struct FontOption(String);

impl gpui_component::select::SelectItem for FontOption {
    type Value = String;

    fn title(&self) -> gpui::SharedString {
        if self.0.is_empty() {
            "系统默认".into()
        } else {
            self.0.clone().into()
        }
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

const UI_FONT_PRESETS: &[&str] = &["SF Pro", "PingFang SC"];
const CODE_FONT_PRESETS: &[&str] = &["Menlo", "SF Mono", "JetBrains Mono"];

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn notification_preferences_apply_only_after_save(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            crate::init(cx);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = Settings::default();
        let (modal, cx) =
            cx.add_window_view(|w, cx| SettingsModal::new(original.clone(), path.clone(), w, cx));
        cx.update(|w, cx| {
            modal.update(cx, |view, cx| {
                view.set_transfer_notifications(TransferNotifications::Problems, cx);
                view.set_notification_status("系统未授权".into(), true, cx);
                for cmd in [
                    SettingsCommand::CheckUpdate,
                    SettingsCommand::ReleaseNotes,
                    SettingsCommand::Migration,
                    SettingsCommand::NotificationSettings,
                ] {
                    view.request_command(cmd, cx);
                    assert_eq!(view.take_command(), Some(cmd));
                    assert!(view.take_command().is_none());
                    assert!(view.take_saved().is_none());
                    assert!(!view.closed());
                }
                assert!(!path.exists());
                assert_eq!(view.initial, original);
                view.handle_save(&gpui::ClickEvent::default(), w, cx);
                let (saved, changed) = view.take_saved().unwrap();
                assert!(changed && saved.notification_offer_dismissed);
                assert_eq!(
                    saved.transfer_notifications,
                    TransferNotifications::Problems
                );
                assert_eq!(saved, Settings::load_at(path.clone()).unwrap());
                assert!(!view.closed());
                view.set_transfer_notifications(TransferNotifications::All, cx);
                assert!(view.has_changes(cx));
                assert!(!view.closed());
                assert_eq!(saved, Settings::load_at(path).unwrap());
            })
        });
    }

    #[gpui::test]
    fn settings_close_protects_edits_across_sections(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, window) = cx
            .add_window_view(|w, cx| SettingsModal::new(Settings::default(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::General, w, cx);
                assert!(!form.has_changes(cx));
                form.ttl.update(cx, |field, cx| field.set_value("0", w, cx));
                form.switch_section(SettingsSection::Transfer, w, cx);
                form.set_transfer_notifications(TransferNotifications::Problems, cx);
                assert!(form.has_changes(cx));
                form.request_close(w, cx);
            });
        });
        assert!(window.has_pending_prompt());
        window.simulate_prompt_answer("取消");
        window.run_until_parked();
        assert!(form.read_with(window, |v, cx| !v.closed() && v.has_changes(cx)));
        window.dispatch_action(CloseWindow);
        window.simulate_prompt_answer("保存并关闭");
        window.run_until_parked();
        assert!(!path.exists());
        window.update(|w, app| {
            form.update(app, |form, cx| {
                assert!(!form.closed());
                assert!(form.error.as_deref().unwrap().contains("有效期"));
                assert_eq!(form.section(), SettingsSection::General);
                assert!(form.ttl.focus_handle(cx).is_focused(w));
                form.ttl
                    .update(cx, |field, cx| field.set_value("720", w, cx));
                form.request_close(w, cx);
            });
        });
        window.simulate_prompt_answer("保存并关闭");
        window.run_until_parked();
        assert!(form.read_with(window, |v, cx| v.closed() && !v.has_changes(cx)));
        let saved = Settings::load_at(path).unwrap();
        assert_eq!(saved.signed_url_ttl_secs, 720);
        assert_eq!(
            saved.transfer_notifications,
            TransferNotifications::Problems
        );
    }

    #[gpui::test]
    fn settings_save_focuses_invalid_field_without_losing_other_edits(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, window) = cx
            .add_window_view(|w, cx| SettingsModal::new(Settings::default(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::Transfer, w, cx);
                form.max_upload_size_mb
                    .update(cx, |input, cx| input.set_value("5120", w, cx));
                form.switch_section(SettingsSection::Appearance, w, cx);
                form.set_appearance_mode(AppearanceMode::Dark, cx);
            });
        });
        window.simulate_keystrokes("cmd-s");
        window.run_until_parked();
        window.update(|w, app| {
            form.update(app, |form, cx| {
                assert_eq!(form.section(), SettingsSection::Transfer);
                assert!(form.max_upload_size_mb.focus_handle(cx).is_focused(w));
                assert!(form.error.as_deref().unwrap().contains("上传大小上限"));
                assert_eq!(form.appearance_mode, AppearanceMode::Dark);
                assert_eq!(form.max_upload_size_mb.read(cx).value().as_ref(), "5120");
                assert!(!form.closed());
                assert!(form.take_saved().is_none());
            });
        });
        assert!(!path.exists());
    }

    #[gpui::test]
    fn settings_discard_and_failed_save_keep_disk_untouched(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::create_dir(&path).unwrap();
        let (form, window) = cx
            .add_window_view(|w, cx| SettingsModal::new(Settings::default(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.set_appearance_mode(AppearanceMode::Dark, cx);
                form.save(true, w, cx);
                assert!(form.error.as_deref().unwrap().contains("保存设置失败"));
                assert!(form.has_changes(cx));
                assert!(!form.closed());
                assert!(form.take_saved().is_none());
                form.request_close(w, cx);
            });
        });
        window.simulate_prompt_answer("放弃更改");
        window.run_until_parked();
        assert!(form.read_with(window, |v, _| v.closed()));
        assert!(path.is_dir());
    }

    #[test]
    fn ui_font_scale_percent_format_preserves_f32_precision() {
        assert_eq!(format_ui_font_scale_percent(1.0), "100");
        assert_eq!(format_ui_font_scale_percent(0.85), "85");
        assert_eq!(format_ui_font_scale_percent(1.125), "112.5");
        for scale in [0.85_f32, 1.0, 1.125, 1.2345678] {
            let text = format_ui_font_scale_percent(scale);
            assert_eq!(parse_ui_font_scale(&text).unwrap(), scale);
        }
    }

    #[test]
    fn ui_font_scale_percent_parses_and_rejects_invalid_inputs() {
        assert_eq!(parse_ui_font_scale("100").unwrap(), 1.0);
        assert_eq!(parse_ui_font_scale("125%").unwrap(), 1.25);
        assert_eq!(parse_ui_font_scale("112.5 %").unwrap(), 1.125);
        for input in ["1.0", "abc", "NaN", "inf", "84.9", "140.1"] {
            let (field, message) = parse_ui_font_scale(input).unwrap_err();
            assert_eq!(field, SettingsField::UiFontScale);
            assert!(message.contains("界面字号缩放"));
            assert!(message.contains("%"));
            assert!(message.contains("百分比"));
        }
    }

    #[test]
    fn ui_font_scale_percent_steps_by_one_and_stays_in_range() {
        assert_eq!(
            step_ui_font_scale_percent("100", StepAction::Increment).unwrap(),
            Some("101".to_string())
        );
        assert_eq!(
            step_ui_font_scale_percent("112.5%", StepAction::Decrement).unwrap(),
            Some("111.5".to_string())
        );
        assert_eq!(
            step_ui_font_scale_percent("85", StepAction::Decrement).unwrap(),
            None
        );
        assert_eq!(
            step_ui_font_scale_percent("140", StepAction::Increment).unwrap(),
            None
        );
        assert_eq!(
            step_ui_font_scale_percent("85.5", StepAction::Decrement).unwrap(),
            Some("85".to_string())
        );
        assert_eq!(
            step_ui_font_scale_percent("139.5", StepAction::Increment).unwrap(),
            Some("140".to_string())
        );
        let (field, _) = step_ui_font_scale_percent("1.0", StepAction::Increment).unwrap_err();
        assert_eq!(field, SettingsField::UiFontScale);
    }

    #[gpui::test]
    fn ui_font_scale_percent_round_trips_and_rejects_out_of_range(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original_scale = 1.125_f32;
        let original = Settings {
            ui_font_scale: original_scale,
            ..Settings::default()
        };
        let (form, window) =
            cx.add_window_view(|w, cx| SettingsModal::new(original.clone(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::General, w, cx);
                assert_eq!(form.ui_font_scale.read(cx).value().as_ref(), "112.5");
                assert!(!form.has_changes(cx));
                form.switch_section(SettingsSection::Appearance, w, cx);
                w.focus(&form.ui_font_scale.focus_handle(cx), cx);
            });
        });
        window.run_until_parked();
        window.simulate_keystrokes("up");
        window.run_until_parked();
        assert_eq!(
            form.read_with(window, |form, cx| form.ui_font_scale.read(cx).value())
                .as_ref(),
            "113.5"
        );
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.switch_section(SettingsSection::General, w, cx);

                form.ui_font_scale
                    .update(cx, |input, cx| input.set_value("150", w, cx));
                assert!(form.has_changes(cx));
                form.save(false, w, cx);
                assert_eq!(form.ui_font_scale.read(cx).value().as_ref(), "150");
                assert_eq!(form.section(), SettingsSection::Appearance);
                assert!(form.ui_font_scale.focus_handle(cx).is_focused(w));
                assert!(form.error.as_deref().unwrap().contains("界面字号缩放"));
                assert!(form.take_saved().is_none());
                assert!(!path.exists());

                form.ui_font_scale
                    .update(cx, |input, cx| input.set_value("112.5", w, cx));
                assert!(!form.has_changes(cx));
                form.save(false, w, cx);
                let (saved, changed) = form.take_saved().unwrap();
                assert!(!changed);
                assert_eq!(saved.ui_font_scale, original_scale);
                assert_eq!(
                    Settings::load_at(path.clone()).unwrap().ui_font_scale,
                    original_scale
                );

                form.ui_font_scale
                    .update(cx, |input, cx| input.set_value("125%", w, cx));
                assert!(form.has_changes(cx));
                form.save(false, w, cx);
                let (saved, changed) = form.take_saved().unwrap();
                assert!(changed);
                assert_eq!(saved.ui_font_scale, 1.25);
                assert_eq!(form.ui_font_scale.read(cx).value().as_ref(), "125");
                assert_eq!(Settings::load_at(path).unwrap().ui_font_scale, 1.25);
            });
        });
    }

    #[gpui::test]
    fn ui_font_scale_reopens_persisted_values_at_bounds(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        for (scale, expected) in [(0.85_f32, "85"), (1.125_f32, "112.5"), (1.40_f32, "140")] {
            let settings = Settings {
                ui_font_scale: scale,
                ..Settings::default()
            };
            settings.save_at(path.clone()).unwrap();
            let loaded = Settings::load_at(path.clone()).unwrap();
            let (form, window) =
                cx.add_window_view(|w, cx| SettingsModal::new(loaded, path.clone(), w, cx));
            window.update(|w, app| {
                form.update(app, |form, cx| {
                    form.attach(SettingsSection::Appearance, w, cx);
                    assert_eq!(form.ui_font_scale.read(cx).value().as_ref(), expected);
                    assert!(!form.has_changes(cx));
                });
            });
        }
    }

    #[test]
    fn transfer_limits_parse_convert_and_reject_invalid_inputs() {
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Upload,
                TransferLimitMode::Unlimited,
                TransferLimitUnit::KiBps,
                "",
            )
            .unwrap(),
            0
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Upload,
                TransferLimitMode::Unlimited,
                TransferLimitUnit::MiBps,
                "not a number",
            )
            .unwrap(),
            0
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Upload,
                TransferLimitMode::Custom,
                TransferLimitUnit::KiBps,
                "1",
            )
            .unwrap(),
            1
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Upload,
                TransferLimitMode::Custom,
                TransferLimitUnit::KiBps,
                "1048576",
            )
            .unwrap(),
            1_048_576
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Download,
                TransferLimitMode::Custom,
                TransferLimitUnit::MiBps,
                "1",
            )
            .unwrap(),
            1024
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Download,
                TransferLimitMode::Custom,
                TransferLimitUnit::MiBps,
                "1024",
            )
            .unwrap(),
            1_048_576
        );
        assert_eq!(
            parse_transfer_limit(
                TransferLimitKind::Upload,
                TransferLimitMode::Custom,
                TransferLimitUnit::KiBps,
                " 2048 ",
            )
            .unwrap(),
            2048
        );
        for (kind, unit, input) in [
            (TransferLimitKind::Upload, TransferLimitUnit::KiBps, "0"),
            (TransferLimitKind::Upload, TransferLimitUnit::KiBps, "-1"),
            (TransferLimitKind::Upload, TransferLimitUnit::KiBps, "1.5"),
            (
                TransferLimitKind::Upload,
                TransferLimitUnit::KiBps,
                "1048577",
            ),
            (TransferLimitKind::Upload, TransferLimitUnit::KiBps, "abc"),
            (TransferLimitKind::Upload, TransferLimitUnit::KiBps, ""),
            (
                TransferLimitKind::Upload,
                TransferLimitUnit::KiBps,
                "999999999999999999999999999999999999999999",
            ),
            (TransferLimitKind::Upload, TransferLimitUnit::MiBps, "0"),
            (TransferLimitKind::Upload, TransferLimitUnit::MiBps, "1025"),
            (
                TransferLimitKind::Upload,
                TransferLimitUnit::MiBps,
                "18014398509481985",
            ),
            (
                TransferLimitKind::Download,
                TransferLimitUnit::MiBps,
                "1025",
            ),
        ] {
            let (field, message) =
                parse_transfer_limit(kind, TransferLimitMode::Custom, unit, input).unwrap_err();
            assert_eq!(field, kind.field());
            assert!(message.contains(kind.label()));
            assert!(message.contains("KiB/s"));
            assert!(message.contains("MiB/s"));
        }
    }

    #[test]
    fn transfer_limits_initial_formats_and_round_trips() {
        assert_eq!(
            transfer_limit_initial(0),
            (
                TransferLimitMode::Unlimited,
                TransferLimitUnit::KiBps,
                TRANSFER_LIMIT_DEFAULT_TEXT.to_string(),
            )
        );
        assert_eq!(
            transfer_limit_initial(1024),
            (
                TransferLimitMode::Custom,
                TransferLimitUnit::MiBps,
                "1".to_string(),
            )
        );
        assert_eq!(
            transfer_limit_initial(1536),
            (
                TransferLimitMode::Custom,
                TransferLimitUnit::KiBps,
                "1536".to_string(),
            )
        );
        assert_eq!(
            transfer_limit_initial(1_048_576),
            (
                TransferLimitMode::Custom,
                TransferLimitUnit::MiBps,
                "1024".to_string(),
            )
        );
        for kib in [1_u32, 512, 1024, 1536, 4096, 1_048_576] {
            let (mode, unit, text) = transfer_limit_initial(kib);
            assert_eq!(
                parse_transfer_limit(TransferLimitKind::Upload, mode, unit, &text).unwrap(),
                kib
            );
        }
    }

    #[gpui::test]
    fn transfer_status_and_limits_save_focus_and_keep_edits(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, window) = cx
            .add_window_view(|w, cx| SettingsModal::new(Settings::default(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::General, w, cx);
                assert!(!form.show_transfer_status);
                assert_eq!(form.upload_limit_mode, TransferLimitMode::Unlimited);
                assert_eq!(form.download_limit_mode, TransferLimitMode::Unlimited);
                assert_eq!(form.upload_limit_unit, TransferLimitUnit::KiBps);
                assert_eq!(form.download_limit_unit, TransferLimitUnit::KiBps);
                assert!(!form.has_changes(cx));

                form.set_show_transfer_status(true, cx);
                form.switch_section(SettingsSection::Transfer, w, cx);
                form.set_transfer_limit_mode(
                    TransferLimitKind::Upload,
                    TransferLimitMode::Custom,
                    cx,
                );
                form.set_transfer_limit_unit(
                    TransferLimitKind::Upload,
                    TransferLimitUnit::MiBps,
                    cx,
                );
                form.upload_limit_value
                    .update(cx, |input, cx| input.set_value("2", w, cx));
                form.set_transfer_limit_mode(
                    TransferLimitKind::Download,
                    TransferLimitMode::Custom,
                    cx,
                );
                form.download_limit_value
                    .update(cx, |input, cx| input.set_value("0", w, cx));
                form.switch_section(SettingsSection::General, w, cx);
                assert!(form.show_transfer_status);
                assert_eq!(form.upload_limit_mode, TransferLimitMode::Custom);
                assert_eq!(form.upload_limit_unit, TransferLimitUnit::MiBps);
                assert_eq!(form.upload_limit_value.read(cx).value().as_ref(), "2");
                assert_eq!(form.download_limit_value.read(cx).value().as_ref(), "0");
                assert!(form.has_changes(cx));

                form.save(false, w, cx);
                assert!(form.take_saved().is_none());
                assert!(!path.exists());
                assert_eq!(form.section(), SettingsSection::Transfer);
                assert!(form.download_limit_value.focus_handle(cx).is_focused(w));
                assert!(form.error.as_deref().unwrap().contains("下载总限速"));
                assert_eq!(form.download_limit_value.read(cx).value().as_ref(), "0");
                assert!(form.show_transfer_status);
                assert_eq!(form.upload_limit_value.read(cx).value().as_ref(), "2");

                form.download_limit_value
                    .update(cx, |input, cx| input.set_value("512", w, cx));
                form.save(false, w, cx);
                let (saved, changed) = form.take_saved().unwrap();
                assert!(changed);
                assert!(saved.show_transfer_status);
                assert_eq!(saved.upload_limit_kib, 2048);
                assert_eq!(saved.download_limit_kib, 512);
                assert_eq!(saved, Settings::load_at(path.clone()).unwrap());
                assert!(!form.closed());
                assert!(form.error.is_none());
            });
        });
    }

    #[gpui::test]
    fn transfer_settings_close_protects_edits_across_sections(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, window) = cx
            .add_window_view(|w, cx| SettingsModal::new(Settings::default(), path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::General, w, cx);
                form.set_show_transfer_status(true, cx);
                form.switch_section(SettingsSection::Transfer, w, cx);
                form.set_transfer_limit_mode(
                    TransferLimitKind::Download,
                    TransferLimitMode::Custom,
                    cx,
                );
                form.download_limit_value
                    .update(cx, |input, cx| input.set_value("2048", w, cx));
                form.request_close(w, cx);
            });
        });
        assert!(window.has_pending_prompt());
        window.simulate_prompt_answer("取消");
        window.run_until_parked();
        assert!(form.read_with(window, |v, cx| !v.closed() && v.has_changes(cx)));
        window.dispatch_action(CloseWindow);
        window.simulate_prompt_answer("保存并关闭");
        window.run_until_parked();
        assert!(form.read_with(window, |v, cx| v.closed() && !v.has_changes(cx)));
        let saved = Settings::load_at(path).unwrap();
        assert!(saved.show_transfer_status);
        assert_eq!(saved.upload_limit_kib, 0);
        assert_eq!(saved.download_limit_kib, 2048);
    }

    #[gpui::test]
    fn transfer_limit_controls_reopen_persisted_values(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = Settings {
            show_transfer_status: true,
            upload_limit_kib: 1024,
            download_limit_kib: 1536,
            ..Settings::default()
        };
        settings.save_at(path.clone()).unwrap();
        let loaded = Settings::load_at(path.clone()).unwrap();
        let (form, window) =
            cx.add_window_view(|w, cx| SettingsModal::new(loaded, path.clone(), w, cx));
        window.update(|w, app| {
            form.update(app, |form, cx| {
                form.attach(SettingsSection::Transfer, w, cx);
                assert!(form.show_transfer_status);
                assert_eq!(form.upload_limit_mode, TransferLimitMode::Custom);
                assert_eq!(form.upload_limit_unit, TransferLimitUnit::MiBps);
                assert_eq!(form.upload_limit_value.read(cx).value().as_ref(), "1");
                assert_eq!(form.download_limit_mode, TransferLimitMode::Custom);
                assert_eq!(form.download_limit_unit, TransferLimitUnit::KiBps);
                assert_eq!(form.download_limit_value.read(cx).value().as_ref(), "1536");
                assert!(!form.has_changes(cx));
            });
        });
    }
}

#[cfg(test)]
mod transfer_layout {
    use super::*;
    use crate::workspace::test_ui as harness;

    fn open(
        cx: &mut gpui::TestAppContext,
        path: PathBuf,
        section: SettingsSection,
        scale: f32,
    ) -> (Entity<SettingsModal>, &mut gpui::VisualTestContext) {
        cx.update(|app| {
            gpui_component::init(app);
            crate::init(app);
        });
        let settings = Settings {
            ui_font_scale: scale,
            ..Settings::default()
        };
        let (form, cx) =
            cx.add_window_view(|w, cx| SettingsModal::new(settings.clone(), path, w, cx));
        cx.simulate_resize(gpui::size(px(720.), px(520.)));
        cx.update(|w, cx| {
            w.activate_window();
            crate::theme::apply_settings(&settings, Some(w), cx);
            form.update(cx, |f, cx| f.attach(section, w, cx));
        });
        harness::draw(cx);
        (form, cx)
    }

    #[gpui::test]
    fn menu_bar_status_checkbox_toggles_and_persists(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, cx) = open(cx, path.clone(), SettingsSection::General, 1.);
        let id = "settings-show-transfer-status";
        for enabled in [true, false] {
            harness::reveal(cx, "settings-scroll", id);
            let before = harness::control(cx, id);
            assert_eq!(before.checked(), Some(!enabled));
            assert_eq!(before.role(), Some(gpui::Role::CheckBox));
            harness::press(cx, id);
            assert_eq!(harness::control(cx, id).checked(), Some(enabled));
            if enabled {
                assert!(!path.exists());
            } else {
                assert!(
                    Settings::load_at(path.clone())
                        .unwrap()
                        .show_transfer_status
                );
            }
            cx.update(|w, cx| {
                form.update(cx, |f, cx| {
                    assert_eq!(f.show_transfer_status, enabled);
                    f.save(false, w, cx);
                    assert_eq!(f.take_saved().unwrap().0.show_transfer_status, enabled);
                })
            });
            let saved = Settings::load_at(path.clone()).unwrap();
            assert_eq!(saved.show_transfer_status, enabled);
            if enabled {
                cx.update(|w, cx| {
                    form.update(cx, |f, cx| {
                        *f = SettingsModal::new(saved, path.clone(), w, cx);
                        f.attach(SettingsSection::General, w, cx);
                    })
                });
                harness::draw(cx);
            }
        }
    }

    #[gpui::test]
    fn limit_modes_keep_second_row_fixed_and_disable_its_controls(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let (form, cx) = open(cx, path.clone(), SettingsSection::Transfer, 1.4);
        for (upload, off, on, mib, row, box_id, next) in [
            (
                true,
                "upload-limit-unlimited",
                "upload-limit-custom",
                "upload-limit-unit-mib",
                "upload-limit-unit-mib-row",
                "upload-limit-unit-mib-box",
                "download-limit-unit-mib-row",
            ),
            (
                false,
                "download-limit-unlimited",
                "download-limit-custom",
                "download-limit-unit-mib",
                "download-limit-unit-mib-row",
                "download-limit-unit-mib-box",
                "download-dir-row",
            ),
        ] {
            harness::reveal(cx, "settings-scroll", mib);
            let input = form.read_with(cx, |f, _| {
                if upload {
                    f.upload_limit_value.clone()
                } else {
                    f.download_limit_value.clone()
                }
            });
            let geometry = |cx: &mut gpui::VisualTestContext| {
                let top = harness::control(cx, on).bounds();
                let numbers = harness::bounds(cx, row);
                let below = harness::bounds(cx, next);
                assert!(numbers.top() > top.bottom() && below.top() >= numbers.bottom());
                (
                    numbers.top() - top.top(),
                    numbers.size.height,
                    below.top() - top.top(),
                    top.size.height,
                )
            };
            let alpha = |cx: &mut gpui::VisualTestContext| {
                let b = harness::bounds(cx, box_id);
                cx.update(|w, _| {
                    w.rendered_scene()
                        .quads
                        .iter()
                        .filter(|q| q.bounds == b.scale(w.scale_factor()))
                        .filter_map(|q| q.background.as_solid().map(|s| s.a))
                        .reduce(f32::max)
                        .expect("单位分段背景")
                })
            };
            let baseline = geometry(cx);
            let dim = alpha(cx);
            assert_eq!(harness::control(cx, mib).disabled(), Some(true));
            let initial = input.read_with(cx, |s, _| s.value());
            let b = harness::bounds(cx, row);
            cx.simulate_click(
                gpui::point(b.left() + px(20.), b.center().y),
                Default::default(),
            );
            cx.simulate_keystrokes("9");
            harness::press(cx, mib);
            cx.update(|w, cx| {
                form.update(cx, |f, cx| {
                    assert!(!input.focus_handle(cx).is_focused(w));
                    assert_eq!(input.read(cx).value(), initial);
                    assert_eq!(
                        if upload {
                            f.upload_limit_unit
                        } else {
                            f.download_limit_unit
                        },
                        TransferLimitUnit::KiBps
                    );
                })
            });
            harness::press(cx, on);
            assert_eq!(geometry(cx), baseline);
            let full = alpha(cx);
            assert!(
                full > 0. && (dim / full - 0.48).abs() < 0.01,
                "{dim} / {full}"
            );
            assert_ne!(harness::control(cx, mib).disabled(), Some(true));
            harness::press(cx, mib);
            cx.update(|w, cx| {
                input.update(cx, |s, cx| {
                    s.set_value(if upload { "2" } else { "3" }, w, cx)
                })
            });
            harness::draw(cx);
            harness::press(cx, off);
            assert_eq!(geometry(cx), baseline);
            assert_eq!(alpha(cx), dim);
            assert_eq!(harness::control(cx, mib).disabled(), Some(true));
            harness::press(cx, on);
            assert_eq!(geometry(cx), baseline);
            assert_eq!(
                input.read_with(cx, |s, _| s.value()).as_ref(),
                if upload { "2" } else { "3" }
            );
            form.read_with(cx, |f, _| {
                assert_eq!(
                    if upload {
                        f.upload_limit_unit
                    } else {
                        f.download_limit_unit
                    },
                    TransferLimitUnit::MiBps
                )
            });
        }
        cx.update(|w, cx| form.update(cx, |f, cx| f.save(false, w, cx)));
        let saved = Settings::load_at(path).unwrap();
        assert_eq!(
            (saved.upload_limit_kib, saved.download_limit_kib),
            (2048, 3072)
        );
    }
}
