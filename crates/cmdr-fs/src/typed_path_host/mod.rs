//! The typed-path resolver's host over real volumes: which volume holds a path is the caller's answer (the app's
//! registry, one volume a caller picked, a test's), and every question to one runs under one deadline, so a hung
//! mount refuses instead of blocking.

mod long_names;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use crate::app_path::{AppPath, AppPathBuf, PathFlavor};
use crate::deadline::{Deadline, timeout_detached_within};
use crate::go_to_path::{FoundKind, GoToHost};
use crate::typed_path::{TypedBy, TypedPath, TypedPathHost, TypedPathRefusal, resolve_typed_with};
use crate::volume::{Volume, VolumeError};

/// One resolve's whole budget, every `..` and stat inside it sharing it (the 2 s read tier): the inner layer of the
/// two-layer timeout, under the frontend's race, so the refusal is ours and typed.
pub const RESOLVE_DEADLINE: Duration = Duration::from_secs(2);

/// Which volume holds a path: the registry in the app, a fixed volume in a test.
type VolumeFor = dyn Fn(&AppPath) -> Option<Arc<dyn Volume>> + Send + Sync;

/// Whether a file is an archive Cmdr browses as a folder.
type IsArchive = dyn Fn(&AppPath) -> bool + Send + Sync;

/// The app as `crate::typed_path` and `crate::go_to_path` ask it, for ONE resolve.
pub struct AppHost {
    volume_for: Box<VolumeFor>,
    is_archive: Arc<IsArchive>,
    deadline: Deadline,
}

impl AppHost {
    /// Over ONE volume, every `..` its answer, with a fresh [`RESOLVE_DEADLINE`]: for text
    /// whose volume the caller already picked, like the transfer dialog's destination box,
    /// where the volume that will do the write is the one that says what its `..` means.
    pub fn on_volume(volume: Arc<dyn Volume>) -> Self {
        Self::over(move |_| Some(Arc::clone(&volume)), RESOLVE_DEADLINE)
    }

    /// Over `volume_for`, every answer inside `budget` from now.
    pub fn over(
        volume_for: impl Fn(&AppPath) -> Option<Arc<dyn Volume>> + Send + Sync + 'static,
        budget: Duration,
    ) -> Self {
        Self {
            volume_for: Box::new(volume_for),
            is_archive: Arc::new(|_| false),
            deadline: Deadline::new(budget),
        }
    }

    /// The same, entering an archive file as a folder where `is_archive` confirms one. It reads the disk, so it's
    /// asked off the async thread.
    #[must_use]
    pub fn entering_archives(mut self, is_archive: impl Fn(&AppPath) -> bool + Send + Sync + 'static) -> Self {
        self.is_archive = Arc::new(is_archive);
        self
    }

    /// The volume holding `path`, or `NotConnected` when none is registered (a server
    /// nobody connected): no volume to ask means no answer, ❌ never a lexical guess.
    pub fn volume(&self, path: &AppPath) -> Result<Arc<dyn Volume>, VolumeError> {
        (self.volume_for)(path).ok_or_else(|| VolumeError::NotConnected(path.wire().into_owned()))
    }

    /// The root of the volume holding `path`, `None` when none does: what the MCP tools' path
    /// door (`crates/cmdr-tools/src/agent_path.rs`) compares to tell a link that leads onto another volume.
    pub fn root_holding(&self, path: &AppPath) -> Option<AppPathBuf> {
        (self.volume_for)(path).map(|volume| volume.root().to_owned())
    }

    /// `work` within what's left of the deadline. Detached on expiry (the MTP rule,
    /// `crate::deadline`): the caller gets `ConnectionTimeout` at once, and the work
    /// runs on to its own end rather than being dropped mid-transaction.
    pub async fn within<T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T, VolumeError>> + Send + 'static,
    ) -> Result<T, VolumeError> {
        timeout_detached_within(
            &self.deadline,
            || VolumeError::ConnectionTimeout("the volume didn't answer in time".into()),
            |detail| VolumeError::IoError {
                message: detail.into(),
                raw_os_error: None,
            },
            work,
        )
        .await
    }
}

impl TypedPathHost for AppHost {
    fn flavor(&self) -> PathFlavor {
        PathFlavor::HOST
    }

    fn expand_tilde(&self, text: &str) -> String {
        crate::tilde::expand_tilde(text)
    }

    async fn parent_for_dot_dot(&self, path: &AppPath) -> Result<AppPathBuf, VolumeError> {
        let volume = self.volume(path)?;
        let path = path.to_owned();
        self.within(async move { volume.parent_for_dot_dot(&path).await }).await
    }

    /// `typed` with a Windows 8.3 short name (`LONGNA~1`) in its existing part spelled long,
    /// as listings name it (#1337), within what's left of the deadline. Only a local path
    /// holding a `~` is asked: `GetLongPathNameW` reads every folder on the way, so it can
    /// wait out a dead share. Any miss (the deadline, a name that isn't Unicode) keeps the
    /// typed spelling, which still opens the same folder.
    async fn spelled_as_listed(&self, typed: TypedPath) -> TypedPath {
        if PathFlavor::HOST != PathFlavor::Windows || !typed.path.wire().contains('~') {
            return typed;
        }
        let Ok(native) = typed.path.to_native_plain() else {
            return typed;
        };
        let long = self
            .within(async move {
                let spelled = tokio::task::spawn_blocking(move || {
                    long_names::long_spelling(&native, crate::app_path::expand_short_names)
                });
                Ok(spelled.await.ok().flatten())
            })
            .await;
        match long.ok().flatten().map(|long| AppPathBuf::from_native(&long)) {
            Some(Ok(path)) => TypedPath { path, ..typed },
            _ => typed,
        }
    }
}

impl GoToHost for AppHost {
    /// A local path through `metadata` (follows links, so a link to a folder is a
    /// folder), off the async thread; a remote one through its volume. Either within
    /// the deadline, since a hung mount blocks `metadata` for minutes. A missed deadline,
    /// or no volume to ask, is `Err` ("couldn't check"); a stat that answers with an
    /// error (missing, refused) is nothing there, as it always was.
    async fn found(&self, path: &AppPath) -> Result<Option<FoundKind>, VolumeError> {
        let is_directory = match path.to_native() {
            Ok(native) => {
                self.within(async move {
                    let stat = tokio::task::spawn_blocking(move || std::fs::metadata(native).map(|meta| meta.is_dir()));
                    Ok(stat.await.ok().and_then(Result::ok))
                })
                .await?
            }
            Err(_) => {
                let volume = self.volume(path)?;
                let path = path.to_owned();
                match self.within(async move { volume.is_directory(&path).await }).await {
                    Ok(is_directory) => Some(is_directory),
                    Err(
                        err @ (VolumeError::ConnectionTimeout(_)
                        | VolumeError::AnswerCutOff(_)
                        | VolumeError::NotConnected(_)
                        | VolumeError::DeviceDisconnected(_)
                        | VolumeError::DeviceSessionReset(_)),
                    ) => return Err(err),
                    Err(_) => None,
                }
            }
        };
        Ok(is_directory.map(|is_directory| {
            if is_directory {
                FoundKind::Directory
            } else {
                FoundKind::File
            }
        }))
    }

    /// A path that crosses into a supported archive is browsed as a folder, even though the
    /// inner path (or the `.zip` file itself) isn't a real directory on disk, so typing it
    /// in the path bar enters the archive. The boundary check confirms a real archive FILE +
    /// zip magic, so a directory named `foo.zip` or a mislabeled file still classifies
    /// normally. Local disks only.
    async fn enters_archive(&self, path: &AppPath) -> bool {
        // Split as an app path, crossing to the OS only for the archive file: the
        // `std::path` form splits at `/` only, so a Windows native path never entered.
        let path = path.to_owned();
        let is_archive = Arc::clone(&self.is_archive);
        let check = self.within(async move {
            let crosses = tokio::task::spawn_blocking(move || is_archive(&path));
            Ok(crosses.await.unwrap_or(false))
        });
        matches!(check.await, Ok(true))
    }
}

impl AppHost {
    /// Resolves text a person or an agent typed (`by`) against `base` (the pane's folder,
    /// for a relative input), every `..` answered by the volume holding the path: the one
    /// door for Go to path, the CLI's paths, deep links, and the MCP tools' path inputs
    /// (`AppHost::resolve_typed`). An agent's `..` above a root is
    /// [`TypedPathRefusal::OffRoot`].
    ///
    /// # Errors
    ///
    /// [`TypedPathRefusal`], typed.
    pub async fn resolve_typed(
        &self,
        text: &str,
        base: Option<&AppPath>,
        by: TypedBy,
    ) -> Result<TypedPath, TypedPathRefusal> {
        resolve_typed_with(text, base, by, self).await
    }
}
