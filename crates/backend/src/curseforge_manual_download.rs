use std::{path::Path, sync::{Arc, atomic::{AtomicUsize, Ordering}}};

use bridge::{handle::FrontendHandle, manual_download::{ManualCurseforgeDownload, ManualCurseforgeDownloadRequest}, message::MessageToFrontend, notify_signal::{KeepAliveNotifySignal, KeepAliveNotifySignalHandle}};
use parking_lot::RwLock;
use rustc_hash::{FxHashMap, FxHashSet};
use sha1::Sha1;
use sha2::Digest;
use tokio::sync::Notify;

use crate::{BackendState, BackendStateFileWatching, WatchTarget};

static DOWNLOAD_SESSION_ID: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Default)]
pub struct ManualCurseforgeDownloadSession(Arc<RwLock<Option<ManualCurseforgeDownloadSessionInner>>>);

pub struct ManualCurseforgeDownloadSessionInner {
    id: usize,
    file_lengths: FxHashSet<u64>,
    sent_hashes: FxHashSet<[u8; 20]>,
    remaining_files_by_hash: FxHashMap<[u8; 20], ManualCurseforgeDownload>,
    stopped_notify: Arc<Notify>,
    add_files_send: tokio::sync::mpsc::UnboundedSender<Vec<ManualCurseforgeDownload>>,
    finished_send: tokio::sync::mpsc::UnboundedSender<[u8; 20]>,
    watching_directory: Option<Arc<Path>>,
    content_library_dir: Arc<Path>,
    frontend_alive: KeepAliveNotifySignalHandle,
    file_watching: Arc<RwLock<BackendStateFileWatching>>,
    /// Notifies everyone waiting for the session once it's dropped
    backend_alive: KeepAliveNotifySignal,
}

#[derive(PartialEq, Eq)]
pub enum SessionState {
    StillActive,
    Inactive
}

fn is_in_library(content_library_dir: &Path, file: &ManualCurseforgeDownload) -> bool {
    let extension = Path::new(&*file.filename).extension();
    let path = crate::fs::create_content_library_path_osstrext(content_library_dir, file.sha1, extension);
    crate::fs::check_sha1_hash(&path, file.sha1).unwrap_or(false)
}

impl ManualCurseforgeDownloadSession {
    pub fn process_candidate(&self, source: &Path, metadata: std::fs::Metadata, id: usize, remove: bool) -> SessionState {
        if !metadata.is_file() {
            return SessionState::StillActive;
        }
        if let Some(source_extension) = source.extension() {
            if matches!(source_extension.as_encoded_bytes(), b"crdownload" | b"part" | b"tmp" | b"new") {
                return SessionState::StillActive;
            }
        }

        // Acquire lock temporarily to check file_lengths
        if let Some(inner) = &*self.0.read() {
            if inner.id != id {
                return SessionState::Inactive;
            }

            if !inner.file_lengths.contains(&metadata.len()) {
                return SessionState::StillActive;
            }
        } else {
            return SessionState::Inactive;
        }

        // Read and hash file (without lock)
        let Ok(bytes) = std::fs::read(&source) else {
            return SessionState::StillActive;
        };

        let mut hasher = Sha1::new();
        hasher.update(&bytes);
        let hash: [u8; 20] = hasher.finalize().try_into().expect("expected sha1 hash to be 20 bytes");

        // Acquire lock for the rest of the function
        let mut lock = self.0.write();
        let Some(inner) = &mut *lock else {
            return SessionState::Inactive;
        };

        if inner.id != id {
            return SessionState::Inactive;
        }

        let Some(file) = inner.remaining_files_by_hash.get(&hash) else {
            return SessionState::StillActive;
        };
        let extension = Path::new(&*file.filename).extension();
        let destination = crate::fs::create_content_library_path_osstrext(&inner.content_library_dir, hash, extension);

        // Write into content library
        if destination != source {
            if crate::fs::write_safe(&destination, &bytes).is_err() {
                return SessionState::StillActive;
            } else if remove {
                _ = std::fs::remove_file(&source);
            }
        }

        // Update state
        inner.remaining_files_by_hash.remove(&hash);
        _ = inner.finished_send.send(hash);

        if inner.remaining_files_by_hash.is_empty() {
            inner.stop();
            *lock = None;

            SessionState::Inactive
        } else {
            SessionState::StillActive
        }
    }

    /// Asks the user for `files` and waits until they have them all or skip the rest.
    /// If they're already being asked for other files, these are added to that list.
    pub async fn start(&self, files: Vec<ManualCurseforgeDownload>, backend: &BackendState) {
        self.run(files, backend.directories.content_library_dir.clone(), backend.file_watching.clone(), &backend.send).await;
    }

    async fn run(
        &self,
        files: Vec<ManualCurseforgeDownload>,
        content_library_dir: Arc<Path>,
        file_watching: Arc<RwLock<BackendStateFileWatching>>,
        send: &FrontendHandle,
    ) {
        if files.is_empty() {
            return;
        }

        // Only ask for files that aren't in the content library yet
        let library = content_library_dir.clone();
        let files = tokio::task::spawn_blocking(move || {
            let mut files = files;
            files.retain(|file| !is_in_library(&library, file));
            files
        }).await.unwrap();
        if files.is_empty() {
            return;
        }

        let id = DOWNLOAD_SESSION_ID.fetch_add(1, Ordering::Relaxed);

        let session = 'session: {
            let mut session_write = self.0.write();
            if let Some(existing) = &mut *session_write {
                if existing.add_files(&files) {
                    // The new files might have been downloaded before the session asked for them
                    if let Some(directory) = existing.watching_directory.clone() {
                        self.check_existing_files(directory, existing.id);
                    }
                    break 'session Err(existing.backend_alive.create_handle());
                }

                // The dialog has just been closed, so the files need a new one
                existing.stop();
            }

            let files: Arc<[ManualCurseforgeDownload]> = files.into();
            let (add_files_send, add_files_recv) = tokio::sync::mpsc::unbounded_channel();
            let (finished_send, finished_recv) = tokio::sync::mpsc::unbounded_channel();
            let (download_dir_send, download_dir_recv) = tokio::sync::oneshot::channel();

            let frontend_keep_alive = KeepAliveNotifySignal::new();
            let backend_keep_alive = KeepAliveNotifySignal::new();
            let frontend_alive = frontend_keep_alive.create_handle();
            let backend_alive = backend_keep_alive.create_handle();

            let mut file_lengths = FxHashSet::default();
            let mut sent_hashes = FxHashSet::default();
            let mut remaining_files_by_hash = FxHashMap::default();

            for file in files.iter() {
                file_lengths.insert(file.size);
                sent_hashes.insert(file.sha1);
                remaining_files_by_hash.insert(file.sha1, file.clone());
            }

            let session = ManualCurseforgeDownloadSessionInner {
                id,
                file_lengths,
                sent_hashes,
                remaining_files_by_hash,
                stopped_notify: Arc::new(Notify::default()),
                add_files_send,
                finished_send,
                watching_directory: None,
                content_library_dir,
                frontend_alive: frontend_alive.clone(),
                file_watching,
                backend_alive: backend_keep_alive,
            };

            *session_write = Some(session);

            send.send(MessageToFrontend::ManualCurseforgeDownloadsRequired {
                request: ManualCurseforgeDownloadRequest {
                    initial_files: files,
                    download_dir_send,
                    add_files_recv,
                    finished_recv,
                    frontend_alive: frontend_keep_alive,
                    backend_alive,
                },
            });

            Ok((download_dir_recv, frontend_alive))
        };

        let (download_dir_recv, frontend_alive) = match session {
            Ok(session) => session,
            Err(joined_session) => {
                joined_session.await_notification().await;
                return;
            },
        };

        // Wait for frontend to confirm download directory
        let download_dir = tokio::select! {
            download_dir = download_dir_recv => {
                download_dir.ok()
            },
            _ = frontend_alive.await_notification() => {
                None
            }
        };

        let (frontend_alive, stopped_notify) = {
            let mut lock = self.0.write();
            let Some(inner) = &mut *lock else {
                return;
            };

            if inner.id != id {
                return;
            }

            let Some(download_dir) = download_dir else {
                *lock = None;
                return;
            };

            if !download_dir.is_dir() {
                *lock = None;
                return;
            }

            // Start watching downloads directory for changes
            inner.file_watching.write().watch_filesystem(download_dir.clone(), WatchTarget::ManualCurseForgeDownloadDirectory { session_id: id });
            inner.watching_directory = Some(download_dir.clone());

            self.check_existing_files(download_dir, id);

            (inner.frontend_alive.clone(), inner.stopped_notify.clone())
        };

        tokio::select! {
            _ = frontend_alive.await_notification() => {},
            _ = stopped_notify.notified() => {}
        }

        let mut lock = self.0.write();
        let Some(inner) = &mut *lock else {
            return;
        };

        if inner.id != id {
            return;
        }

        inner.stop();
        *lock = None;
    }

    /// Checks files that are already in the downloads directory
    fn check_existing_files(&self, download_dir: Arc<Path>, id: usize) {
        let session = self.clone();
        tokio::task::spawn_blocking(move || {
            let Ok(mut read_dir) = std::fs::read_dir(&download_dir) else {
                return;
            };
            while let Some(Ok(entry)) = read_dir.next() {
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };

                if session.process_candidate(&entry.path(), metadata, id, false) == SessionState::Inactive {
                    break;
                }
            }
        });
    }
}

impl ManualCurseforgeDownloadSessionInner {
    /// Adds the files that weren't asked for yet. Returns false if the dialog is gone.
    fn add_files(&mut self, files: &[ManualCurseforgeDownload]) -> bool {
        if self.frontend_alive.is_notified() {
            return false;
        }

        let new_files: Vec<_> = files.iter().filter(|file| !self.sent_hashes.contains(&file.sha1)).cloned().collect();
        if new_files.is_empty() {
            return true;
        }

        if self.add_files_send.send(new_files.clone()).is_err() {
            return false;
        }

        for file in new_files {
            self.file_lengths.insert(file.size);
            self.sent_hashes.insert(file.sha1);
            self.remaining_files_by_hash.insert(file.sha1, file);
        }
        true
    }

    pub fn stop(&mut self) {
        if let Some(watch) = self.watching_directory.take() {
            let mut file_watching = self.file_watching.write();
            if let Some(WatchTarget::ManualCurseForgeDownloadDirectory { session_id }) = file_watching.get_target(&watch) {
                if *session_id == self.id {
                    file_watching.remove(&watch);
                }
            }
        }
        self.stopped_notify.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn file(name: &str, content: &[u8]) -> ManualCurseforgeDownload {
        ManualCurseforgeDownload {
            project_id: 1,
            file_id: 1,
            name: name.into(),
            filename: name.into(),
            sha1: Sha1::digest(content).into(),
            size: content.len() as u64,
            page_url: "".into(),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn second_import_joins_the_open_dialog() {
        let root = std::env::temp_dir().join(format!("unlucky-manual-download-test-{}", uuid::Uuid::new_v4()));
        let downloads = root.join("downloads");
        let library: Arc<Path> = root.join("library").into();
        std::fs::create_dir_all(&downloads).unwrap();
        // The second pack's file is already downloaded when its import starts
        std::fs::write(downloads.join("second.jar"), b"second pack").unwrap();

        let watcher = notify_debouncer_full::new_debouncer(Duration::from_millis(100), None, |_| {}).unwrap();
        let file_watching = Arc::new(RwLock::new(BackendStateFileWatching::new(watcher)));
        let (_backend_recv, _backend_send, mut frontend_recv, send) = bridge::handle::create_pair();
        let session = ManualCurseforgeDownloadSession::default();

        let import = |file: ManualCurseforgeDownload| {
            let (session, library, file_watching, send) = (session.clone(), library.clone(), file_watching.clone(), send.clone());
            tokio::spawn(async move { session.run(vec![file], library, file_watching, &send).await })
        };

        // Writing to a busy disk can take tens of seconds
        let timeout = Duration::from_secs(120);
        let (first_file, second_file) = (file("first.jar", b"first"), file("second.jar", b"second pack"));

        let first = import(first_file.clone());
        let message = tokio::time::timeout(timeout, frontend_recv.recv()).await.unwrap().unwrap();
        let MessageToFrontend::ManualCurseforgeDownloadsRequired { mut request } = message else {
            panic!("expected a request for manual downloads");
        };
        assert_eq!(request.initial_files.len(), 1);
        request.download_dir_send.send(downloads.as_path().into()).unwrap();
        tokio::time::timeout(timeout, async {
            while session.0.read().as_ref().unwrap().watching_directory.is_none() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }).await.unwrap();

        let second = import(second_file.clone());
        let added = tokio::time::timeout(timeout, request.add_files_recv.recv()).await.unwrap().unwrap();
        assert_eq!(added.iter().map(|file| file.sha1).collect::<Vec<_>>(), [second_file.sha1]);
        let finished = tokio::time::timeout(timeout, request.finished_recv.recv()).await.unwrap().unwrap();
        assert_eq!(finished, second_file.sha1);
        assert!(is_in_library(&library, &second_file));
        assert!(!first.is_finished() && !second.is_finished());

        let id = session.0.read().as_ref().unwrap().id;
        let path = downloads.join("first.jar");
        std::fs::write(&path, b"first").unwrap();
        session.process_candidate(&path, std::fs::metadata(&path).unwrap(), id, false);

        tokio::time::timeout(timeout, async { first.await.unwrap(); second.await.unwrap(); }).await.unwrap();
        assert!(is_in_library(&library, &first_file));
        assert!(session.0.read().is_none());

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn import_after_closing_the_dialog_asks_again() {
        let library: Arc<Path> = std::env::temp_dir().join(format!("unlucky-manual-download-test-{}", uuid::Uuid::new_v4())).into();
        let watcher = notify_debouncer_full::new_debouncer(Duration::from_millis(100), None, |_| {}).unwrap();
        let file_watching = Arc::new(RwLock::new(BackendStateFileWatching::new(watcher)));
        let (_backend_recv, _backend_send, mut frontend_recv, send) = bridge::handle::create_pair();
        let session = ManualCurseforgeDownloadSession::default();
        let timeout = Duration::from_secs(120);

        for name in ["first.jar", "second.jar"] {
            let file = file(name, name.as_bytes());
            let import = {
                let (session, library, file_watching, send, file) = (session.clone(), library.clone(), file_watching.clone(), send.clone(), file.clone());
                tokio::spawn(async move { session.run(vec![file], library, file_watching, &send).await })
            };

            let message = tokio::time::timeout(timeout, frontend_recv.recv()).await.unwrap().unwrap();
            let MessageToFrontend::ManualCurseforgeDownloadsRequired { request } = message else {
                panic!("expected a request for manual downloads");
            };
            assert_eq!(request.initial_files[0].sha1, file.sha1);

            // Nothing can be added to a closed dialog, even before the session notices
            drop(request);
            assert!(!session.0.write().as_mut().unwrap().add_files(&[file]));
            tokio::time::timeout(timeout, import).await.unwrap().unwrap();
        }
        assert!(session.0.read().is_none());
    }
}
