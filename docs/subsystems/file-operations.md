# 文件操作

[模块索引](README.md) · [对象浏览](objects.md) · [传输与生命周期](transfers.md)

## 上传与拖放

[上传入口](../../crates/ui/src/workspace/upload.rs)把 ⌘U 选文件、选文件夹和 Finder 拖入交给同一条准备流程。一批可包含文件和目录。提交前固定账号、Bucket、地域和目标目录，避免后台准备期间切换位置导致误传。

1. `scan_upload_paths` 在后台扫描。`walk_folder` 采集源文件元数据和大小，保留根目录名及相对路径，以 `/` 拼接对象键。忽略 `.DS_Store`、`.localized`、`._*`、符号链接和空目录。不可读、非 UTF-8 等错误需呈现。
2. `enqueue_upload_candidates` 按 `upload_exceeds_cap` 分流。设置为 0 不限，等于上限允许，超限逐项跳过，最多点名 3 个。上限同样用于[保存文本](preview.md)，不拦云端复制、移动或重命名。服务商硬上限另计，见[服务商限制](providers.md)。
3. `list_existing_upload_children` 按目标目录分页列直接子对象，使用 `delimiter="/"`。单文件或同一主干的文件只查目录加主干的前缀，覆盖原名和所有编号候选。不同主干仍合并按目录列举，分页标记循环立即中止。共用 `resolve_conflict_in_dir` 给重名文件追加 ` (1)`、` (2)`，保留扩展名并预留批内已分配的名字。列举报错不能当作没有重名。
4. [传输服务](../../crates/app/src/services/transfers.rs)在新任务和重试时核对来源，用 `open_upload_source` 打开并绑定同一只读句柄。[上传流](../../crates/storage-core/src/upload.rs)释放末块前复查文件身份、长度、修改时间和内容版本，申请最终提交。支持的卷上，绑定句柄后可区分内容改写与仅权限、扩展属性变化。没有内容版本时严格核对状态时间，已绑定版本不可降级。可写共享映射使版本不可信时提示关闭写入程序。源文件异常必须保留具体原因，避免误判成网络错误而重复上传。

拖放通过 `ExternalPaths` 进入对象区。保留 `hover` 监听与透明预留边框，保证系统拖入首帧之后会刷新，布局不跳。悬停仅显示灰色虚线，拖动预览交给系统。

## 选择下载位置

[下载入口](../../crates/ui/src/workspace/download.rs)与[确认流程](../../crates/ui/src/workspace/download/sheets.rs)处理文件、普通多选及目录。有效默认下载路径先让用户确认，仍可另存为、另选目录或取消。一次选择不改默认设置。

- [名称预估](../../crates/ui/src/workspace/download/planning.rs)依据目标卷的大小写规则、Unicode 名称、现有项和批内预留名称编号。普通多选中有风险的项单独跳过，全部不可用则报错。确认前展示跳过情况。
- [落盘](../../crates/storage-core/src/download.rs)在目标侧写临时文件，下载内容默认不可执行。完整下载拒绝 HTTP 206 或含 `Content-Range` 的响应。逐级校验目录身份，防止跟随被调换的符号链接。
- 默认用 `RENAME_EXCL` 排他提交，出现并发重名继续编号。只有用户明确许可替换时才使用 `RENAME_SWAP` 并校验原件身份。禁止把替换授权持久化。Finder 定位使用实际提交路径并核对身份，原件移动或被替换后只能定位可验证的目录。

## 文件夹扫描

工具栏和右键调用同一个 `DirectoryScan`。用以 `/` 结尾的完整前缀、`delimiter: None` 逐页列举。扫描结束并确认前不得启动部分下载。单次最多 10,000 个文件、30,000 个路径节点、10,000 页，路径最多 128 段、相对路径 1,024 字节，单段最多 255 个 UTF-16 码元。

- 相同对象键去重。只忽略尾斜杠且大小为零的占位符。尾斜杠对象有内容、前缀越界、返回折叠子目录或分页标记重复都要报错。
- 拒绝空段、`.`、`..`、控制字符、反斜杠、冒号、路径过长、文件与目录同名或映射到相同本地路径的不同名称。目录树含任何此类风险就停止整次扫描。

## 远端操作

- [新建目录](../../crates/ui/src/workspace/folder.rs)按面包屑所示目录生成带尾斜杠的对象键。当前搜索结果和已加载页只能用于初步校验。提交时按完整目录前缀查询，发现同名占位或已有子项就停止。通过后再以 `create_only` 上传空占位对象，拒绝覆盖并发创建的同名键。失败留在表单内提示，成功退出搜索并刷新原目录。新建目录、复制和移动使用主窗口附属表单，点击背景不关闭。
- [行内重命名](../../crates/ui/src/workspace/rename.rs)只接受单文件。Return 或菜单在名称列编辑，默认选中文件名主体，扩展名可改。Return 提交，原名未改时直接退出。Esc 取消并回焦；窗口内失焦取消且保留新焦点，切到外部应用导致窗口失焦时保留编辑与输入。
- 仅替换原目录下的最后一段。空名、斜杠、`.`、`..` 和已发现的同名项不可提交。源或目标有草稿或待完成的文本保存时先处理保存。提交中禁止重复操作，失败显示原因。成功后核对账号、桶、前缀和请求代号，在原列表同步对象键、选区与锚点。
- [复制与移动](../../crates/ui/src/workspace/copy_move.rs)在同一 Bucket 内执行。不论目标来自浏览还是手动输入，提交时按文件名主干分页核对目标目录，不能只依赖弹层已经加载的页。`skip_self_move_targets` 跳过移到自身，复制到自身保留副本，`resolve_copy_move_name_conflicts` 处理同名与批内占名。
- [AppServices](../../crates/app/src/services.rs) 的 `write_new_key` 先下载到临时文件，再以 `create_only` 上传，防止预检之后出现的同名项被覆盖。[服务商限制](providers.md)仍适用。移动和改名仅在目标创建成功、临时文件清理完成后删除源。整个过程不具备原子性，失败需说明已完成步骤与残留状态。
- [删除](../../crates/ui/src/workspace/delete.rs)由 ⌘⌫ 和菜单共用。无废纸篓，确认前固定操作目标，多选列出数量和最多 3 个名称。逐项执行并披露失败，禁止因选区改变误删其他项。

## 验证

```sh
cargo test -p object-storage-ui --lib upload
cargo test -p object-storage-ui --lib workspace::download
cargo test -p object-storage-ui --lib copy_move
cargo test -p object-storage-ui --lib rename
cargo test -p object-storage-app --lib rename
cargo test -p object-storage-app --lib create_folder
cargo test -p object-storage-core --lib
```

重点核对临界大小、重复页、手动输入同名目标、目录树冲突和确认后目标被替换的情况。
