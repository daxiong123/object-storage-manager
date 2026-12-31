//! 只读对应标签的 GitHub Release 正文。版本说明独立于安装包校验，
//! 读取失败不更改可安装状态，缓存和内置内容均不跨版本复用。
use crate::AppServices;
use reqwest::{Client, redirect::Policy};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const REPOSITORY: &str = "daxiong123/Stratum";
const MAX_BYTES: usize = 1024 * 1024;
static INSTALL_LOCK: Mutex<()> = Mutex::new(());

fn bundled_notes(version: &str) -> Option<&'static str> {
    match version {
        "1.0.0" => Some(include_str!("release-v1.0.0.md")),
        "1.2.0" => Some(include_str!("release-v1.2.0.md")),
        "1.1.0" => Some(include_str!("release-v1.1.0.md")),
        _ => None,
    }
}

/// 仅供本地验收的构建没有公开 Release，不能将它的正文复用到正式版。
pub fn local_candidate_notes(version: &str) -> Option<&'static str> {
    match version {
        "1.1.0-rc.1" => Some(include_str!("release-v1.1.0-rc.1.md")),
        "1.1.0-rc.2" => Some(include_str!("release-v1.1.0-rc.2.md")),
        "1.1.0-rc.3" => Some(include_str!("release-v1.1.0-rc.3.md")),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub body: String,
    /// 仅使用同版缓存或内置副本时存在，供 UI 说明无法获取在线原文的原因。
    pub offline_reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Release {
    tag_name: String,
    html_url: String,
    #[serde(default, rename = "url", skip_serializing_if = "Option::is_none")]
    api_url: Option<String>,
    body: Option<String>,
    #[serde(default)]
    draft: bool,
}

fn validate(version: &str) -> Result<(), String> {
    Version::parse(version)
        .map(|_| ())
        .map_err(|e| format!("版本号无效：{e}"))
}

pub fn url(version: &str) -> Result<String, String> {
    validate(version)?;
    Ok(format!(
        "https://github.com/{REPOSITORY}/releases/tag/v{version}"
    ))
}

fn parse(version: &str, bytes: &[u8]) -> Result<Release, String> {
    if bytes.len() > MAX_BYTES {
        return Err("更新说明响应过大".into());
    }
    let release: Release =
        serde_json::from_slice(bytes).map_err(|e| format!("更新说明格式无效：{e}"))?;
    let api_prefix = format!("https://api.github.com/repos/{REPOSITORY}/releases/");
    let invalid_api = release.api_url.as_deref().is_some_and(|api| {
        !api.strip_prefix(&api_prefix)
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
    });
    if invalid_api
        || release.tag_name != format!("v{version}")
        || release.html_url != url(version)?
        || release.draft
    {
        return Err("更新说明的版本、仓库或发布状态不匹配".into());
    }
    if release
        .body
        .as_deref()
        .is_none_or(|body| body.trim().is_empty())
    {
        return Err("GitHub 暂未提供该版本的更新说明".into());
    }
    Ok(release)
}

fn client() -> Result<Client, String> {
    Client::builder()
        .user_agent(concat!("Stratum/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(7))
        .redirect(Policy::none())
        .build()
        .map_err(|err| format!("无法初始化更新说明请求：{err}"))
}

async fn fetch(client: Client, endpoint: &str, version: &str) -> Result<Release, String> {
    let mut response = client
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("无法连接 GitHub：{}", e.without_url()))?;
    if response.status().is_redirection() || response.url().as_str() != endpoint {
        return Err("更新说明请求发生了非预期重定向".into());
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "GitHub 更新说明不可用（HTTP {}）",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|len| len > MAX_BYTES as u64)
    {
        return Err("更新说明响应过大".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("更新说明读取中断：{}", e.without_url()))?
    {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err("更新说明响应过大".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    parse(version, &bytes)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("缺少保存目录"))?;
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!(".stratum-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = File::create_new(&temp)?;
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&temp, path));
    if result.is_err()
        && let Err(err) = fs::remove_file(&temp)
    {
        eprintln!("[release-notes] 临时文件清理失败：{err}");
    }
    result
}

fn read_local(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_file() => return Err(io::Error::other("版本数据不是普通文件")),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("版本数据过大"));
    }
    Ok(Some(bytes))
}

fn cache_path(root: &Path, version: &str) -> PathBuf {
    // SemVer 的预发布及构建标识区分大小写，不能让大小写不敏感的卷合并两个版本。
    root.join(format!(
        "{}.json",
        hex::encode(Sha256::digest(version.as_bytes()))
    ))
}

fn resolve(
    root: &Path,
    version: &str,
    remote: Result<Release, String>,
) -> Result<ReleaseNotes, String> {
    let path = cache_path(root, version);
    let mut reason = match remote {
        Ok(release) => {
            let bytes =
                serde_json::to_vec(&release).map_err(|e| format!("保存更新说明失败：{e}"))?;
            if let Err(e) = atomic_write(&path, &bytes) {
                // 在线原文仍可阅读；缓存写入失败不伪装为“使用离线副本”。
                eprintln!("[release-notes] v{version} 同版离线副本保存失败：{e}");
            }
            return Ok(ReleaseNotes {
                body: release.body.expect("已验证 GitHub 正文"),
                offline_reason: None,
            });
        }
        Err(reason) => reason,
    };
    let cached = read_local(&path)
        .map_err(|e| e.to_string())
        .and_then(|data| {
            data.as_deref()
                .map(|bytes| parse(version, bytes))
                .transpose()
        });
    match cached {
        Ok(Some(release)) => {
            return Ok(ReleaseNotes {
                body: release.body.expect("已验证缓存正文"),
                offline_reason: Some(reason),
            });
        }
        Ok(None) => {}
        Err(e) => reason.push_str(&format!("；同版缓存不可用：{e}")),
    }
    if let Some(body) = bundled_notes(version) {
        return Ok(ReleaseNotes {
            body: body.to_owned(),
            offline_reason: Some(reason),
        });
    }
    Err(reason)
}

impl AppServices {
    /// GPUI 后台线程调用。固定 GitHub API host 和仓库，绝不访问清单或正文给出的地址。
    pub fn release_notes(&self, version: &str) -> Result<ReleaseNotes, String> {
        validate(version)?;
        if let Some(body) = local_candidate_notes(version) {
            return Ok(ReleaseNotes {
                body: body.to_owned(),
                offline_reason: None,
            });
        }
        let root = dirs::cache_dir()
            .ok_or("无法定位更新说明缓存目录")?
            .join("io.stratum.app/release-notes");
        let endpoint =
            format!("https://api.github.com/repos/{REPOSITORY}/releases/tags/v{version}");
        let remote = client().and_then(|client| {
            self.runtime_handle()
                .block_on(fetch(client, &endpoint, version))
        });
        resolve(&root, version, remote)
    }
}

fn marker() -> Result<PathBuf, String> {
    object_storage_persistence::default_data_dir()
        .map(|path| path.join("pending-update-version"))
        .map_err(|e| format!("无法定位安装记录目录：{e}"))
}

fn record(path: &Path, version: &str) -> Result<(), String> {
    validate(version)?;
    let _guard = INSTALL_LOCK.lock().expect("更新标记锁中毒");
    atomic_write(path, version.as_bytes()).map_err(|e| format!("更新标记写入失败：{e}"))
}

fn consume(path: &Path, version: &str) -> Result<bool, String> {
    validate(version)?;
    let _guard = INSTALL_LOCK.lock().expect("更新标记锁中毒");
    let Some(bytes) = read_local(path).map_err(|e| format!("读取更新标记失败：{e}"))?
    else {
        return Ok(false);
    };
    let expected = std::str::from_utf8(&bytes).map_err(|e| format!("更新标记无效：{e}"))?;
    validate(expected)?;
    if expected != version {
        return Ok(false);
    }
    fs::remove_file(path).map_err(|e| format!("清除更新标记失败：{e}"))?;
    Ok(true)
}

/// 已决定开始安装，启动 helper 前写入。
pub fn mark_install(version: &str) -> Result<(), String> {
    record(&marker()?, version)
}
/// 安装启动失败，只撤销本轮目标，不删掉别的版本。
pub fn cancel_install(version: &str) -> Result<(), String> {
    consume(&marker()?, version).map(|_| ())
}
/// 只有匹配的版本首次启动会消费记录；首次安装和重复启动均不提示。
pub fn take_installed(version: &str) -> Result<bool, String> {
    consume(&marker()?, version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("stratum-release-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap()
        }
    }

    fn release(version: &str, body: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "tag_name":format!("v{version}"),
            "url":format!("https://api.github.com/repos/{REPOSITORY}/releases/12345"),
            "html_url":url(version).unwrap(),
            "body":body,
        }))
        .unwrap()
    }

    #[test]
    fn local_candidate_has_exact_notes_without_a_public_release() {
        let services = AppServices::open_at(":memory:").unwrap();
        for version in ["1.1.0-rc.1", "1.1.0-rc.2", "1.1.0-rc.3"] {
            let notes = services.release_notes(version).unwrap();
            assert!(notes.body.starts_with(&format!("## Stratum v{version}\n")));
            assert!(notes.offline_reason.is_none());
        }
        for other in ["1.0.0", "1.1.0", "1.1.0-rc.4"] {
            assert!(local_candidate_notes(other).is_none());
        }
    }

    #[test]
    fn release_url_is_pinned_to_semver_and_repository() {
        assert_eq!(
            url("1.2.3-rc.1+build.8").unwrap(),
            "https://github.com/daxiong123/Stratum/releases/tag/v1.2.3-rc.1+build.8"
        );
        for invalid in [
            "",
            "1",
            "1.0",
            "v1.0.0",
            "01.0.0",
            "1.0.0/../../other",
            "1.0.0?tab=other",
            "1.0.0#title",
            "1.0.0\n",
        ] {
            assert!(url(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn release_rejects_mismatches_missing_empty_body_and_drafts() {
        let bytes = release("1.2.0", "  ## 更新\n\n- 原始段落\n");
        let valid: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            parse("1.2.0", &bytes).unwrap().body.as_deref(),
            Some("  ## 更新\n\n- 原始段落\n")
        );
        assert!(parse("1.1.0", &bytes).is_err());
        for (key, bad) in [
            ("tag_name", serde_json::json!("v1.2.1")),
            (
                "url",
                serde_json::json!("https://api.github.com/repos/other/repo/releases/1"),
            ),
            (
                "html_url",
                serde_json::json!("https://github.com/another/repo/releases/tag/v1.2.0"),
            ),
            ("body", serde_json::json!(null)),
            ("body", serde_json::json!(" \n\t")),
            ("draft", serde_json::json!(true)),
        ] {
            let mut value = valid.clone();
            value[key] = bad;
            assert!(
                parse("1.2.0", &serde_json::to_vec(&value).unwrap()).is_err(),
                "{key}"
            );
        }
        assert!(parse("1.2.0", b"{}").is_err());
        assert!(parse("1.2.0", &vec![b'x'; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn release_offline_never_falls_back_to_another_version() {
        let root = Scratch::new();
        let live = parse("1.2.0", &release("1.2.0", "v1.2.0 的原文")).unwrap();
        let notes = resolve(&root.0, "1.2.0", Ok(live)).unwrap();
        assert_eq!(notes.offline_reason, None);
        let cached = resolve(&root.0, "1.2.0", Err("断网".into())).unwrap();
        assert_eq!(cached.body, notes.body);
        assert_eq!(cached.offline_reason.as_deref(), Some("断网"));
        assert!(resolve(&root.0, "1.2.1", Err("断网".into())).is_err());
        fs::copy(cache_path(&root.0, "1.2.0"), cache_path(&root.0, "1.2.1")).unwrap();
        assert!(
            resolve(&root.0, "1.2.1", Err("断网".into()))
                .unwrap_err()
                .contains("不匹配")
        );
        let bundled = resolve(&root.0, "1.0.0", Err("断网".into())).unwrap();
        assert!(bundled.body.starts_with("## Stratum v1.0.0\n"));
        assert!(bundled.body.contains("CloudStorage.app (0.6.0)"));
        assert_eq!(bundled.offline_reason.as_deref(), Some("断网"));
    }

    #[test]
    fn stable_notes_prefer_online_then_same_version_cache_then_bundle() {
        let root = Scratch::new();
        let offline = || resolve(&root.0, "1.1.0", Err("断网".into())).unwrap();
        let bundled = offline();
        assert!(bundled.body.starts_with("## Stratum v1.1.0\n"));
        assert!(!bundled.body.contains("1.1.0-rc."));
        assert_eq!(bundled.offline_reason.as_deref(), Some("断网"));
        let live = parse("1.1.0", &release("1.1.0", "在线更新说明")).unwrap();
        let online = resolve(&root.0, "1.1.0", Ok(live)).unwrap();
        assert_eq!(online.offline_reason, None);
        assert_eq!(online.body, "在线更新说明");
        assert_eq!(offline().body, online.body);
    }

    fn request(status: &str, headers: &str, body: Vec<u8>) -> Result<Release, String> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let prefix = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n");
        let thread = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut received = [0; 4096];
            let count = socket.read(&mut received).unwrap();
            let request = String::from_utf8_lossy(&received[..count]);
            assert!(request.starts_with("GET /releases/tags/v1.2.0 HTTP/1.1"));
            socket.write_all(prefix.as_bytes()).unwrap();
            socket.write_all(&body).unwrap();
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(fetch(
            client().unwrap(),
            &format!("http://{address}/releases/tags/v1.2.0"),
            "1.2.0",
        ));
        thread.join().unwrap();
        result
    }

    #[test]
    fn release_http_denies_redirects_missing_tags_and_oversize() {
        let valid = release("1.2.0", "## 正文");
        assert_eq!(
            request("200 OK", "", valid).unwrap().body.as_deref(),
            Some("## 正文")
        );
        assert!(
            request("302 Found", "Location: /a-different-version\r\n", vec![])
                .unwrap_err()
                .contains("重定向")
        );
        assert!(
            request("404 Not Found", "", vec![])
                .unwrap_err()
                .contains("404")
        );
        assert!(
            request("200 OK", "Content-Length: 1048577\r\n", vec![])
                .unwrap_err()
                .contains("过大")
        );
    }

    #[test]
    fn release_install_prompt_is_bound_to_target_and_consumed_once() {
        let root = Scratch::new();
        let marker = root.0.join("pending-update-version");
        assert!(!consume(&marker, "1.0.0").unwrap());
        assert!(record(&marker, "invalid").is_err());
        assert!(!marker.exists());
        record(&marker, "1.2.0").unwrap();
        assert!(!consume(&marker, "1.1.0").unwrap());
        assert!(consume(&marker, "1.2.0").unwrap());
        assert!(!consume(&marker, "1.2.0").unwrap());
        record(&marker, "1.3.0").unwrap();
        record(&marker, "1.4.0").unwrap();
        assert!(!consume(&marker, "1.3.0").unwrap());
        assert!(consume(&marker, "1.4.0").unwrap());
        fs::write(&marker, "damaged").unwrap();
        assert!(consume(&marker, "1.4.0").is_err());
    }
}
