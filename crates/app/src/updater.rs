//! 自动更新：GitHub Releases（`latest.json`）→ 后台下载 → 校验 → 用户确认 → 外部 helper 替换 `.app`。
//!
//! 每个阶段完成后才能进入下一步。
//! - Check：读取 `releases/latest/download/latest.json`，与当前版本做 semver 比较；
//! - Download：流式写入缓存（不把大 zip 读进内存），同时计算 SHA-256；
//! - Verify：大小 / SHA-256 / `codesign --verify` / Bundle ID 与版本号；
//!   ad-hoc 签名、未公证的构建同样放行（对齐 FlClash：信任来源是 GitHub Release
//!   HTTPS 通道 + 清单 SHA-256，`codesign --verify` 只保证更新包签名结构完整）；
//! - Install：退出后由独立 helper 原子替换 `.app` 并重新打开，不在运行中覆盖 bundle。
//!
//! 红线：任何一步校验失败都不得安装；禁止直接运行未校验的二进制。

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Client;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

/// 更新清单入口：GitHub Releases 的 latest 资产，避开 API 限流。
pub const UPDATE_FEED_URL: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/latest/download/latest.json"
);

const FEED_SUFFIX: &str = "/releases/latest/download/latest.json";
const CACHE_DIR_NAME: &str = "io.stratum.app";
const APP_BUNDLE_NAME: &str = "Stratum.app";
const CODESIGN: &str = "/usr/bin/codesign";
const DITTO: &str = "/usr/bin/ditto";
const PLUTIL: &str = "/usr/bin/plutil";

/// `latest.json`：由 `scripts/build-app.sh` 随 zip 一起生成并上传到 GitHub Release。
///
/// `file` 只是资产名，下载 URL 由 feed 仓库 + `v{version}` 拼出；不接受路径分隔符或任意 URL，
/// 避免清单把下载引到别的地址。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub minimum_system_version: Option<String>,
}

impl UpdateManifest {
    fn validate(&self) -> Result<Version, UpdateError> {
        let version = Version::parse(&self.version)
            .map_err(|e| UpdateError::Manifest(format!("版本号无效：{e}")))?;
        validate_asset_file(&self.file)?;
        if self.sha256.len() != 64 || !self.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(UpdateError::Manifest("sha256 必须是 64 位十六进制".into()));
        }
        if self.size == 0 {
            return Err(UpdateError::Manifest("更新包大小不能为 0".into()));
        }
        if let Some(minimum) = &self.minimum_system_version {
            parse_os_version(minimum)?;
        }
        Ok(version)
    }
}

/// `Check` 的结果。UI 按这个决定是否进入下载/安装流程。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: String, latest: String },
    Available(UpdateManifest),
    Incompatible { required: String, current: String },
}

/// 已下载、解压并通过校验的更新，等待用户确认后安装。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUpdate {
    pub version: String,
    pub app_path: PathBuf,
    pub target_bundle: PathBuf,
    pub cleanup_dir: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("仅 .app 包支持自动更新（当前为开发运行）")]
    NotBundled,
    #[error("检查更新失败：{0}")]
    Http(String),
    #[error("更新清单格式错误：{0}")]
    Manifest(String),
    #[error("版本号解析失败：{0}")]
    Version(String),
    #[error("更新需要 macOS {required}，当前系统为 {current}")]
    IncompatibleOs { required: String, current: String },
    #[error("读取系统版本失败：{0}")]
    OsVersion(String),
    #[error("下载更新失败：{0}")]
    Download(String),
    #[error("更新包校验失败：{0}")]
    Checksum(String),
    #[error("解压更新包失败：{0}")]
    Extract(String),
    #[error("更新包签名校验失败：{0}")]
    Signature(String),
    #[error("更新包与当前应用不匹配：{0}")]
    BundleMismatch(String),
    #[error("无法安装更新：{0}")]
    Install(String),
    #[error("读写更新文件失败：{0}")]
    Io(String),
}

/// 当前可执行文件所在的 `.app` bundle（开发期直接运行 target 二进制时为 None）。
pub fn current_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    app_bundle_from_exe(&exe)
}

/// 当前构建不能自动更新的原因；`None` 表示可用。
///
/// 只有开发运行（未打包成 `.app`）不可用；ad-hoc 签名与未公证的 `.app` 同样可以
/// 自动更新（对齐 FlClash：不要求 Developer ID，靠 HTTPS + SHA-256 + `codesign --verify`）。
pub fn update_unavailable_reason() -> Option<String> {
    current_app_bundle()
        .is_none()
        .then(|| "仅 .app 包支持自动更新（当前为开发运行）".into())
}

/// 从可执行文件路径推导 `.app`：`Foo.app/Contents/MacOS/Foo` → `Foo.app`。
pub(crate) fn app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    if macos.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents = macos.parent()?;
    if contents.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app = contents.parent()?;
    if app.extension().and_then(|ext| ext.to_str()) == Some("app") {
        Some(app.to_path_buf())
    } else {
        None
    }
}

/// 检查最新版本。无更新时返回 `UpToDate`；不触碰磁盘、不下载资产。
pub async fn check_for_update(
    client: &Client,
    feed_url: &str,
    current_version: &str,
) -> Result<UpdateCheck, UpdateError> {
    let feed = normalize_feed_url(feed_url)?;
    let response = client
        .get(&feed)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| UpdateError::Http(e.to_string()))?;
    if !response.status().is_success() {
        return Err(UpdateError::Http(format!(
            "GitHub 返回 HTTP {}",
            response.status()
        )));
    }
    let manifest: UpdateManifest = response
        .json()
        .await
        .map_err(|e| UpdateError::Manifest(format!("解析 latest.json 失败：{e}")))?;
    let latest = manifest.validate()?;
    let current =
        Version::parse(current_version).map_err(|e| UpdateError::Version(e.to_string()))?;
    if latest <= current {
        return Ok(UpdateCheck::UpToDate {
            current: current_version.to_string(),
            latest: manifest.version,
        });
    }
    if let Some(minimum) = &manifest.minimum_system_version {
        let host = macos_version()?;
        if !meets_minimum_macos(&host, minimum)? {
            return Ok(UpdateCheck::Incompatible {
                required: minimum.clone(),
                current: host,
            });
        }
    }
    Ok(UpdateCheck::Available(manifest))
}

/// 下载并准备更新：流式下载 → 校验 → 解压 → 校验 `.app`。失败会清理本次缓存目录。
pub async fn download_and_prepare(
    client: &Client,
    feed_url: &str,
    manifest: &UpdateManifest,
    current_version: &str,
) -> Result<PreparedUpdate, UpdateError> {
    let target_bundle = current_app_bundle().ok_or(UpdateError::NotBundled)?;
    let latest = manifest.validate()?;
    let current =
        Version::parse(current_version).map_err(|e| UpdateError::Version(e.to_string()))?;
    if latest <= current {
        return Err(UpdateError::Manifest("更新版本不高于当前版本".into()));
    }
    if let Some(minimum) = &manifest.minimum_system_version {
        let host = macos_version()?;
        if !meets_minimum_macos(&host, minimum)? {
            return Err(UpdateError::IncompatibleOs {
                required: minimum.clone(),
                current: host,
            });
        }
    }
    let asset_url = release_asset_url(feed_url, &manifest.version, &manifest.file)?;
    let updates_root = updates_root()?;
    if updates_root.exists() {
        fs::remove_dir_all(&updates_root).map_err(io_error)?;
    }
    let version_dir = updates_root.join(&manifest.version);
    fs::create_dir_all(&version_dir).map_err(io_error)?;
    let part_path = version_dir.join(format!("{}.part", manifest.file));
    let archive_path = version_dir.join(&manifest.file);

    let response = client
        .get(&asset_url)
        .header("Accept", "application/octet-stream")
        .timeout(Duration::from_secs(600))
        .send()
        .await
        .map_err(|e| UpdateError::Download(e.to_string()))?;
    if !response.status().is_success() {
        let _ = fs::remove_dir_all(&version_dir);
        return Err(UpdateError::Download(format!(
            "下载返回 HTTP {}",
            response.status()
        )));
    }

    let download_result = stream_to_file(response, &part_path).await;
    let (actual_sha256, actual_size) = match download_result {
        Ok(result) => result,
        Err(error) => {
            let _ = fs::remove_dir_all(&version_dir);
            return Err(error);
        }
    };
    if let Err(error) =
        verify_checksum(&manifest.sha256, manifest.size, &actual_sha256, actual_size)
    {
        let _ = fs::remove_dir_all(&version_dir);
        return Err(error);
    }
    tokio::fs::rename(&part_path, &archive_path)
        .await
        .map_err(|e| UpdateError::Io(format!("保存更新包失败：{e}")))?;

    let stage = version_dir.join("stage");
    fs::create_dir_all(&stage).map_err(io_error)?;
    let status = Command::new(DITTO)
        .args(["-x", "-k"])
        .arg(&archive_path)
        .arg(&stage)
        .status()
        .map_err(|e| UpdateError::Extract(format!("启动 ditto 失败：{e}")))?;
    if !status.success() {
        let _ = fs::remove_dir_all(&version_dir);
        return Err(UpdateError::Extract(format!(
            "ditto 解压失败（退出码 {:?}）",
            status.code()
        )));
    }
    let new_app = stage.join(APP_BUNDLE_NAME);
    if !new_app.is_dir() {
        let _ = fs::remove_dir_all(&version_dir);
        return Err(UpdateError::Extract(format!(
            "更新包内缺少 {APP_BUNDLE_NAME}"
        )));
    }
    if let Err(error) = verify_app_bundle(&new_app, &target_bundle, &manifest.version) {
        let _ = fs::remove_dir_all(&version_dir);
        return Err(error);
    }
    let _ = fs::remove_file(&archive_path);
    Ok(PreparedUpdate {
        version: manifest.version.clone(),
        app_path: new_app,
        target_bundle,
        cleanup_dir: version_dir,
    })
}

/// 启动外部 helper：等待当前进程退出 → 备份旧 `.app` → 复制新 `.app` → 重新打开。
///
/// 不覆盖正在运行的 bundle；helper 通过 `/bin/sh` 的位置参数接收路径，不拼接命令字符串。
pub fn install_prepared_update(prepared: &PreparedUpdate) -> Result<(), UpdateError> {
    verify_app_bundle(
        &prepared.app_path,
        &prepared.target_bundle,
        &prepared.version,
    )?;
    ensure_install_target_ready(&prepared.target_bundle)?;
    let log_path = updater_log_path()?;
    let pid = std::process::id().to_string();
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(HELPER_SCRIPT)
        .arg("stratum-updater")
        .arg(pid)
        .arg(&prepared.app_path)
        .arg(&prepared.target_bundle)
        .arg(&prepared.cleanup_dir)
        .arg(&log_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
        .spawn()
        .map_err(|e| UpdateError::Install(format!("启动更新助手失败：{e}")))?;
    Ok(())
}

async fn stream_to_file(
    response: reqwest::Response,
    path: &Path,
) -> Result<(String, u64), UpdateError> {
    let mut file = tokio::fs::File::create(path)
        .await
        .map_err(|e| UpdateError::Io(format!("创建更新临时文件失败：{e}")))?;
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| UpdateError::Download(e.to_string()))?;
        hasher.update(&chunk);
        total += chunk.len() as u64;
        file.write_all(&chunk)
            .await
            .map_err(|e| UpdateError::Io(format!("写入更新临时文件失败：{e}")))?;
    }
    file.flush()
        .await
        .map_err(|e| UpdateError::Io(format!("刷新更新临时文件失败：{e}")))?;
    Ok((hex::encode(hasher.finalize()), total))
}

fn verify_checksum(
    expected_sha256: &str,
    expected_size: u64,
    actual_sha256: &str,
    actual_size: u64,
) -> Result<(), UpdateError> {
    if actual_size != expected_size {
        return Err(UpdateError::Checksum(format!(
            "大小不符：期望 {expected_size} 字节，实际 {actual_size} 字节"
        )));
    }
    if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
        return Err(UpdateError::Checksum(format!(
            "SHA-256 不符：期望 {expected_sha256}，实际 {actual_sha256}"
        )));
    }
    Ok(())
}

fn normalize_feed_url(feed_url: &str) -> Result<String, UpdateError> {
    let feed = feed_url.trim_end_matches('/');
    if !feed.starts_with("https://") {
        return Err(UpdateError::Manifest("更新地址必须使用 HTTPS".into()));
    }
    if !feed.ends_with(FEED_SUFFIX) {
        return Err(UpdateError::Manifest(format!(
            "更新地址必须指向 {FEED_SUFFIX}"
        )));
    }
    Ok(feed.to_string())
}

fn release_asset_url(feed_url: &str, version: &str, file: &str) -> Result<String, UpdateError> {
    let feed = normalize_feed_url(feed_url)?;
    let base = feed
        .strip_suffix(FEED_SUFFIX)
        .ok_or_else(|| UpdateError::Manifest("无法从更新地址推导仓库地址".into()))?;
    validate_asset_file(file)?;
    let version = Version::parse(version).map_err(|e| UpdateError::Version(e.to_string()))?;
    Ok(format!("{base}/releases/download/v{version}/{file}"))
}

fn validate_asset_file(file: &str) -> Result<(), UpdateError> {
    if file.is_empty()
        || file == "."
        || file == ".."
        || file.contains('/')
        || file.contains('\\')
        || file.chars().any(|c| c.is_control())
        || !file.starts_with("Stratum-")
        || !file.ends_with(".zip")
    {
        return Err(UpdateError::Manifest(format!("更新资产名不合法：{file:?}")));
    }
    Ok(())
}

fn updates_root() -> Result<PathBuf, UpdateError> {
    let cache = dirs::cache_dir().ok_or_else(|| UpdateError::Install("无法定位缓存目录".into()))?;
    Ok(cache.join(CACHE_DIR_NAME).join("updates"))
}

fn updater_log_path() -> Result<PathBuf, UpdateError> {
    let home = dirs::home_dir().ok_or_else(|| UpdateError::Install("无法定位用户主目录".into()))?;
    let dir = home.join("Library/Logs/Stratum");
    fs::create_dir_all(&dir).map_err(io_error)?;
    Ok(dir.join("updater.log"))
}

#[derive(Deserialize)]
struct BundleInfo {
    #[serde(rename = "CFBundleIdentifier")]
    identifier: String,
    #[serde(rename = "CFBundleShortVersionString")]
    short: String,
    #[serde(rename = "CFBundleVersion")]
    build: Option<String>,
    #[serde(rename = "StratumVersion")]
    version: Option<String>,
}

impl BundleInfo {
    fn matches_version(&self, expected: &str) -> bool {
        // 旧版没有完整版本字段，只能按同号的稳定版识别。
        let Some(full) = self.version.as_deref() else {
            return !expected.contains('-')
                && self.short == expected
                && self.build.as_deref().is_none_or(|build| build == expected);
        };
        if full != expected {
            return false;
        }
        // 候选版和正式版在 macOS 中共用短版本，必须同时核对构建号。
        match expected.split_once("-rc.") {
            Some((short, number)) => {
                self.short == short
                    && number.parse::<u8>().is_ok_and(|n| n > 0)
                    && self.build.as_deref() == Some(&format!("{short}fc{number}"))
            }
            None => self.short == expected && self.build.as_deref() == Some(expected),
        }
    }
}

fn verify_app_bundle(
    new_app: &Path,
    current_app: &Path,
    expected_version: &str,
) -> Result<(), UpdateError> {
    let current = bundle_info(current_app)?;
    let new = bundle_info(new_app)?;
    if new.identifier != current.identifier {
        return Err(UpdateError::BundleMismatch(format!(
            "Bundle ID 不一致：更新包 {}，当前应用 {}",
            new.identifier, current.identifier
        )));
    }
    if !new.matches_version(expected_version) {
        return Err(UpdateError::BundleMismatch(format!(
            "应用版本不一致：更新包 {}（短版本 {}，构建号 {}），清单 {expected_version}",
            new.version.as_deref().unwrap_or("旧版"),
            new.short,
            new.build.as_deref().unwrap_or("无")
        )));
    }
    let output = Command::new(CODESIGN)
        .args(["--verify", "--deep", "--strict", "--verbose=2"])
        .arg(new_app)
        .output()
        .map_err(|e| UpdateError::Signature(format!("启动 codesign 失败：{e}")))?;
    if !output.status.success() {
        return Err(UpdateError::Signature(format!(
            "codesign 校验失败：{}",
            trim_output(&output)
        )));
    }
    Ok(())
}

fn bundle_info(app: &Path) -> Result<BundleInfo, UpdateError> {
    let plist = app.join("Contents/Info.plist");
    let output = Command::new(PLUTIL)
        .args(["-convert", "json", "-o", "-"])
        .arg(&plist)
        .output()
        .map_err(|e| UpdateError::BundleMismatch(format!("读取应用信息失败：{e}")))?;
    if !output.status.success() {
        return Err(UpdateError::BundleMismatch(format!(
            "读取应用信息失败：{}",
            trim_output(&output)
        )));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|e| UpdateError::BundleMismatch(format!("应用信息格式无效：{e}")))
}

fn ensure_install_target_ready(target: &Path) -> Result<(), UpdateError> {
    if target.to_string_lossy().contains("/AppTranslocation/") {
        return Err(UpdateError::Install(
            "应用正从 App Translocation 运行；请先把它移到「应用程序」再更新".into(),
        ));
    }
    let metadata = fs::symlink_metadata(target)
        .map_err(|e| UpdateError::Install(format!("找不到当前应用 {}：{e}", target.display())))?;
    if metadata.file_type().is_symlink() {
        return Err(UpdateError::Install(
            "当前应用是符号链接，不能原地替换".into(),
        ));
    }
    let parent = target
        .parent()
        .ok_or_else(|| UpdateError::Install("应用路径没有父目录".into()))?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let probe = parent.join(format!(
        ".stratum-update-probe-{}-{nanos}",
        std::process::id()
    ));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
        .map_err(|e| UpdateError::Install(format!("没有权限修改 {}：{e}", parent.display())))?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

fn trim_output(output: &std::process::Output) -> String {
    let mut text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    text = text.trim().to_string();
    if text.chars().count() > 400 {
        text = text.chars().take(400).collect::<String>() + "…";
    }
    text
}

fn macos_version() -> Result<String, UpdateError> {
    let output = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .map_err(|e| UpdateError::OsVersion(e.to_string()))?;
    if !output.status.success() {
        return Err(UpdateError::OsVersion(trim_output(&output)));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
    parse_os_version(&version)?;
    Ok(version)
}

fn parse_os_version(value: &str) -> Result<(u64, u64), UpdateError> {
    let mut parts = value.trim().split('.');
    let major = parts
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .ok_or_else(|| UpdateError::OsVersion(format!("macOS 版本号无效：{value:?}")))?;
    let minor = parts
        .next()
        .and_then(|part| part.parse::<u64>().ok())
        .unwrap_or(0);
    Ok((major, minor))
}

fn meets_minimum_macos(host: &str, required: &str) -> Result<bool, UpdateError> {
    Ok(parse_os_version(host)? >= parse_os_version(required)?)
}

fn io_error(error: std::io::Error) -> UpdateError {
    UpdateError::Io(error.to_string())
}

const HELPER_SCRIPT: &str = r#"
pid="$1"; new_app="$2"; target="$3"; cleanup="$4"; log="$5"
exec >>"$log" 2>&1
echo "[$(date '+%Y-%m-%d %H:%M:%S')] updater helper started pid=$pid"
i=0
while kill -0 "$pid" 2>/dev/null; do
  i=$((i + 1))
  if [ "$i" -gt 600 ]; then
    echo "timeout waiting for app exit"
    exit 1
  fi
  sleep 0.2
done
backup="${target}.updating.$$"
if ! mv "$target" "$backup"; then
  echo "failed to move current app: $target"
  exit 1
fi
if ! /usr/bin/ditto "$new_app" "$target"; then
  echo "failed to copy new app; restoring old app"
  rm -rf "$target"
  mv "$backup" "$target"
  exit 1
fi
/usr/bin/xattr -dr com.apple.quarantine "$target" 2>/dev/null || true
rm -rf "$backup"
rm -rf "$cleanup"
if ! /usr/bin/open "$target"; then
  echo "warning: failed to relaunch $target"
fi
echo "[$(date '+%Y-%m-%d %H:%M:%S')] update installed"
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_manifest() -> UpdateManifest {
        UpdateManifest {
            version: "0.6.0".into(),
            file: "Stratum-v0.6.0-macos-arm64.zip".into(),
            sha256: "a".repeat(64),
            size: 12345,
            minimum_system_version: Some("14.0".into()),
        }
    }

    #[test]
    fn manifest_validation_accepts_expected_shape() {
        assert!(valid_manifest().validate().is_ok());
        let json = r#"{
            "version": "0.6.0",
            "file": "Stratum-v0.6.0-macos-arm64.zip",
            "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "size": 12345,
            "minimum_system_version": "14.0"
        }"#;
        let parsed: UpdateManifest = serde_json::from_str(json).unwrap();
        assert_eq!(parsed, valid_manifest());
    }

    #[test]
    fn manifest_validation_rejects_unsafe_fields() {
        let mut manifest = valid_manifest();
        manifest.file = "../evil.zip".into();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.file = "other.zip".into();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.sha256 = "xyz".into();
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.size = 0;
        assert!(manifest.validate().is_err());

        let mut manifest = valid_manifest();
        manifest.version = "not-a-version".into();
        assert!(manifest.validate().is_err());
    }

    #[test]
    fn release_asset_url_uses_tag_and_validates_file() {
        let feed =
            "https://github.com/acme/object-storage-manager/releases/latest/download/latest.json";
        let url = release_asset_url(feed, "0.6.0", "Stratum-v0.6.0-macos-arm64.zip").unwrap();
        assert_eq!(
            url,
            "https://github.com/acme/object-storage-manager/releases/download/v0.6.0/Stratum-v0.6.0-macos-arm64.zip"
        );
        assert!(release_asset_url(feed, "0.6.0", "../evil.zip").is_err());
        assert!(
            release_asset_url("http://example.com/latest.json", "0.6.0", "Stratum-x.zip").is_err()
        );
    }

    #[test]
    fn checksum_check_accepts_case_insensitive_and_rejects_mismatch() {
        let sha = "a".repeat(64);
        assert!(verify_checksum(&sha, 10, &sha.to_uppercase(), 10).is_ok());
        assert!(verify_checksum(&sha, 10, &sha, 9).is_err());
        assert!(verify_checksum(&sha, 10, &"b".repeat(64), 10).is_err());
    }

    #[test]
    fn version_comparison_and_os_version_are_numeric() {
        assert!(Version::parse("0.6.0").unwrap() > Version::parse("0.5.2").unwrap());
        assert!(meets_minimum_macos("14.5.1", "14.0").unwrap());
        assert!(!meets_minimum_macos("14.0", "14.1").unwrap());
        assert!(!meets_minimum_macos("13.7.9", "14.0").unwrap());
        assert!(meets_minimum_macos("27.0.0", "14.0").unwrap());
    }

    #[test]
    fn app_bundle_from_exe_recognizes_bundle_only() {
        assert_eq!(
            app_bundle_from_exe(Path::new(
                "/Applications/Stratum.app/Contents/MacOS/Stratum"
            )),
            Some(PathBuf::from("/Applications/Stratum.app"))
        );
        assert_eq!(
            app_bundle_from_exe(Path::new("/tmp/target/release/Stratum")),
            None
        );
        assert_eq!(
            app_bundle_from_exe(Path::new("/Applications/Stratum.app/Contents/Resources/x")),
            None
        );
    }

    #[test]
    fn feed_url_points_to_github_release_manifest() {
        assert!(
            UPDATE_FEED_URL.starts_with("https://github.com/"),
            "实际：{UPDATE_FEED_URL}"
        );
        assert!(
            UPDATE_FEED_URL.ends_with(FEED_SUFFIX),
            "实际：{UPDATE_FEED_URL}"
        );
    }

    #[test]
    fn install_target_requires_existing_writable_bundle() {
        let root = std::env::temp_dir().join(format!(
            "stratum-update-target-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = root.join("Stratum.app");
        fs::create_dir_all(target.join("Contents")).unwrap();
        assert!(ensure_install_target_ready(&target).is_ok());

        let symlink = root.join("Link.app");
        std::os::unix::fs::symlink(&target, &symlink).unwrap();
        assert!(ensure_install_target_ready(&symlink).is_err());
        assert!(ensure_install_target_ready(&root.join("missing.app")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn candidate_build_cannot_be_relabelled_as_stable_or_another_candidate() {
        let mut info = BundleInfo {
            identifier: "io.stratum.app".into(),
            short: "1.1.0".into(),
            build: Some("1.1.0fc1".into()),
            version: None,
        };
        assert!(!info.matches_version("1.1.0"));
        assert!(!info.matches_version("1.1.0-rc.1"));
        for version in ["1.1.0", "1.1.0-rc.2", "1.1.1-rc.1"] {
            info.version = Some(version.into());
            assert!(!info.matches_version(version));
        }
        let rc = Version::parse("1.1.0-rc.1").unwrap();
        assert!(Version::parse("1.0.0").unwrap() < rc);
        assert!(rc < Version::parse("1.1.0").unwrap());
    }

    #[test]
    fn ad_hoc_bundle_passes_signature_verification() {
        let root = std::env::temp_dir().join(format!(
            "stratum-update-adhoc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let app = root.join("Stratum.app");
        let macos_dir = app.join("Contents/MacOS");
        fs::create_dir_all(&macos_dir).unwrap();
        fs::copy("/usr/bin/true", macos_dir.join("Stratum")).unwrap();
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.stratum.app</string>
<key>CFBundleShortVersionString</key><string>0.6.0</string>
<key>CFBundleExecutable</key><string>Stratum</string>
</dict></plist>"#;
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        let sign = Command::new(CODESIGN)
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .status()
            .unwrap();
        assert!(sign.success(), "测试用 ad-hoc 签名失败");

        assert!(
            verify_app_bundle(&app, &app, "0.6.0").is_ok(),
            "ad-hoc 签名应通过校验"
        );
        let err = verify_app_bundle(&app, &app, "0.6.1").unwrap_err();
        assert!(
            err.to_string().contains("应用版本不一致"),
            "版本不匹配必须拒绝，实际：{err}"
        );
        for (build, version, other) in [
            ("1.1.0fc1", "1.1.0-rc.1", "1.1.0"),
            ("1.1.0fc2", "1.1.0-rc.2", "1.1.0-rc.1"),
            ("1.1.0fc2", "1.1.0-rc.2", "1.1.0"),
            ("1.1.0fc3", "1.1.0-rc.3", "1.1.0-rc.2"),
            ("1.1.0fc3", "1.1.0-rc.3", "1.1.0"),
            ("1.1.0", "1.1.0", "1.1.0-rc.1"),
        ] {
            let metadata = plist.replace(
                "<string>0.6.0</string>",
                &format!(
                    "<string>1.1.0</string>
<key>CFBundleVersion</key><string>{build}</string>
<key>StratumVersion</key><string>{version}</string>"
                ),
            );
            fs::write(app.join("Contents/Info.plist"), metadata).unwrap();
            assert!(
                Command::new(CODESIGN)
                    .args(["--force", "--sign", "-"])
                    .arg(&app)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(matches!(
                verify_app_bundle(&app, &app, other),
                Err(UpdateError::BundleMismatch(_))
            ));
            verify_app_bundle(&app, &app, version).unwrap();
        }
        fs::remove_dir_all(&root).unwrap();
    }
}
