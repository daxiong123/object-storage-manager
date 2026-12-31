//! 上传来源与传输队列同生命周期。处理图片的内存数据不进入历史或诊断。
mod codec;
pub use codec::{Screenshot, encode_image};

use crate::AppServices;
use object_storage_domain::Account;
use object_storage_transfer::{TransferEngine, TransferId, TransferItem, TransferKind};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;

// 仅在后台串行处理新副本入队与无引用副本回收，防止刚写完就被清理。
static HANDOFF: Mutex<()> = Mutex::new(());
// 路径由写入端以相同根目录拼接。这里不能访问文件系统，副本丢失后仍要能识别并提示。
fn private_source(dir: &Path, path: &Path) -> bool {
    if path.parent() != Some(dir) || path.extension().is_none_or(|s| s != "png") {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Ok(id) = Uuid::try_parse(stem) else {
        return false;
    };
    id.get_version_num() == 4 && id.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == stem
}
pub fn random_name(stem: &str) -> String {
    format!("{stem}-{}.png", Uuid::new_v4().simple())
}

fn ensure_private(dir: &Path) -> Result<(), String> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
            if !meta.is_dir() || meta.permissions().mode() & 0o077 != 0 {
                return Err("截图暂存目录不是私有目录，请检查权限".into());
            }
            Ok(())
        }
        Err(e) => Err(format!("无法创建截图暂存目录：{e}")),
    }
}
fn save_and_enqueue(
    dir: &Path,
    png: &[u8],
    enqueue: impl FnOnce(PathBuf, fs::Metadata) -> Result<TransferId, String>,
) -> Result<TransferId, String> {
    ensure_private(dir)?;
    let source = dir.join(format!("{}.png", Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&source)
        .map_err(|e| format!("无法创建私有截图副本：{e}"))?;
    let result = file
        .write_all(png)
        .and_then(|()| file.sync_all())
        .and_then(|()| file.metadata())
        .map_err(|e| format!("无法保存截图：{e}"))
        .and_then(|m| enqueue(source.clone(), m));
    if let Err(reason) = &result
        && let Err(error) = fs::remove_file(source)
    {
        return Err(format!("{reason}。副本清理失败：{error}"));
    }
    result
}
fn collect(dir: &Path, protected: &HashSet<PathBuf>) -> Result<(), String> {
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(());
    }
    ensure_private(dir)?;
    for file in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = file.map_err(|e| e.to_string())?;
        let path = entry.path();
        if private_source(dir, &path) && !protected.contains(&path) {
            if !entry.file_type().map_err(|e| e.to_string())?.is_file() {
                return Err("截图副本不是普通文件，已停止清理".into());
            }
            fs::remove_file(path).map_err(|e| format!("无法清理截图暂存文件：{e}"))?;
        }
    }
    Ok(())
}

impl AppServices {
    /// 只识别本库私有目录的直接子文件。普通文件夹即使同名也不能获得截图专用行为。
    pub fn is_screenshot(&self, path: &Path) -> bool {
        private_source(&self.screenshot_dir, path)
    }

    pub fn enqueue_screenshot(
        &self,
        engine: &TransferEngine,
        account: &Account,
        bucket: &str,
        key: &str,
        png: &[u8],
    ) -> Result<TransferId, String> {
        let _exclusive = HANDOFF.lock().expect("截图队列交接锁已损坏");
        save_and_enqueue(&self.screenshot_dir, png, |source, metadata| {
            let now = self.list_accounts().map_err(|e| e.to_string())?;
            if !now.iter().any(|a| {
                a.id == account.id
                    && a.provider == account.provider
                    && a.access_key == account.access_key
                    && a.created_at_millis == account.created_at_millis
            }) {
                return Err("账号身份已变化，未上传截图".into());
            }
            let item = TransferItem::new(
                TransferKind::Upload {
                    account_id: account.id.clone(),
                    bucket: bucket.into(),
                    key: key.into(),
                    source,
                },
                key.rsplit('/').next().unwrap_or(key).to_owned(),
            )
            .for_account(account)
            .with_source_metadata(&metadata);
            let item = if account.provider == object_storage_domain::ProviderKind::Qiniu {
                item
            } else {
                item.confirmed_name()
            };
            engine
                .enqueue_batch(vec![item])?
                .into_iter()
                .next()
                .ok_or_else(|| "截图未加入队列".into())
        })
    }
    /// 仅在恢复交接完成之后调用。退出时先冻结队列并完成所有提交与保存。
    pub fn clean_screenshots(&self, engine: &TransferEngine, exiting: bool) -> Result<(), String> {
        let _exclusive = HANDOFF.lock().expect("截图队列交接锁已损坏");
        let dir = &self.screenshot_dir;
        if !dir.try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let mut keep = if exiting {
            HashSet::new()
        } else {
            engine.referenced_upload_paths()
        };
        keep.extend(self.saved_sources()?.into_iter().map(PathBuf::from));
        collect(dir, &keep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_direct_private_sources_belong_to_the_current_database() {
        let app = AppServices::open_at(":memory:").unwrap();
        let other = AppServices::open_at(":memory:").unwrap();
        let dir = &app.screenshot_dir;
        let filename = format!("{}.png", Uuid::new_v4());
        let own = dir.join(&filename);
        assert!(app.is_screenshot(&own));
        assert!(!other.is_screenshot(&own));
        for unrelated in [
            PathBuf::from("ScreenshotSources").join(&filename),
            PathBuf::from("Finder/album.ScreenshotSources").join(&filename),
            PathBuf::from("Finder")
                .join(dir.file_name().unwrap())
                .join(&filename),
            dir.join("subdirectory").join(&filename),
            dir.join("..").join(&filename),
            dir.join(format!("{}.png", Uuid::nil())),
            dir.join("ordinary.png"),
            own.with_extension("jpg"),
        ] {
            assert!(!app.is_screenshot(&unrelated));
        }
    }

    #[test]
    fn private_copy_survives_only_while_referenced() {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        let dir = root.join("ScreenshotSources");
        let mut keep = HashSet::new();
        save_and_enqueue(&dir, b"png", |path, m| {
            assert_eq!(m.permissions().mode() & 0o077, 0);
            keep.insert(path);
            Ok(TransferId(7))
        })
        .unwrap();
        assert!(save_and_enqueue(&dir, b"bad", |_, _| Err("failed".into())).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let unrelated = dir.join("cover.png");
        fs::write(&unrelated, b"safe").unwrap();
        collect(&dir, &keep).unwrap();
        let live = keep.iter().next().unwrap();
        assert_eq!(fs::read(live).unwrap(), b"png");
        collect(&dir, &HashSet::new()).unwrap();
        assert!(!live.exists() && unrelated.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
