# 存储服务商与网络

[模块索引](README.md) · [账号与地域缓存](accounts.md) · [文件操作](file-operations.md)

## 接口归属

[领域模型](../../crates/domain/src/lib.rs) 定义账号、桶、对象和分页。各实现遵循 [StorageProvider](../../crates/storage-core/src/lib.rs)，异步方法返回 `impl Future + Send`，以便后台执行。通过 [BuiltProvider](../../crates/app/src/provider.rs) 枚举分发。同一账号的连续请求复用服务商实例、HTTP 连接池与有效期内的区域信息。切换或修改凭据后应重新构建，旧请求完成不得污染新身份的地域信息。对象键保留云端层级和字面含义，禁止先用本地路径规则归一化。

定位协议问题时读对应笔记及签名向量。先核对实际请求的 host、地域、路径、query 与签名头。排查日志保留状态码与 RequestId，必须移除凭据和带签名的 URL。

## 七牛 Kodo

[API 笔记](../notes/qiniu-api-notes.md) · [请求](../../crates/provider-qiniu/src/lib.rs) · [签名](../../crates/provider-qiniu/src/sign.rs)

- V2 使用实际发出的原始查询串，按规则规范化并排序 `X-Qiniu-*` 头。保留 Base64 padding。注意 `putTime` 单位为 100 ns。
- 表单上传令牌放在 multipart 中，文件流式发送。新建模式同时设置 `insertOnly`、`forceInsertOnly`，避免同名同内容被误算成新建成功。
- 区域上传域名来自公开 UC `/v4/query`，不传 Authorization。同一账号、同一桶的并发上传共用一次区域查询，按 host 级 TTL 缓存 `hosts[0].up.domains[0]`。查询者取消后由等待者接手。失败时只记录错误类别与耗时，本轮使用 `upload.qiniup.com`，下次重新查询。本地模拟服务使用注入的上传端点，不能误连生产。
- 七牛表单上传仍为单个请求。文件达到 1 MiB 时每次最多预读 256 KiB，每次交给 HTTP 层的量仍不超过 64 KiB。预读不产生进度，也不提前锁定提交。其他服务商保持原有读取大小。
- 完整读取默认回执后检查对象键和非空哈希字段，便于后续请求复用连接。回执最多 64 KiB，响应头到达后最多等待 60 秒。若已提交而回执异常，要求核对云端，禁止自动重传。
- 下载与外链签名仅使用 UC `/v2/domains` 返回的空间绑定域名，不把区域公共源站 `io.domains`（如 `iovip.qbox.me`）拼入下载列表；自定义域名排在七牛临时测试域名之前。下载默认先试 HTTPS，仅在传输/TLS 建连失败时对同一域名回退 HTTP，服务端已返回 HTTP 状态码时不降级。
- 列举结束时 marker 可以是空串。目录占位与有内容的特殊键必须区分，见[目录扫描](file-operations.md)。

## 阿里云 OSS

[API 笔记](../notes/aliyun-api-notes.md) · [请求](../../crates/provider-aliyun/src/lib.rs) · [签名](../../crates/provider-aliyun/src/sign.rs)

- 对象请求使用 `{bucket}.{location}.aliyuncs.com`，path-style 仅用于本地模拟。Bucket 和地域在组装主机名前校验。
- V1 的 `Date` 与 `x-oss-date` 发送相同 GMT 值，签名保留 Date 行并将后者纳入规范头。列举对象的资源串为 `/{bucket}/`。新增禁止覆盖头时，要把它一并纳入请求和签名。

## 腾讯云 COS

[API 笔记](../notes/tencent-cos-api-notes.md) · [请求](../../crates/provider-tencent/src/lib.rs) · [签名](../../crates/provider-tencent/src/sign.rs)

- 全局 `service.cos.myqcloud.com` 列桶也需分页。对象使用 `{bucket}.cos.{region}.myqcloud.com`，桶名带 APPID 后缀。地域按账号和桶缓存到 [AppServices](../../crates/app/src/services.rs)，新实例回填。无缓存时才查全局入口，取不到就报错，禁止猜地域。恢复任务携带地域。
- v5 中 `SignKey` 以十六进制文本参与下一步，`UriPathname` 取解码后的路径，`HttpString` 保留空行、LF 和末尾换行。签 `host`，上传加入 `content-type` 以及实际发送的禁止覆盖头，不额外签 `date` 或 `content-length`。
- 简单 PUT 支持流式上传，超出 `MAX_SIMPLE_UPLOAD_BYTES`（5 GB） 在上传前拒绝。遇到 503 `SlowDown` 按限流处理，错误保留 RequestId。支持范围见[模块索引](README.md)。

## 共同边界

- OSS 和 COS 使用 `encoding-type=url`，按协议解码 Key、Prefix 和 NextMarker。XML 实体只解一次，避免请求另一个键。分页未完缺 marker、响应截断或条目字段无效时必须报错。
- URL 库会折叠独立的 `.`、`..` 段。在构造无法按字面寻址的请求前拒绝，避免读写其他对象。
- 下载以响应体停滞判超时。上传用 `StallTracker` 和 `with_stall_timeout` 看请求体进度。停滞阈值为 60 秒，持续有进度的大文件允许更长时间。上传提交边界见[流式请求体](../../crates/storage-core/src/upload.rs)。
- 普通新建与确认覆盖必须传递正确的写入意图。OSS/COS 桶的版本控制可能使禁止覆盖头失效。文本保存还要[核对云端内容](preview.md)，不可保证外部并发写入互斥。

## 新增服务商时

从 `ProviderKind`、账户构造和分发跟到所有调用路径。检查 SQLite 的 provider 约束和旧库迁移、账号分段选择、侧栏图标、URL 构造、命令面板关键词、错误提示与脱敏。编译通过不能代替这些检查。保留既有服务商的测试向量和真实旧表迁移用例。

## 验证

```sh
cargo test -p object-storage-qiniu -p object-storage-aliyun -p object-storage-tencent
cargo test -p object-storage-core --lib
```

优先用本地模拟响应验证请求与错误。真实云测试的启用条件见 [README](../../README.md)。
