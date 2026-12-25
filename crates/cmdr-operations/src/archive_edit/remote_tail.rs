//! The lean commit of a remote zip edit that only ADDED: the server copies the
//! original into the upload temp (`Volume::copy_within`, SMB's copychunk), and
//! only the new tail crosses the network (`Volume::write_at_offset`), instead
//! of the whole rewritten archive. The mutator's lean append guarantees the
//! local edit starts with the original's bytes up to its old central directory
//! ([`TailRewrite`]); the server's copy is checked to hold that same original
//! before anything is written over it.
//!
//! Any refusal (a server without copychunk, a backend that can't write at an
//! offset, a copy that doesn't match what was pulled, a dropped share) declines
//! the lean commit: the caller abandons the temp and uploads the whole archive
//! as before, with its outage waits. Only a cancel ends the edit here.
//! `DETAILS.md` § "Remote edit: the lean commit".

use cmdr_archive::mutator::TailRewrite;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{Volume, VolumeError};
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::super::state::WriteOperationState;
use super::super::transfer::StagedWrite;
use super::super::transfer::original_look::OriginalLook;

/// What a remote commit reports while it uploads: bytes as they cross the
/// network, then the final swap. Lives with [`RemoteCommit`], which carries
/// the observer, so the commit vocabulary has one home.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RemoteCommitProgress {
    Transferring { bytes_done: u64, bytes_total: u64 },
    Finishing,
}

pub(crate) type RemoteProgressObserver = Arc<dyn Fn(RemoteCommitProgress) + Send + Sync>;

/// How a remote edit commits, from the op's [`MutatorHooks`](super::engine::MutatorHooks):
/// where the upload reports its progress, and the note the mutator leaves
/// when its edit was a lean append. `Default` reports nothing and never takes
/// the lean commit (no mutator writes to its note).
// DEFAULT-OK: no observer and an empty note claim nothing about the disk; an
// empty note only ever answers "upload the whole archive".
#[derive(Clone, Default)]
pub struct RemoteCommit {
    pub(crate) progress: Option<RemoteProgressObserver>,
    pub(crate) landed: LandedNote,
    /// How the zip looked to a step before the edit that the edit relies on (a move
    /// out's extract): one that changed since is refused before it's edited.
    pub(crate) since: Option<OriginalLook>,
}

impl RemoteCommit {
    /// For an edit that relies on how the zip looked to an earlier step.
    pub(crate) fn since(self, look: OriginalLook) -> Self {
        Self {
            since: Some(look),
            ..self
        }
    }
}

/// What the edit's `apply` calls reported through `MutationHooks::on_landed`.
/// The lean commit needs exactly ONE apply, a lean append: a second apply
/// would have rebuilt the working copy from something other than the remote
/// original, so its rewrite says nothing about the server's bytes.
// DEFAULT-OK: "nothing landed yet", which offers no lean commit.
#[derive(Clone, Default)]
pub(crate) struct LandedNote(Arc<Mutex<Landed>>);

// DEFAULT-OK: "nothing landed yet", which offers no lean commit.
#[derive(Default)]
enum Landed {
    #[default]
    Nothing,
    /// The edit had nothing to change, so it ran no `apply` and there's nothing to upload.
    Unchanged {
        for_originals: bool,
    },
    Once(Option<TailRewrite>),
    Several,
}

impl LandedNote {
    /// Records one landed `apply`.
    pub(crate) fn record(&self, rewrite: Option<TailRewrite>) {
        let mut landed = self.0.lock_ignore_poison();
        *landed = match *landed {
            Landed::Nothing | Landed::Unchanged { .. } => Landed::Once(rewrite),
            Landed::Once(_) | Landed::Several => Landed::Several,
        };
    }

    /// Records that the edit had nothing to change. ❗ Said only by an edit that ran no `apply`;
    /// one that already landed stays landed. `for_originals`: the operation removes its originals
    /// all the same, because the zip has what they hold.
    pub(crate) fn record_unchanged(&self, for_originals: bool) {
        let mut landed = self.0.lock_ignore_poison();
        if matches!(*landed, Landed::Nothing) {
            *landed = Landed::Unchanged { for_originals };
        }
    }

    /// Whether the edit said it changed nothing, so a remote one uploads and swaps nothing.
    /// ❌ Never true on silence: an edit that says neither uploads.
    pub(crate) fn is_unchanged(&self) -> bool {
        matches!(*self.0.lock_ignore_poison(), Landed::Unchanged { .. })
    }

    /// Whether an edit that [changed nothing](Self::is_unchanged) lets originals go, so its
    /// zip is looked at once more like one that takes a swap.
    pub(crate) fn lets_originals_go(&self) -> bool {
        matches!(*self.0.lock_ignore_poison(), Landed::Unchanged { for_originals: true })
    }

    /// The lean append to commit, when exactly one apply landed and it was one.
    pub(crate) fn lean_append(&self) -> Option<TailRewrite> {
        match *self.0.lock_ignore_poison() {
            Landed::Once(rewrite) => rewrite,
            Landed::Nothing | Landed::Unchanged { .. } | Landed::Several => None,
        }
    }
}

/// How the lean commit ended.
pub(super) enum TailUpload {
    /// The temp holds the whole edited archive, ready to swap.
    Uploaded,
    /// The user cancelled; the caller abandons the temp.
    Cancelled,
    /// Not possible here or now; the caller abandons the temp and uploads the
    /// whole archive.
    Declined,
}

/// What [`upload_tail`] works on.
pub(super) struct TailJob<'a> {
    pub(super) parent: &'a Arc<dyn Volume>,
    pub(super) staged: &'a StagedWrite,
    pub(super) archive_path: &'a AppPath,
    /// The edited local copy.
    pub(super) working: &'a Path,
    pub(super) rewrite: TailRewrite,
    pub(super) state: &'a WriteOperationState,
    pub(super) progress: Option<&'a RemoteProgressObserver>,
}

/// Whether `parent` could take a lean commit at all, asked before any work.
pub(super) fn can_commit_lean(parent: &dyn Volume) -> bool {
    parent.supports_copy_within() && parent.supports_write_at_offset()
}

/// Builds the edited archive in the staged temp: the server copies the
/// original there, the copy is checked against what the edit started from,
/// and the new tail goes over it from the old central directory on.
pub(super) async fn upload_tail(job: &TailJob<'_>) -> TailUpload {
    let rewrite = job.rewrite;
    let temp = job.staged.target_app();
    let tail_len = rewrite.new_len.saturating_sub(rewrite.kept_len);
    // The original's end must be inside the part the tail overwrites, or its
    // old end would survive past the new one.
    if rewrite.new_len < rewrite.original_len {
        return TailUpload::Declined;
    }
    let total = rewrite.kept_len + tail_len;
    let report = |done: u64| {
        if let Some(observer) = job.progress {
            observer(RemoteCommitProgress::Transferring {
                bytes_done: done.min(total),
                bytes_total: total,
            });
        }
    };
    report(0);
    let carry_on = || match job.state.intent().is_cancelled() {
        true => ControlFlow::Break(()),
        false => ControlFlow::Continue(()),
    };

    let copied = job
        .parent
        .copy_within(job.archive_path, temp, &|done, _| {
            report(done.min(rewrite.kept_len));
            carry_on()
        })
        .await;
    if let Some(ended) = settle("copy", copied, job.state) {
        return ended;
    }
    match server_copy_is_the_original(job).await {
        Ok(true) => {}
        Ok(false) => {
            log::info!(target: "archive_remote_edit", "the server's copy of the archive isn't the one the edit started from, so the whole archive uploads");
            return TailUpload::Declined;
        }
        Err(err) => return settle("check", Err::<(), _>(err), job.state).unwrap_or(TailUpload::Declined),
    }

    let stream = match open_local_tail(job.working, rewrite.kept_len, tail_len).await {
        Ok(stream) => stream,
        Err(err) => {
            log::debug!(target: "archive_remote_edit", "couldn't read the edit's tail back: {err}");
            return TailUpload::Declined;
        }
    };
    let written = job
        .parent
        .write_at_offset(temp, rewrite.kept_len, stream, &|written| {
            report(rewrite.kept_len + written);
            carry_on()
        })
        .await;
    if let Some(ended) = settle("tail write", written, job.state) {
        return ended;
    }
    match job.parent.flush_writes().await {
        Ok(()) => {}
        Err(err) => return settle("flush", Err::<(), _>(err), job.state).unwrap_or(TailUpload::Declined),
    }
    if let Some(observer) = job.progress {
        observer(RemoteCommitProgress::Finishing);
    }
    TailUpload::Uploaded
}

/// `None` to go on after a step that worked; else how the lean commit ends:
/// a cancel ends it, anything else declines it (logged, since a refusal on a
/// server that offered the feature is worth seeing).
fn settle<T>(step: &str, result: Result<T, VolumeError>, state: &WriteOperationState) -> Option<TailUpload> {
    match result {
        Ok(_) if state.intent().is_cancelled() => Some(TailUpload::Cancelled),
        Ok(_) => None,
        Err(_) if state.intent().is_cancelled() => Some(TailUpload::Cancelled),
        Err(VolumeError::NotSupported) => {
            log::debug!(target: "archive_remote_edit", "the server can't take the lean commit's {step}, so the whole archive uploads");
            Some(TailUpload::Declined)
        }
        Err(err) => {
            log::info!(target: "archive_remote_edit", "the lean commit's {step} stopped ({}), so the whole archive uploads", cmdr_fs::log_error::LogError(&err));
            Some(TailUpload::Declined)
        }
    }
}

/// How much of the original's central directory one check reads at a time.
const CHECK_WINDOW: u64 = 1024 * 1024;

/// Whether the server's copy in the temp is the archive the edit started
/// from: the same length, and the same central directory, which names every
/// entry's offset, sizes, and CRC. The local edit carries that directory
/// verbatim at `original_cd_moved_to`, so it's the reference. A remote
/// archive replaced since the pull fails this, and the caller asks whether the
/// edit still has a zip to land on.
async fn server_copy_is_the_original(job: &TailJob<'_>) -> Result<bool, VolumeError> {
    let rewrite = job.rewrite;
    let temp = job.staged.target_app();
    let copied_len = job.parent.get_metadata(temp).await?.size;
    if copied_len != Some(rewrite.original_len) {
        return Ok(false);
    }
    let mut checked = 0;
    while checked < rewrite.original_cd_len {
        if job.state.intent().is_cancelled() {
            return Err(VolumeError::Cancelled("Operation cancelled by user".into()));
        }
        let len = (rewrite.original_cd_len - checked).min(CHECK_WINDOW);
        let remote = job
            .parent
            .read_range(temp, rewrite.kept_len + checked, len as usize)
            .await?;
        let local = read_local(job.working, rewrite.original_cd_moved_to + checked, len as usize)
            .await
            .map_err(|err| VolumeError::IoError {
                message: err.to_string().into(),
                raw_os_error: err.raw_os_error(),
            })?;
        if remote != local {
            return Ok(false);
        }
        checked += len;
    }
    Ok(true)
}

#[cfg(not(target_family = "wasm"))]
async fn read_local(path: &Path, at: u64, len: usize) -> std::io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(at)).await?;
    let mut bytes = vec![0u8; len];
    file.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// The browser build has no local working copy (archive edits refuse before
/// they get here).
#[cfg(target_family = "wasm")]
async fn read_local(_path: &Path, _at: u64, _len: usize) -> std::io::Result<Vec<u8>> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// The edited local copy from `at` to its end, `len` bytes, as a stream.
#[cfg(not(target_family = "wasm"))]
async fn open_local_tail(
    path: &Path,
    at: u64,
    len: u64,
) -> std::io::Result<Box<dyn cmdr_fs::volume::VolumeReadStream>> {
    use tokio::io::AsyncSeekExt as _;
    let mut file = tokio::fs::File::open(path).await?;
    file.seek(std::io::SeekFrom::Start(at)).await?;
    Ok(Box::new(LocalTail { file, len, read: 0 }))
}

#[cfg(target_family = "wasm")]
async fn open_local_tail(
    _path: &Path,
    _at: u64,
    _len: u64,
) -> std::io::Result<Box<dyn cmdr_fs::volume::VolumeReadStream>> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

/// The edited archive's tail, read off the local working copy in chunks.
#[cfg(not(target_family = "wasm"))]
struct LocalTail {
    file: tokio::fs::File,
    len: u64,
    read: u64,
}

/// One chunk of the tail: bounds what's in flight to the server.
#[cfg(not(target_family = "wasm"))]
const TAIL_CHUNK: u64 = 1024 * 1024;

#[cfg(not(target_family = "wasm"))]
impl cmdr_fs::volume::VolumeReadStream for LocalTail {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            use tokio::io::AsyncReadExt as _;
            let want = (self.len - self.read).min(TAIL_CHUNK);
            if want == 0 {
                return None;
            }
            let mut chunk = vec![0u8; want as usize];
            match self.file.read_exact(&mut chunk).await {
                Ok(_) => {
                    self.read += want;
                    Some(Ok(chunk))
                }
                Err(err) => Some(Err(VolumeError::IoError {
                    message: err.to_string().into(),
                    raw_os_error: err.raw_os_error(),
                })),
            }
        })
    }

    fn total_size(&self) -> cmdr_fs::volume::StreamLength {
        cmdr_fs::volume::StreamLength::Known(self.len)
    }

    fn bytes_read(&self) -> u64 {
        self.read
    }

    /// The tail is fresh bytes with no date of their own: the swap dates the archive.
    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }
}

#[cfg(test)]
#[path = "remote_tail_tests.rs"]
mod tests;
