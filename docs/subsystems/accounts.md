# 账号、凭据与设置

[模块索引](README.md) · [服务商与地域](providers.md) · [传输恢复](transfers.md)

## 身份与存储

账号 UUID 是本地身份。显示名可改，桶名不跨账号唯一。`Account` 只含元数据，凭据由 [AccountService](../../crates/app/src/account_service.rs) 协调。

| 数据 | 权威位置 | 兼容规则 |
| --- | --- | --- |
| 账号、待恢复任务、历史摘要 | [SQLite](../../crates/persistence/src/accounts.rs) 的 `database.sqlite` | 元数据可存 Access Key ID，禁止存 Secret。枚举值受 CHECK 约束。 |
| Secret | [macOS Keychain](../../crates/macos/src/keychain.rs)，service 为 `io.stratum.app.credentials`，account 为 UUID | 新 service 缺少条目时才查 `com.example.cloudstorage.credentials`，命中后迁入。两边都缺失时报 `MissingSecret`，授权或读取失败须保留错误。删除时清理两边。 |
| 偏好 | [Settings](../../crates/persistence/src/settings.rs) 的 `settings.json` | 缺文件可用默认值。新增字段须兼容旧文件并提供默认值。损坏或无法读写必须明确失败，不得自动重置。 |

数据库和偏好位于 `~/Library/Application Support/Stratum/`。`resolve_data_dir` 从旧 `CloudStorage` 目录迁入缺失文件，保留已有目标，数据库迁移要考虑 WAL 等配套文件。迁移测试先建真实旧库再走 `open`，仅建新内存库不能覆盖旧约束重建。参考 `migrate_accounts_allow_tencent` 和[传输表迁移](../../crates/persistence/src/transfers.rs)。

## 写入顺序与失败

- **新增**。先写 Keychain，再写 SQLite。后者失败则删除刚写入的凭据，补偿也失败时报 `AddRollbackCompromised`。
- **修改**。校验名称和 AK。未填写新 Secret 时不碰钥匙串。修改 Secret 前保留旧值，元数据写入失败则恢复旧值，原先没有条目时移除新增条目。回滚失败保留两层错误，见 `UpdateRollbackCompromised`。
- **删除**。先删 SQLite，关联任务与摘要随账号清理。再幂等清理钥匙串。若后一步失败，报告错误，关闭弹层时从数据库刷新，不得让已删账号在 UI 复活。[工作区回调](../../crates/ui/src/workspace/accounts.rs) 同步清理选择、预览、传输和系统通知。

[AppServices](../../crates/app/src/services.rs) 在内存保留最近一个账号的服务商客户端，复用凭据与连接池。切换账号时置换，每次取用仍查 SQLite 核验账号身份。账号锁内统一管理客户端与身份失效，网络等待前释放锁。`credentials_changed` 包含服务商、AK 或 Secret 变化，会清除该账号的凭据和地域缓存。仅改显示名保留缓存和桶列表。删除无论结果都清缓存。

## 界面与草稿

[账号树](../../crates/ui/src/workspace/buckets.rs) 用系统双击间隔和 `account_click_gen` 区分单击与双击。单击选中并加载，双击只打开编辑。Enter、Space 立即选中。编辑入口还有文件菜单与命令面板。删除仅从[账号表单](../../crates/ui/src/account_modal.rs)进入，列出活动任务并确认。

账号表单附属于主窗口，点击背景保留输入。名称示例和密钥标识提示随服务商更新，不覆盖已输入的值。添加账号时若只切换过服务商且输入仍为空，取消或 Esc 直接关闭。编辑已有账号时，服务商变化也要提示确认。取消、关闭或 Esc 遇到未保存修改时，先选择继续编辑或放弃更改。确认中再按 Esc 返回表单。保存或删除期间禁止关闭。

有未上传草稿时，允许补填同一身份的 Secret，禁止直接换服务商或 AK 使草稿错绑。删除需提示草稿影响。弹层通过 `done`、`closed`、编辑或删除结果交回工作区，只有当前账号凭据变化才重载对应工作区。

## 设置如何生效

[设置窗口](../../crates/ui/src/workspace/settings.rs)独立于主窗口。⌘,、应用菜单、侧栏和命令面板共用一个入口，重复打开只前置已有窗口。工具栏分通用、外观、代码字体、传输与下载四组，本次运行内重新打开会回到上次分组。

[SettingsModal](../../crates/ui/src/settings_modal.rs) 保留所有分组的编辑值。⌘S 保存，⌘W、红色关闭按钮或 Esc 走同一离开检查。有更改时可保存并关闭、取消或放弃更改。校验或写入失败保留窗口和输入。主窗口观察者通过 `take_saved` 接收成功保存的设置，更新外观和并发度。系统通知设置、检查更新和查看日志等命令经 `take_command` 单独处理，保留正在编辑的值。

- 签名链接有效期和剪贴板清除间隔按运行时值生效。清除间隔为零时关闭清理。
- 外观可跟随系统或固定为浅色、深色。设置窗口保留原生窗口按钮，当前分组名居中。界面字号缩放以百分比输入和显示，每步 1 个百分点，范围 85%–140%。持久化仍使用倍率，旧值 1.125 对应 112.5%。代码字体和字号独立配置。
- 传输并发数为 1–8。默认下载目录须可用且经过确认。上传上限可设为 0–5119 MB，适用入口见[文件操作](file-operations.md)。
- 设置窗口打开期间，传输面板暂时隐藏首次引导。引导写入期间暂缓打开设置，避免并发写入同一配置文件。显式开启才请求系统授权，见[通知规则](transfers.md#系统通知)。

## 验证

```sh
cargo test -p object-storage-app --lib account_service
cargo test -p object-storage-persistence --lib
cargo test -p object-storage-ui --lib modal::tests
cargo test -p object-storage-ui --lib workspace::settings
```

核对旧库重开后仍能读到原账号、回滚失败能看到原因、仅改显示名保留选择、取消设置不落盘。真实 Keychain 的隔离要求见[工程标准](../code-standards.md)。

## 分享与目录偏好

[分享偏好](../../crates/persistence/src/sharing.rs)只保存账号、空间和已选访问方式及主机。首次使用时创建 SQLite 表。账号改名保留选择，删除或更换身份时清除，已绑定域名再次使用前仍需核验。签名地址、剪贴板原文和刷新回执不进此表。[目录收藏](../../crates/persistence/src/favorites.rs)单独按账号、桶与原始前缀存储，身份变化时停用旧位置。

菜单栏开关、上传总限速和下载总限速随本机设置保存。旧配置缺少字段时，菜单栏默认关闭，两方向均不限速。设置保存成功后才更新状态项和限速额度，细节见[传输与生命周期](transfers.md)。
