//! 用户下载：同一目录中的独占临时文件，完整接收后用 Darwin 的原子重命名提交。
//! 目录由文件描述符固定，绝不按可能被替换的路径再次打开半成品。

use crate::{ByteProgress, StorageError};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CStr, CString, OsStr, OsString},
    fs::{File, Metadata, OpenOptions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadIdentity {
    device: u64,
    inode: u64,
    created: Option<std::time::SystemTime>,
    modified: (i64, i64),
    size: u64,
}

impl DownloadIdentity {
    fn from_meta(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            // 部分外接卷没有创建时间。此时仍校验设备、inode、长度与纳秒修改时间。
            created: meta.created().ok(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            size: meta.len(),
        }
    }

    fn same_inode(&self, other: &Self) -> bool {
        (self.device, self.inode, self.created) == (other.device, other.inode, other.created)
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn file(path: &Path) -> io::Result<Self> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::other("目标不是普通文件，请另选名称"));
        }
        Ok(Self::from_meta(&meta))
    }

    pub fn directory(path: &Path) -> io::Result<Self> {
        Ok(Self::from_meta(&open_directory(path)?.metadata()?))
    }

    pub fn case_sensitive(path: &Path) -> io::Result<bool> {
        let dir = open_directory(path)?;
        // SAFETY: fd 在 fpathconf 调用期间保持打开。
        match unsafe { libc::fpathconf(dir.as_raw_fd(), libc::_PC_CASE_SENSITIVE) } {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(io::Error::other("无法确认目标卷的文件名规则，请另选目录")),
        }
    }

    /// 只在原授权目录下独占创建单级目录，不跟随打开前插入的符号链接。
    pub fn create_child(&self, path: &Path) -> io::Result<Self> {
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("缺少父目录"))?;
        let name = c_name(
            path.file_name()
                .ok_or_else(|| io::Error::other("缺少目录名"))?,
        )?;
        let dir = open_directory(parent)?;
        if !self.same_inode(&Self::from_meta(&dir.metadata()?)) {
            return Err(io::Error::other("已选择的目录已发生变化"));
        }
        // SAFETY: name 是单独文件名；dir 为持有的原目录。
        if unsafe { libc::mkdirat(dir.as_raw_fd(), name.as_ptr(), 0o700 as libc::mode_t) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let id = Self::directory(path)?;
        if !self.matches_directory(parent)? {
            return Err(io::Error::other("创建时下载目录发生变化"));
        }
        Ok(id)
    }

    pub fn matches_directory(&self, path: &Path) -> io::Result<bool> {
        Ok(self.same_inode(&Self::directory(path)?))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadPlan {
    /// 目录批次的根目录，用于显示和定位。
    pub directory: Option<PathBuf>,
    /// 仅明确确认的单文件另存为允许替换。重试及重启不继承。
    pub replace: Option<DownloadIdentity>,
    /// 本文件的直接父目录，防止排队后被替换。
    pub parent: Option<DownloadIdentity>,
}

fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
        .open(path)
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::other("文件名中含 NUL"))
}

/// APFS 的文件名匹配忽略规范等价的 Unicode 表示。仅用于扫描和预估；
/// 实际写入仍保留原始名称并以目标卷的排他提交为准。
pub fn download_name_key(name: &str, case_sensitive: bool) -> String {
    let normalized = icu_normalizer::ComposingNormalizer::new_nfc().normalize(name);
    if case_sensitive {
        normalized.into_owned()
    } else {
        normalized.to_lowercase()
    }
}

/// 文件名含多个点时保留最后一个扩展名；不拆分 .env 等无扩展名的隐藏文件。
pub fn numbered_path(path: &Path, index: usize) -> PathBuf {
    if index == 0 {
        return path.to_path_buf();
    }
    let mut name = OsString::from(path.file_stem().expect("已校验的下载文件名"));
    name.push(format!(" ({index})"));
    if let Some(ext) = path.extension() {
        name.push(".");
        name.push(ext);
    }
    path.with_file_name(name)
}

/// 多个批次可能都预估为「海报 (1).png」。只有与原名的编号规则吻合时，
/// 才接着尝试「海报 (2).png」，避免误拆用户自选的文件名或自带编号的云对象。
fn numbering_origin(dest: &Path, key: &str) -> Option<(PathBuf, usize)> {
    let name = key.rsplit('/').next()?;
    if name.is_empty() || matches!(name, "." | "..") {
        return None;
    }
    let original = dest.with_file_name(name);
    if original == dest {
        return None;
    }
    let (_, suffix) = dest
        .file_stem()?
        .to_str()?
        .strip_suffix(')')?
        .rsplit_once(" (")?;
    let index = suffix
        .parse::<usize>()
        .ok()
        .filter(|n| *n > 0 && *n <= 10_000)?;
    (numbered_path(&original, index) == dest).then_some((original, index))
}

fn io_error(err: io::Error) -> StorageError {
    StorageError::Io(format!(
        "下载写入失败：{err}。请检查可用空间、文件名与目录权限，或另选目录"
    ))
}

pub struct StagedDownload {
    dir: File,
    temp: CString,
    dest: PathBuf,
    plan: DownloadPlan,
    file: File,
    armed: bool,
}

impl StagedDownload {
    fn create(dest: &Path, plan: &DownloadPlan) -> io::Result<Self> {
        if !dest.is_absolute()
            || dest
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(io::Error::other("下载路径包含非绝对路径或上级目录"));
        }
        let parent = dest
            .parent()
            .filter(|_| dest.file_name().is_some())
            .ok_or_else(|| io::Error::other("保存路径缺少目录或文件名"))?;
        if let Some(root) = &plan.directory
            && !parent.starts_with(root)
        {
            return Err(io::Error::other("文件超出下载根目录"));
        }
        let dir = open_directory(parent)?;
        if let Some(expected) = &plan.parent
            && !expected.same_inode(&DownloadIdentity::from_meta(&dir.metadata()?))
        {
            return Err(io::Error::other("下载目录已被替换"));
        }
        let temp =
            CString::new(format!(".stratum-{}.part", uuid::Uuid::new_v4())).expect("UUID 不含 NUL");
        // SAFETY: dir 指向仍然打开的目录，临时名为单路径段，创建模式为 0600。
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                temp.as_ptr(),
                libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_RDWR,
                0o600 as libc::c_int,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 成功的 openat 返回独占 fd，所有权仅交给本 File。
        let file = unsafe { File::from_raw_fd(fd) };
        Ok(Self {
            dir,
            temp,
            dest: dest.into(),
            plan: plan.clone(),
            file,
            armed: true,
        })
    }

    pub async fn receive(
        mut response: reqwest::Response,
        dest: &Path,
        plan: &DownloadPlan,
        progress: Option<ByteProgress>,
    ) -> Result<Self, StorageError> {
        if response.status() == reqwest::StatusCode::PARTIAL_CONTENT
            || response
                .headers()
                .contains_key(reqwest::header::CONTENT_RANGE)
        {
            return Err(StorageError::InvalidResponse(
                "服务商只返回了部分对象，未保存文件".into(),
            ));
        }
        let guard = Self::create(dest, plan).map_err(io_error)?;
        let mut file = tokio::fs::File::from_std(guard.file.try_clone().map_err(io_error)?);
        let len = response.content_length();
        let mut total = 0;
        if let Some(cb) = &progress {
            cb(0, len);
        }
        let mut traffic = super::bandwidth::Traffic::current();
        while let Some(mut bytes) = response
            .chunk()
            .await
            .map_err(|e| StorageError::Network(format!("接收下载数据中断：{}", e.without_url())))?
        {
            while !bytes.is_empty() {
                let n = match &mut traffic {
                    Some(budget) => budget.acquire(bytes.len()).await.map_err(io_error)?,
                    None => bytes.len(),
                };
                file.write_all(&bytes.split_to(n)).await.map_err(io_error)?;
                total += n as u64;
                if let Some(cb) = &progress {
                    cb(total, len);
                }
            }
        }
        file.flush().await.map_err(io_error)?;
        if len.is_some_and(|expected| expected != total) {
            return Err(StorageError::InvalidResponse(
                "响应大小与声明不一致，未提交文件".into(),
            ));
        }
        // 包括延迟分配导致的空间不足，也必须在提交前报错。
        file.sync_data().await.map_err(io_error)?;
        Ok(guard)
    }

    fn identity_at(&self, name: &CStr) -> io::Result<DownloadIdentity> {
        // SAFETY: name 是独立的文件名。O_NOFOLLOW 阻止通过符号链接确认替换。
        let fd = unsafe {
            libc::openat(
                self.dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_EVTONLY,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: 本次 openat 返回独占 fd。
        let meta = unsafe { File::from_raw_fd(fd) }.metadata()?;
        if !meta.is_file() {
            return Err(io::Error::other("目标不是普通文件"));
        }
        Ok(DownloadIdentity::from_meta(&meta))
    }

    fn rename(&self, dest: &CStr, flags: libc::c_uint) -> io::Result<()> {
        let fd = self.dir.as_raw_fd();
        // SAFETY: 两个名称都为单路径段，相对同一个仍打开的目录。
        if unsafe { libc::renameatx_np(fd, self.temp.as_ptr(), fd, dest.as_ptr(), flags) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn replace(
        &mut self,
        dest: &CStr,
        authorized: &DownloadIdentity,
        incoming: &DownloadIdentity,
    ) -> io::Result<()> {
        let changed = || io::Error::other("本地文件已发生变化，请重新确认替换");
        if self.identity_at(dest)? != *authorized {
            return Err(changed());
        }
        // 交换保留原件，再验证实际换出的文件。检查与交换之间若有人更换目标，
        // 在新文件仍归本任务时换回；若再次发生变化则保留原件并明确报告位置。
        self.rename(dest, libc::RENAME_SWAP)?;
        self.armed = false;
        if self.identity_at(&self.temp).as_ref().ok() != Some(authorized) {
            if self.identity_at(dest).as_ref().ok() == Some(incoming)
                && self.rename(dest, libc::RENAME_SWAP).is_ok()
            {
                self.armed = true;
                return Err(changed());
            }
            return Err(io::Error::other(format!(
                "目标在替换时被修改，无法安全还原，原件保留在同目录 {}",
                self.temp.to_string_lossy()
            )));
        }
        self.unlink_temp().map_err(|err| {
            io::Error::other(format!(
                "已写入新文件，旧文件保留在同目录 {}，清理失败：{err}",
                self.temp.to_string_lossy()
            ))
        })
    }

    fn unlink_temp(&self) -> io::Result<()> {
        // SAFETY: temp 是本任务的随机单段临时名，dir 寿命覆盖此调用。
        if unsafe { libc::unlinkat(self.dir.as_raw_fd(), self.temp.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn commit(self, key: &str) -> Result<(PathBuf, DownloadIdentity), StorageError> {
        self.publish(Some(key)).map_err(io_error)
    }

    pub(crate) fn commit_exact(self) -> Result<u64, StorageError> {
        self.publish(None).map(|(_, id)| id.size).map_err(io_error)
    }

    fn publish(mut self, key: Option<&str>) -> io::Result<(PathBuf, DownloadIdentity)> {
        let parent = self.dest.parent().expect("create 已校验父目录");
        if !DownloadIdentity::from_meta(&self.dir.metadata()?).matches_directory(parent)? {
            return Err(io::Error::other("传输期间下载目录发生变化"));
        }
        let incoming = DownloadIdentity::from_meta(&self.file.metadata()?);
        if self.identity_at(&self.temp)? != incoming {
            self.armed = false;
            return Err(io::Error::other("下载临时文件已被替换"));
        }
        if let Some(expected) = self.plan.replace.clone() {
            self.replace(
                &c_name(self.dest.file_name().unwrap())?,
                &expected,
                &incoming,
            )?;
            return Ok((self.dest.clone(), incoming));
        }
        let (base, start) = key
            .and_then(|key| numbering_origin(&self.dest, key))
            .unwrap_or_else(|| (self.dest.clone(), 0));
        for index in start..=10_000 {
            let target = numbered_path(&base, index);
            match self.rename(&c_name(target.file_name().unwrap())?, libc::RENAME_EXCL) {
                Ok(()) => {
                    self.armed = false;
                    return Ok((target, incoming));
                }
                Err(e) if key.is_some() && e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("同名文件过多，无法分配名称"))
    }
}

impl Drop for StagedDownload {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let cleanup = self.file.metadata().and_then(|meta| {
            let current = self.identity_at(&self.temp)?;
            if !current.same_inode(&DownloadIdentity::from_meta(&meta)) {
                return Err(io::Error::other("临时文件已被替换，停止清理"));
            }
            self.unlink_temp()
        });
        if let Err(e) = cleanup
            && e.kind() != io::ErrorKind::NotFound
        {
            eprintln!(
                "[download] 清理未提交的临时文件 {} 失败：{e}",
                self.temp.to_string_lossy()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, os::unix::fs::symlink};
    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("stratum-{}", uuid::Uuid::new_v4()));
            fs::create_dir(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    fn staged(dest: &Path, plan: &DownloadPlan, contents: &str) -> StagedDownload {
        let mut tmp = StagedDownload::create(dest, plan).unwrap();
        tmp.file.write_all(contents.as_bytes()).unwrap();
        tmp
    }
    #[test]
    fn guard_writes_to_private_temp_and_commit_publishes_atomically() {
        let dir = Sandbox::new();
        let dest = dir.0.join("a.bin");
        fs::write(&dest, b"old").unwrap();
        let plan = DownloadPlan {
            replace: Some(DownloadIdentity::file(&dest).unwrap()),
            ..Default::default()
        };
        let aborted = staged(&dest, &plan, "partial");
        let other = staged(&dest, &plan, "new");
        assert_ne!(aborted.temp, other.temp);
        drop(aborted);
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        let (path, identity) = other.commit("a.bin").unwrap();
        assert_eq!(path, dest);
        assert_eq!(identity, DownloadIdentity::file(&dest).unwrap());
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert_eq!(dir.0.read_dir().unwrap().count(), 1);
    }
    #[test]
    fn guard_temp_name_does_not_depend_on_destination_length() {
        let dir = Sandbox::new();
        let dest = dir.0.join("a".repeat(255));
        let tmp = staged(&dest, &DownloadPlan::default(), "");
        assert!(tmp.temp.as_bytes().len() < 64);
        assert_eq!(tmp.commit("image.png").unwrap().1.size(), 0);
    }
    #[test]
    fn concurrent_submissions_and_midflight_creation_preserve_every_copy() {
        let dir = Sandbox::new();
        let dest = dir.0.join("海报.png");
        let jobs: Vec<_> = (0..8)
            .map(|n| staged(&dest, &DownloadPlan::default(), &n.to_string()))
            .collect();
        fs::write(&dest, "local").unwrap();
        let handles: Vec<_> = jobs
            .into_iter()
            .map(|j| std::thread::spawn(|| j.commit("海报.png").unwrap()))
            .collect();
        for (ix, h) in handles.into_iter().enumerate() {
            let (path, identity) = h.join().unwrap();
            assert_eq!(DownloadIdentity::file(&path).unwrap(), identity);
            assert_eq!(fs::read_to_string(path).unwrap(), ix.to_string());
        }
        assert_eq!(fs::read(&dest).unwrap(), b"local");
        assert!(dir.0.join("海报 (8).png").is_file());
        assert_eq!(dir.0.read_dir().unwrap().count(), 9);
    }
    #[test]
    fn another_batch_taking_a_proposed_number_continues_the_sequence() {
        let dir = Sandbox::new();
        let dest = dir.0.join("海报 (1).png");
        let tmp = staged(&dest, &DownloadPlan::default(), "new");
        fs::write(&dest, "competing").unwrap();
        let (path, _) = tmp.commit("images/海报.png").unwrap();
        assert_eq!(path, dir.0.join("海报 (2).png"));
        assert_eq!(fs::read_to_string(&dest).unwrap(), "competing");
        assert!(numbering_origin(&dest, "images/海报 (1).png").is_none());
    }
    #[test]
    fn changed_target_invalidates_authorization_even_with_matching_content() {
        let dir = Sandbox::new();
        let dest = dir.0.join("image.png");
        fs::write(&dest, "old").unwrap();
        let expected = DownloadIdentity::file(&dest).unwrap();
        let plan = DownloadPlan {
            replace: Some(expected.clone()),
            ..Default::default()
        };
        let tmp = staged(&dest, &plan, "downloaded");
        fs::rename(&dest, dir.0.join("moved")).unwrap();
        fs::write(&dest, "old").unwrap();
        assert_ne!(DownloadIdentity::file(&dest).unwrap(), expected);
        assert!(
            tmp.commit("image.png")
                .unwrap_err()
                .to_string()
                .contains("重新确认替换")
        );
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(dir.0.read_dir().unwrap().count(), 2);
    }
    #[test]
    fn stale_directory_and_symlink_are_rejected_before_write_and_before_commit() {
        let dir = Sandbox::new();
        let saved = dir.0.join("saved");
        let external = dir.0.join("external");
        fs::create_dir(&saved).unwrap();
        fs::create_dir(&external).unwrap();
        let dest = saved.join("file");
        let plan = DownloadPlan {
            parent: Some(DownloadIdentity::directory(&saved).unwrap()),
            ..Default::default()
        };
        let tmp = staged(&dest, &plan, "data");
        fs::rename(&saved, dir.0.join("moved")).unwrap();
        symlink(&external, &saved).unwrap();
        assert!(tmp.commit("image.png").is_err());
        assert!(StagedDownload::create(&dest, &plan).is_err());
        assert_eq!(external.read_dir().unwrap().count(), 0);
        assert_eq!(dir.0.join("moved").read_dir().unwrap().count(), 0);
        fs::remove_file(&saved).unwrap();
        fs::create_dir(&saved).unwrap();
        assert!(StagedDownload::create(&dest, &plan).is_err());
    }
    #[test]
    fn full_download_rejects_206_or_content_range_before_temp_creation() {
        use std::io::Read;
        let dir = Sandbox::new();
        let dest = dir.0.join("original");
        fs::write(&dest, b"original").unwrap();
        let plan = DownloadPlan {
            replace: Some(DownloadIdentity::file(&dest).unwrap()),
            ..Default::default()
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for (status, extra) in [
            ("206 Partial Content", ""),
            ("200 OK", "Content-Range: bytes 0-3/40\r\n"),
        ] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let handle = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                assert!(stream.read(&mut request).unwrap() > 0);
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: 4\r\nConnection: close\r\n\r\npart"
                )
                .unwrap();
            });
            rt.block_on(async {
                let response = reqwest::Client::builder()
                    .no_proxy()
                    .build()
                    .unwrap()
                    .get(format!("http://{address}"))
                    .send()
                    .await
                    .unwrap();
                let result = StagedDownload::receive(response, &dest, &plan, None).await;
                assert!(matches!(result, Err(StorageError::InvalidResponse(_))));
            });
            handle.join().unwrap();
            assert_eq!(fs::read(&dest).unwrap(), b"original");
            assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
        }
    }

    #[test]
    fn interrupted_response_never_publishes_partial_data_or_replaces_original() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut input = [0; 1024];
            assert!(socket.read(&mut input).unwrap() > 0);
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\npartial",
                )
                .unwrap();
        });
        let dir = Sandbox::new();
        let dest = dir.0.join("image.png");
        fs::write(&dest, b"existing").unwrap();
        let plan = DownloadPlan {
            replace: Some(DownloadIdentity::file(&dest).unwrap()),
            ..Default::default()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let client=reqwest::Client::builder().no_proxy().build().unwrap();
            let response=client.get(format!("http://{addr}/private?token=private-token")).send().await.unwrap();
            let result = StagedDownload::receive(response, &dest, &plan, None).await;
            assert!(matches!(result,Err(StorageError::Network(ref message)) if !message.contains("private-token")));
        });
        server.join().unwrap();
        assert_eq!(fs::read(dest).unwrap(), b"existing");
        assert_eq!(dir.0.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn directory_creation_checks_identity_and_rejects_escape() {
        let dir = Sandbox::new();
        let id = DownloadIdentity::directory(&dir.0).unwrap();
        let sub = dir.0.join("images");
        let parent = id.create_child(&sub).unwrap();
        assert!(id.create_child(&sub).is_err());
        let plan = DownloadPlan {
            directory: Some(sub.clone()),
            parent: Some(parent),
            replace: None,
        };
        assert!(StagedDownload::create(&sub.join("../escape"), &plan).is_err());
        let link = dir.0.join("other");
        symlink(&sub, &link).unwrap();
        assert!(id.create_child(&link).is_err());
        assert!(DownloadIdentity::directory(&link).is_err());
        assert!(DownloadIdentity::case_sensitive(&dir.0).is_ok());
    }

    #[test]
    fn unicode_equivalent_names_preserve_local_original() {
        let dir = Sandbox::new();
        let composed = dir.0.join("é.png");
        let decomposed = dir.0.join("e\u{301}.png");
        assert_eq!(
            download_name_key("é.png", true),
            download_name_key("e\u{301}.png", true)
        );
        assert_eq!(download_name_key("A", false), download_name_key("a", false));
        assert_ne!(download_name_key("A", true), download_name_key("a", true));
        fs::write(&composed, b"local").unwrap();
        let alias = decomposed.exists();
        let (path, _) = staged(&decomposed, &DownloadPlan::default(), "copy")
            .commit("é.png")
            .unwrap();
        assert_eq!(fs::read(composed).unwrap(), b"local");
        assert_eq!(fs::read(&path).unwrap(), b"copy");
        assert_eq!(path, numbered_path(&decomposed, usize::from(alias)));
    }

    #[test]
    fn numbered_download_name_keeps_extensions_and_hidden_files() {
        for (from, to) in [
            ("sample", "sample (1)"),
            ("a.b.zip", "a.b (1).zip"),
            (".env", ".env (1)"),
        ] {
            assert_eq!(numbered_path(Path::new(from), 1), Path::new(to));
        }
    }
}
