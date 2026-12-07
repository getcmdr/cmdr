//! What a caller was promised each top-level source is, and the pre-flight that
//! holds the filesystem to it.
//!
//! A reviewed batch — Ask Cmdr's rename plan, an approved suggestion group — is
//! decided against files as they looked at review time and executed later. Often
//! much later: an approved operation can sit queued behind a forty-minute copy on
//! the same lane, and a suggestion can wait weeks for someone to click Approve. In
//! between, the file can be edited, replaced, or swapped for a different file under
//! the same name. A fingerprint is what lets the operation notice, and dropping the
//! source that changed is the only answer that stays inside what the person
//! actually approved.
//!
//! **Nothing here asks who started the operation.** A source with no expectation
//! bound to it is not checked at all, so every user-started copy, move, delete, and
//! trash runs exactly as it always did. The binding is an input a caller may supply,
//! ❌ never a policy the engine applies to some callers and not others.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cmdr_fs::file_identity::{FileId, Follow};

use super::event_sinks::OperationEventSink;
use super::queued_sources::{kept_after_queue_local, kept_after_queue_on, local_source_is_gone};
use super::state::WriteOperationState;
use super::types::{SourceItemOutcome, WriteCompleteEvent, WriteOperationType, WriteSourceItemDoneEvent};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::Volume;

/// Server-owned identity of one source, captured when a caller last looked at it.
///
/// The frontend never creates this data: it holds opaque row / op ids, and the
/// backend maps them to the fingerprint it recorded itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceFingerprint {
    /// A source on the local filesystem, where `(device, inode)` is a real
    /// identity the kernel maintains.
    Local {
        /// Which node the source is. `None` where the OS's metadata carries no id,
        /// which leaves `content` alone to tell a replaced source apart.
        id: Option<FileId>,
        /// What its bytes looked like.
        content: LocalContent,
    },
    /// A source on a Volume backend (SMB, MTP, an archive). No inode exists, so
    /// the normalized path stands in for identity and the content carries the
    /// rest.
    Remote {
        /// The source's path, normalized, standing in for its identity.
        normalized_path: String,
        /// What it looked like.
        content: RemoteContent,
    },
}

/// What a local source's bytes looked like.
///
/// A directory answers [`LocalContent::Directory`] and nothing more. Its own size
/// and mtime move with every child write, so they describe the folder's traffic
/// rather than the folder the person picked: holding a proposed
/// `delete ~/projects/cmdr/target/` to yesterday's directory mtime would refuse it
/// after any build. `(device, inode)` plus "still a directory" is the whole
/// identity worth binding, and a directory that became a file (or the reverse)
/// still mismatches, because the two variants differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalContent {
    /// A file.
    File {
        /// Its size in bytes.
        size: u64,
        /// Its modification time in nanoseconds since the epoch, when the OS gives one.
        modified_nanos: Option<u128>,
    },
    /// A folder.
    Directory,
}

/// What a remote source looked like. `Directory` for the same reason as
/// [`LocalContent::Directory`]; `size` / `modified` are `Option` because MTP and
/// some SMB servers report neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteContent {
    /// A file.
    File {
        /// Its size in bytes, when the backend reports one.
        size: Option<u64>,
        /// Its modification time, when the backend reports one.
        modified: Option<i64>,
    },
    /// A folder.
    Directory,
}

/// Nanoseconds in one second — the divisor that brings a local fingerprint into
/// the journal's unit.
const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// Why a source gave no fingerprint, for a caller that tells the person which:
/// "isn't there any more" and "couldn't be read" want different words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceUnread {
    /// Nothing is at the path: it was moved, renamed, or deleted (`ENOENT`, or a
    /// parent that's no longer a folder; a backend's `NotFound`).
    Gone,
    /// Something may be there, but the stat didn't answer: refused, timed out, or
    /// a backend that couldn't say.
    Unreadable,
}

impl SourceFingerprint {
    /// Reads a local source's identity now. `None` when the path can't be
    /// stat'd at all, which every caller treats as a mismatch: an unreadable
    /// source is not the source anybody reviewed.
    ///
    /// Symlinks are never followed (`symlink_metadata`), matching every other
    /// walker in this module: the link IS the source item.
    pub fn capture_local(path: &Path) -> Option<Self> {
        Self::read_local(path).ok()
    }

    /// [`Self::capture_local`], saying why a source gave no fingerprint.
    ///
    /// # Errors
    ///
    /// [`SourceUnread::Gone`] when nothing is at the path, else
    /// [`SourceUnread::Unreadable`]. Typed by the errno's kind, ❌ never its text.
    pub fn read_local(path: &Path) -> Result<Self, SourceUnread> {
        let metadata = std::fs::symlink_metadata(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => SourceUnread::Gone,
            _ => SourceUnread::Unreadable,
        })?;
        let content = if metadata.file_type().is_dir() {
            LocalContent::Directory
        } else {
            LocalContent::File {
                size: metadata.len(),
                modified_nanos: metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|time| time.as_nanos()),
            }
        };
        Ok(Self::Local {
            // From the stat above where it carries the id (Unix: no second read, so id and
            // content describe one node), else by path, the one reader Windows answers.
            id: FileId::of(&metadata).or_else(|| FileId::at(path, Follow::NotLinks)),
            content,
        })
    }

    /// [`Self::read_local`] for a source held as an app path: crossed to the OS once, at
    /// `to_native`, through its canonical twin (`/a//b` names the file the OS opens at
    /// `/a/b`). A path with no native form (a scheme path, a `..`) gives no fingerprint, as
    /// an unstat-able one does: nobody reviewed it.
    ///
    /// # Errors
    ///
    /// As [`Self::read_local`]; [`SourceUnread::Unreadable`] for a path with no native form.
    pub fn read_local_at(path: &AppPath) -> Result<Self, SourceUnread> {
        // A page in the browser has no OS to stat: no native form, so no fingerprint.
        #[cfg(target_family = "wasm")]
        {
            let _ = path;
            Err(SourceUnread::Unreadable)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            let native = path
                .to_canonical()
                .ok()
                .and_then(|canonical| canonical.to_native().ok())
                .ok_or(SourceUnread::Unreadable)?;
            Self::read_local(&native)
        }
    }

    /// Reads a source's identity now by the capture rule [`ExpectedSources::matches_on`]
    /// names: [`Self::read_local_at`] when `volume` has a `local_path()`,
    /// [`Self::read_remote_at`] when it doesn't. What a caller binding a batch it reviewed
    /// runs per source.
    ///
    /// # Errors
    ///
    /// As the read the rule picks.
    pub async fn read_on(volume: &dyn Volume, path: &AppPath) -> Result<Self, SourceUnread> {
        if volume.local_path().is_some() {
            Self::read_local_at(path)
        } else {
            Self::read_remote_at(volume, path).await
        }
    }

    /// Reads a remote source's identity now, through the volume that owns it.
    /// `None` when the backend can't stat it.
    pub async fn capture_remote(volume: &dyn Volume, path: &Path) -> Option<Self> {
        Self::read_remote(volume, path).await.ok()
    }

    /// [`Self::capture_remote`], saying why a source gave no fingerprint.
    ///
    /// # Errors
    ///
    /// [`SourceUnread::Gone`] for the backend's typed `NotFound`, else
    /// [`SourceUnread::Unreadable`].
    pub async fn read_remote(volume: &dyn Volume, path: &Path) -> Result<Self, SourceUnread> {
        Self::read_remote_at(volume, &on_volume(path)).await
    }

    /// [`Self::read_remote`] for a source held as an app path, which its volume takes as is.
    ///
    /// # Errors
    ///
    /// As [`Self::read_remote`].
    pub async fn read_remote_at(volume: &dyn Volume, path: &AppPath) -> Result<Self, SourceUnread> {
        let metadata = volume.get_metadata(path).await.map_err(|e| match e {
            cmdr_fs::volume::VolumeError::NotFound(_) => SourceUnread::Gone,
            _ => SourceUnread::Unreadable,
        })?;
        let content = if metadata.is_directory {
            RemoteContent::Directory
        } else {
            RemoteContent::File {
                size: metadata.size,
                modified: metadata.modified_at.map(|value| value as i64),
            }
        };
        Ok(Self::Remote {
            normalized_path: normalized_path(path),
            content,
        })
    }

    /// Whether the source at `path` is still this fingerprint, asked through
    /// `volume` when the fingerprint is a `Remote` one: the per-item check a
    /// synchronize run makes right before it copies the item. The fingerprint
    /// picks the namespace, as [`ExpectedSources::matches_on`] explains.
    pub(crate) async fn still_holds_on(&self, volume: &dyn Volume, path: &Path) -> bool {
        match self {
            Self::Local { .. } => Self::capture_local(path).as_ref() == Some(self),
            Self::Remote { .. } => Self::capture_remote(volume, path).await.as_ref() == Some(self),
        }
    }

    /// The `(size, mtime)` identity snapshot the journal records for one applied
    /// item, in the journal's units: bytes, and Unix **seconds** for mtime.
    ///
    /// **The unit is the whole risk here.** Undo rechecks these two numbers against
    /// the live entry (`cmdr_operation_log::rollback::verify_snapshot` vs
    /// `FileEntry::modified_at`), and every backend reports `modified_at` in whole
    /// Unix seconds — the local reader via `Duration::as_secs`, SMB pinned by
    /// `smb_integration_modified_at_is_unix_seconds`. Journal nanoseconds and every
    /// undo reports drift and refuses, which silently disables undo; journal nothing
    /// and identity rests on size alone, so a same-size replacement file gets renamed
    /// back in place of the original.
    ///
    /// A rename never touches the file's mtime (POSIX `rename` changes the parent
    /// directory's, not the inode's; SMB's `FILE_RENAME_INFORMATION` likewise), so
    /// the pre-rename fingerprint stays the destination's true identity.
    ///
    /// `None` for mtime when the backend reported none (MTP, some SMB servers): the
    /// recheck then falls back to size alone rather than inventing a value that
    /// would read as a match. A directory answers `(None, None)` — it has no bytes
    /// of its own to be held to.
    pub(crate) fn journal_snapshot(&self) -> (Option<i64>, Option<i64>) {
        match self {
            Self::Local {
                content: LocalContent::File { size, modified_nanos },
                ..
            } => (
                Some(*size as i64),
                // Floor-divide, matching the truncation `Duration::as_secs` applies on
                // the read side, so both readings of one file land on the same second.
                // `try_from` rather than `as`: a saturating or wrapping cast would
                // journal a timestamp that isn't the file's, and undo would then refuse
                // forever. An unrepresentable value (past year 292,277,026,596) degrades
                // to the size-only check instead of panicking.
                modified_nanos.and_then(|nanos| i64::try_from(nanos / NANOS_PER_SECOND).ok()),
            ),
            // A remote fingerprint already holds `FileEntry::modified_at`, in seconds.
            Self::Remote {
                content: RemoteContent::File { size, modified },
                ..
            } => (size.map(|size| size as i64), *modified),
            Self::Local {
                content: LocalContent::Directory,
                ..
            }
            | Self::Remote {
                content: RemoteContent::Directory,
                ..
            } => (None, None),
        }
    }
}

/// The comparison key a remote fingerprint is stored under, so two spellings of
/// one path can't read as two different sources. The path's literal text
/// (`AppPath::to_text`), the text a stored row and a listing hold, so a rename
/// plan's stored key (`normalize_for_comparison` over the row's text) and a live
/// read agree; for every path that is Unicode text that's what the `std::path`
/// value's text was. A path no literal text spells (a name that isn't Unicode
/// text) keys by its own spelling, which is lossless where the lossy text let two
/// such names share a key.
pub(crate) fn normalized_path(path: &AppPath) -> String {
    let text = path.to_text().unwrap_or(std::borrow::Cow::Borrowed(path.as_str()));
    cmdr_fs::name_fold::normalize_for_comparison(&text)
}

/// The top-level sources one operation is allowed to touch, and what each was
/// when its caller last looked.
///
/// **Binding is all-or-nothing.** A source this doesn't name is treated as
/// unverifiable and dropped, not waved through: a caller that supplies a partial
/// map has a bug, and the failure mode of guessing "probably fine" is acting on a
/// file nobody reviewed. A caller that wants no checking at all passes no
/// `ExpectedSources` rather than an empty one.
#[derive(Debug, Clone)]
pub struct ExpectedSources {
    /// Keyed by each source's app path by the per-source key rule (`source_keys.rs`), so
    /// a body holding a source typed finds it as is, and one holding the start's
    /// `std::path` spelling finds it too ([`Self::bound_to_native`]).
    by_path: HashMap<AppPathBuf, SourceFingerprint>,
}

impl ExpectedSources {
    /// A binding of each source path to the fingerprint it was reviewed with, keyed by
    /// the app paths the start is given.
    pub fn new(entries: impl IntoIterator<Item = (AppPathBuf, SourceFingerprint)>) -> Self {
        Self {
            by_path: entries
                .into_iter()
                .map(|(path, fingerprint)| (crate::source_keys::key(&path), fingerprint))
                .collect(),
        }
    }

    /// The fingerprint this binding holds for `path`, if any.
    ///
    /// For the one executor whose rows carry a fingerprint each (`start_bulk_rename`): it
    /// takes the identity per row rather than a set to filter against, so it reads what the
    /// preflight captured instead of stat-ing the same files a second time.
    pub fn fingerprint_of(&self, path: &AppPath) -> Option<&SourceFingerprint> {
        self.by_path.get(&*crate::source_keys::key(path))
    }

    /// The fingerprint bound to a source a body holds in the start's `std::path`
    /// spelling (`source_keys::native_key`).
    fn bound_to_native(&self, path: &Path) -> Option<&SourceFingerprint> {
        self.by_path.get(&*crate::source_keys::native_key(path))
    }

    /// Whether `path` still is what the caller was promised, with only the local
    /// filesystem available to ask. A `Remote` expectation cannot be settled here
    /// and fails closed; [`Self::matches_on`] explains why the EXPECTATION picks
    /// the namespace.
    fn matches_locally(&self, path: &Path) -> bool {
        match self.bound_to_native(path) {
            Some(expected @ SourceFingerprint::Local { .. }) => {
                SourceFingerprint::capture_local(path).as_ref() == Some(expected)
            }
            Some(SourceFingerprint::Remote { .. }) | None => false,
        }
    }

    /// Whether `path` still is what the caller was promised, with `volume` also
    /// available to ask.
    ///
    /// **The EXPECTATION picks the namespace, not the call site.** One entry point
    /// can take two routes: `copy_between_volumes` hands a both-local transfer to
    /// the local starters and everything else to the Volume engine, and a caller
    /// that fingerprinted its sources a week ago cannot know which route the
    /// operation takes when its turn finally comes. Dispatching on what the caller
    /// actually holds keeps one binding correct on both routes, which leaves the
    /// capture rule a single sentence: **fingerprint with `capture_local` when the
    /// source volume has a `local_path()`, and with `capture_remote` when it does
    /// not.**
    async fn matches_on(&self, volume: &dyn Volume, path: &Path) -> bool {
        match self.bound_to_native(path) {
            Some(expected @ SourceFingerprint::Local { .. }) => {
                SourceFingerprint::capture_local(path).as_ref() == Some(expected)
            }
            Some(expected @ SourceFingerprint::Remote { .. }) => {
                SourceFingerprint::capture_remote(volume, path).await.as_ref() == Some(expected)
            }
            None => false,
        }
    }

    /// [`Self::matches_on`] for a source a body holds typed: looked up as is, and read
    /// by the typed reads (crossed at `to_native` for a `Local` expectation, the path
    /// itself to the volume for a `Remote` one). `path` is already the source's key
    /// (`source_keys::key`).
    async fn matches_on_app(&self, volume: &dyn Volume, path: &AppPath) -> bool {
        match self.by_path.get(path) {
            Some(expected @ SourceFingerprint::Local { .. }) => {
                SourceFingerprint::read_local_at(path).ok().as_ref() == Some(expected)
            }
            Some(expected @ SourceFingerprint::Remote { .. }) => {
                SourceFingerprint::read_remote_at(volume, path).await.ok().as_ref() == Some(expected)
            }
            None => false,
        }
    }

    /// [`Self::kept_positions_on`] for sources a body holds typed. `natives` are the
    /// same sources in the start's `std::path` spelling, one per source, which a skip
    /// is announced in, as every other per-source event of the volume engines is.
    async fn kept_app_positions_on(
        &self,
        volume: &dyn Volume,
        events: &dyn OperationEventSink,
        operation_id: &str,
        sources: &[AppPathBuf],
        natives: &[PathBuf],
    ) -> Vec<usize> {
        let mut kept = Vec::with_capacity(sources.len());
        for (position, (source, native)) in sources.iter().zip(natives).enumerate() {
            // `x/link/` names the link, as the start's own crossing reads it.
            let source = crate::source_keys::key(source);
            if self.matches_on_app(volume, &source).await {
                kept.push(position);
            } else {
                // As in `kept_positions_on`: "changed" or "gone" decides whether every
                // stale search snapshot may drop its row.
                let gone = !volume.exists(&source).await;
                announce_skip(events, operation_id, native, gone);
            }
        }
        kept
    }

    /// The positions in `sources` that still hold what the caller was promised, in
    /// the caller's own order. Every drop is announced on the sink as a `Skipped`
    /// source item, so a consumer tracking per-source outcomes learns about it on
    /// the one channel every other outcome arrives on.
    ///
    /// Positions rather than paths because a caller may hold a second list indexed
    /// against the same order (trash's `item_sizes`), and re-deriving the pairing
    /// from paths is how the two drift.
    pub(crate) fn kept_positions_local(
        &self,
        events: &dyn OperationEventSink,
        operation_id: &str,
        sources: &[PathBuf],
    ) -> Vec<usize> {
        let mut kept = Vec::with_capacity(sources.len());
        for (position, source) in sources.iter().enumerate() {
            if self.matches_locally(source) {
                kept.push(position);
            } else {
                announce_skip(events, operation_id, source, local_source_is_gone(source));
            }
        }
        kept
    }

    /// The counterpart of [`Self::kept_positions_local`] for a route that has a
    /// volume to ask as well as the local filesystem.
    pub(crate) async fn kept_positions_on(
        &self,
        volume: &dyn Volume,
        events: &dyn OperationEventSink,
        operation_id: &str,
        sources: &[PathBuf],
    ) -> Vec<usize> {
        let mut kept = Vec::with_capacity(sources.len());
        for (position, source) in sources.iter().enumerate() {
            if self.matches_on(volume, source).await {
                kept.push(position);
            } else {
                // One extra round trip, and only for a source that already
                // mismatched: the difference between "changed" and "gone" is what
                // decides whether every stale search snapshot may drop its row.
                let gone = !volume.exists(&on_volume(source)).await;
                announce_skip(events, operation_id, source, gone);
            }
        }
        kept
    }
}

/// The sources a local operation may still touch, or `None` when it has nothing
/// left to do or was cancelled — in which case the terminal event has already
/// gone out and the caller returns `Ok(())` without touching the filesystem.
///
/// An operation with no binding is held to nothing but the queue check
/// (`queued_sources.rs`): one that waited behind another operation asks the
/// person about any source that left meanwhile, and every other one gets its
/// sources back untouched. That is the whole reason this can sit at the top of
/// every verb. The queue check may BLOCK on that answer, so the local forms run
/// only on the operation's blocking task.
pub fn retain_bound_sources(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    expected: Option<&ExpectedSources>,
    sources: Vec<PathBuf>,
) -> Option<Vec<PathBuf>> {
    let Some(expected) = expected else {
        let kept = kept_after_queue_local(events, operation_id, operation_type, state, &sources)?;
        return Some(select(&sources, &kept));
    };
    let kept = expected.kept_positions_local(events, operation_id, &sources);
    finish_or_keep(events, operation_id, operation_type, sources, kept)
}

/// [`retain_bound_sources`] for a route that runs through a `Volume`.
///
/// It still honours a `Local` expectation, because the expectation picks the
/// namespace ([`ExpectedSources::matches_on`]); the volume is what makes a
/// `Remote` one answerable.
pub(crate) async fn retain_bound_sources_on(
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    expected: Option<&ExpectedSources>,
    sources: Vec<PathBuf>,
) -> Option<Vec<PathBuf>> {
    let Some(expected) = expected else {
        let kept = kept_after_queue_on(volume, events, operation_id, operation_type, state, &sources).await?;
        return Some(select(&sources, &kept));
    };
    let kept = expected.kept_positions_on(volume, events, operation_id, &sources).await;
    finish_or_keep(events, operation_id, operation_type, sources, kept)
}

/// [`retain_bound_sources_on`] for a start that holds its sources as app paths (the
/// cross-volume copy and move): the binding looked up and read by the typed source
/// ([`ExpectedSources::matches_on_app`]), the queue check (still `std::path`) asked in
/// the start's spelling (`wire_paths::engine_paths`), and the typed sources kept by
/// position.
pub(crate) async fn retain_bound_app_sources_on(
    volume: &dyn Volume,
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    expected: Option<&ExpectedSources>,
    sources: Vec<AppPathBuf>,
) -> Option<Vec<AppPathBuf>> {
    let natives = crate::wire_paths::engine_paths(&sources);
    let Some(expected) = expected else {
        let kept = kept_after_queue_on(volume, events, operation_id, operation_type, state, &natives).await?;
        return Some(select(&sources, &kept));
    };
    let kept = expected
        .kept_app_positions_on(volume, events, operation_id, &sources, &natives)
        .await;
    if kept.is_empty() {
        announce_empty_batch(events, operation_id, operation_type, sources.len());
        return None;
    }
    Some(select(&sources, &kept))
}

/// [`retain_bound_sources`] for a verb that carries a second list indexed against
/// the same source order. Both halves are filtered together, so a dropped source
/// takes its size with it rather than shifting every later reading onto the wrong
/// item.
pub(crate) fn retain_bound_sources_with_sizes(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    state: &WriteOperationState,
    expected: Option<&ExpectedSources>,
    sources: Vec<PathBuf>,
    item_sizes: Option<Vec<u64>>,
) -> Option<(Vec<PathBuf>, Option<Vec<u64>>)> {
    let Some(expected) = expected else {
        let kept = kept_after_queue_local(events, operation_id, operation_type, state, &sources)?;
        return Some((select(&sources, &kept), item_sizes.map(|sizes| select(&sizes, &kept))));
    };
    let kept = expected.kept_positions_local(events, operation_id, &sources);
    let item_sizes = item_sizes.map(|sizes| select(&sizes, &kept));
    let sources = finish_or_keep(events, operation_id, operation_type, sources, kept)?;
    Some((sources, item_sizes))
}

/// The items at `positions`, in that order.
fn select<T: Clone>(items: &[T], positions: &[usize]) -> Vec<T> {
    positions
        .iter()
        .filter_map(|position| items.get(*position).cloned())
        .collect()
}

fn finish_or_keep(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    sources: Vec<PathBuf>,
    kept: Vec<usize>,
) -> Option<Vec<PathBuf>> {
    if kept.is_empty() {
        announce_empty_batch(events, operation_id, operation_type, sources.len());
        return None;
    }
    Some(select(&sources, &kept))
}

fn announce_skip(events: &dyn OperationEventSink, operation_id: &str, source: &Path, source_removed: bool) {
    log::info!(
        target: "source_binding",
        "skipping {}: it is no longer the file this operation was approved against",
        LogPrivate::path(source)
    );
    events.emit_source_item_done(WriteSourceItemDoneEvent {
        operation_id: operation_id.to_string(),
        source_path: source.display().to_string(),
        source_removed,
        outcome: SourceItemOutcome::Skipped,
        // Changed or gone, it's no longer what was reviewed; `source_removed` says which.
        skip_reason: Some(cmdr_operation_log::types::SkipReason::Drift),
    });
}

/// The terminal event for an operation whose binding left it nothing to do.
///
/// ❌ Not a `write-error`. Every source was already announced as a `Skipped`
/// item, so the caller has its per-source answers; a failure dialog on top of them
/// would be the engine editorializing about a decision the person is entitled to
/// make differently. The event's shape is [`WriteCompleteEvent::all_skipped`],
/// shared with the queue check whose every source left (`queued_sources.rs`).
fn announce_empty_batch(
    events: &dyn OperationEventSink,
    operation_id: &str,
    operation_type: WriteOperationType,
    skipped: usize,
) {
    log::info!(
        target: "source_binding",
        "operation {operation_id} has nothing left to do: all {skipped} source(s) were skipped"
    );
    events.emit_complete(WriteCompleteEvent::all_skipped(operation_id, operation_type, skipped));
}

/// A source the binding holds as a `std::path` value (the routed starts take `PathBuf`s) as
/// the app path its volume takes, losslessly: the one crossing here.
fn on_volume(path: &Path) -> std::borrow::Cow<'_, AppPath> {
    AppPath::legacy_unchecked(path)
}

#[cfg(test)]
mod tests;
