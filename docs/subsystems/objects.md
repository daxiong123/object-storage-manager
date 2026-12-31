# 对象浏览

[模块索引](README.md) · [工作区与事件](workspace.md) · [文件操作](file-operations.md)

## 列举和导航

- [空间选择](../../crates/ui/src/workspace/buckets.rs)确定账号和 Bucket。[对象请求](../../crates/ui/src/workspace/objects.rs)带上地域、前缀、每页上限和 marker。`reload_objects` 清空旧行、选区和翻页位置，收起祖先菜单。`load_more` 追加到现有列表，失败仍保留已加载内容。回调先比对 `object_gen`，避免旧页覆盖新位置。
- 浏览时目录由 `CommonPrefix` 表示。写入列表前统一通过 `is_directory_object` 过滤以 `/` 结尾的对象，否则同一目录可能显示两次，预览或签名链接也可能指向占位对象。递归下载需要独立检查内容和路径，见[文件夹扫描](file-operations.md#文件夹扫描)。
- `open_prefix` 下钻前压入导航历史。⌘[、⌘] 在桶内后退、前进，跳到新位置会清空前进栈。⌘L、面包屑和祖先菜单见[标题栏](../../crates/ui/src/workspace/titlebar.rs)。

## 上传后的列表同步

- [上传同步](../../crates/ui/src/workspace/objects/upload_sync.rs)只处理当前账号身份、空间和已提交前缀内的成功事件。事件使用冲突处理后的最终对象键。下级目录按首个成功子项补齐一层。单个文件立即查询，批量从首个成功项开始，每秒最多发起一轮，最后一轮处理剩余项。没有新事件时不轮询。
- [后台列举](../../crates/app/src/services/upload_listing.rs)使用独立游标，按完整键或一组目标的共同前缀查询，按精确键合并元数据。结果部分缺失时先合并已确认行，状态条重试只查询失败项。首页未成功时保留待同步项，等待首页重试成功。跨目录、账号或搜索的旧响应不得写回。
- 合并保留已加载页和后续 marker。文件和目录分别去重，保留旧行相对顺序，以对象键恢复选择锚点和首个可见行的偏移。仅可视区的单个新文件显示短暂浅底。选中、批量、预览和减少动态效果时不闪烁。见[界面回归用例](../../crates/ui/src/workspace/objects/upload_sync/tests.rs)。

## 前缀搜索

⌘F 聚焦常驻的[搜索框](../../crates/ui/src/ui/mod.rs)。放大镜是输入框内的图标。回车或点击放大镜提交后，结果区显示已生效的完整键前缀与「清除搜索」。编辑非空文本保留上一次结果，不发新请求。删空、清除按钮、提交空值与 Esc 都退出搜索并重新列举原目录。Esc 优先退出路径框。没有提交过搜索时，清空输入不发请求。

提交时先区分搜索起点，再用 `normalize_prefix_query` 去除首尾空白和前导斜杠，不自动补尾部 `/`。`commit_prefix_search` 用服务端前缀重新列举。只筛选已加载页会漏掉后续结果。普通输入相对当前目录，以 `/` 开头则相对空间根目录。例如在 `docs/` 下提交 `images/2025` 可找到 `docs/images/2025.jpg`，提交 `/images/2025` 可找到 `images/2025.jpg`。清空或只提交斜杠会结束搜索。已提交的 `search_prefix` 只参与列表请求、翻页和改名后的结果匹配。面包屑、上传、新建目录与复制移动默认目标仍用 `current_prefix` 指向的 `docs/`。没有匹配结果时显示搜索空态。目录跳转和切换空间会重置查询。

## 选择和操作目标

[选择逻辑](../../crates/ui/src/workspace/selection.rs)维护 `selected_object_keys`、当前键和范围锚点。集合使用 `IndexSet`。改动后同步当前项、锚点和滚动位置。

- 普通点击或方向键只选目标文件。⌘点击和复选框切换单项，⇧按显示顺序选范围，⌘⇧追加范围。表头和 ⌘A 只选已加载的文件。仅有文件夹时全选不可用。鼠标与键盘分别通过 `apply_object_selection` 和 `apply_object_keyboard_nav` 处理。
- 单击或勾选文件夹由 `select_download_directory` 清空文件集合，状态条单独显示「已选 1 个文件夹」。再次勾选或 ⌘点击该文件夹取消选择。目录只作为下载目标，不能混入批量删除、重命名或移动。`row_activation` 区分单击与双击。双击目录下钻，双击文件定位到该文件并预览，重命名中不触发。
- [右键菜单](../../crates/ui/src/workspace/menus.rs)对已选文件保留多选，对未选文件只选点击项。多选只列下载、复制到、移动到和删除，目录只列「下载文件夹…」。再次右键同一行收起。菜单过滤后保留原命令索引，鼠标和键盘执行时复核目标。主菜单保留固定项，不可用时置灰。

## 排序与虚拟列表

[排序](../../crates/ui/src/workspace/sort.rs)返回显示下标，目录始终在前。`Natural` 在各组内保留云端原序。名称、大小和时间在组内排序。范围选择按排序后的文件顺序计算，滚动定位用包含目录的 `display_slot_of_key`。

[对象列表](../../crates/ui/src/workspace/object_list.rs)用 `uniform_list` 渲染可见行。显示顺序在列表外计算，避免每行或每次回调重复排序。第 0 行决定其他行的高度，统一使用 `tokens::row_height` 和行高约束。表头和数据行共享勾选、名称、大小、修改时间四列，名称吸收余宽，大小和时间定宽右对齐。行内不加动作列。

## B6 空白点击

清除选择的 `on_mouse_down` 挂在 `uniform_list` 自身。行、复选框和菜单要阻止按下事件继续冒泡。这样只有真正点中空白才会清空选择，无需推算行坐标。滚动容器的命中区域会挡住祖先层，改挂祖先的 capture 或 bubble 都不可靠。

## 验证

```sh
cargo test -p object-storage-ui --lib selection
cargo test -p object-storage-ui --lib prefix_search
cargo test -p object-storage-ui --lib right_click
cargo test -p object-storage-ui --lib object_context
cargo test -p object-storage-ui --lib sort_entries
cargo test -p object-storage-ui --lib directory_of_prefix
```

复验 B6 要选行数少于一屏的目录。选中文件，点末行下方空白，确认选区消失。再点行和复选框，确认选择保留。长列表滚到中间后检查右键菜单位置、排序后 ⇧ 范围和键盘滚动。见[排障记录](../notes/lessons.md)。

## 收藏、定位与高级搜索

收藏存于本机 SQLite，保留账号、服务商、空间、地域与原始前缀。账号改名不改变收藏，凭据变更后旧收藏暂停使用，可在重新访问原位置后确认。删除账号同时删除其收藏。侧栏和命令面板共用打开动作，在授权允许时直接读取收藏前缀，不调用列桶接口。

[远端定位](../../crates/ui/src/workspace/remote_navigation.rs)先核对目标目录首页及所需的完整对象键。两者都可用后，当前窗口才更新账号、空间、路径、选择和滚动。定位失败提供重试与打开所在目录。新导航、账号身份变化或打开新的编辑确认层会使在途结果失效。

[高级搜索](../../crates/ui/src/workspace/advanced_search.rs)通过独立游标分页列举，先用服务商前缀缩小范围，再匹配文件名、扩展名、大小和修改时间。每轮至多检查 5,000 个文件或请求 50 页，页内中断保留未处理行。扫描期间可对已显示的结果执行操作。列表暂时为空时提示当前进度或下一步操作，仅当搜索查完且所有对象都能判断时才提示没有匹配文件。缺少筛选所需修改时间的对象单列为无法判断。

相关写入使旧搜索页和游标失效。复制或移动结果未知时，移除未确认路径的命中和选择，保留其他结果，提示重新搜索。上传和文本保存成功后按原账号、空间、地域和对象键回查元数据，再用原条件判断。不同对象独立回查，同一对象只采用最新回执。若正在预览的对象不再匹配，等用户离开该预览后再移除，保护后续编辑。

[对象详情](../../crates/ui/src/workspace/details.rs)从选中的普通对象打开，先显示列表快照，再单独读取存储端属性。版本冲突最多自动复核一次。云端明确返回对象不存在时，详情保留对象键，停用分享与刷新动作。
