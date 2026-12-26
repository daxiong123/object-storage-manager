# agents.md — 项目操作契约

> **单一事实来源**：本文件是操作契约；平台细节以 `docs/spec/macos-platform-spec.md` 为准（冲突时规范优先）。
> 在本仓库动手前读完本文件；写 UI 前先查 `docs/notes/gpui-api-notes.md`，不凭记忆猜 API 签名。

## 0. 现状快照

| 项 | 值 |
|---|---|
| 版本 | `1.0.0`（`Cargo.toml` 的 `[workspace.package] version`，发版时一处改） |
| 平台 | macOS 14+ / Apple Silicon（`aarch64-apple-darwin`） |
| 语言与 UI | Rust 2024（stable ≥ 1.100）+ `gpui` 0.3.0 + `gpui_platform` 0.3.0 + `gpui-component` 1.1.0 + `gpui-kit-assets` 1.1.0 |
| 验证状态 | `cargo fmt --check` 干净、`cargo clippy --all-targets` 无告警、`cargo test --workspace` **275 passed / 2 ignored**（被忽略的是需真实凭证的七牛与腾讯云 COS 联网用例）；无 UI 交互自动化，交互靠人肉验收 |
|已落地|账号增删改与 Keychain、Bucket/对象浏览（前缀下钻/搜索/排序/分页/虚拟列表）、选择语义、上传下载删除重命名复制移动、传输引擎与系统事件、预览与 Quick Look、设置、命令面板、原生菜单、自动更新（ad-hoc 构建即可用，不要求 Developer ID；对齐 FlClash）|
|未落地|见 §10（含明确不做的项）|

文档地图：`README.md` 面向使用者与新人；本文件面向在本仓库工作的 Agent；`design.md`（仓库根）是**界面设计规范**（token / 组件 / 弹层 / 全部页面与状态）；`docs/design/components.html` 是 `design.md` 的可视化组件设计稿（深/浅主题、基础 token 与全组件状态对照；先改规范再同步它，不是第二套标准）；`docs/spec/macos-platform-spec.md` 是 70 节完整规范；`docs/notes/*.md` 是在源码里核实过的 API 事实与踩坑记录。旧的 `docs/design/ui-redesign-v2/`（沉淀设计稿与组件样例）已删除，视觉细节一律以 `design.md` 为准。

## 1. 产品定位

**一款专为 macOS 设计的高性能七牛 Kodo / 阿里云 OSS / 腾讯云 COS 对象存储工作台。**

> Build the best Qiniu Kodo + Aliyun OSS + Tencent COS client for macOS, not the most portable one.

UX 标准：如果 Zed / ChatGPT 团队设计一个 OSS Browser，大概就应该是这个样子。不是 OSSBrowser 换皮，也不是 Web 云控制台塞进桌面客户端。

## 2. 平台

- **macOS Only**。不支持且不考虑 Windows / Linux / Web / iOS / Android。
- Apple Silicon 是 P0 目标（`aarch64-apple-darwin`）。Universal Binary 可选，非 P0。
- 最低 macOS 版本：**已定 macOS 14+**（`.cargo/config.toml` 中 `MACOSX_DEPLOYMENT_TARGET=14.0`；`gpui` 0.3.0 对下限无更高要求）。Rust 需要 stable **≥ 1.100**（`gpui-macros` 0.3.0 使用 `trim_prefix_suffix`，1.97 会报 unstable）。
- **禁止**提出"为了以后支持 Windows/Linux 我们应该……"。除非用户主动改变产品目标。

## 3. 技术选型（硬约束）

优先级：`macOS Native Experience > 性能 > 低内存 > 开发效率 > 架构优雅 > 跨平台能力(权重 0)`。

固定栈（版本以 `Cargo.toml` 为准，此处只是快照）：

```text
Rust 2024 + gpui 0.3.0 + gpui_platform 0.3.0 + gpui-component 1.1.0   主 UI（Sidebar + Content Workspace / Virtual List / Command Palette / Keyboard-first）
Tokio                          异步运行时
reqwest + rustls               网络层（json / http2 / stream / multipart）
SQLite（rusqlite bundled）     持久化（永不存 Secret）
macOS Keychain                 所有 Secret（security-framework 3）
objc 0.2 + block 0.1（NSWorkspace/NSPasteboard/NWPathMonitor 等） / security-framework   系统集成
hmac / sha1 / base64           服务商签名
indexmap / dirs / uuid / chrono / thiserror / anyhow   基础能力
```

明确禁止引入：

```text
Electron / Chromium / WebView / React / Vue / Node.js Runtime
Slint 切换（除非 GPUI 有无法解决的技术阻碍）
trait GuiBackend 等跨平台 GUI 抽象层
跨平台 Credential abstraction（直接 MacOSCredentialStore，除非抽象有测试价值）
Windows / Linux compatibility code
Lucide + Material + Heroicons 混用
```

原则：**GPUI 负责主 UI，macOS Framework 负责系统级能力**；macOS 已提供的能力（文件选择器、剪贴板、Quick Look、通知等）不要重新实现。为真实需求抽象，不为不存在的平台抽象。

## 4. Workspace 结构

```text
crates/
    desktop/        macOS App 入口（二进制名 Stratum；菜单栏定义在主程序里）
    app/            Application Services（账号编排 / Provider 构建 / 传输任务落盘）
    domain/         Domain Models
    storage-core/   Provider abstraction
    provider-qiniu/ Qiniu Kodo
    provider-aliyun/ Aliyun OSS
    provider-tencent/ Tencent Cloud COS
    transfer/       Transfer Engine（队列/状态机/watch 事件驱动；runner 闭包由 UI 注入）
    persistence/    SQLite + settings.json
    macos/          macOS native integration（Keychain/系统事件 NSWorkspace+NWPathMonitor/QuickLook/Clipboard/关于面板）
    preview/        Preview（**占位 crate，尚无实现**）
    ui/             GPUI views/components
    common/         small shared utilities（**占位 crate，尚无实现**）
```

不要建 `platform/{macos,windows,linux}` 目录。

### 4.1 crates/ui 内部布局（对齐 waku 的 `src/app/*` + `src/ui/*`）

`workspace_view.rs` 曾是 8724 行单文件（占全仓 45%、含 208 个函数与 61 个测试），
任何改动都要在这一个文件里定位。现按 feature 拆分：

```text
crates/ui/src/
    workspace/          # 主窗口：按功能分文件（22 个 feature 模块 + tests）
        mod.rs          #   WorkspaceView 结构体 / 状态类型 / 常量 / new / render / render_body
        accounts.rs buckets.rs sidebar.rs titlebar.rs objects.rs
        object_list.rs selection.rs sort.rs download.rs upload.rs delete.rs
        rename.rs folder.rs copy_move.rs preview.rs menus.rs transfers.rs
        settings.rs quit.rs palette.rs format.rs update.rs
        tests.rs        #  81 个纯逻辑测试（ui 全 crate 共 118 个）
    ui/                 # 跨视图复用的**基础件**（不放业务视图）
        mod.rs          #  icon_button / compact_search_field（附带大段形状说明）
        overlay.rs      #  mask / surface / fade_in（浮层规范的可执行版本）
        motion.rs       #  动效时长与曲线常量
        menu.rs         #  popup / item / separator（锚定菜单形状）
    theme.rs tokens.rs actions.rs file_type.rs account_modal.rs settings_modal.rs
    command_palette.rs lib.rs
```

> 曾经的 `workspace/filter.rs`（本地过滤）已随「⌘F 改服务端前缀搜索」一并删除，见 §5.6。

拆分机制（决定了这是**纯搬运而非重写**，也决定了以后新增功能的放置方式）：

- 子模块以 `use super::*;` 取用父模块的类型与 import；父模块把子模块条目
  `use self::xxx::*;` glob 回来，整棵模块树看到的名称与拆分前一致。
- 子模块的 `impl WorkspaceView` 是**固有 impl**，方法随类型可见、不需要 import；
  只含方法的模块因此不参与 glob（否则会得到 unused_imports）。
- 私有字段的可见性是「定义模块及其后代」，所以子模块可直接读写 `WorkspaceView`
  的字段，**不要**为了拆分去加 getter。
- 原先私有的条目标 `pub(super)`（= 本模块子树可见）即可跨子模块调用，不必放宽到
  `pub(crate)`。

新增 UI 的放置判据：**业务视图进 `workspace/*`；两个以上视图重复、且能收成具名
形状的进 `ui/*`**。收「具名形状」（`icon_button` / `popup` / `separator`）而不是
通用抽象（`row(..)` / `card(..)`）——后者要塞进宽度、内边距、圆角、悬停、间距等
一堆参数，读起来不如各视图显式写链式调用。

## 5. 关键技术决策

> 每条都带**根因**：多数是被踩过之后修出来的，删掉理由就会有人再踩一次。
> 按主题分组，组内不排序。

### 5.1 账号、凭据与持久化

| 领域 | 决策 |
|---|---|
| Keychain key | `service = io.stratum.app.credentials`（`KEYCHAIN_SERVICE`，另保留 `LEGACY_KEYCHAIN_SERVICE = com.example.cloudstorage.credentials` 用于老账号读取时平滑迁入、删除时双边清理），`account = <account_uuid>`（不用账号名）；实现用 security-framework 3 的 generic password 三函数（`set/get/delete_generic_password`，get 返回 `Vec<u8>`，not-found 用 `err.code() == errSecItemNotFound` 归一化为正常分支） |
| 账号编排 | `AccountService`（crates/app）：Secret 只入 Keychain，元数据（含 AK，AK 非 Secret）只入 SQLite；一致性顺序 —— add 先 Keychain 后 SQLite（失败补偿删 Keychain，补偿再失败报复合错误不吞）；update 见下行；delete 先 SQLite 后 Keychain（幂等）；Keychain 条目缺失报 `MissingSecret` 不静默。本层无状态：`load_secret`/`build_provider(_with_secret)` 分离，Secret 可由调用方提供 |
| 修改/删除账号（2026-12） | 修改：`AccountService::update` 校验 name/AK 非空；SecretKey `None` = 不改（不碰 Keychain），`Some` 时先读旧 Secret → 写 Keychain → 写 SQLite，SQLite 失败把旧 Secret 写回（原无条目则删除新条目），回滚失败报 `UpdateRollbackCompromised`；返回 `AccountUpdate { account, credentials_changed }`。`AppServices::update_account` 在 `credentials_changed`（服务商 / AK / Secret 任一变化）时清该账号的 `cached_secret` 与腾讯云地域缓存；仅改显示名不清缓存/不重载桶。删除：`AccountService::delete` 先删 SQLite 再删 Keychain（幂等）；`AppServices::delete_account` 无论删除结果都清该账号会话缓存。UI 入口（2026-12 设计稿改版）：**双击账号行**打开修改弹层（复用 `row_activation` 语义；只编辑不切换当前选中；单击经 `NSEvent.doubleClickInterval` 延迟仲裁后再选中/加载桶，避免双击首击先触发选中；键盘 Enter/Space 立即选中；代数 `account_click_gen` 作废旧单击），不再有账号行右键菜单；文件菜单/命令面板保留 `EditAccount` 作为键盘入口；`DeleteAccount` Action 与菜单项已删除。编辑复用 `AccountModal::edit`（预填名称/服务商/AK，Secret 留空不改），底部左侧「删除账号」（仅编辑模式）→ 弹层内 ConfirmSheet 确认（列该账号活动传输数）→ 弹层内调 `delete_account`；成功后 `done` + `delete_result` 交 WorkspaceView 清选择/桶/对象/预览/任务并移除账号；失败就地报错，关闭时 `reload_accounts_on_close` 让列表以 SQLite 为准刷新（覆盖 Keychain 清理失败但元数据已删的情形）。弹层以 theme.popover 为卡片面（设计稿比主背景亮一档），保存/删除中禁止关闭。保存后本地替换账号；凭证变化且为当前账号时清桶/对象/预览并重载桶。`account_modal` 字段保存添加/编辑共用模态。 |
| SK 会话缓存 | 钥匙串授权弹窗只在「选中账号后的第一次操作」出现：`AppServices.build_provider`（crates/app/src/services.rs）优先用单条会话缓存 `cached_secret`（最近使用账号的 SK，内存驻留、不落盘不进日志），未命中才现取钥匙串并写缓存；切换账号即置换淘汰。账号删除后缓存可能残留，但任何使用都因元数据缺失报 NotFound（不复活）。缓存锁与账号锁永不嵌套 |
| SQLite schema | `accounts` 表列固定为 `id/name/provider/access_key/created_at_millis`；`transfers` 表（⌘Q 暂停并退出）列为 `id/kind/account_id/bucket/object_key/dest/display_name/state/region/enqueued_at_millis`（region 可空，腾讯云任务随行落盘地域供重启后回填会话缓存），kind/state 有 CHECK。两表均有「无 Secret 列」回归测试把守；provider/kind/state 用 CHECK 在 DB 层 Fail Fast |
| 本地路径 | `PathBuf`；Cloud Object Key：`String` + `/`。两者严格区分 |
| 设置（⌘,） | `Settings`（crates/persistence/src/settings.rs）存 `settings.json`（Application Support/Stratum/，spec §58；永不存 Secret；首次启动自动兼容迁移旧 CloudStorage 目录），损坏显式报错不静默重置（Fail Fast）；新增字段必须 serde default，旧配置缺字段正常补默认（`load_old_settings_file_fills_new_defaults` 用已删除字段 `theme_style` 把这条兜底变成可证伪的）。可配：签名链接 TTL、复制后清剪贴板秒数（0=关闭）、外观模式（System/Light/Dark）、界面字体族/字号缩放、代码字体族/字号、传输并发数（1..8）、默认下载目录（单/批量下载交互一致：设置了有效默认目录先弹确认 sheet「使用默认目录/另存为…或另选目录/取消」；单文件另存为面板以默认目录为初始目录；不自动回写）、**上传大小上限（MB，0 = 不限制，可设上限 5119 MB——严格小于 5 GB，因为 5 GB 是 COS 简单上传的硬顶，不是用户可调项）**。运行时值在 `WorkspaceView.settings`，改动经 `SettingsModal`（自建 overlay，同 AddAccountModal 机制）保存后即时生效；`copy_object_url_request` 的 TTL 是运行时参数，禁止退回编译期常量。Transfer 列表：进度条 + 百分比 + 字节；失败原因完整换行展示（不 truncate） |
| 上传大小上限的作用面 | **只管本地→云的上传**：⌘U 上传文件、上传文件夹、Finder 拖放、⌘S 保存编辑后的文本。**不拦云端复制/移动/重命名**——它们在本 App 里虽是「下载到临时文件再上传」，但用户心智是「搬运已有对象」而非「上传」，按上限拒掉会像 bug。判据是纯函数 `upload::upload_exceeds_cap`（`cap_mb == 0` = 不限制；`size == cap` **放行**，上限是闭区间上界），四处入口共用，超限**逐文件跳过后在状态条点名**（最多 3 个），不整批拒绝。目录上传的大小在 `walk_folder` 后台递归时随 `FolderUploadFile::size` 采集，避免为了判大小回 UI 线程再 stat 一遍。COS 自己的 5 GB 硬顶（`MAX_SIMPLE_UPLOAD_BYTES`）与用户设置无关，保留作最后一道防线 |

### 5.2 Provider 与网络

| 领域 | 决策 |
|---|---|
| Provider trait | `StorageProvider`（`crates/storage-core`）：方法返回 `impl Future + Send`（不用裸 `async fn`，Send 义务显式化，否则无法 spawn 到 tokio/gpui 后台执行器）；非 dyn-safe，上层按服务商 enum 分发 |
| 七牛签名 | V2 请求签名逐字节核对自官方 SDK 源码并内置官方向量测试（V1 hello/world + V2 X-Qiniu-* 规范化排序）；坑：Base64 必须带 padding、签名用实际发送的原始 query 串、X-Qiniu-* 头名规范化为 Title-Case 后排序、putTime 单位 100ns。详见 `docs/notes/qiniu-api-notes.md`，勿凭记忆重写 |
| 阿里云签名 | V1 签名，逐项核对官方文档并内置测试。坑：对象请求走 virtual-hosted 三级域名（`{bucket}.{location}.aliyuncs.com`，只有本地 mock 用 path-style）；**同时发送 `Date` 与 `x-oss-date`（同一 GMT 串）**——StringToSign 的 Date 行填该时间，并把 `x-oss-date` 列入 CanonicalizedOSSHeaders，Date 留空会 `SignatureDoesNotMatch`；ListObjects 的 CanonicalizedResource 是 `/{bucket}/`（服务端 StringToSign 只认这个）。详见 `docs/notes/aliyun-api-notes.md` |
| 腾讯云 COS 签名 | 签名 v5（`q-sign-algorithm=sha1`），逐字节核对官方文档 + 五个官方 SDK 并内置三条可复现向量（含 Go SDK 的端到端向量）。**腾讯云没有官方 Rust SDK，只能照规范实现**。三个静默签错的坑：① `SignKey` 的**十六进制字符串当文本**用作下一层 HMAC 的 key（不是原始字节）；② `HttpString` 里的 `UriPathname` 必须是**解码后**的 UTF-8 路径（用线上百分号编码形式会得到一个服务端永远算不出的签名）；③ `HttpString` 用 LF 且**结尾换行必须有**，空分量保留空行。只签 `host`（上传加 `content-type`），不签 `date`/`content-length`。详见 `docs/notes/tencent-cos-api-notes.md` |
| 腾讯云 COS 端点与地域 | 列举空间走全局 `https://service.cos.myqcloud.com`（**一次拿到全部地域的桶且带 `<Location>`**，但**它也分页**，容易漏）；对象操作走 `{bucket}.cos.{region}.myqcloud.com`。Bucket 标识是 `<名称>-<APPID>`（`examplebucket-1250000000`），**只写名称会得到 DNS 失败或 404、完全看不出原因**，故联网前用 `bucket_name_error` 挡住。地域缺失时回退查一次全局入口并缓存，仍拿不到就报错——**不蒙默认地域**（地域错了只会回 `SignatureDoesNotMatch`，无从判断）。**地域会话缓存在 AppServices**（`(account_id, bucket) → region`，`list_buckets`/`list_objects` 成功后写入、`build_provider` 回填进新 Tencent 实例）——provider 实例内的缓存活不过单次操作，没有这层的话每次下载/上传都要查一次 service 端点，无 `cos:GetService` 权限的账号（单独请求某个桶）会永远卡死；限流是 **503 `SlowDown` 而非 429**（与阿里云的映射不同，不能照抄）；错误响应带 `RequestId`，签名类错误必须把它带进报错文案 |
| 腾讯云 COS 上传 | 简单上传（`PUT /{key}`）**上限 5 GB**，超过即在联网前 Fail Fast 报错（**分块上传明确不做**，与七牛断点续传同一决定）；支持 `Transfer-Encoding: chunked`，故流式上传不预先声明 `Content-Length` |
| 七牛区域上传 | 上传 host 按 bucket 经 UC `GET /v4/query?ak=&bucket=` 解析（**公开接口无 Authorization**；官方 Rust SDK `BucketRegionsQueryer` 同构），取 `hosts[0].up.domains[0]`，进程内缓存（host 级 ttl，缺省 86400），失败回退 `upload.qiniup.com`。测试模式（UC 指向 127.0.0.1）直接用注入 up_base，不做真实解析。**断点续传明确不做**（用户决定） |
| 七牛目录占位对象 | key 以 `/` 结尾的占位对象（size=0、mimeType `application/qiniu-object-manager`）不是文件——下载/预览/签名 URL 必 404，目录语义的唯一载体是 `CommonPrefix`；因此在 entries 数据填充点**单点过滤**掉（单一真相源），不在各交互入口打拦截补丁。腾讯云 COS 在控制台建目录同样产生 `<前缀>/` 的空对象，同一条判据覆盖 |
| 列举编码 / 主机校验 / 停滞超时（issue #7） | 阿里云/腾讯云 `list_objects` 固定带 `encoding-type=url`，`Key`/`Prefix`/`NextMarker` 做 percent-decode；两家 `xml_unescape` 单遍解命名实体 + 数字字符引用（`&#13;`/`&#x0A;`，不递归）。主机名输入白名单 `[a-z0-9-]+`：阿里云 bucket 与 region、腾讯云 region（`validate_bucket_name`/`validate_region_name`/`cos_region_error`），腾讯云 bucket 仍走 `bucket_name_error`。传输超时拆两类：下载客户端 `read_timeout(60s)`（响应体逐帧读停滞）；上传客户端不设总超时/读超时，`StallTracker` + `with_stall_timeout` 在请求体 chunk 进展上做 60s 看门狗（避免超过 60s 的大文件上传被 `read_timeout` 误杀）。 |
| 新增一家服务商要改的地方 | 判据是「编译器会拦住多少」。`ProviderKind`（domain）加变体后，三处 `match` + `BuiltProvider` 的 7 个臂 + `build_provider_with_secret` 的构造臂会**编译失败**，跟着改即可；`Sidebar 图标` / `URL scheme` / 账号弹层分段控件 / 下载失败排查文案 / 命令面板关键词是**不会编译失败**的几处，必须自己想起来。`accounts.provider` 的 CHECK 约束放宽需要**整表重建迁移**（SQLite 不能 ALTER CHECK），范式抄 `transfers.rs` 的 `migrate_transfers_allow_upload`，并配一条「用真的旧 schema 建库再走 open()」的迁移测试——直接测 `open_in_memory()` 得到的是新 schema，迁移分支根本不会执行 |

### 5.3 传输引擎与生命周期

| 领域 | 决策 |
|---|---|
| Transfer | Sleep/Wake/断网后状态为 `Waiting/Paused` 并恢复，**不得**误标 `Failed`（P0）；事件驱动，不轮询。已落地：`crates/transfer` 引擎（队列/状态机/并发上限）+ 单测锁死 P0 语义；任务执行体由 UI 层注入 `TaskRunner` 闭包（内调 `AppServices::build_provider` 即锁即放），future spawn 到 AppServices 的 tokio 运行时，暂停/挂起/取消 = `JoinHandle::abort()`（future 在 await 点丢弃即断 reqwest 连接）；attempt 代号丢弃过期完成回调；UI 经 `watch` 令牌订阅快照（无定时器）；字节进度经 `ProgressSink` 回写，通知节流 100ms，禁止按块 redraw。系统事件已接线（`crates/macos/src/system_events.rs`）：睡眠 `NSWorkspaceWillSleepNotification` → `suspend_all`；网络 `NWPathMonitor`（C API + block crate，私有 dispatch 队列）非 satisfied → `suspend_all`、satisfied → `resume_all`；**didWake 故意不恢复**——唤醒瞬间网络常未就绪，等 satisfied 事件再 resume，否则重排队任务会变 `Failed`（P0）。监视器在 `WorkspaceView::new` 启动（单窗口一次性创建约束）。上传已落地：⌘U 多选文件；「上传文件夹…」递归入队（key=当前前缀+目录名+相对路径，`/` 分隔；跳过 .DS_Store/`._*`/符号链接/空目录）。七牛表单直传（token 在 multipart，分块读盘不进 `Vec<u8>`）。Finder 拖放：对象浏览区 `on_drop::<ExternalPaths>`（文件立即入队，目录后台递归）；拖入提示照参照实现是**灰色虚线框、不加底色**（`drag_over` 里 `border_dashed()` + `theme.drag_border`，实测参照实现为 #757575 虚线；**不要**再加 `bg(drop_target)` 或彩色实线）。截图里跟随光标的橙色文件名胶囊**不是应用画的**——那是 Chromium 原生拖拽预览（其包里没有该橙色），macOS 下系统会自己画拖拽图，所以应用侧只有那圈虚线。区域上传域名已落地，断点续传/拖出到 Finder 见 §10 |
| 唤醒恢复（issue #7） | 唤醒回调不立即 `resume_all`；记录 `wake_epoch` + `path_available`（NWPathMonitor 回调更新），2 秒后若 epoch 未变且路径仍可用则恢复。避免「睡眠期间路径状态无变化、NWPathMonitor 不再回调」时任务永远 Waiting；若睡眠/断网事件在延迟窗口内到达则 epoch/flag 使其失效。仍需真实睡眠唤醒实机验证。 |
| ⌘Q vs ⌘W | ⌘W 只关窗口（**必须先禁用 close 动画再 remove_window**，见下行）；⌘Q 有 Transfer 时弹确认，默认 `Pause + Persist` |
| 关窗口实现 | macOS 15 close 动画会被 gpui 立即 teardown 杀死 → 窗口卡死可见。`handle_close_window`：`setAnimationBehavior: None` + `remove_window()`；失败方案与机制详见 `docs/notes/gpui-api-notes.md`「关闭窗口」章节，勿重复试错 |
| Quit 处理 | 全局 `cx.on_action` 在 **bubble 末尾**（源码 `app.rs:1696`，不是 capture）：有窗口时 `WorkspaceView::handle_quit` 先处理，窗口全关后仍可 ⌘Q。有活动传输时走**应用内 ConfirmSheet**（`workspace/prompt.rs`：`prompt_sheet` 返回 oneshot，Esc/点遮罩 = 取消；**禁止 `window.prompt` / runModal**）三个按钮：取消（默认 Esc）/ 立即退出 / 暂停并退出（primary）；暂停并退出把活动任务写入 SQLite `transfers` 表（无 Secret 列）后 `cx.quit()`，下次启动 `take_transfers` 入队恢复（paused 保持暂停，其余自动继续）；立即退出 `clear_transfers` 后退出；落盘失败 Fail Fast 不退出 |

### 5.4 macOS 系统能力

| 领域 | 决策 |
|---|---|
| 文件选择 | 只用 gpui 平台 API：`cx.prompt_for_new_path`（保存）/ `cx.prompt_for_paths`（打开），结果经 oneshot 异步回传；**禁止在事件处理器里同步 `runModal`**——模态循环重入 gpui `App` RefCell 借用 → "RefCell already borrowed" 闪退（详见 docs/notes/gpui-api-notes.md「文件对话框」；crates/macos 不再封装面板，panel.rs 已删） |
| 剪贴板 | `NSPasteboard`（`copy_text` / `read_text` / `clear_if_equals`）；Signed URL 可配置 N 秒自动清除（0=关闭） |
| Open With / Show in Finder | ⌘O / 对象菜单入口：`ensure_local_copy` 复用 `preview_path`（判据 `cached_copy_matches` 纯函数：文件名 = `{nanos}-{display_name}` 后缀匹配且非全等，单测锁死），无副本先下载到临时目录（与预览同缓存位置）→ `object_storage_macos::open_with_default_app`（NSWorkspace）/ gpui `cx.reveal_path`（spec §14/§16） |
| 预览 | 常见格式应用内；PDF/Office/视频走系统 Quick Look（`object_storage_macos::quick_look`），不自建 Preview Engine。图片等比完整显示：**不要**用 `img(..).size_full().object_fit(Contain)`——布局阶段按自然尺寸推导会撑出容器被 `overflow_hidden` 裁切，可靠写法是外层 flex 居中 + `overflow_hidden`，img 改 `max_w_full().max_h_full()`，Contain 仅作 paint 兜底。文本用 GPUI Kit `EditorState` 查看与编辑，⌘S 保存并上传（dirty 约束：内容与原文一致时按钮禁用，且 ⌘S 入口在保存函数内加同一检查，快捷键不得绕过按钮语义；编辑器内容变化须 `cx.subscribe_in(.., InputEvent::Change)` + `cx.notify()` 驱动禁用态刷新）。**哪些文件进应用内文本预览由 `preview.rs` 的两张表决定**（`TEXT_EXTENSIONS` 扩展名 → 语言名、`TEXT_FILE_NAMES` 无扩展名/点开头按名识别，如 `Dockerfile`/`Makefile`/`README`/`.env`）：白名单与语言映射是同一张表，不会两半各改一次；语言名在已启用的 grammar 里找不到时高亮自动回落纯文本（`xml` 即此类，只有显示名）。判据只看 key 的最后一段，点开头的名字要连点一起写。**超过 2 MiB 的文本对象不报错**：不读进内存，浮层改成超限提示 + 复用「系统预览」按钮（`can_open_system` 同时认 `preview_oversized`） |
|「关于」用系统面板|走 `NSApplication.orderFrontStandardAboutPanelWithOptions:`（`crates/macos/src/about.rs` 的 `show_about_panel`，`OpenAbout` Action 入口不变）。**不要**再自建 About 浮层：系统已提供的能力不自建（§3），而且原生面板自动跟随系统语言/外观/无障碍设置。对齐参照实现——oss-browser2 的「关于」就是 Electron 的 `role: 'about'`（主菜单里只有这一项，两份 bundle 里都没有自建对话框）。用 **WithOptions** 而非无参版本：无参版读 bundle 的 Info.plist，开发期裸二进制没有它，会显示可执行文件名与空版本号|
|自动更新|照 Paseo 的方式走 GitHub Releases：`latest.json` 放 `releases/latest/download/latest.json`（避开 API 限流），资产 URL 由仓库 + `v{version}` + 资产名拼出；启动 5 秒后首次检查、每 30 分钟自动检查；后台流式下载后校验大小 + SHA-256 + `codesign --verify` + Bundle ID/版本号匹配（**不要求 Developer ID、不查 TeamIdentifier、不跑 `spctl` 公证**——对齐 FlClash，无证书可用；信任来源是 GitHub Release HTTPS + 清单 SHA-256），任一失败即拒绝安装。入口判据 `update_unavailable_reason()`：仅开发运行（非 `.app`）禁用自动检查，ad-hoc/未公证的 `.app` 可自动更新（cask 不声明 `auto_updates`）。下载完成不自动安装，由用户确认；安装前若传输活跃先暂停并持久化，再由退出后运行的 `/bin/sh` helper 原子替换 `.app` 并重启。缓存 `~/Library/Caches/io.stratum.app/updates/`，日志 `~/Library/Logs/Stratum/updater.log`|

### 5.5 UI 架构与线程模型

| 领域 | 决策 |
|---|---|
| AppServices 线程模型 | `AccountService` 内含 rusqlite `Connection`（内部 RefCell，非 Sync），直接 `Arc<AppServices>` 进不了 gpui 后台任务（要求 Send+Sync）。连接统一收进 `Mutex<AccountService>`（crates/app/src/services.rs），同一时刻至多一个后台线程用数据库/钥匙串；锁毒化（持锁线程 panic）直接 panic 响报，不静默 |
| UI 异步编排 | UI 层永不直接调 provider/runtime：一律 `cx.spawn` → `background_executor().spawn` 调 AppServices 阻塞方法（内部 `runtime.block_on`）。并发竞态用代数计数（`bucket_gen`/`object_gen`/`preview_gen`）丢弃过期结果（last-click-wins）；账号模态（添加/修改）用 `done/closed` 标志 + `observe_in` 由 WorkspaceView 回收，保存中禁止关闭（防丢成功结果）。GPUI 焦点时序：**不要在 `on_mouse_down` 里立即 `window.focus()`**——会被同一次事件的后续处理覆盖；打开弹层只置 needs-focus 标记，等元素渲染挂载后（render 内）再 focus |
| 可访问性与传输面板（issue #7） | 侧栏底部「传输/设置」、添加账号行、`account_row` / `bucket_row`（账号/桶行）、标题栏面包屑各段统一用 `Button`（`ghost` + `selected(active)`，组件提供 Tab/Enter/Space 与焦点环），不再用 `div.on_click`；账号/桶行仍保留右键菜单。传输面板在无选中 Bucket、对象加载中、加载失败且空列表分支也渲染，标题栏「N 项传输中」在所有状态都能展开。 |
| Action 注册点 | 所有跨 菜单/快捷键/右键菜单/工具栏 共用的 Action **只**定义在 `crates/ui/src/actions.rs`（`actions!(cloud_storage, …)`），键位在 `bind_keys(cx)` 统一绑定，不得散落各 view |
| 全局键位边界 | 不绑定 ⌘X/⌘C/⌘V/⌘A 全局快捷键（会吞文本输入的原生响应链）；Edit 菜单走 `MenuItem::os_action` 触发系统行为。⌘A 全选走 **Workspace context 绑定**（`SelectObjectAll`），命令面板/输入框聚焦时由组件原生响应链处理 |
| 命令面板 | GPUI Kit 1.1.0 `Command` + `CommandState` 负责过滤、虚拟列表、键盘导航、滚动和无障碍语义；条目用 `CommandGroup` 分「命令 / 空间」两组（「空间」= 动态 Bucket 跳转，查询非空时组标题带「· N 项匹配」，确认时 `IndexPath` section/row 映射回命令列表）；应用层只维护命令条目、共享 Action 编排与动态 Bucket Handler。不要恢复手写列表/方向键 Action。`command_palette::tests::native_command_filters_and_confirms_dynamic_items` 用新版 headless test-support 锁死过滤 + 动态确认链路 |
| Sidebar | **自建视图**，不用 gpui-component `Sidebar`（组件固定 255px/48px，与规范 180/232/360 + 44px rail 冲突）；可拖拽宽度用 gpui-component `resizable`，按布局变体用不同 group id 保持各自记忆宽度。主界面只保留两列结构，不再提供额外详情列。底部有**常驻入口**（传输 + 设置，在滚动区**之外**，否则会被账号/空间列表顶走）：传输项带进行中数量角标，点它展开标题栏的传输面板；两者都是 `sidebar_footer_entry` 这一形状 |
| 对象列表虚拟化 | 列表用 `gpui::uniform_list`（**不是** gpui-component 的 `List`/`ListState`——后者的 `ListDelegate` 自带选中/搜索语义，会与 `apply_object_selection` 那套被 61 个测试钉死的 Finder 选择语义打架）。只渲染可见区间，行数不再影响每帧成本。三处硬约束：①**行高固定**（见 §5.7「设计 token」），行不能再由内容撑开；②行渲染闭包经 `cx.processor` 拿到 `&mut self`，但它每被调用一次就重排一遍是 O(n log n)，所以**显示顺序每帧只算一次**存在 `display_order: Vec<usize>`（存下标而非克隆条目，过期只会表现为下标越界，由取用处 `get()` 兜住）；③**键盘导航要把选中行滚进视野**——虚拟列表里「选中了但看不见」等于没反馈，滚动用 `display_slot_of_key` 求槽位（目录前缀也占槽位，不能拿只含对象的 keys 下标替代） |
| UI 基础件（`crates/ui/src/ui/`） | 只放**跨视图复用的基础件**，不放业务视图。判据：两个以上视图重复、且能收成**具名形状**的才进来——`icon_button`（紧凑 ghost 图标按钮的唯一形状：图标 + 幽灵底 + Small + tooltip；工具栏/图标栏/各浮层关闭按钮共用）、`menu::popup`/`menu::item`/`menu::separator`（锚定菜单卡片与条目）、`overlay::mask`/`surface`/`fade_in`、`motion`（动效常量）。**不要**收通用抽象（`row(..)`/`card(..)`）——参数一多就不比各视图显式写链式调用清楚 |
| 动效与 reduce_motion | 时长与曲线只在 `crates/ui/src/ui/motion.rs` 定义，不在调用点写 `180`/`cubic_bezier(...)`。**走 `AnimationExt::with_animation` 的动效不需要自己判 `App::reduce_motion()`**——gpui 已内建（开启时渲染终态且不排帧，见 `gpui/src/elements/animation.rs:326`）；只有装饰性的 `request_animation_frame` 才需要显式判 |
| 文件类型图标 | `crates/ui/src/file_type.rs`：按 Object Key 扩展名选 Lucide SVG（素材 `crates/ui/assets/icons/`，Lucide 官方源码 stroke=currentColor，与 gpui-component 图标同规格；只用 Lucide 一家）。纯函数 `file_icon_kind`（扩展名 → 9 类分组，单测锁死；无扩展名/未知 = Generic）。自有 SVG 用 `include_bytes!` + GPUI Kit 1.1.0 `Icon::data` 直接渲染，不再维护组合 AssetSource/路径注册表；通用图标仍由 `gpui-kit-assets` 提供。着色**按类型**（Blob0 参照，2026-10 契约翻转）：`theme::file_type_icon_color(kind, mode)` 下发（媒体粉/薄荷、视频紫、代码青、压缩包琥珀、文档浅蓝……未知类型中性灰）；目录恒用 `theme::file_folder_color(mode)`（macOS 文件夹蓝），走 `IconName::Folder` 的调用点（对象行、复制/移动列表）都用它，不硬编码色值 |
| render 纯净性（性能红线） | `render_*` 及其可达路径**不得**做文件系统、网络、子进程、阻塞锁或同步 IPC：一帧的成本只应与「屏上内容」成正比。需要 IO 就丢 `AppServices` 后台执行器、把结果存到实体上再 `cx.notify()`；未命中即「还不知道」，要优雅降级而不是当场去取（waku 把 render 里可达的 IO 称为 defect，即便它看起来便宜、被缓存或只对少数行发生） |

### 5.6 内容区与交互语义

| 领域 | 决策 |
|---|---|
| 对象多选（方案 A · 单一选择真源，2026-12） | `selected_object_keys: IndexSet<String>`（**勾选集合**，有序）是唯一真相；`selected_object_key`（当前行）与 `selection_anchor`（⇧ 范围起点）随它同步，二者**不得偏离集合**：单选时主选 = 唯一项，多选时主选 = 集合末项，清空时皆空。**普通单击 / 不带 ⇧ 的 ↑↓ 把集合替换为 `{clicked}`**（不是累加、也不只是移高亮）——旧契约「普通点击不动集合」造成「行变蓝、复选框空、状态条不显示已选 1 项」的分裂态。多选只来自显式动作：⌘Click（切换）/ ⇧Click（锚点范围）/ 行首复选框（= ⌘Click）/ ⌘A 全选。判据 `ObjectSelectionIntent::plain_click()`（= `!command && !shift && !select_all`）为唯一定义处。**行级作用域**（右键未选中行、双击预览行）用 `select_object_for_row_action(key)` 把集合**收敛为 `{key}`**（不再清空集合）；`open_object_menu` 随后传 `keep_selection = false` 给 `menu_targets_for`，且 `menu_targets_for` 对空集合兜底返回 `[key]`（绝不允许空目标把 7 项全置灰）。行渲染只读 `checked = selected_object_keys.contains(key)`。语义决策在纯函数 `apply_object_selection`（workspace/selection.rs，单测锁死）；⇧Click 分支先于 ⌘Click（⌘⇧=增量范围）。批量删除：确认一次（标题报数量，明细列前 3 个名）→ 后台逐项删，失败逐项可见不中断；批量下载（多选≥2）：`prompt_for_paths(directories:true, multiple:false)` 选目标目录 → 逐项入队 |
| 行激活 | **列表行一律「单击选择、双击打开」**（Finder 语义，判据为纯函数 `row_activation`，单测锁死）：对象行双击打开预览（先 `select_object_for_row_action` scope 再 `open_preview_overlay`），目录行双击进入（`open_prefix`）；单击只做选择（含 ⌘/⇧ 语义），文件名不是独立点击目标，重命名弹层开着时不激活 |
| ⌘F 前缀搜索（原「⌘F 过滤」已废弃） | 工具栏右端那个框是**服务端前缀搜索**（对齐 oss-browser2 的「文件前缀搜索」）：回车或点 🔍 **显式提交**（不是边打边筛），提交时把输入值经 `normalize_prefix_query` 规范化后作为 `ListObjectsRequest::prefix` **重新列举**——所以能查到还没加载出来的对象，本地过滤做不到。⌘F 只负责聚焦该框，Esc 清空（框是常驻控件，没有隐藏态）。**已删除本地过滤**（`filter_entries` / `filtered_ix` / `ToggleObjectFilter` / `workspace/filter.rs`）：旧的「本地过滤 + 选择集」组合有过安全隐患——⌘⌫/批量下载取选择**全集**且不含可见性判断，过滤后按 ⌘⌫ 会删掉「看不见的对象」（实测复现过：显示 5 行、实删 45 个）。现在改由**重新列举**代替：`reload_objects` 会清空 entries 与选择，那条隐患从根上消失（切桶/下钻/改每页条数同此纪律）。跳转 Bucket：带数据 Action `SelectBucketByName(String)`（`#[action(no_json)]`）保留作菜单/快捷键入口；**命令面板动态命令例外**——经 `WeakEntity<WorkspaceView>` 直调 `select_bucket`，避免面板关闭后向失效焦点 deferred 派发 Action |
| 重命名弹层（`rename.rs`） | Return 打开**弹层**（照参照实现），仅单选；多选不弹、只在状态条报错。弹层内容：标题 + ✕ / 「原路径：」原文件名 / 「重命名：」预填新名的 Input / 目录影响说明 / 底部「取消 + 确认修改」。**校验即时反映在界面上**：`rename_validation_message` 不合法 → 输入框下方红字 + 确认置灰；名称未变（`RENAME_UNCHANGED`）→ 只置灰不报错（用户可能只是打开看一眼）。进行中（`renaming_busy`）禁止关闭（✕/取消/遮罩/Esc 全拒）——后台任务完成时要回写弹层；失败保持弹层打开、错误就地显示（不再丢进底部状态条）。Esc 走 context "Renaming" → `DismissRename`（Input **不设 clean_on_escape**，否则 Esc 被输入框吃掉冒泡不出来）。提交：`rename_target_key` 只改最后一段（含 `/`、`.`、`..` 拒绝，单测锁死）→ `AppServices::rename_object`（下载临时文件→上传新 key→删旧 key；上传失败旧对象保留，删旧失败报复合错误不静默）。**卡片外观在 `pub fn rename_dialog`**（与业务解耦，供离屏预览验收） |
| 上传/拖放同名冲突（issue #7） | 三条上传递径（文件选择 / 文件夹 / Finder 拖放）统一走 `enqueue_upload_candidates`：先按大小上限分流，再在后台列每个目标目录直接子对象（`ListObjectsRequest` + `delimiter="/"`），用 `copy_move::resolve_conflict_in_dir` 复用同一套 `name (N).ext` 规则；批内占名顺延，列举失败不按入队（Fail Fast）。 |
| 复制/移动同名冲突（`copy_move.rs`） | 目标目录已有同名对象时**自动改名后执行**（`name (1).ext` 顺延，批内占名继续顺延），不报错、不覆盖——旧实现只在「浏览到目标目录」时校验同名，手动输入路径会**静默覆盖**远端对象（数据安全隐患，已修）。复制到当前目录（目标 == 源）不再报错，按改名处理＝复制一份语义；**移动到当前目录**（目标 == 源）由 `skip_self_move_targets` 跳过（原位成功，不改名也不执行同 key 移动）。检测在 commit 时后台按 `target_prefix + 文件名主干` 平铺列举（`collect_existing_target_keys`，含翻页；源对象若在目标目录内必被收进 existing，因此改名候选永不撞上本批另一源）；列举失败 Fail Fast 整批不执行。纯函数 `resolve_copy_move_name_conflicts` 单测锁死 |
| 排序（`sort.rs`） | **目录恒排在对象前**（Finder 语义，参照实现亦然），组内才谈「原序 / 名称 / 大小 / 时间」。`Natural`（默认）也走这一步分组，只是组内保持 provider 返回顺序——它曾经直接 `return ix`，于是默认视图的顺序完全由 provider 决定（OSS 把对象排在 `CommonPrefix` 之前 → 目录被推到整张表最后），与函数自己的注释和 Finder 行为都矛盾。见 `sort_entries_natural_keeps_listing_order_within_groups_but_puts_dirs_first` |
| 对象列表的列 | 列＝勾选 / 名称 / 大小 / 最新修改时间，**没有行内动作列**（两个图标按钮贴在每行右端会让密集列表很吵）。**表头必须给每一列同样的固定宽度占位**——表头少一列时名称列（`flex_1`）会多吸收那部分宽度，后面几列整体右移（实测曾偏 55px）。大小与时间右对齐。行级动作的入口是**右键菜单**（`toggle_object_context_menu` → `open_object_menu`，后者已按 Finder 语义把被右键的行纳入选择）＋菜单栏 ＋ 命令面板 ＋ 工具栏下载；`open_row_actions_menu` 与旧的 `toggle_object_menu` 已随操作列删除，不要因为「点行要能下载」再加回悬停按钮 |
| 工具栏 | 左＝上传（**实心主色分裂按钮**，+ ▾：上传文件… / 上传文件夹…——Blob0 参照，2026-10 契约翻转，上传是本区最常用动作）· 新建目录（描边默认按钮）· 下载 · 更多（▾，ghost）；右＝搜索 + 刷新。下拉菜单的状态是**单个枚举** `toolbar_menu: Option<ToolbarMenu>`（Upload/More），所以不可能两个菜单同时开着；锚定一律用触发点的窗口坐标（`position_mode(Window)` + `position`）。「上传文件夹」已从「更多」移到这里，不再两处重复 |
| 标题栏 | 标题栏（46px）是窗口级导航，不是产品名牌，也没有独立地址栏。左＝侧栏开关 + 后退/前进，中＝当前位置（⌘L 路径框，否则设计稿 2026-12 面包屑：bucket 入口 chip（数据库图标 + `secondary` 底）+ `/` 分隔的祖先段 + 当前段；当前段前景色 SEMIBOLD，祖先段次要色；长路径折叠成「首段 / … / 父段 / 当前段」，**`…` 是展开器**：打开 Popover 列出被折叠祖先（`breadcrumb_menu_open`），点击某项跳到该目录，不再直接跳某个前缀；右侧链接图标复制当前路径（`bucket/prefix`，1.3s 勾反馈），复制按钮 hover 才显亮）。不画 `oss://` / `kodo://` / `cos://` 协议前缀。右＝仅当有进行中的传输时出现「N 项传输中」+ 细进度条，点击展开传输面板。空闲时不要写「当前暂无传输任务」。⌘L 路径框高 28、最大宽 380，原地替换面包屑，右侧 `Kbd` 提示「回车 跳转 · Esc 取消」 |
| 紧凑搜索控件（`ui::compact_search_field`） | 一个 `Input::small()` + 旁边的 ghost 放大镜，中间有间隙，**不要**再焊成无间隙的接合控件。回车和按钮走同一条提交；**不要覆写 `Input` 的 border_color**，聚焦环由输入框自己画。该控件单独导出（`lib.rs` 的 `pub use`）以便离屏预览渲染生产代码本身。**宽度由调用方给、控件自己 `w_full` 铺满**：输入框是 `flex_1`，作为内容尺寸 flex 行的子项会塌成一条缝（工具栏踩过），预览也必须照抄调用点的父链才验得出来 |
| 弹层内分段控件（服务商选择） | 「添加账号」的服务商用库自带 `ButtonGroup` + 每段 `Button::selected(bool)`，选中底走 `ButtonVariant::Custom` 的 **`active`** 色 = `sidebar_accent`（`ButtonGroup` 的选中样式取 variant 的 `active`，所以 accent 必须放 `active` 而非 `color`），选中项另加对勾图标 + `sidebar_accent_foreground` 文字色（不得只靠颜色表意）。两段等宽 `w(tokens::text(120.))` 且**等宽是必须的**——不然加了对勾会把另一段挤动。**禁止退回「选中 Secondary + 非选中 ghost」**：Secondary 的底 ≈ 面板底色，与 ghost 只差约 1%，选中态等于看不见（用户报过这个问题）；`theme.rs` 的 `selection_tint_is_visible_against_the_surface` 把这条钉住 |
| 点击空白清空选择（B6，已落地并实测通过） | 清空处理器挂在**对象列表滚动容器自己**身上（`render_object_list` 的 `on_mouse_down`；列表改虚拟化后挂点仍是滚动容器——`UniformList` 自己实现了 `InteractiveElement`，挂不到它的祖先上去），行处理器一律 `cx.stop_propagation()`——能冒泡到容器的一定没命中行，判据不需要几何、也不依赖注册顺序。**不要**回到前几版方案：内容区容器的 `capture_any_mouse_down` 的 `is_hovered` 只统计 `BlockMouseExceptScroll` hitbox 链（非滚动容器收不到事件）；canvas 几何命中版要每帧重建全部行 bounds + 每行挂一个 canvas，为一个交互付 O(行) 代价。注：行处理器 `stop_propagation` 会跳过 WorkspaceView 根节点的菜单兜底关闭，行内已由 `handle_object_row_click` 自己关菜单 |
| B6 复验要点（踩过的两个坑） | ①**空白区只在列表没铺满视口时才存在**：行数 ×行高（`tokens::row_height()`）≥ 视口高度时最后一行下方没有空白，点到的是被裁切的行（被 `stop_propagation` 正确挡住，表现为「点了没反应」——这不是 bug，是测试选错了对象，换对象少的桶或把窗口拉高再看）。②**选中底色要按当前外观模式取色**：亮色 (229,232,245)、暗色约 (26,30,44)，系统会在傍晚自动切暗色，按亮色值去找会误判成「没选中」 |
| 标题栏内的交互控件必须保留 `on_mouse_down(stop_propagation)` | 统一标题栏（gpui-component `TitleBar`）在 macOS 上把**双击**当窗口缩放（`on_double_click → window.titlebar_double_click()`）。**拦住它靠的是 mouse_down 的 stop，不是 click 的 stop**：标题栏要触发双击，必须先在**它自己的** mouse_down（bubble 阶段）里置位，才能在 mouse_up 时合成 click；控件在 mouse_down 就 `stop_propagation()` 之后，标题栏那一步永远不会发生。所以**不要**再额外加 `.on_click(stop)`——我一度以为要在过滤框上加它来修「双击选词缩放窗口」，并写了测试；结果测试的**对照组**（去掉 mouse_down 的 stop）显示 click 本来就会漏到标题栏，说明护栏早已生效、那个猜想是错的。两条断言留在 `workspace/titlebar.rs` 的测试里（`click_reaches_the_titlebar_when_the_mouse_down_stop_is_removed` 为对照组），谁误删这条 stop 就会红。**教训**：给「祖先会不会收到事件」下结论前，先写一个能失败的对照组，否则会写出「永远通过」的测试 |
| 弹层内滚动容器 | 滚动容器必须显式 `h_full() + min_h_0()`：flex 子元素默认 `min-height:auto`（=内容高度），容器高度会等于内容高度 → 越过父层底部叠压后续兄弟元素（如状态条），且无溢出 → 滚动条失效；两个症状同根。列表类滚动容器的**常驻元素（表头、状态条）必须放在滚动容器之外**，否则条数少时上浮、条数多时被卷走 |

### 5.7 视觉与设计 token

| 领域 | 决策 |
|---|---|
| 色板取值 | **只有一套调色板**：`light_palette()`/`dark_palette()`（`crates/ui/src/theme.rs`）。壳层走 Blob0 平铺式（见下行「壳层与选中态」），中性面是低饱和冷灰（hue 215–235 带内）。主色是克制的蓝（亮色 `#3F63F0` / 暗色 `#4C6EF5`，hue 227–228），**不是** Ant `#0064c8`。`theme.input` 是**边框**色，不是填充色。对象列表选中靠 `selection` 淡染色、文字保持中性前景；侧栏桶选中是实心主色 pill（见「壳层与选中态」）。曾存在过的 `ThemeStyle` 视觉风格切换**已删除**。**不要再加回第二套调色板**；要改观感就改这一套的取值，并同步 `theme.rs` 的纪律测试 |
| 壳层与选中态（Blob0 参照，2026-10 定稿） | **平铺壳层**：内容区与窗口边缘齐平（不做浮起卡片），侧栏/标题栏是极浅灰 chrome（亮色 `#F5F6F8` / 暗色 `#17191C`），内容是最「纯」的面（白 / 近黑 `#0E0F11`），1px 分隔线划界——明暗两套同构（chrome 向中间灰靠一步）。面包屑（2026-12）**取消横贯标题栏的凹陷槽**：贴内容宽度裸放在 chrome 上；bucket 是 `secondary` 底的入口 chip（数据库图标），祖先段是次要色 ghost 按钮，当前段前景色 SEMIBOLD。侧栏桶选中＝**实心主色 pill + 白字**（`bucket_row` / rail 直接用 `theme.primary`+`primary_foreground`）——这是「选中≠主色」的**唯一例外**；**账号行不再是实心 pill**：选中 = `list_hover` 中性底 + 加粗 + 22px 服务商图标 chip 换 `sidebar_accent` 底 / `link` 图标色；对象列表选中仍是 `selection` 淡染（暗色 rgba(76,110,245,.23)，亮色 `#E4E9FB`）。弹层内选中（设置导航、服务商分段）仍用 `sidebar_accent` 淡底 |
| 色板族纪律（`crates/ui/src/theme.rs`） | 六族：surface / primary / interactive+selection / **status**（唯一允许外来色相的一族）/ 中性面（border+text 与之同族）/ inverse。规则不是审美口号，由测试把守：`neutral_families_carry_no_hue`、`every_colored_field_matches_a_declared_anchor`（带色相的字段必须对得上 accent/selection/状态色之一）、`status_is_the_only_foreign_hue_family`、`grays_and_colors_are_clearly_separated`、`status_hues_are_mutually_distinguishable`，且对**亮/暗两套**都生效。判「是不是灰」用**绝对彩度 ΔRGB**，**不要**用 HSL 的 `s`——接近白/黑时 s 会失真（`rgb(0xF6F5F6)` 只差 1/255 却算出 s=0.053、色相 300°）。**例外（2026-10 契约翻转，Blob0 参照）**：文件类型图标色是第二处允许外来色相的地方——`theme::file_type_icon_color`/`file_folder_color`（目录=macOS 蓝、媒体粉/薄荷、视频紫、代码青、压缩包琥珀……色值不进 Palette，由模块函数下发；可识别类型必须有色、未知类型保持中性灰，测试 `file_type_colors_are_colored_but_generic_stays_neutral` 把住） |
| 设计 token（`crates/ui/src/tokens.rs`） | 字号阶梯（`caption` 11 / `label` 12 / `body` 13 / `heading` 15 / `title` 15 / `display` 20 / `icon_sm` 28 / `icon_lg` 42，均为 100% 字号下的设计值）、圆角（`radius` 6 / `radius_lg` 10 / `radius_icon` 14 / `radius_nested`）、行距（`row_pad_y` / `row_pad_y_sidebar` / `row_pad_y_transfer`）、**对象列表行高**（`row_height` / `row_line_height`）与**随字号缩放**的列宽（`col_size_width` / `col_time_width` / `col_check_width`）都只在这里定义。新增文字/圆角/行距先选现有档位，不要新增第 9 个数字；任何跟随字号的尺寸都必须经 `text()`，固定 `px()` 在 140% 档位会与文字错位（列宽曾如此）。**例外**：行高在「非虚拟列表」里由内容撑开；**对象列表走虚拟列表，行高必须固定**（`uniform_list` 按第 0 行给所有行定高），所以行用 `.h(row_height())` 且必须同时设 `.line_height(row_line_height())`，二者一起保证定高与文字行盒恒等——只固定高度不固定行盒，字号缩放后会裁字或行间留缝。`radius_nested(inset)` = 外圆角 − 内缩（同心圆角规则），嵌套面紧贴时用它推导而不是复用 `radius()`。`theme.rs` 管颜色（六族语义 token）与组件级 `Theme.radius`，`tokens.rs` 管自绘元素的尺寸。**写文档或代码时不要复制这里的数值当常量**——数值会随设计调整，唯一事实来源是 `tokens.rs` |
| 字体 | 默认系统 UI 字体；代码/技术字段默认系统等宽（设置里 `code_font_family = None` 即系统默认），不捆绑 Inter；用户可在设置里配置界面字体族、界面字号缩放、代码字体族与代码字号。字号缩放统一走 `tokens.rs` 的**字号阶梯**，不要新增裸 `text_size(px(...))`，也不要新增阶梯以外的字号档位 |
| 列表行分隔线 | 对象行**不画逐行分隔线**。表头下缘、工具栏下缘、状态条上缘各一条发丝线就够了；行与行靠 hover / selection 区分。不要加回斑马纹或网格线 |
| 列表选中底色 | 用 `theme.selection`，**不要用 `list_active` / `table_active`**：gpui-component 的 `apply_config` 把 list_active/table_active 的 alpha 压到 ≤0.2（源色太淡，叠上去几乎不可见）；selection 属主题自带值，库**原样使用（不钳制 alpha）**。当前暗色 selection = rgba(76,110,245,.23)（随色板 alpha 下发），亮色 = `#E4E9FB`。`theme.rs` 的 `selection_tint_survives_library_alpha_clamp` 回归测试按「色板 alpha × 明度差」钉住这条 |
| 弹层规范（所有自建 overlay 统一） | **Esc 必关**：有输入框的经专属 context 绑定（`Renaming`→DismissRename、`AccountModal`/`SettingsModal`→DismissModal、`ObjectFilter`→DismissFilter），无输入框的（详情/预览）统一 context `Overlay` + `UnifiedDismiss`，卡片上 `on_action` 注册 handler；**遮罩点击关**：遮罩 `on_mouse_down` 调 close，busy 中由 close handler 自行拒绝（保存/创建/复制移动中不可关）；**卡片两相冒泡阻断由构造器保证**：浮层的遮罩与卡片一律经 `crates/ui/src/ui/overlay.rs` 的 `mask()` / `surface()` 构造——`surface()` 内已做 `on_mouse_down` + `on_mouse_up` 双阻断（只阻断 down 时，卡片内滚动列表的滚动手势 up 会冒到遮罩，表现为「滚动一下就关闭」，SettingsModal 曾漏此项）；不要再手写卡片样式链；**入场动画**：浮层一律经 `overlay::fade_in(id, el)` 收口（时长/曲线在 `ui/motion.rs`，180ms opacity 淡入；gpui 无 div 级 transform/blur，故无位移/模糊；退场即时），且必须在链式装配最后一步调用；**卡片宽度必须响应窗口**：写 `w_full().max_w(px(设计宽度))`，**不要**写死 `w(px(N))`（窗口窄于设计宽度时卡片会压出窗口边缘）；**锚定菜单（anchored）必须按触发点的窗口坐标定位**：`position_mode(AnchoredPositionMode::Window).position(<触发点窗口坐标>)`（右键取 `MouseDownEvent.position`），**不要**靠「锚定元素所在容器的原点」相对定位——行在滚动容器里时两者坐标系不一致，菜单会压到侧栏上并纵向偏移（机制见 docs/notes/gpui-api-notes.md「弹出层」）；更不要手算像素几何（`6. + row × 40.`）——行高随字号/内容变化，偏移随行号线性漂移；遮罩自带 `p_6` 内边距，新增遮罩不要再各写 padding；**例外**：命令面板卡片由 GPUI Kit `Command` 自行绝对定位（按窗口宽度手算 `left`），必须用**无内边距**遮罩——绝对定位子元素的包含块是遮罩的 padding box，套 `mask()` 的 `p_6` 会把卡片整体右移 24px 而偏心（见 `render_palette_overlay` 注释）；卡片宽 580px 且按视口宽度夹紧（左右各留 24px 槽），窄窗口下居中不压出边缘；**视觉统一**：卡片圆角 `tokens::radius_lg()`、标题字号 `tokens::title()` + SEMIBOLD（**含 AddAccountModal**——它曾是唯一用 `heading()` 的）、标题栏右侧关闭按钮（busy 时 disabled）、底部按钮「取消在左、主操作在右」（macOS HIG 顺序）。新弹层先按本行自查再实现 |
| 统一确认层（ConfirmSheet，2026-12） | 系统级确认一律走 `workspace/prompt.rs` 的 `prompt_sheet`（400px ConfirmSheet，替代全部 `window.prompt`）：tone 图标块 + 标题/说明 + 可选提示条 + 右下按钮；Esc / 点遮罩回调 `cancel_index`，用 oneshot 把索引交回原异步流程（不重写状态机）。`pending_prompt` 打开时 root 的 `key_context` 切到 `PromptRoot`（屏蔽 Workspace 绑定），全局快捷键 handler 自查 `pending_prompt`；`ConfirmSheet` 内用 context `Prompt` + `DismissPrompt`。设计细节见 `design.md` §4。 |

### 5.8 验证手段与工具边界

| 领域 | 决策 |
|---|---|
| UI 冒烟边界 | 无屏幕录制权限 → `kCGWindowName` 恒为 `"(no title)"`，窗口存在性用 `/tmp/winall.swift`（按 OwnerName 过滤）输出非空判断，不能 grep 窗口名。**不要**直接合成全局键鼠事件（会打到用户在用的前台应用）。用 `orca computer`（`orca-computer-use` skill）后台语义操作：实测 gpui 0.3.0 / gpui-component 1.1.0 会暴露 AX 树（Button / toggle / text field / secure field），`click --element-index` 与 `set-value` 在 `background` 可用；静态错误文字与自绘区域不入树，需配合 `get-app-state` 的 screenshot 看像素。右键菜单、拖拽、hover 与视觉稿仍人工验收；`--restore-window` 会抢前台，须先征得用户同意。测试包用 `open -g -n --env HOME=/tmp/<tmp-home> dist/Stratum.app` 隔离 DB/settings；但 login keychain 仍是用户真实钥匙串，临时 HOME 下账号保存会 `Keychain 写入失败`，涉及账号/Keychain 的自动化需用独立测试用户或先做可达的存储+钥匙串隔离，禁止拿用户真实账号数据来测。 |
| 单视图视觉验收 | **单个视图的视觉**可以脚本化：`crates/desktop/examples/view_preview.rs` 把**生产代码本身**的视图放进 `focus: false` 的离屏窗口，再按 pid 取 `CGWindowNumber` 用 `screencapture -x -o -l <号>` 抓图（离屏窗口也能抓到），全程不抢用户焦点。`OSM_PREVIEW_VIEW` = `search`（默认）/ `provider` / `edit` / `dropframe` / `rename`；`OSM_PREVIEW_DARK=1`、`OSM_PREVIEW_FOCUS=1` 对所有视图生效。色值必须**采样**而非肉眼读（gpui 渲染值与 token 不完全相等，如 `#E6F7FF`→`#E3F6FE`）。详见 `docs/notes/gpui-api-notes.md`「离屏预览 + 截图验收」 |
| GPUI API 陷阱 | 当前 **gpui 0.3.0 / gpui_platform 0.3.0 / gpui-component 1.1.0** 已验证的 API 事实与陷阱清单见 `docs/notes/gpui-api-notes.md`；写 UI 前先查，不凭记忆猜签名。1.1.0 迁移点：`cx.open_window(...)` 返回 `Task<Result<WindowHandle<_>>>`，调用方需在 `cx.spawn` 里 `.await`；`ScrollWheelEvent` 改名 `ScrollEvent`。历史 0.6.x 的改名：`Corner`→`Anchor`、`window.focus(&h)`→`(…, cx)`、代码编辑器 `InputState`→`EditorState`、`Progress::new()`→`new(id)` 且 `value` 取值域变为 0..100 |
| 可访问性 | 每个鼠标可达控件都必须键盘可达：`track_focus` + `tab_index`/`tab_group`/`tab_stop` 排 Tab 序，焦点态用可见的 `focus_visible`；补齐常规控件键（方向键、Home/End、Enter/Space、Esc）。**不得只靠颜色/悬停/动效表意**——状态色必须与图标或文字配对。命中区域宁可放大控件，不要把字形缩小。装饰性动画判 `cx.reduce_motion()` |
| 调试方法论 | 静态分析数轮无果后**不再继续猜**：在交互链路关键点（处理器入口 → 浮层打开入口 → 各守卫分支）加 `eprintln!("[模块] …")`，或临时 canvas 打印各层真实 bounds（`eprintln!("[bounds] tag: origin/size")`），一轮拿决定性证据。**假设一旦被证伪立即停手**，升级诊断层级，不要在同一假设上再做第三个补丁。临时诊断改动标 `TODO(diagnose): 修完删除`，确认修复后立即连同随之失效的死代码一起删净 |

## 6. 目录与数据

```text
~/Library/Application Support/Stratum/        SQLite / settings.json / state
~/Library/Caches/<bundle-id>/                 Thumbnail / Preview / 临时下载缓存
~/Library/Logs/<AppName>/  或 os_log           日志（Credential 必须 Redact）
/tmp/<app-name>/                              应用临时工作区，退出按策略清理
```

内存红线：大 Bucket 列表不整体驻留、大文件不进 `Vec<u8>`、上传下载全部 Streaming；Thumbnail LRU 上限（Entry 数 + 内存，如 128MB）。下载文件默认不可执行。

## 7. UX 硬标准

- Unified Titlebar（Traffic Lights + **窗口级导航**一体：侧栏开关 / 后退前进 / 当前位置），Sidebar（180/232/360px，折叠 44px Icon Rail，⌘⌥S），Content 主列表占据剩余空间；主界面不再显示额外详情列。Resize 实时 60 FPS。
  **对象区的操作不放标题栏**：上传 / 更多 / 搜索在表格**正上方**的工具栏里（`render_object_toolbar`，操作在左、搜索在右）。分工判据——作用于**窗口**的进 Titlebar，作用于**对象列表**的进内容区工具栏；标题栏属于窗口拖拽区，控件越多越容易和拖拽/双击缩放打架。
- 快捷键一律 Command 系（⌘K/⌘L/⌘F/⌘U/⌘R/⌘,/⌘[/⌘]/⌘A/⌘W/⌘Q）；UI 中只显示 `⌘ ⌥ ⌃ ⇧` 符号，不显示 "Cmd+Shift+P" 文字。
- **列表行一律「单击选择、双击打开」**（Finder 语义，判据为纯函数 `row_activation`，单测锁死）。Space 预览（再按 Space/Esc 关闭，方向键切换）；Return 打开重命名弹层；删除用 `⌘⌫` 且远端删除必须确认（应用内 ConfirmSheet `prompt_sheet`，无废纸篓）。命令面板/添加账号打开时 ⌘⌫ 不删对象。
- Selection：Click / ⌘Click / ⇧Click / ⌘A，完整 macOS 语义。
- Context Menu 顺序参考 Finder，Delete 放最底。Menu Bar：App/文件/编辑/显示/对象/传输/窗口/帮助；同一 Action 必须在 Menu / Context Menu / Toolbar / 快捷键 / Command Palette 共用。
- 外观默认跟随 System（监听变化），设置中可手动固定 Light/Dark；低饱和 Accent，自有视觉身份（图标不得拼接七牛+阿里云+腾讯云 Logo）。**系统外观变化的订阅必须由 `WorkspaceView` 持有**（`watch_window_appearance` → `appearance_subscription` 字段）：gpui 的 `Subscription` 析构即退订，绑成窗口创建闭包里的局部变量会当场失效——曾因此长期「系统切亮/暗 App 不跟」，回归测试 `watch_window_appearance_is_retained_by_the_view` 把这条钉住。详见 `docs/notes/gpui-api-notes.md`「Subscription 是 RAII」。
- Retina 全适配；Trackpad 滚动平滑（虚拟列表不得丢惯性/跳跃）。
- **可访问性（与视觉同等的要求）**：每个鼠标可达的控件都要键盘可达——`track_focus` + `tab_index`/`tab_group`/`tab_stop` 排 Tab 序、焦点态有可见的 `focus_visible`，并补齐该控件类型的常规键（方向键、Home/End、Enter/Space、Esc）；**不得只靠颜色/悬停/动效表意**，状态色必须与图标或文字配对；命中区域宁可放大控件也不要把字形缩小。装饰性动画必须尊重 `reduce_motion`（`with_animation` 已内建，`request_animation_frame` 需自判）。
- **UI 设计基调（Blob0 参照的 Finder 式文件管理器语言，2026-10 定稿；语义 token 六族沿用 [OpenChamber](https://github.com/openchamber/openchamber) theme-system，已落地 `crates/ui/src/theme.rs`）**：surface（面）/ primary（主 CTA）/ interactive+selection（可交互与选中）/ status（**唯一允许外来色相的一族**，只用于真实反馈）/ 中性（border 与 text 同属中性族）/ inverse。铁律：UI 代码只用 `cx.theme()` 语义字段，禁止硬编码 hex/hsla（`file_type_icon_color` 等模块函数下发的类型图标色是既定例外）；hover 只给可交互元素；**selection ≠ primary**（唯一例外：侧栏选中 = 实心主色 pill，见 §5.7「壳层与选中态」）；**中性面不得带外来色相**（文件类型图标色见 §5.7「色板族纪律」例外）。壳层是平铺式：侧栏/标题栏极浅灰 chrome、内容最纯、1px 分隔线；主色给提交动作与工具栏「上传」（Blob0 参照，2026-10 契约翻转）；对象列表选中是淡染色、文字保持中性前景；圆角见 `tokens.rs`，组件级由 `Theme.radius` 写入。亮/暗两套（`Stratum Light/Dark`）经 `Theme::apply_config` 写入全局，`observe_window_appearance` 跟随系统切换并同步浅/深双模应用图标。不要退回 Ant / oss-browser 的同色侧栏、2px 圆角、协议前缀地址栏。
- 收尾纪律：修复经确认后立即移除临时调试日志与随之失效的死代码；平时 `cargo check -p <crate>` 快速确认，收尾跑全量验证（§9）。

## 8. 性能指标（必须用 Instruments 测量，不许猜）

- 空闲 RSS < 60 MB（上限 80 MB）；Idle CPU ≈ 0%，禁止定时 Poll UI / 持续 redraw / 持续 network polling。
- 冷启动 < 1s：先显示窗口 → 恢复本地状态 → 异步加载云数据。**绝不**等 ListBuckets 才显示主窗口。

## 9. 构建与验证

- 主 Target：`aarch64-apple-darwin`；`cargo build --release`。
- 开发环境只保证 macOS + Apple Silicon，不为 Linux CI / Windows Developer 加 Workaround。
- **验证闸门**（提交前全量跑；仓库**尚未接入 CI**，勿假设有流水线把守）：

  ```bash
  cargo fmt --check
  cargo clippy --all-targets
  cargo test --workspace
  cargo build --release
  ```

  基线：275 passed / 2 ignored（ignored 的是需真实凭证的七牛与腾讯云 COS 联网用例；跑法见 README）、clippy 无告警。
- 打包：`./scripts/build-app.sh` → `.app` Bundle（`scripts/Info.plist.in` + `app-icon-light.png`/`app-icon-dark.png` 编译的浅/深双模 `Assets.car` 与 `AppIcon.icns`）→ ad-hoc 签名 → `dist/Stratum-v<版本>-macos-arm64.zip` + sha256。
- 正式发布流程（尚未走完）：Developer ID 签名 → Notarize → Staple → DMG；Homebrew Cask 由 `daxiong123/homebrew-tap` 分发，仓内定义在 `Casks/stratum.rb`（URL 资产名必须与脚本产物同名）。初期不做 App Store Sandbox。
- UI 交互先用 `orca computer` 后台语义烟测（见 §5.8「UI 冒烟边界」：可读 AX 树、后台 click/set-value、截图）；涉及右键/拖拽/真实 Keychain 与最终视觉仍请用户复现确认；单视图视觉走 §5.8 的离屏预览。

## 10. 未落地与明确不做

| 项 | 状态 |
|---|---|
| 系统通知（UserNotifications） | **未实现**。`crates/macos` 目前只有 keychain / clipboard / quicklook / system_events / about。规范定位：仅长时间 Transfer 完成/失败、Migration 完成时通知 |
| Developer ID 签名与公证 | 未做，发布包为 ad-hoc 签名；Bundle ID 与 Keychain service 已定稿为 `io.stratum.app` / `io.stratum.app.credentials` |
| 自动更新端到端验收 | 无证书可用（ad-hoc 签名，按 FlClash 模型）：校验不要求 Developer ID/TeamIdentifier/公证，保留大小 + SHA-256 + `codesign --verify` + Bundle ID/版本号；仍待发一次 Release 后人工验收「旧版 → 下载 → 退出替换 → 重启/传输恢复」 |
| `crates/preview` / `crates/common` | 占位 crate，尚无实现（预览能力目前落在 `crates/ui/src/workspace/preview.rs` 与 `crates/macos/src/quicklook.rs`） |
| 七牛断点续传 | **明确不做**（用户决定） |
| 腾讯云 COS 分块上传 / STS 临时凭证 | **明确不做**。COS 简单上传上限 5 GB，超过即 Fail Fast 报错；STS（`x-cos-security-token`）未接，账号只支持永久密钥 |
| 对象拖出到 Finder | 未做 |
| 命令面板卡片窄窗口偏心 | 已修（2026-12）：卡片宽 580px，按视口宽度夹紧并居中（`CARD_GUTTER` 24px），不再压出左边缘 |
| CI | 未接入，验证靠本地闸门（§9） |

## 11. 工程纪律

1. **Fail Fast**：不写吞错误的兜底逻辑，错误必须暴露。
2. **Fix the Cause**：定位根因，不打补丁糊症状。
3. **Make It Observable**：关键路径留足日志/可观测性；信息不足就明说，不假装修好。
4. **Traceability**：关键节点可追溯。
5. **Living Documentation**：技术栈或产品方向变更时同步更新本文件与 `docs/spec/`；新踩的 gpui / 服务商坑记入 `docs/notes/`。本文件里的**事实性陈述必须可核对**——写数值（字号、圆角、测试数、版本）前先看代码，宁可只写「见 `tokens.rs`」。
6. **Don't Break Mainline**：大规模重构/实验前先切分支。
7. **验证环节由用户主导**：改完 UI 给出简短分点验证要点，让用户亲自复现确认。
