//! What the server behind [`InMemoryVolume`] can do beyond a plain store: the
//! answers that pick the transfer engine's routes (a one-step replace, a copy
//! on the server, a single-shot write, a transport's window). Each knob stands
//! in for a named real backend, and every one is off by default, so a plain
//! double keeps answering as a local store.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{InMemoryVolume, shown};
use crate::app_path::AppPath;
use crate::ignore_poison::RwLockIgnorePoison;
use crate::volume::{RenameWork, StreamLength, VolumeError};

/// The answers [`InMemoryVolume`]'s server knobs set. All off by default.
// DEFAULT-OK: every zero value is the plain store's true answer (no one-step
// replace, no server copy, staged writes, local), and no copies made yet.
#[derive(Default)]
pub(super) struct ServerAnswers {
    /// What `Volume::supports_atomic_replace_rename` reports. The store's forced
    /// rename already replaces a file in one map update, so `true` is honest.
    pub(super) replaces_atomically: bool,
    /// Whether `Volume::reached_node` names each entry's node.
    pub(super) names_nodes: bool,
    /// What `Volume::supports_copy_within` reports, and whether `copy_within`
    /// copies (else `NotSupported`).
    pub(super) copies_within: bool,
    /// How many files `copy_within` copied, for a test telling the server's
    /// copy from a streamed one.
    pub(super) server_copies: AtomicUsize,
    /// What `Volume::supports_write_at_offset` reports, and whether
    /// `write_at_offset` writes (else `NotSupported`).
    pub(super) writes_at_offset: bool,
    /// How many bytes `write_at_offset` wrote, for a test proving which bytes
    /// crossed the "network".
    pub(super) bytes_written_at_offset: std::sync::atomic::AtomicU64,
    /// Whether `Volume::write_is_single_shot` answers `true` for a known length.
    pub(super) single_shot: bool,
    /// `Some(n)`: a remote transport whose window is `n`
    /// (`Volume::operations_are_local` false, `Volume::max_concurrent_ops` n).
    pub(super) remote_window: Option<usize>,
    /// `Some(secs)`: the server's clock reads `secs` for every date it stamps
    /// (a write, a new folder, a parent's change).
    pub(super) frozen_clock: Option<u64>,
    /// Whether `rename` works as an object store's does: a file by a copy and
    /// then a delete, a folder never (`Volume::rename_work` sends it to the
    /// engine).
    pub(super) object_store_renames: bool,
}

impl InMemoryVolume {
    /// Makes [`Volume::supports_atomic_replace_rename`](crate::volume::Volume::supports_atomic_replace_rename)
    /// answer `true`, standing in for a local disk's `rename(2)`, NFS, or SMB's
    /// `ReplaceIfExists`: a forced rename onto a file replaces it in one step,
    /// which the store's rename already does.
    pub fn with_atomic_replace_rename(mut self) -> Self {
        self.server.replaces_atomically = true;
        self
    }

    /// Makes [`Volume::reached_node`](crate::volume::Volume::reached_node) name each
    /// entry's node, as SMB's index numbers and NFS's `fileid` do. A rename keeps it.
    pub fn with_named_nodes(mut self) -> Self {
        self.server.names_nodes = true;
        self
    }

    /// Puts the file at `path` at `also` too, as one node: a hard link.
    pub fn hard_link(&self, path: &AppPath, also: &AppPath) {
        let (from, to) = (self.normalize(path).into_owned(), self.normalize(also).into_owned());
        let mut entries = self.entries.write_ignore_poison();
        let first = entries.get(&from).expect("a file to link");
        let row = super::listed_row(&to, false, false).expect("a name a listing holds");
        let mut metadata = first.metadata.clone();
        (metadata.name, metadata.path) = (row.name, row.path);
        let mut second = super::InMemoryEntry::new(metadata, first.content.clone());
        second.node = first.node;
        entries.insert(to, second);
    }

    /// Makes this volume copy a file inside itself on the server
    /// ([`Volume::copy_within`](crate::volume::Volume::copy_within), and
    /// `supports_copy_within`), as SMB's server-side copy, SFTP's `copy-data`,
    /// WebDAV's `COPY`, and ADB do. Only from this very instance, the trait
    /// default for `may_copy_on_server_from`.
    pub fn with_copy_within(mut self) -> Self {
        self.server.copies_within = true;
        self
    }

    /// Makes this volume overwrite a file from an offset on
    /// ([`Volume::write_at_offset`](crate::volume::Volume::write_at_offset),
    /// and `supports_write_at_offset`), as SMB's writer opened at an offset does.
    pub fn with_write_at_offset(mut self) -> Self {
        self.server.writes_at_offset = true;
        self
    }

    /// How many bytes [`Self::with_write_at_offset`]'s writes carried.
    pub fn bytes_written_at_offset(&self) -> u64 {
        self.server.bytes_written_at_offset.load(Ordering::SeqCst)
    }

    /// Stops this server's clock at `secs` (unix seconds): every date it
    /// stamps on its own (a write, a new folder, a parent touched by a child
    /// landing or leaving) is `secs`, so a run that replays an input stamps the
    /// same dates however long it took. A server with a coarse clock does the
    /// same within one tick.
    pub fn with_frozen_clock(mut self, secs: u64) -> Self {
        self.server.frozen_clock = Some(secs);
        self
    }

    /// Makes this volume rename like S3 (`cmdr-s3`'s `mutation.rs::rename_impl`):
    /// a file is one call, a server copy and then a delete of the source, which
    /// a refused delete leaves with BOTH names holding the bytes; a folder is
    /// `NotSupported`, and its [`Volume::rename_work`](crate::volume::Volume::rename_work)
    /// is `CopyThenDelete`. Every file here sits under S3's part floor, past
    /// which a real object renames by copy too.
    pub fn with_object_store_renames(mut self) -> Self {
        self.server.object_store_renames = true;
        self
    }

    /// What an object store's `rename_work` answers for `path`, or `None` on a
    /// double that renames as a filesystem does.
    pub(super) fn object_store_rename_work(&self, path: &AppPath) -> Option<Result<RenameWork, VolumeError>> {
        if !self.server.object_store_renames {
            return None;
        }
        let normalized = self.normalize(path);
        if normalized.spelling() == "/" {
            // A bucket's top can't be renamed at all, which `rename` says.
            return Some(Ok(RenameWork::OneCall));
        }
        let entries = self.entries.read_ignore_poison();
        Some(match entries.get(&*normalized) {
            None => Err(VolumeError::NotFound(shown(&normalized))),
            Some(entry) if entry.metadata.is_directory => Ok(RenameWork::CopyThenDelete),
            Some(_) => Ok(RenameWork::OneCall),
        })
    }

    /// Where an object store's rename stops short of the plain rename: a folder
    /// is refused, and a source whose delete the store refuses keeps its bytes
    /// with the copy already landed at `to`. `None` lets the rename run whole.
    pub(super) fn object_store_rename_stops(&self, from: &AppPath, to: &AppPath, force: bool) -> Option<VolumeError> {
        if !self.server.object_store_renames {
            return None;
        }
        let from_normalized = self.normalize(from);
        let content = {
            let entries = self.entries.read_ignore_poison();
            let Some(entry) = entries.get(&*from_normalized) else {
                return Some(VolumeError::NotFound(shown(&from_normalized)));
            };
            if entry.metadata.is_directory {
                return Some(VolumeError::NotSupported);
            }
            if !self.delete_fails {
                return None;
            }
            let to_normalized = self.normalize(to);
            if !force && from_normalized != to_normalized && entries.contains_key(&*to_normalized) {
                return Some(VolumeError::AlreadyExists(shown(&to_normalized)));
            }
            entry
                .content
                .clone()
                .unwrap_or_else(|| super::InMemoryContent::bytes(Vec::new()))
        };
        if let Err(refused) = self.replace_whole(to, content) {
            return Some(refused);
        }
        Some(VolumeError::IoError {
            message: "injected delete failure".into(),
            raw_os_error: None,
        })
    }

    /// How many files [`Self::with_copy_within`]'s server copied for a caller.
    pub fn server_copies(&self) -> usize {
        self.server.server_copies.load(Ordering::SeqCst)
    }

    /// Makes [`Volume::write_is_single_shot`](crate::volume::Volume::write_is_single_shot)
    /// answer `true` for a write of known length, standing in for a small upload
    /// to a share. Honest, since the double stores a write only at its stream's
    /// end; and a source that failed before that leaves nothing at the name, even
    /// with [`Self::with_continuable_writes`].
    pub fn with_single_shot_writes(mut self) -> Self {
        self.server.single_shot = true;
        self
    }

    /// Makes this volume a REMOTE transport carrying `window` operations at
    /// once: [`Volume::operations_are_local`](crate::volume::Volume::operations_are_local)
    /// answers `false` and `max_concurrent_ops` answers `window`. One is MTP's
    /// single USB transport; more is SMB's `network.smbConcurrency` (1..=32).
    ///
    /// # Panics
    ///
    /// On a `window` of zero, which no transport has.
    pub fn with_remote_window(mut self, window: usize) -> Self {
        assert!(window > 0, "a transport carries at least one operation");
        self.server.remote_window = Some(window);
        self
    }

    /// Whether a write of `length` is single-shot here.
    pub(super) fn writes_single_shot(&self, length: StreamLength) -> bool {
        self.server.single_shot && length.known().is_some()
    }

    /// The body of `copy_within`: `to` gets `from`'s bytes, created or replaced
    /// whole, once the progress callback let it go on, so a cancel leaves no
    /// partial. Files only; a full volume refuses it like a write.
    pub(super) fn copy_within_impl<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        on_progress: &'a (dyn Fn(u64, u64) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<u64, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !self.server.copies_within {
                return Err(VolumeError::NotSupported);
            }
            self.breathe().await;
            let content = {
                let normalized = self.normalize(from);
                let entries = self.entries.read_ignore_poison();
                let entry = entries
                    .get(&*normalized)
                    .ok_or_else(|| VolumeError::NotFound(shown(&normalized)))?;
                if entry.metadata.is_directory {
                    return Err(VolumeError::IsADirectory(shown(&normalized)));
                }
                entry
                    .content
                    .clone()
                    .unwrap_or_else(|| super::InMemoryContent::bytes(Vec::new()))
            };
            let size = content.len();
            self.check_room_for(size)?;
            if on_progress(size, size).is_break() {
                return Err(VolumeError::Cancelled("Operation cancelled".into()));
            }
            self.replace_whole(to, content)?;
            self.server.server_copies.fetch_add(1, Ordering::SeqCst);
            self.patch_created(&self.normalize(to)).await;
            Ok(size)
        })
    }
}

impl InMemoryVolume {
    /// The body of `write_at_offset`: `target`'s bytes before `at` (zeros
    /// where it's shorter), then the stream's, then whatever of the old file
    /// lies past them, landed in one step once the stream ends and the
    /// progress callback let it go on, so a cancel leaves the file as it was.
    pub(super) fn write_at_offset_impl<'a>(
        &'a self,
        target: &'a AppPath,
        at: u64,
        mut stream: Box<dyn crate::volume::VolumeReadStream>,
        on_progress: &'a (dyn Fn(u64) -> std::ops::ControlFlow<()> + Sync),
    ) -> Pin<Box<dyn Future<Output = Result<u64, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            if !self.server.writes_at_offset {
                return Err(VolumeError::NotSupported);
            }
            self.breathe().await;
            let old = {
                let normalized = self.normalize(target);
                let entries = self.entries.read_ignore_poison();
                match entries.get(&*normalized) {
                    Some(entry) if entry.metadata.is_directory => {
                        return Err(VolumeError::IsADirectory(shown(&normalized)));
                    }
                    Some(entry) => entry.content.clone(),
                    None => None,
                }
            };
            let old = old.unwrap_or_else(|| super::InMemoryContent::bytes(Vec::new()));
            let at_usize = usize::try_from(at).map_err(|_| VolumeError::NotSupported)?;
            let mut bytes = old.read_at(0, at_usize);
            bytes.resize(at_usize, 0);
            let mut written = 0u64;
            while let Some(chunk) = stream.next_chunk().await {
                let chunk = chunk?;
                written += chunk.len() as u64;
                bytes.extend_from_slice(&chunk);
                if on_progress(written).is_break() {
                    return Err(VolumeError::Cancelled("Operation cancelled".into()));
                }
            }
            let end = at + written;
            bytes.extend(old.read_at(end, usize::try_from(old.len().saturating_sub(end)).unwrap_or(0)));
            self.check_room_for((bytes.len() as u64).saturating_sub(old.len()))?;
            self.replace_whole(target, super::InMemoryContent::bytes(bytes))?;
            self.server.bytes_written_at_offset.fetch_add(written, Ordering::SeqCst);
            Ok(written)
        })
    }
}

#[cfg(test)]
#[path = "server_test.rs"]
mod tests;
