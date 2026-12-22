use std::{collections::HashSet, io::ErrorKind, path::{Path, PathBuf}, sync::Arc};

use bridge::handle::FrontendHandle;
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::fs::IoOrSerializationError;

static REPORTER: Mutex<Option<FrontendHandle>> = Mutex::new(None);
/// Files whose last save failed, so that a repeatedly failing save is only shown once
static FAILED_SAVES: Lazy<Mutex<HashSet<Arc<Path>>>> = Lazy::new(Default::default);

/// Show problems with settings files to the user from now on
pub fn set_reporter(handle: FrontendHandle) {
    *REPORTER.lock() = Some(handle);
}

fn report(message: String) {
    log::error!("{message}");
    let handle = REPORTER.lock().clone();
    if let Some(handle) = handle {
        handle.send_error(message);
    }
}

#[derive(Debug)]
pub struct Persistent<T: Serialize + for <'de> Deserialize<'de>> {
    path: Arc<Path>,
    dirty: bool,
    /// The file on disk exists but couldn't be loaded, it must be backed up before it is overwritten
    unreadable: bool,
    data: T
}

impl<T: Serialize + for <'de> Deserialize<'de> + Default> Persistent<T> {
    pub fn load(path: Arc<Path>) -> Self {
        Self::load_or(path, T::default())
    }
}

impl<T: Serialize + for <'de> Deserialize<'de>> Persistent<T> {
    pub fn try_load(path: Arc<Path>) -> Result<Self, IoOrSerializationError> {
        let data = crate::fs::read_json(&path)?;
        Ok(Self {
            path,
            dirty: false,
            unreadable: false,
            data,
        })
    }

    pub fn load_or(path: Arc<Path>, default_value: T) -> Self {
        let mut this = Self {
            path,
            dirty: false,
            unreadable: false,
            data: default_value,
        };
        if let Err(err) = this.load_from_disk() {
            match back_up(&this.path) {
                Ok(backup) => {
                    this.unreadable = false;
                    report(format!("Unable to load {}, so default values are being used. The old file was kept as {}. ({err})",
                        this.path.display(), backup.display()));
                },
                Err(backup_err) => {
                    report(format!("Unable to load {}, so default values are being used. Changes won't be saved until the file can be read or backed up. ({err}; {backup_err})",
                        this.path.display()));
                },
            }
        }
        this
    }

    pub fn modify(&mut self, func: impl FnOnce(&mut T)) {
        if self.dirty || self.unreadable {
            _ = self.load_from_disk();
        }

        (func)(&mut self.data);

        match self.save() {
            Ok(()) => {
                self.dirty = true;
                FAILED_SAVES.lock().remove(&self.path);
            },
            Err(err) => {
                if FAILED_SAVES.lock().insert(self.path.clone()) {
                    report(format!("Unable to save {}, changes will be lost when the launcher closes: {err}", self.path.display()));
                }
            },
        }
    }

    fn save(&mut self) -> Result<(), IoOrSerializationError> {
        let bytes = serde_json::to_vec(&self.data)?;
        if self.unreadable {
            let backup = back_up(&self.path)?;
            log::warn!("{:?} was damaged, kept it as {backup:?}", self.path);
            self.unreadable = false;
        }
        crate::fs::write_safe(&self.path, &bytes)?;
        Ok(())
    }

    pub fn get(&mut self) -> &T {
        if self.dirty {
            _ = self.load_from_disk();
        }

        &self.data
    }

    #[inline(always)]
    pub fn sanity_check_path_eq(&self, path: &Path) {
        debug_assert_eq!(path, &*self.path);
    }

    #[inline(always)]
    pub fn mark_changed(&mut self, path: &Path) {
        self.sanity_check_path_eq(path);
        self.dirty = true;
    }

    /// Keeps the data in memory if the file is missing or can't be loaded
    fn load_from_disk(&mut self) -> Result<(), IoOrSerializationError> {
        self.dirty = false;
        self.unreadable = false;

        match crate::fs::read_json(&self.path) {
            Ok(data) => {
                self.data = data;
                Ok(())
            },
            Err(IoOrSerializationError::Io(err)) if err.kind() == ErrorKind::NotFound => Ok(()),
            Err(err) => {
                log::error!("Error while loading {:?}: {err:?}", self.path);
                self.unreadable = true;
                Err(err)
            },
        }
    }
}

/// Copy a damaged file next to itself, without replacing an earlier backup that has different content
fn back_up(path: &Path) -> std::io::Result<PathBuf> {
    let content = std::fs::read(path)?;
    for i in 1..100 {
        let mut backup = path.to_path_buf();
        backup.add_extension(if i == 1 { "bak".to_string() } else { format!("bak{i}") });
        match std::fs::read(&backup) {
            Ok(existing) if existing == content => return Ok(backup),
            Ok(_) => continue,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                crate::fs::write_safe(&backup, &content)?;
                return Ok(backup);
            },
            Err(_) => continue,
        }
    }
    Err(std::io::Error::new(ErrorKind::AlreadyExists, "too many backups"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::test_dir;

    type Numbers = Vec<u32>;

    #[test]
    fn damaged_file_is_backed_up_before_saving() {
        let dir = test_dir();
        let path: Arc<Path> = dir.join("config.json").into();
        std::fs::write(&path, "[1, 2,").unwrap();

        let mut config = Persistent::<Numbers>::load(path.clone());
        assert!(config.get().is_empty());
        config.modify(|v| v.push(3));

        assert_eq!(std::fs::read_to_string(dir.join("config.json.bak")).unwrap(), "[1, 2,");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[3]");

        // A second, different damaged file doesn't replace the first backup
        std::fs::write(&path, "oops").unwrap();
        config.mark_changed(&path);
        config.modify(|v| v.push(4));
        assert_eq!(std::fs::read_to_string(dir.join("config.json.bak")).unwrap(), "[1, 2,");
        assert_eq!(std::fs::read_to_string(dir.join("config.json.bak2")).unwrap(), "oops");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[3,4]");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_file_is_not_a_problem() {
        let dir = test_dir();
        let path: Arc<Path> = dir.join("config.json").into();
        let mut config = Persistent::<Numbers>::load(path.clone());
        config.modify(|v| v.push(1));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(Persistent::<Numbers>::load(path).get(), &[1]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_that_cannot_be_backed_up_is_left_alone() {
        let dir = test_dir();
        // A folder can be neither read nor backed up
        let path: Arc<Path> = dir.join("config.json").into();
        std::fs::create_dir(&path).unwrap();
        let mut config = Persistent::<Numbers>::load(path.clone());
        config.modify(|v| v.push(1));
        assert_eq!(config.get(), &[1]);
        assert!(path.is_dir());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
