# 按症状排查

[模块索引](../subsystems/README.md) · [工程标准](../code-standards.md) · [GPUI API 笔记](gpui-api-notes.md)

从症状查起，先找能区分原因的证据。下文的测试名可以直接用作模块页中 `cargo test` 的过滤条件。记录新问题时写清触发条件、根因和复验办法。协议细节和完整规则留在相应模块或 API 笔记。

## 界面与事件

**点列表空白，选区没有清掉。** 先确认末行下方真有空白。满屏列表中看似空白的部分可能是被裁切的行。换成只有几行的目录，再检查[滚动容器和行的事件处理](../subsystems/objects.md#b6-空白点击)。不要把事件移到祖先层或用行数估算命中范围。

**双击控件意外缩放窗口。** 标题栏也处理双击。只阻止 click 可能已经太晚。对照[标题栏测试](../../crates/ui/src/workspace/titlebar.rs)的 `click_stops_at_the_filter_wrapper` 和 `click_reaches_the_titlebar_when_the_mouse_down_stop_is_removed`，检查按下事件是否已传给窗口。

**长弹层内容被裁掉，滚轮没有反应。** 先比较滚动容器的实际高度和内容高度。flex 子项按内容撑开时，两者可能等高。给父层高度约束，允许滚动区用 `min_h_0` 收缩。窄窗口卡片偏心还要核对是否重复扣除边距。见[浮层布局](../subsystems/visuals.md#控件与浮层)。

**设置跟随系统，切换主题却不刷新。** 检查 `Subscription` 是否随创建窗口的局部变量析构。先验证[工作区持有订阅](../../crates/ui/src/workspace/tests.rs)的 `watch_window_appearance_is_retained_by_the_view`，再查配色。反复触发重绘无法恢复已取消的订阅。

**文件面板闪退或关闭后键盘失效。** 若有 `RefCell already borrowed`，检查是否在 GPUI 事件中同步进入原生模态循环，改用[异步系统面板](../subsystems/macos.md#系统能力)。若发生在应用内弹层，核对[确认与焦点](../../crates/ui/src/workspace/prompt.rs)的 `dismissing_a_sheet_restores_the_list_or_the_underlying_panel` 和 `late_confirmation_does_not_steal_focus_or_replace_the_first_choice`。

## 文件、传输与更新

**子目录中可见的文件搜不到。** 不存在的前缀即使请求发错位置也会返回空列表。先在同一子目录用真实存在的相对前缀和以 `/` 开头的完整键分别查找，再核对[首屏和翻页请求](../../crates/ui/src/workspace/objects.rs)的前缀是否一致。还要验证清除后返回原目录。

**搜索结果里上传，文件名多了一截。** 用 `images/2025` 搜索，核对[浏览目录和搜索前缀](../subsystems/objects.md#前缀搜索)是否分开。上传和新建目录应落在面包屑显示的目录，不能拼接搜索词。

**空白标题栏拖不动。** GPUI 的 macOS 后端将当前 AppKit 事件传给 `performWindowDragWithEvent:`。该接口要求原始按下事件。等到第一次移动再调用会传错事件，而且重绘可能重建局部按下标记。复验主栏和侧栏时，分别检查空白、路径框和传输按钮。

**GPUI 测试偶发跨线程唤醒。** 系统网络回调会通过传输引擎唤醒 UI 订阅，测试调度器要求在测试线程唤醒。测试工作区使用内存服务与隔离设置，不订阅真实网络和睡眠事件。应用启动时仍安装这两类监听。

**下载看似成功，但只有部分内容。** [完整下载测试](../../crates/storage-core/src/download.rs)的 `full_download_rejects_206_or_content_range_before_temp_creation` 覆盖了 206 和带范围头的 200。传输中断要检查 `interrupted_response_never_publishes_partial_data_or_replaces_original`，只看状态码或目录中已有同名文件无法确认本次提交。

**补传后计数变多，或取消补传后失败记录消失。** 先区分重试任务与原文件的对应关系，再对照引擎、面板和持久化。见[面板测试](../../crates/ui/src/workspace/transfers/tests.rs)的 `retry_attempts_never_inflate_counts_or_hide_a_cancelled_retry` 及[服务层测试](../../crates/app/src/services/transfers.rs)的 `restoring_retry_updates_only_the_original_history_row_after_process_restart`。

**保存后继续编辑，旧回调把新内容当成已保存。** 对照提交快照、编辑器当前值和云端基线，特别是上传期间撤销到旧原文的情形。见[文本测试](../../crates/ui/src/workspace/preview/text.rs)的 `preview_reverting_to_base_after_confirming_a_save_still_needs_preservation`。恢复旧任务不得覆盖已有会话草稿。

**更新弹层或安装提示打开了错误版本。** 分别记录当前运行版、待安装版和实际打开的标签。核对[弹层目标](../../crates/ui/src/workspace/update/dialog.rs)的 `github_destinations_distinguish_installed_and_prepared_versions` 及[缓存隔离](../../crates/app/src/release_notes.rs)的 `release_offline_never_falls_back_to_another_version`。缺失说明不能借用其他版本。

## 证据仍然不足时

沿入口、守卫、异步结果、回写顺序记录脱敏信息。布局问题采集真实 bounds，网络问题保留错误分类与 RequestId。假设被证伪后改查下一层。修复后清理临时探针，保留可复现的最小用例和必要诊断。
