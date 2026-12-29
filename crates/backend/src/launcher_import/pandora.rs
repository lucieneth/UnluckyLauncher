//! Imports instances from PandoraLauncher, which this launcher is a fork of. Its instances have the same layout as ours

use std::{io::{Error, ErrorKind, Result}, path::{Path, PathBuf}, sync::Arc};

use bridge::{import::ImportFromOtherLauncherJob, modal_action::{ModalAction, ProgressTrackerFinishType}};
use schema::instance::InstanceConfiguration;

use crate::BackendState;

const INFO_NAME: &str = "info_v1.json";
/// Where the user's mods are while the game runs, the mods folder only has a copy for that session
const ORIGINAL_MODS_NAME: &str = "original_mods";
const MAX_DEPTH: usize = 256;

pub fn get_import_job(path: Arc<Path>) -> Option<ImportFromOtherLauncherJob> {
    let paths = super::collect_subfolders_matching(&path.join("instances"), &|path| path.join(INFO_NAME).is_file());
    if paths.is_empty() && !path.join("contentlibrary").is_dir() {
        return None;
    }
    Some(ImportFromOtherLauncherJob {
        import_accounts: false,
        paths,
        root: path,
    })
}

pub fn import_from_pandora(backend: &BackendState, import_job: ImportFromOtherLauncherJob, modal_action: ModalAction) {
    let all_tracker = modal_action.push_tracker("Importing instances".into());
    all_tracker.set_total(import_job.paths.len());

    // Has to be known before the instances load, so that their mods can be updated
    backend.mod_metadata_manager.add_missing_content_sources(&import_job.root.join("contentmeta"));

    let check_cancel = || match modal_action.has_requested_cancel() {
        true => Err(Error::from(ErrorKind::Interrupted)),
        false => Ok(()),
    };

    let mut errors = Vec::new();
    for folder in &import_job.paths {
        if modal_action.has_requested_cancel() {
            break;
        }
        let Some(filename) = folder.file_name() else {
            continue;
        };
        let name = filename.to_string_lossy();
        let tracker = modal_action.push_tracker(format!("Importing {name}").into());

        let result = import_instance(
            folder,
            &import_job.root,
            &backend.directories.instances_dir.join(filename),
            &|configuration| {
                // Accounts aren't imported
                if let Some(account) = configuration.preferred_account
                    && !backend.account_info.write().get().accounts.contains_key(&account)
                {
                    configuration.preferred_account = None;
                }
            },
            &|done, total| {
                tracker.set_total(total);
                tracker.set_count(done);
            },
            &check_cancel,
        );

        tracker.set_finished(match result {
            Ok(()) => ProgressTrackerFinishType::Fast,
            Err(_) => ProgressTrackerFinishType::Error,
        });
        if let Err(err) = result && !modal_action.has_requested_cancel() {
            log::error!("Unable to import {folder:?} from Pandora: {err}");
            errors.push(format!("Unable to import {name}: {err}"));
        }
        all_tracker.add_count(1);
    }

    all_tracker.set_finished(ProgressTrackerFinishType::from_err(!errors.is_empty()));
    if errors.is_empty() {
        modal_action.set_finished();
    } else {
        modal_action.set_finished_with_error(errors.join("\n").into());
    }
}

/// Copies one instance. If it fails, nothing is left behind in `dest`. Never changes `source`
fn import_instance(
    source: &Path,
    pandora_root: &Path,
    dest: &Path,
    adjust: &dyn Fn(&mut InstanceConfiguration),
    progress: &dyn Fn(usize, usize),
    check_cancel: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let info_path = source.join(INFO_NAME);
    let info = std::fs::read(&info_path).map_err(|err| describe(&info_path, err))?;
    let mut configuration = serde_json::from_slice::<InstanceConfiguration>(&info).map_err(|err| describe(&info_path, err.into()))?;
    adjust(&mut configuration);
    let info = serde_json::to_vec(&configuration)?;

    let mut plan = CopyPlan {
        instance: source.canonicalize().map_err(|err| describe(source, err))?,
        pandora_root: pandora_root.canonicalize().map_err(|err| describe(pandora_root, err))?,
        original_mods: source.join(ORIGINAL_MODS_NAME),
        directories: Vec::new(),
        files: Vec::new(),
        links: Vec::new(),
    };
    plan.add_directory(source, Path::new(""), &mut Vec::new(), check_cancel)?;

    // Fails if it exists, so that cleaning up can only ever delete what was made here
    std::fs::create_dir(dest).map_err(|err| describe(dest, err))?;

    let result = plan.copy_to(dest, progress, check_cancel)
        // Written last, the launcher only loads the instance once this exists
        .and_then(|()| crate::fs::write_safe(&dest.join(INFO_NAME), &info));
    if result.is_err() && let Err(err) = std::fs::remove_dir_all(dest) {
        log::error!("Unable to remove the partly imported instance {dest:?}: {err}");
    }
    result
}

struct CopyPlan {
    /// Canonical, to compare the targets of links with
    instance: PathBuf,
    pandora_root: PathBuf,
    original_mods: PathBuf,
    directories: Vec<PathBuf>,
    files: Vec<(PathBuf, PathBuf)>,
    links: Vec<Link>,
}

struct Link {
    relative: PathBuf,
    target: LinkTarget,
}

enum LinkTarget {
    /// Relative to the instance
    Internal(PathBuf),
    External(PathBuf),
}

impl CopyPlan {
    /// `parents` are the canonical folders being visited, so that links can't lead in a circle
    fn add_directory(&mut self, directory: &Path, relative: &Path, parents: &mut Vec<PathBuf>, check_cancel: &dyn Fn() -> Result<()>) -> Result<()> {
        check_cancel()?;
        let canonical = directory.canonicalize().map_err(|err| describe(directory, err))?;
        if parents.contains(&canonical) {
            log::warn!("Not importing {directory:?}, it links to a folder that it is in");
            return Ok(());
        }
        if parents.len() >= MAX_DEPTH {
            return Err(describe(directory, ErrorKind::QuotaExceeded.into()));
        }
        parents.push(canonical);

        let mods = Path::new(".minecraft").join("mods");
        let original_mods = self.original_mods.is_dir();
        let is_root = relative.as_os_str().is_empty();
        if !is_root {
            self.directories.push(relative.to_path_buf());
        }

        for entry in std::fs::read_dir(directory).map_err(|err| describe(directory, err))? {
            let entry = entry.map_err(|err| describe(directory, err))?;
            let name = entry.file_name();
            if is_root && (name == INFO_NAME || name == ORIGINAL_MODS_NAME || name == crate::mods_session::KEPT_NAME) {
                continue;
            }

            let entry_relative = relative.join(&name);
            if original_mods && entry_relative == mods {
                continue;
            }
            self.add_entry(entry.path(), entry_relative, parents, check_cancel)?;
        }

        if original_mods && relative == Path::new(".minecraft") {
            self.add_entry(self.original_mods.clone(), mods, parents, check_cancel)?;
        }

        parents.pop();
        Ok(())
    }

    fn add_entry(&mut self, path: PathBuf, relative: PathBuf, parents: &mut Vec<PathBuf>, check_cancel: &dyn Fn() -> Result<()>) -> Result<()> {
        if let Some(target) = link_target(&path).map_err(|err| describe(&path, err))? {
            let Ok(canonical) = path.canonicalize() else {
                log::warn!("Not importing {path:?}, it links to {target:?} which doesn't exist");
                return Ok(());
            };
            if let Ok(internal) = canonical.strip_prefix(&self.instance) {
                self.links.push(Link { relative, target: LinkTarget::Internal(internal.to_path_buf()) });
                return Ok(());
            }
            if !canonical.starts_with(&self.pandora_root) {
                self.links.push(Link { relative, target: LinkTarget::External(target) });
                return Ok(());
            }
            // Folders synced between Pandora's instances. The imported instance gets its own copy,
            // otherwise it would break when Pandora is removed
        }

        let metadata = path.metadata().map_err(|err| describe(&path, err))?;
        if metadata.is_dir() {
            self.add_directory(&path, &relative, parents, check_cancel)?;
        } else if metadata.is_file() {
            self.files.push((path, relative));
        }
        Ok(())
    }

    fn copy_to(&self, dest: &Path, progress: &dyn Fn(usize, usize), check_cancel: &dyn Fn() -> Result<()>) -> Result<()> {
        for relative in &self.directories {
            let path = dest.join(relative);
            std::fs::create_dir(&path).map_err(|err| describe(&path, err))?;
        }

        let total = self.files.len();
        progress(0, total);
        let mut buf = vec![0_u8; 128 * 1024];
        for (index, (from, relative)) in self.files.iter().enumerate() {
            crate::duplicate::copy_file(from, &dest.join(relative), &mut buf, check_cancel).map_err(|err| describe(from, err))?;
            progress(index + 1, total);
        }

        for link in &self.links {
            check_cancel()?;
            let target = match &link.target {
                LinkTarget::Internal(internal) => dest.join(internal),
                LinkTarget::External(target) => target.clone(),
            };
            let path = dest.join(&link.relative);
            create_link(&target, &path, &mut buf, check_cancel).map_err(|err| describe(&target, err))?;
        }
        Ok(())
    }
}

/// Where a symlink or junction leads, or None if the path isn't one
fn link_target(path: &Path) -> Result<Option<PathBuf>> {
    #[cfg(windows)]
    if let Ok(target) = junction::get_target(path) {
        return Ok(Some(target));
    }
    if !path.symlink_metadata()?.is_symlink() {
        return Ok(None);
    }
    let target = std::fs::read_link(path)?;
    Ok(Some(match path.parent() {
        Some(parent) => parent.join(target),
        None => target,
    }))
}

fn create_link(target: &Path, link: &Path, buf: &mut [u8], check_cancel: &dyn Fn() -> Result<()>) -> Result<()> {
    // Windows allows junctions to everyone, but symlinks only to some
    #[cfg(windows)]
    if target.is_dir() {
        return junction::create(target, link);
    }
    if crate::fs::symlink_dir_or_file(target, link).is_ok() {
        return Ok(());
    }
    if target.is_file() {
        return crate::duplicate::copy_file(target, link, buf, check_cancel).map(|_| ());
    }
    Err(ErrorKind::Unsupported.into())
}

fn describe(path: &Path, err: Error) -> Error {
    Error::new(err.kind(), format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = r#"{"minecraft_version":"1.21.1","loader":"Fabric","memory":{"enabled":true,"min":2048,"max":4096}}"#;

    struct Setup {
        dir: PathBuf,
        pandora: PathBuf,
        source: PathBuf,
        dest: PathBuf,
    }

    fn write(path: &Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(path: PathBuf) -> String {
        std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path:?}: {err}"))
    }

    fn link_dir(target: &Path, link: &Path) {
        create_link(target, link, &mut [0; 16], &|| Ok(())).unwrap();
    }

    fn setup() -> Setup {
        let dir = crate::fs::test_dir();
        let pandora = dir.join("PandoraLauncher");
        let source = pandora.join("instances/Pack");
        write(&source.join(INFO_NAME), INFO);
        write(&source.join("icon.png"), "icon");
        write(&source.join(".minecraft/mods/a.jar"), "a");
        write(&source.join(".minecraft/config/nested/a.txt"), "config");
        let dest = dir.join("UnluckyLauncher/instances/Pack");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        Setup { dir, pandora, source, dest }
    }

    fn import(s: &Setup) -> Result<()> {
        import_instance(&s.source, &s.pandora, &s.dest, &|_| {}, &|_, _| {}, &|| Ok(()))
    }

    #[test]
    fn finds_instances() {
        let s = setup();
        std::fs::create_dir_all(s.pandora.join("instances/not_an_instance")).unwrap();
        let job = get_import_job(s.pandora.clone().into()).unwrap();
        assert_eq!(job.paths, [Arc::from(s.source.as_path())]);
        assert!(!job.import_accounts);
        assert!(get_import_job(s.dir.into()).is_none());
    }

    #[test]
    fn copies_everything_with_its_time() {
        let s = setup();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        let config = s.source.join(".minecraft/config/nested/a.txt");
        std::fs::File::options().write(true).open(&config).unwrap().set_modified(old).unwrap();

        import(&s).unwrap();

        assert_eq!(read(s.dest.join("icon.png")), "icon");
        assert_eq!(read(s.dest.join(".minecraft/mods/a.jar")), "a");
        let copied = s.dest.join(".minecraft/config/nested/a.txt");
        assert_eq!(copied.metadata().unwrap().modified().unwrap(), old);
        assert_eq!(read(copied), "config");
        let info: InstanceConfiguration = serde_json::from_str(&read(s.dest.join(INFO_NAME))).unwrap();
        assert_eq!(info.minecraft_version.as_str(), "1.21.1");
        assert_eq!(info.memory.unwrap().max, 4096);
        assert_eq!(read(s.source.join(INFO_NAME)), INFO);
    }

    #[test]
    fn synced_folders_become_own_copies() {
        let s = setup();
        let synced = s.pandora.join("synced/saves");
        write(&synced.join("World/level.dat"), "world");
        // Would never end if it was followed
        link_dir(&synced, &synced.join("World/loop"));
        link_dir(&synced, &s.source.join(".minecraft/saves"));

        import(&s).unwrap();

        let saves = s.dest.join(".minecraft/saves");
        assert!(link_target(&saves).unwrap().is_none());
        write(&saves.join("World/level.dat"), "changed");
        assert_eq!(read(synced.join("World/level.dat")), "world");
        assert!(link_target(&s.source.join(".minecraft/saves")).unwrap().is_some());
    }

    #[test]
    fn other_links_stay_links() {
        let s = setup();
        let outside = s.dir.join("shared_packs");
        write(&outside.join("pack.zip"), "pack");
        link_dir(&outside, &s.source.join(".minecraft/resourcepacks"));
        link_dir(&s.source.join(".minecraft/config"), &s.source.join(".minecraft/config_link"));
        let gone = s.dir.join("gone");
        std::fs::create_dir(&gone).unwrap();
        link_dir(&gone, &s.source.join(".minecraft/broken"));
        std::fs::remove_dir(&gone).unwrap();

        import(&s).unwrap();

        let packs = s.dest.join(".minecraft/resourcepacks");
        assert!(link_target(&packs).unwrap().is_some());
        assert_eq!(packs.canonicalize().unwrap(), outside.canonicalize().unwrap());
        assert_eq!(
            s.dest.join(".minecraft/config_link").canonicalize().unwrap(),
            s.dest.join(".minecraft/config").canonicalize().unwrap(),
        );
        assert!(s.dest.join(".minecraft/broken").symlink_metadata().is_err());
    }

    #[test]
    fn takes_the_users_mods_of_an_unfinished_session() {
        let s = setup();
        write(&s.source.join("original_mods/mine.jar"), "mine");

        import(&s).unwrap();

        assert_eq!(read(s.dest.join(".minecraft/mods/mine.jar")), "mine");
        assert!(!s.dest.join(".minecraft/mods/a.jar").exists());
        assert!(!s.dest.join(ORIGINAL_MODS_NAME).exists());

        // Also when it stopped before the folder for the session was made
        std::fs::remove_dir_all(&s.dest).unwrap();
        std::fs::remove_dir_all(s.source.join(".minecraft/mods")).unwrap();
        import(&s).unwrap();
        assert_eq!(read(s.dest.join(".minecraft/mods/mine.jar")), "mine");
    }

    #[test]
    fn existing_instance_is_left_alone() {
        let s = setup();
        write(&s.dest.join("mine.txt"), "mine");
        assert_eq!(import(&s).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read_dir(&s.dest).unwrap().count(), 1);
    }

    #[test]
    fn nothing_is_left_after_cancelling() {
        let s = setup();
        let copied = std::cell::Cell::new(0);
        let result = import_instance(&s.source, &s.pandora, &s.dest, &|_| {}, &|done, _| copied.set(done), &|| {
            match copied.get() {
                0 => Ok(()),
                _ => Err(ErrorKind::Interrupted.into()),
            }
        });
        assert!(result.is_err());
        assert_eq!(copied.get(), 1);
        assert!(!s.dest.exists());
        assert_eq!(read(s.source.join(".minecraft/mods/a.jar")), "a");
    }

    #[test]
    fn unreadable_configuration_is_reported() {
        let s = setup();
        write(&s.source.join(INFO_NAME), "{");
        assert!(import(&s).unwrap_err().to_string().contains(INFO_NAME));
        assert!(!s.dest.exists());
    }
}
