use std::{borrow::Cow, collections::BTreeMap, ffi::{OsStr, OsString}, io::{Error, ErrorKind, PipeReader, PipeWriter}, path::{Path, PathBuf}, sync::Arc};

#[cfg(target_os = "macos")]
use crate::unix::unix_helpers::RawStringVec;
use crate::{process::UnluckyProcess, spawner::SpawnType};

#[derive(Debug)]
pub struct UnluckyCommand {
    pub(crate) executable: UnluckyArg,
    pub(crate) args: Vec<UnluckyArg>,
    pub(crate) inherit_env: Option<fn(&OsStr) -> bool>,
    pub(crate) env: BTreeMap<UnluckyArg, UnluckyArg>,
    pub(crate) current_dir: Option<PathBuf>,
    pub(crate) stdin: UnluckyStdioWriteMode,
    pub(crate) stdout: UnluckyStdioReadMode,
    pub(crate) stderr: UnluckyStdioReadMode,
    #[cfg(windows)]
    pub(crate) force_feedback: bool,
    #[cfg(unix)]
    pub(crate) pass_fds: Vec<std::os::fd::OwnedFd>,
    #[cfg(target_os = "macos")]
    pub(crate) sandbox_profile: Option<std::ffi::CString>,
    #[cfg(target_os = "macos")]
    pub(crate) sandbox_params: Option<RawStringVec>,
}

impl UnluckyCommand {
    pub fn new(executable: impl Into<UnluckyArg>) -> Self {
        let executable = executable.into();
        assert!(!executable.0.is_empty());
        Self {
            executable,
            args: Vec::new(),
            inherit_env: None,
            env: BTreeMap::default(),
            current_dir: None,
            stdin: Default::default(),
            stdout: Default::default(),
            stderr: Default::default(),
            #[cfg(windows)]
            force_feedback: false,
            #[cfg(unix)]
            pass_fds: Default::default(),
            #[cfg(target_os = "macos")]
            sandbox_profile: None,
            #[cfg(target_os = "macos")]
            sandbox_params: None,
        }
    }

    pub fn arg(&mut self, arg: impl Into<UnluckyArg>) {
        self.args.push(arg.into());
    }

    pub fn env(&mut self, k: impl Into<UnluckyArg>, v: impl Into<UnluckyArg>) {
        self.env.insert(k.into(), v.into());
    }

    pub fn current_dir(&mut self, current_dir: &Path) {
        self.current_dir = Some(current_dir.to_path_buf());
    }

    pub fn stdin(&mut self, stdin: UnluckyStdioWriteMode) {
        self.stdin = stdin;
    }

    pub fn stdout(&mut self, stdout: UnluckyStdioReadMode) {
        self.stdout = stdout;
    }

    pub fn stderr(&mut self, stderr: UnluckyStdioReadMode) {
        self.stderr = stderr;
    }

    #[cfg(windows)]
    pub fn force_feedback(&mut self, force_feedback: bool) {
        self.force_feedback = force_feedback;
    }

    pub async fn spawn(self) -> std::io::Result<UnluckyChild> {
        crate::spawner::spawn(self, SpawnType::Normal)
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "spawning thread has shutdown"))
            .flatten()
    }

    pub async fn spawn_elevated(self) -> std::io::Result<UnluckyProcess> {
        crate::spawner::spawn(self, SpawnType::Elevated)
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "spawning thread has shutdown"))
            .flatten()
            .map(|child| child.process)
    }

    pub async fn spawn_sandboxed(self, sandbox: UnluckySandbox) -> std::io::Result<UnluckyChild> {
        crate::spawner::spawn(self, SpawnType::Sandboxed(sandbox))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "spawning thread has shutdown"))
            .flatten()
    }

    pub(crate) fn resolve_executable_path(&self) -> std::io::Result<PathBuf> {
        let path = Path::new(&self.executable.0);
        let path = if path.components().count() > 1 {
            let Ok(path) = path.canonicalize() else {
                return Err(Error::new(ErrorKind::NotFound, "executable file doesn't exist"));
            };
            path
        } else if let Some(path) = crate::path_cache::get_command_path(&self.executable.0) {
            path.to_path_buf()
        } else {
            return Err(Error::new(ErrorKind::NotFound, "unable to resolve executable"));
        };

        debug_assert!(path.is_absolute());

        #[cfg(windows)]
        {
            // Try to remove the \\?\ verbatim path prefix since it can break some applications
            let encoded_bytes = path.as_os_str().as_encoded_bytes();
            if let Some(rest) = encoded_bytes.strip_prefix(b"\\\\?\\") {
                return Ok(PathBuf::from(unsafe { OsStr::from_encoded_bytes_unchecked(&rest) }));
            }
        }

        Ok(path)
    }

    pub(crate) fn take_final_env(&mut self) -> BTreeMap<UnluckyArg, UnluckyArg> {
        if let Some(inherit_env) = self.inherit_env {
            for (k, v) in std::env::vars_os() {
                let k: UnluckyArg = k.into();
                if self.env.contains_key(&k) {
                    continue;
                }
                if !(inherit_env)(&k.0) {
                    continue;
                }
                self.env.insert(k, v.into());
            }
        } else {
            for (k, v) in std::env::vars_os() {
                let k: UnluckyArg = k.into();
                if self.env.contains_key(&k) {
                    continue;
                }
                self.env.insert(k, v.into());
            }
        }
        std::mem::take(&mut self.env)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnluckyStdioReadMode {
    Null,
    #[default]
    Inherit,
    Pipe,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnluckyStdioWriteMode {
    #[default]
    Null,
    Inherit,
    Pipe,
}

#[derive(Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub struct UnluckyArg(pub(crate) Cow<'static, OsStr>);

impl From<&'static str> for UnluckyArg {
    fn from(value: &'static str) -> Self {
        UnluckyArg(Cow::Borrowed(OsStr::new(value)))
    }
}

impl From<&'static OsStr> for UnluckyArg {
    fn from(value: &'static OsStr) -> Self {
        UnluckyArg(Cow::Borrowed(value))
    }
}

impl From<OsString> for UnluckyArg {
    fn from(value: OsString) -> Self {
        UnluckyArg(Cow::Owned(value))
    }
}

impl From<String> for UnluckyArg {
    fn from(value: String) -> Self {
        UnluckyArg(Cow::Owned(value.into()))
    }
}

impl From<PathBuf> for UnluckyArg {
    fn from(value: PathBuf) -> Self {
        UnluckyArg(Cow::Owned(value.into_os_string()))
    }
}

pub struct UnluckySandbox {
    pub allow_read: Vec<Arc<Path>>,
    pub allow_write: Vec<Arc<Path>>,
    pub is_jvm: bool,

    pub grant_network_access: bool,

    #[cfg(target_os = "linux")]
    pub sandbox_dir: Arc<Path>,
    #[cfg(windows)]
    pub name: Arc<OsStr>,
    #[cfg(windows)]
    pub description: Arc<OsStr>,
    #[cfg(windows)]
    pub self_elevate_for_acl_arg: Option<UnluckyArg>,
    #[cfg(windows)]
    pub grant_winsta_writeattributes: bool,
}

#[derive(Debug)]
pub struct UnluckyChild {
    pub process: UnluckyProcess,
    pub stdin: Option<PipeWriter>,
    pub stdout: Option<PipeReader>,
    pub stderr: Option<PipeReader>,
}
