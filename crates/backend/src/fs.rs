use std::{borrow::Cow, ffi::{OsStr, OsString}, io::{Error, ErrorKind, Write}, path::{Path, PathBuf}, sync::Arc};

use bridge::{instance::InstanceContentSummary, notify_signal::{KeepAliveNotifySignal, KeepAliveNotifySignalHandle}, safe_path::SafePath};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rand::RngCore;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use sha1::{Digest, Sha1};
use uuid::Uuid;

use crate::instance::InstanceContentDirectories;

static FILE_LOCKS: Lazy<Mutex<FxHashMap<Arc<Path>, KeepAliveNotifySignalHandle>>> = Lazy::new(Default::default);
pub async fn lock_file(path: Arc<Path>) -> KeepAliveNotifySignal {
    loop {
        let occupied = match FILE_LOCKS.lock().entry(path.clone()) {
            std::collections::hash_map::Entry::Occupied(mut occupied_entry) => {
                let handle = occupied_entry.get();
                if handle.is_notified() {
                    let signal = KeepAliveNotifySignal::new();
                    occupied_entry.insert(signal.create_handle());
                    return signal;
                }
                handle.clone()
            },
            std::collections::hash_map::Entry::Vacant(vacant_entry) => {
                let signal = KeepAliveNotifySignal::new();
                vacant_entry.insert(signal.create_handle());
                return signal;
            },
        };

        occupied.await_notification().await;
    }
}

pub fn is_single_component_path_str(path: &str) -> bool {
    is_single_component_path(std::path::Path::new(path))
}

pub fn is_single_component_path(path: &Path) -> bool {
    let mut components = path.components().peekable();

    if let Some(first) = components.peek() && !matches!(first, std::path::Component::Normal(_)) {
        return false;
    }

    components.count() == 1
}

pub fn unique_name<'a>(parent: &Path, original_name: &'a str, is_dir: bool) -> Cow<'a, str> {
    if !parent.join(original_name).exists() {
        return Cow::Borrowed(original_name);
    }

    let candidate = Path::new(original_name);
    let (stem, ext) = if is_dir {
        (Cow::Borrowed(original_name), String::new())
    } else {
        let stem = candidate.file_stem().unwrap_or_default().to_string_lossy();
        let ext = candidate.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        (stem, ext)
    };

    const MAX_RETRIES: u32 = 100;
    for i in 1..MAX_RETRIES {
        let numbered = format!("{stem} ({i}){ext}");
        if !parent.join(&numbered).exists() {
            return Cow::Owned(numbered);
        }
    }

    Cow::Owned(format!("{stem} ({}){ext}", Uuid::new_v4()))
}

pub(crate) fn get_sha1_hash(path: &Path) -> std::io::Result<[u8; 20]> {
    // 256 KB reads instead of io::copy's default 8 KB: far fewer syscalls on big jars.
    let mut file = std::io::BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut hasher = Sha1::new();
    let _ = std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().try_into().expect("expected sha1 hash to be 20 bytes"))
}

pub(crate) fn check_sha1_hash(path: &Path, expected_hash: [u8; 20]) -> std::io::Result<bool> {
    let actual_hash = get_sha1_hash(path)?;
    Ok(expected_hash == actual_hash)
}

#[derive(Debug, thiserror::Error)]
pub enum IoOrSerializationError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub(crate) fn read_json<T: for <'de> Deserialize<'de>>(path: &Path) -> Result<T, IoOrSerializationError> {
    let data = std::fs::read(path)?;
    Ok(serde_json::from_slice(&data)?)
}

pub(crate) fn remove_dir_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

pub(crate) fn write_safe(path: &Path, content: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    replace_file(path, |temp| {
        let mut temp_file = std::fs::File::create(temp)?;
        temp_file.write_all(content)?;
        temp_file.flush()?;
        temp_file.sync_all()
    })
}

/// A unique path next to `path`. The file watcher ignores files ending in `.new`
pub(crate) fn temp_sibling(path: &Path) -> PathBuf {
    let mut temp = path.to_path_buf();
    temp.add_extension(format!("{}", rand::thread_rng().next_u32()));
    temp.add_extension("new");
    temp
}

/// Create a file with `create` at a temporary path, then move it over `path`.
/// The existing file is left untouched if anything fails.
fn replace_file(path: &Path, create: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let temp = temp_sibling(path);

    let result = create(&temp).and_then(|()| std::fs::rename(&temp, path));
    if result.is_err() {
        _ = std::fs::remove_file(&temp);
    }
    result
}

/// Remove a file, treating a file that is already gone as removed
pub(crate) fn remove_file_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Move a file or folder to the Recycle Bin. Windows asks the user first if it can't be recycled.
#[cfg(windows)]
pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW, SHFileOperationW}};

    // The shell doesn't support verbatim paths, and relative paths might not end up in the Recycle Bin
    let path = std::path::absolute(path)?;
    let path = match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        Some(stripped) => match stripped.strip_prefix(r"UNC\") {
            Some(unc) => PathBuf::from(format!(r"\\{unc}")),
            None => PathBuf::from(stripped),
        },
        None => path,
    };
    std::fs::symlink_metadata(&path)?;

    // The list of paths is terminated by an additional nul
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();

    let mut operation = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    // SAFETY: `from` is double nul terminated and outlives the call
    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(Error::other(format!("unable to move to the Recycle Bin, a file might be in use (code {code:#x})")));
    }
    if operation.fAnyOperationsAborted.as_bool() || path.exists() {
        return Err(Error::other("the folder was not moved to the Recycle Bin"));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn move_to_trash(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

pub(crate) fn unlucky_aux_path(id: &Option<Arc<str>>, name: &Option<Arc<str>>, path: &Path) -> Option<PathBuf> {
    let name = id.as_ref().or(name.as_ref());

    if let Some(name) = name {
        let name = name.trim_ascii();
        if !name.is_empty() {
            let mut path = path.parent()?.join(format!(".{name}"));
            path.add_extension("aux");
            path.add_extension("json");
            return Some(path);
        }
    }

    let mut new_path = path.to_path_buf();

    if let Some(extension) = new_path.extension() {
        if extension == "disabled" {
            new_path.set_extension("");
        }
    }

    let mut new_filename = OsString::new();
    new_filename.push(".");
    new_filename.push(new_path.file_name()?);
    new_path.set_file_name(new_filename);

    new_path.add_extension("aux");
    new_path.add_extension("json");

    Some(new_path)
}

pub(crate) fn unlucky_relative_aux_path(id: &Option<Arc<str>>, name: &Option<Arc<str>>, path: &SafePath) -> Option<SafePath> {
    let name = id.as_ref().or(name.as_ref());

    if let Some(name) = name {
        let name = name.trim_ascii();
        if !name.is_empty() {
            return Some(path.with_file_name(&format!(".{name}.aux.json"))?);
        }
    }

    let mut new_path = path.clone();

    if let Some(stripped) = new_path.with_stripped_extension("disabled") {
        new_path = stripped;
    }

    let mut new_filename = String::new();
    new_filename.push('.');
    new_filename.push_str(new_path.file_name()?);
    new_filename.push_str(".aux.json");
    new_path.with_file_name(&new_filename)
}

pub(crate) fn unlucky_aux_path_for_content(directories: &InstanceContentDirectories, content: &InstanceContentSummary) -> Option<PathBuf> {
    let relative = unlucky_relative_aux_path_for_content(content)?;
    Some(relative.to_path(&directories.content_folders[content.content_folder]))
}

pub(crate) fn unlucky_relative_aux_path_for_content(content: &InstanceContentSummary) -> Option<SafePath> {
    unlucky_relative_aux_path(&content.content_summary.id, &content.content_summary.name, &content.relative_path)
}

pub(crate) fn create_content_library_path(content_library_dir: &Path, expected_hash: [u8; 20], extension: Option<&str>) -> PathBuf {
    create_content_library_path_osstrext(content_library_dir, expected_hash, extension.map(OsStr::new))
}

pub(crate) fn create_content_library_path_osstrext(content_library_dir: &Path, expected_hash: [u8; 20], extension: Option<&OsStr>) -> PathBuf {
    let hash_as_str = hex::encode(expected_hash);

    let hash_folder = content_library_dir.join(&hash_as_str[..2]);
    let mut path = hash_folder.join(hash_as_str);

    if let Some(extension) = extension {
        path.set_extension(extension);
    }

    path
}

#[derive(Debug)]
pub struct FolderChanges {
    all_dirty: bool,
    paths: FxHashSet<SafePath>,
}

impl FolderChanges {
    pub fn no_changes() -> Self {
        Self { all_dirty: false, paths: Default::default() }
    }

    pub fn all_dirty() -> Self {
        Self { all_dirty: true, paths: Default::default() }
    }

    pub fn single(path: SafePath) -> Self {
        let mut paths = FxHashSet::with_capacity_and_hasher(1, Default::default());
        paths.insert(path);
        Self { all_dirty: false, paths }
    }

    pub fn is_empty(&self) -> bool {
        !self.all_dirty && self.paths.is_empty()
    }

    pub fn dirty_path(&mut self, path: SafePath) {
        if self.all_dirty {
            return;
        }
        self.paths.insert(path);
    }

    pub fn take(&mut self) -> (bool, FxHashSet<SafePath>) {
        if self.all_dirty {
            self.all_dirty = false;
            self.paths.clear();
            (true, Default::default())
        } else {
            (false, std::mem::take(&mut self.paths))
        }
    }

    pub fn dirty_all(&mut self) {
        self.all_dirty = true;
        self.paths.clear();
    }

    pub fn apply_to(self, other: &mut FolderChanges) {
        if other.all_dirty {
            return;
        }
        if self.all_dirty {
            other.all_dirty = true;
            other.paths.clear();
        } else {
            other.paths.extend(self.paths);
        }
    }

    pub fn is_all_dirty(&self) -> bool {
        self.all_dirty
    }
}

pub fn copy_content_recursive(from: &Path, to: &Path, strict: bool, progress: &dyn Fn(u64, u64)) -> std::io::Result<()> {
    let from = from.canonicalize()?;
    if !from.is_dir() {
        return Err(ErrorKind::NotADirectory.into());
    }
    if !to.is_dir() {
        return Err(ErrorKind::AlreadyExists.into());
    }

    let mut directories = Vec::new();
    let mut files = Vec::new();
    let mut internal_symlinks = Vec::new();
    let mut external_symlinks = Vec::new();
    #[cfg(windows)]
    let mut internal_junctions = Vec::new();
    #[cfg(windows)]
    let mut external_junctions = Vec::new();

    let mut total_bytes = 0;

    let mut directories_to_visit = Vec::new();
    directories_to_visit.push((from.to_path_buf(), 0));

    while let Some((directory, depth)) = directories_to_visit.pop() {
        let read_dir = std::fs::read_dir(directory)?;
        for entry in read_dir {
            let entry = entry?;
            let path = entry.path();
            let file_type = entry.file_type()?;
            let Ok(relative) = path.strip_prefix(&from) else {
                return Err(Error::new(ErrorKind::Other, format!("{path:?} is not a child of {from:?}")));
            };
            #[cfg(windows)]
            if let Ok(target) = junction::get_target(&path) {
                if let Ok(internal) = target.strip_prefix(&from) {
                    internal_junctions.push((relative.to_path_buf(), internal.to_path_buf()));
                } else {
                    external_junctions.push((relative.to_path_buf(), target));
                }
                continue;
            }
            if file_type.is_symlink() {
                let target = std::fs::read_link(&path)?;
                if let Ok(internal) = target.strip_prefix(&from) {
                    internal_symlinks.push((relative.to_path_buf(), internal.to_path_buf()));
                } else {
                    external_symlinks.push((relative.to_path_buf(), target));
                }
            } else if file_type.is_file() {
                let metadata = entry.metadata()?;
                files.push((relative.to_path_buf(), path));
                total_bytes += metadata.len();

            } else if file_type.is_dir() {
                if depth >= 256 {
                    return Err(ErrorKind::QuotaExceeded.into());
                }

                directories.push(relative.to_path_buf());
                directories_to_visit.push((path, depth+1));
            }
        }
    }
    (progress)(0, total_bytes);

    for directory in directories {
        _ = std::fs::create_dir(to.join(directory));
    }
    let mut copied_bytes = 0;
    for (relative, copy_from) in files {
        let dest = to.join(relative);
        match std::fs::copy(copy_from, dest) {
            Ok(bytes) => copied_bytes += bytes,
            Err(err) => if strict {
                return Err(err);
            },
        }
        (progress)(copied_bytes, total_bytes);
    }
    if strict && copied_bytes != total_bytes {
        return Err(Error::new(ErrorKind::Other,
            format!("Expected copy size did not match. Expected to copy {total_bytes} bytes, copied {copied_bytes} instead")));
    }
    for (relative, internal) in internal_symlinks {
        let dest = to.join(relative);
        let target = to.join(internal);
        if let Err(err) = symlink_dir_or_file(&target, &dest) && strict {
            return Err(err);
        }
    }
    for (relative, target) in external_symlinks {
        let dest = to.join(relative);
        if let Err(err) = symlink_dir_or_file(&target, &dest) && strict {
            return Err(err);
        }
    }
    #[cfg(windows)]
    for (relative, internal) in internal_junctions {
        let dest = to.join(relative);
        let target = to.join(internal);
        if let Err(err) = junction::create(&target, &dest) && strict {
            return Err(err);
        }
    }
    #[cfg(windows)]
    for (relative, target) in external_junctions {
        let dest = to.join(relative);
        if let Err(err) = junction::create(&target, &dest) && strict {
            return Err(err);
        }
    }
    Ok(())
}

pub fn symlink_dir_or_file(original: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        if !original.exists() {
            return Err(ErrorKind::NotFound.into());
        }
        std::os::unix::fs::symlink(original, link)
    }
    #[cfg(windows)]
    {
        let metadata = original.metadata()?;
        if metadata.is_dir() {
            std::os::windows::fs::symlink_dir(original, link)
        } else if metadata.is_file() {
            std::os::windows::fs::symlink_file(original, link)
        } else {
            return Err(ErrorKind::NotFound.into());
        }
    }
    #[cfg(not(any(windows, unix)))]
    compile_error!("Unsupported platform: can't symlink");
}

/// Copy a file, replacing `to` only once the copy is complete
pub fn fastcopy(from: &Path, to: &Path, reflink: bool, mut hard_link: bool) -> std::io::Result<()> {
    let mut hard_linked_temp = None;

    replace_file(to, |temp| {
        if reflink {
            let Err(err) = reflink_copy::reflink(from, temp) else {
                return Ok(());
            };

            if err.kind() == ErrorKind::CrossesDevices {
                // If the paths are on different devices, hard linking will also fail
                hard_link = false;
            }
        }

        if hard_link && std::fs::hard_link(from, temp).is_ok() {
            hard_linked_temp = Some(temp.to_path_buf());
            return Ok(());
        }

        std::fs::copy(from, temp).map(|_| ())
    })?;

    if let Some(temp) = hard_linked_temp {
        // Renaming does nothing if both paths are already links to the same file
        _ = std::fs::remove_file(temp);
    }
    Ok(())
}

pub fn rename_with_fallback_across_devices(from: &Path, to: &Path) -> std::io::Result<()> {
    // Remove empty 'to' directory to ensure consistent behaviour across unix and windows
    if let Err(err) = std::fs::remove_dir(to) && !matches!(err.kind(), ErrorKind::NotADirectory | ErrorKind::NotFound) {
        return Err(err);
    }
    if let Err(err) = std::fs::rename(from, to) {
        if err.kind() == ErrorKind::CrossesDevices {
            #[cfg(windows)]
            if let Ok(true) = junction::exists(&from) {
                // Junction points cannot be made across devices, so return the CrossesDevices error
                return Err(err);
            }
            // Obviously this is racy, but this is the best we can do
            let file_type = std::fs::symlink_metadata(from)?.file_type();
            if file_type.is_symlink() {
                let target = std::fs::read_link(from)?;
                symlink_dir_or_file(&target, to)?;
                _ = std::fs::remove_file(from);
            } else if file_type.is_dir() {
                std::fs::create_dir(to)?;
                if let Err(err) = copy_content_recursive(from, to, true, &|_, _| {}) {
                    _ = std::fs::remove_dir_all(to);
                    return Err(err);
                } else {
                    _ = std::fs::remove_dir_all(from);
                    return Ok(());
                }
            } else if file_type.is_file() {
                std::fs::copy(from, to)?;
                _ = std::fs::remove_file(from);
            } else {
                return Err(Error::new(ErrorKind::Other, format!("{from:?} is not a symlink, file or folder")));
            }
            return Ok(());
        }
        Err(err)
    } else {
        Ok(())
    }
}

/// Identifies a file with more than one hard link
#[cfg(unix)]
pub type HardLinkId = (u64, u64);
#[cfg(windows)]
pub type HardLinkId = ((u32, u32, u32), Option<(u64, [u8; 16])>);

#[cfg(unix)]
pub struct FileMetadata(std::fs::Metadata);

#[cfg(windows)]
pub struct FileMetadata {
    number_of_links: u32,
    low_precision_id: (u32, u32, u32),
    high_precision_id: Option<(u64, [u8; 16])>,
}

#[cfg(unix)]
impl FileMetadata {
    pub fn new(path: &Path) -> std::io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        if metadata.is_dir() {
            return Err(std::io::ErrorKind::IsADirectory.into());
        }
        Ok(Self(metadata))
    }

    pub fn is_same(&self, other: &FileMetadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        self.0.dev() == other.0.dev() && self.0.ino() == other.0.ino()
    }

    pub fn number_of_links(&self) -> u64 {
        use std::os::unix::fs::MetadataExt;
        self.0.nlink()
    }

    pub fn hard_link_id(&self) -> Option<HardLinkId> {
        use std::os::unix::fs::MetadataExt;
        (self.0.nlink() > 1).then(|| (self.0.dev(), self.0.ino()))
    }
}

#[cfg(windows)]
impl FileMetadata {
    pub fn new(path: &Path) -> std::io::Result<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::Storage::FileSystem::{FILE_ID_INFO, BY_HANDLE_FILE_INFORMATION};

        // Reading metadata needs no access rights, but `open` fails unless an access mode is given
        let file = std::fs::OpenOptions::new().access_mode(0).open(path)?;
        let handle = windows::Win32::Foundation::HANDLE(file.as_raw_handle());

        let mut file_info: BY_HANDLE_FILE_INFORMATION = Default::default();

        unsafe {
            windows::Win32::Storage::FileSystem::GetFileInformationByHandle(
                handle,
                &mut file_info as *mut BY_HANDLE_FILE_INFORMATION as *mut _,
            )?;
        }

        let mut metadata = Self {
            number_of_links: file_info.nNumberOfLinks,
            low_precision_id: (file_info.dwVolumeSerialNumber, file_info.nFileIndexHigh, file_info.nFileIndexLow),
            high_precision_id: None,
        };

        let mut file_id_info: FILE_ID_INFO = Default::default();
        let result = unsafe {
            windows::Win32::Storage::FileSystem::GetFileInformationByHandleEx(
                handle,
                windows::Win32::Storage::FileSystem::FileIdInfo,
                &mut file_id_info as *mut FILE_ID_INFO as *mut _,
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if result.is_ok() {
            metadata.high_precision_id = Some((file_id_info.VolumeSerialNumber, file_id_info.FileId.Identifier));
        }

        Ok(metadata)
    }

    pub fn is_same(&self, other: &FileMetadata) -> bool {
        self.low_precision_id == other.low_precision_id && self.high_precision_id == other.high_precision_id
    }

    pub fn number_of_links(&self) -> u64 {
        self.number_of_links as u64
    }

    pub fn hard_link_id(&self) -> Option<HardLinkId> {
        (self.number_of_links > 1).then_some((self.low_precision_id, self.high_precision_id))
    }
}

/// Create a unique empty folder for a test
#[cfg(test)]
pub(crate) fn test_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unlucky_launcher_test_{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file_count(dir: &Path) -> usize {
        std::fs::read_dir(dir).unwrap().count()
    }

    #[test]
    fn fastcopy_replaces_and_leaves_no_temp_files() {
        for (reflink, hard_link) in [(false, false), (true, false), (false, true), (true, true)] {
            let dir = test_dir();
            let (from, to) = (dir.join("from"), dir.join("to"));
            std::fs::write(&from, "new").unwrap();
            std::fs::write(&to, "old").unwrap();
            // The second time, both might already be links to the same file
            for _ in 0..2 {
                fastcopy(&from, &to, reflink, hard_link).unwrap();
                assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
                assert_eq!(std::fs::read_to_string(&from).unwrap(), "new");
                assert_eq!(file_count(&dir), 2);
                if hard_link && !reflink {
                    assert!(FileMetadata::new(&from).unwrap().is_same(&FileMetadata::new(&to).unwrap()));
                }
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn failed_fastcopy_keeps_the_old_file() {
        let dir = test_dir();
        let to = dir.join("to");
        std::fs::write(&to, "old").unwrap();
        assert!(fastcopy(&dir.join("missing"), &to, true, true).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "old");
        assert_eq!(file_count(&dir), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_metadata_detects_hard_links() {
        let dir = test_dir();
        let (a, b, c) = (dir.join("a"), dir.join("b"), dir.join("c"));
        std::fs::write(&a, "same").unwrap();
        std::fs::hard_link(&a, &b).unwrap();
        std::fs::write(&c, "same").unwrap();

        let (a, b, c) = (FileMetadata::new(&a).unwrap(), FileMetadata::new(&b).unwrap(), FileMetadata::new(&c).unwrap());
        assert_eq!((a.number_of_links(), c.number_of_links()), (2, 1));
        assert!(a.is_same(&b));
        assert!(!a.is_same(&c));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trashing_a_missing_folder_is_an_error() {
        let dir = test_dir();
        assert!(move_to_trash(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "leaves a folder in the Recycle Bin"]
    fn trashing_a_folder_removes_it() {
        let dir = test_dir();
        std::fs::write(dir.join("file"), "content").unwrap();
        move_to_trash(&dir.canonicalize().unwrap()).unwrap();
        assert!(!dir.exists());
    }
}
