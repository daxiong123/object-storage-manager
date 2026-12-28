//! Private immutable upload snapshots and remote confirmation for text saves.

use std::{
    fs::{OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};

use object_storage_app::BuiltProvider;
use object_storage_transfer::{TransferKind, TransferTask};
use tempfile::{Builder, TempDir};

use super::{TEXT_PREVIEW_MAX_BYTES, sanitize_remote_error};
use object_storage_core::ByteProgress;

const SAVE_DIR_PREFIX: &str = "stratum-text-save-";
pub(super) const SAVE_SOURCE: &str = "upload";
pub(super) const SAVE_BASE: &str = "baseline";

fn private_tempdir(prefix: &str) -> std::io::Result<TempDir> {
    Builder::new()
        .prefix(prefix)
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
}

pub(super) async fn current_remote_text(
    provider: &BuiltProvider,
    bucket: &str,
    key: &str,
) -> Result<String, String> {
    let dir = private_tempdir("stratum-text-compare-")
        .map_err(|error| format!("创建文本核对目录失败：{error}"))?;
    let path = dir.path().join("remote");
    let (overflow, mut limit) = tokio::sync::watch::channel(false);
    let progress: ByteProgress = Arc::new(move |done, total| {
        if done > TEXT_PREVIEW_MAX_BYTES
            || total.is_some_and(|total| total > TEXT_PREVIEW_MAX_BYTES)
        {
            overflow.send_if_modified(|over| {
                let changed = !*over;
                *over = true;
                changed
            });
        }
    });
    let download = provider.download_object_to_file(bucket, key, &path, Some(progress));
    // 大对象流式核对达到上限后停止，避免读取云端替换后的任意大二进制文件。
    let oversized = "云端文件已超过文本编辑上限，请核对后另行上传。";
    let count = tokio::select! {
        biased;
        result = download => result.map_err(|error| {
            format!("无法核对云端版本：{}", sanitize_remote_error(&error.to_string()))
        })?,
        _ = limit.wait_for(|exceeded| *exceeded) => return Err(oversized.into()),
    };
    if count > TEXT_PREVIEW_MAX_BYTES || *limit.borrow() {
        return Err(oversized.into());
    }
    let text = tokio::fs::read_to_string(&path)
        .await
        .map_err(|error| format!("读取云端文本失败：{error}"))?;
    if let Err(error) = dir.close() {
        eprintln!(
            "[preview-save] failed to remove compare directory: {:?}",
            error.kind()
        );
    }
    Ok(text)
}

pub(super) fn snapshot_directory(source: &Path) -> Option<&Path> {
    let dir = source.parent()?;
    (source.file_name()?.to_str()? == SAVE_SOURCE
        && dir.file_name()?.to_str()?.starts_with(SAVE_DIR_PREFIX)
        && dir.parent() == Some(std::env::temp_dir().as_path()))
    .then_some(dir)
}

pub(super) fn prepare_save_snapshot(body: &str, baseline: &str) -> std::io::Result<TempDir> {
    let dir = private_tempdir(SAVE_DIR_PREFIX)?;
    for (name, bytes) in [(SAVE_SOURCE, body), (SAVE_BASE, baseline)] {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(dir.path().join(name))?;
        file.write_all(bytes.as_bytes())?;
        // 快照会在暂停退出或安装重启后恢复。
        file.sync_all()?;
    }
    Ok(dir)
}

pub(in crate::workspace) async fn verify_text_save_source(
    provider: &BuiltProvider,
    bucket: &str,
    key: &str,
    source: &Path,
) -> Result<(), String> {
    let Some(dir) = snapshot_directory(source) else {
        return Err("文本保存快照无效，请返回编辑器重新确认覆盖。".into());
    };
    let dir_metadata = tokio::fs::symlink_metadata(dir)
        .await
        .map_err(|error| format!("无法读取文本快照目录：{:?}", error.kind()))?;
    if !dir_metadata.is_dir() || dir_metadata.permissions().mode() & 0o077 != 0 {
        return Err("文本快照目录被移走或权限不再私有，请重新确认覆盖。".into());
    }
    let baseline = dir.join(SAVE_BASE);
    for path in [source, baseline.as_path()] {
        let metadata = tokio::fs::symlink_metadata(path)
            .await
            .map_err(|error| format!("文本保存快照不完整，请重新确认覆盖：{:?}", error.kind()))?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o077 != 0 {
            return Err("文本快照被替换或权限不再私有，请重新确认覆盖。".into());
        }
    }
    let expected = tokio::fs::read_to_string(baseline)
        .await
        .map_err(|error| format!("缺少已确认的文本版本，请重新确认覆盖：{error}"))?;
    let remote = current_remote_text(provider, bucket, key).await?;
    if remote != expected {
        return Err("确认后云端文件已变化，本次上传已停止。请返回编辑器重新核对。".into());
    }
    Ok(())
}

/// The saved body is authoritative for recovery. Failure to open the comparison
/// baseline cannot invalidate a readable draft.
pub(super) fn load_recovered_text(source: &Path) -> std::io::Result<(String, Option<String>)> {
    let invalid = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid private text snapshot",
        )
    };
    let dir = snapshot_directory(source).ok_or_else(invalid)?;
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
        return Err(invalid());
    }

    let read = |path: &Path| {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err(invalid());
        }
        std::fs::read_to_string(path)
    };
    let body = read(source)?;
    let baseline = match read(&dir.join(SAVE_BASE)) {
        Ok(baseline) => Some(baseline),
        Err(error) => {
            eprintln!(
                "[preview-save] restored without a usable baseline: {:?}",
                error.kind()
            );
            None
        }
    };
    Ok((body, baseline))
}

pub(super) fn cleanup_save_snapshot(source: PathBuf) -> std::io::Result<()> {
    let dir = snapshot_directory(&source).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "unexpected text snapshot directory",
        )
    })?;
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() && metadata.permissions().mode() & 0o077 == 0 => {}
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a private text snapshot directory",
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    for path in [&source, &dir.join(SAVE_BASE)] {
        if let Err(error) = std::fs::remove_file(path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error);
        }
    }
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 强制退出前调用。暂停退出保留该批快照，待任务进入终态后再清除。
pub(in crate::workspace) fn cleanup_text_save_snapshots(
    tasks: &[TransferTask],
) -> Result<(), String> {
    let mut failures = Vec::new();
    for task in tasks.iter().filter(|task| task.is_text_save) {
        if let TransferKind::Upload { source, .. } = &task.kind
            && let Err(error) = cleanup_save_snapshot(source.clone())
        {
            eprintln!(
                "[preview-save] task {} snapshot cleanup failed: {:?}",
                task.id.0,
                error.kind()
            );
            failures.push(format!(
                "任务 {} 的文本快照清理失败：{:?}",
                task.id.0,
                error.kind()
            ));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_reads_body_when_baseline_is_missing() {
        let snapshot = prepare_save_snapshot("edited", "previous").unwrap();
        std::fs::remove_file(snapshot.path().join(SAVE_BASE)).unwrap();
        let source = snapshot.path().join(SAVE_SOURCE);
        assert_eq!(
            load_recovered_text(&source).unwrap(),
            ("edited".into(), None)
        );
        assert_eq!(std::fs::read_to_string(&source).unwrap(), "edited");
    }

    #[test]
    fn text_snapshots_are_private_and_have_distinct_upload_paths() {
        use std::os::unix::fs::PermissionsExt;
        let first = prepare_save_snapshot("first draft", "remote").unwrap();
        let second = prepare_save_snapshot("next draft", "first draft").unwrap();
        let first_source = first.path().join(SAVE_SOURCE);
        let second_source = second.path().join(SAVE_SOURCE);
        assert_ne!(first_source, second_source);
        assert_eq!(
            std::fs::read_to_string(&first_source).unwrap(),
            "first draft"
        );
        assert_eq!(
            std::fs::read_to_string(first.path().join(SAVE_BASE)).unwrap(),
            "remote"
        );
        assert_eq!(
            std::fs::metadata(&first_source)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(first.path())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let first_path = first.keep();
        cleanup_save_snapshot(first_path.join(SAVE_SOURCE)).unwrap();
        assert!(!first_path.exists());
        assert!(second_source.exists());
    }
}
