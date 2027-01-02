//! The four primitives the sweep's rules need, pointed at this machine's
//! filesystem or at one volume's own namespace ([`Surface`]), and the answers
//! they give. Split out of `in_flight_sweep.rs`, which holds the rules.
//!
//! Each surface takes its own path type ([`Surface::Path`]): the local one the OS's
//! `Path`, a volume one the app path its records hold. So a rule can't hand a
//! volume a native path or the local disk an app path, and a volume's names split
//! and join by the app path on every host (on Windows `std::path` read a POSIX
//! server's `a\b.txt` as `b.txt` in `a`).

use std::borrow::Borrow;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};

use super::{Outcome, local_name};
use crate::carry::{Beside, Carried, NobodyToTell, ToTheEnd, carry, carry_back, keep_beside};
use crate::local_disk::rename_exclusive as rename_local_exclusive;
use crate::moved_temp::delete_left_temp;
use crate::unique_name::{AppNameCandidates, NameCandidates, recovered_sibling, recovered_sibling_app};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{RemovalRefusal, remove_file_clearing_blockers};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::staging::is_staging_temp_name;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

/// Which filesystem answers a record's paths, and the four primitives the rules
/// need from it, on the paths that filesystem speaks.
pub(super) trait Surface {
    /// The path this surface takes.
    type Path: ?Sized;
    /// [`Self::Path`]'s text, as a log line marks it.
    type LogText: cmdr_fs::log_private::LogText + ?Sized;
    /// [`Self::Path`], owned.
    type Owned: Borrow<Self::Path> + Clone;
    /// The ` (N)` names a rescue tries after the bare ` (recovered)` one.
    type Candidates<'a>: RescueNames<Self::Owned>
    where
        Self::Path: 'a;

    async fn standing_at(&self, path: &Self::Path) -> Standing;
    /// Whether the folder `path` sits in isn't there either: then this may not be the drive the
    /// record is about, and `path` missing says nothing.
    async fn has_no_folder(&self, path: &Self::Path) -> bool;
    async fn remove_file(&self, path: &Self::Path) -> Removal;
    /// Removes a staged partial the record has matched as OURS.
    async fn remove_temp(&self, path: &Self::Path) -> Removal;
    /// Removes a directory ONLY if it is empty.
    async fn remove_empty_dir(&self, path: &Self::Path) -> Removal;
    async fn rename_no_replace(&self, from: &Self::Path, to: &Self::Path) -> Renaming;
    /// Brings what a stopped move left at `aside` back into the folder at `home`, on a store that
    /// moves a folder file by file (`carry.rs`). `Refused` everywhere else, where a folder moves
    /// whole or not at all.
    async fn gather(&self, aside: &Self::Path, home: &Self::Path) -> Renaming;
    /// Whether the files in the FOLDER at `path` come to `bytes` in all, not counting what a file
    /// manager or an unfinished transfer leaves there. `Some(false)` when `bytes` is 0, which
    /// proves nothing; `None` when it couldn't be read.
    async fn holds_all(&self, path: &Self::Path, bytes: u64) -> Option<bool>;
    /// Moves the FOLDER at `path` to a ` (unfinished)` name beside it, and answers that name.
    /// `None` when it isn't a folder, or it stays.
    async fn keep_unfinished(&self, path: &Self::Path) -> Option<Self::Owned>;

    /// The last name, as a person reads it (lossy), for the kind check and the notices.
    fn name_of(path: &Self::Path) -> Option<String>;
    /// The last name as the operation log spells it, `None` for one it can't.
    fn journal_name(path: &Self::Path) -> Option<String>;
    /// `path`'s text for a log line, which the caller marks (`LogPrivate::new`).
    fn log_text(path: &Self::Path) -> &Self::LogText;
    /// The bare ` (recovered)` sibling of `destination`, or `None` when it has none.
    fn recovered(destination: &Self::Path) -> Option<Self::Owned>;
    /// The ` (N)` variants of `recovered`.
    fn candidates(recovered: &Self::Path) -> Self::Candidates<'_>;
}

/// The ` (N)` names a rescue tries, in order.
pub(super) trait RescueNames<Owned> {
    /// The next name, or `None` when there's no other one to try.
    fn next_name(&mut self) -> Option<Owned>;
    /// How many names were handed out.
    fn attempts(&self) -> u32;
}

/// This machine's filesystem, on native paths.
pub(super) struct LocalSurface;

/// One volume's own namespace, on its app paths.
pub(super) struct VolumeSurface(pub(super) Arc<dyn Volume>);

/// What is standing at a path.
///
/// ❗ [`Unknown`](Self::Unknown) is never read as [`Missing`](Self::Missing): a
/// restore aimed at a path nobody could look at would bury whatever is there.
pub(super) enum Standing {
    Missing,
    /// A regular file, how big it is, and when it was last saved (Unix seconds), where that's known.
    File {
        size: u64,
        modified_at: Option<u64>,
    },
    /// A directory, a symlink, or anything else that isn't a plain file.
    Other,
    /// The question couldn't be answered.
    Unknown,
}

fn modified_secs(meta: &std::fs::Metadata) -> Option<u64> {
    let since = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(since.as_secs())
}

/// How a removal ended.
pub(super) enum Removal {
    Removed,
    AlreadyGone,
    /// Including a `remove_dir` on a directory that isn't empty, which is the
    /// staging-folder rule working.
    Refused,
}

impl Removal {
    pub(super) fn into_outcome(self) -> Outcome {
        match self {
            Self::Removed => Outcome::Swept,
            Self::AlreadyGone => Outcome::AlreadyGone,
            Self::Refused => Outcome::Deferred,
        }
    }
}

/// How a no-replace rename ended.
pub(super) enum Renaming {
    Renamed,
    /// The name is taken, so the caller may try another one.
    Occupied,
    Refused,
}

impl Surface for LocalSurface {
    type Path = Path;
    type LogText = Path;
    type Owned = PathBuf;
    type Candidates<'a> = NameCandidates<'a>;

    async fn standing_at(&self, path: &Path) -> Standing {
        match cmdr_fs::disk::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => Standing::File {
                size: meta.len(),
                modified_at: modified_secs(&meta),
            },
            Ok(_) => Standing::Other,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Standing::Missing,
            Err(e) => {
                log::debug!(target: "copy", "couldn't read what's at {}: {e}", LogPrivate::path(path));
                Standing::Unknown
            }
        }
    }

    async fn has_no_folder(&self, path: &Path) -> bool {
        path.parent().is_some_and(
            |folder| matches!(cmdr_fs::disk::symlink_metadata(folder), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        )
    }

    async fn remove_file(&self, path: &Path) -> Removal {
        match cmdr_fs::disk::remove_file(path) {
            Ok(()) => Removal::Removed,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Removal::AlreadyGone,
            Err(e) => {
                log::debug!(target: "copy", "couldn't remove the leftover {}: {e}", LogPrivate::file_path(path));
                Removal::Refused
            }
        }
    }

    /// One that refuses is cleared and retried once: an APFS clone copies the
    /// source's `uchg` and ACL onto the temp in the same call, so a crash before
    /// the landing clears them leaves a temp `unlink` refuses
    /// (`cmdr_fs::metadata::remove_file_clearing_blockers`). ❌ Only a temp: an
    /// aside is the user's own file, and its flags are theirs.
    async fn remove_temp(&self, path: &Path) -> Removal {
        match remove_file_clearing_blockers(path) {
            Ok(()) => Removal::Removed,
            Err(RemovalRefusal::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Removal::AlreadyGone,
            Err(refusal) => {
                log::debug!(target: "copy", "couldn't remove the leftover {}: {refusal:?}", LogPrivate::file_path(path));
                Removal::Refused
            }
        }
    }

    /// ❌ Never `remove_dir_all`, and never the bare `remove_dir`, which takes a folder of `._`
    /// files for empty on a FAT drive.
    async fn remove_empty_dir(&self, path: &Path) -> Removal {
        match cmdr_fs::dir_read::remove_empty_dir(path) {
            Ok(()) => Removal::Removed,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Removal::AlreadyGone,
            Err(e) => {
                log::debug!(target: "copy", "leaving the staging folder {}: {e}", LogPrivate::dir_path(path));
                Removal::Refused
            }
        }
    }

    async fn rename_no_replace(&self, from: &Path, to: &Path) -> Renaming {
        // The primitive `overwrite::rename_no_replace` delegates to, named at
        // its home: `overwrite` tracks through this ledger, so reaching back
        // up into it would weld the two modules into a cycle.
        match rename_local_exclusive(from, to) {
            Ok(()) => Renaming::Renamed,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Renaming::Occupied,
            Err(e) => {
                log::debug!(
                    target: "copy",
                    "couldn't put {} at {}: {e}",
                    LogPrivate::path(from),
                    LogPrivate::path(to)
                );
                Renaming::Refused
            }
        }
    }

    async fn gather(&self, _aside: &Path, _home: &Path) -> Renaming {
        Renaming::Refused
    }

    /// Only the volume engine sets a file aside for a folder that lands over several copies
    /// (`ItemKind::HeldForFolder`), and its records are never this surface's.
    async fn keep_unfinished(&self, _path: &Path) -> Option<PathBuf> {
        None
    }

    async fn holds_all(&self, _path: &Path, _bytes: u64) -> Option<bool> {
        Some(false)
    }

    fn name_of(path: &Path) -> Option<String> {
        path.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn journal_name(path: &Path) -> Option<String> {
        local_name(path)
    }

    fn log_text(path: &Path) -> &Path {
        path
    }

    fn recovered(destination: &Path) -> Option<PathBuf> {
        Some(recovered_sibling(destination))
    }

    fn candidates(recovered: &Path) -> NameCandidates<'_> {
        NameCandidates::for_file(recovered)
    }
}

impl Surface for VolumeSurface {
    type Path = AppPath;
    type LogText = AppPath;
    type Owned = AppPathBuf;
    type Candidates<'a> = AppNameCandidates<'a>;

    async fn standing_at(&self, path: &AppPath) -> Standing {
        match self.0.get_metadata(path).await {
            Ok(entry) if entry.is_directory || entry.is_symlink => Standing::Other,
            // A backend that can't say how big a file is can't prove a
            // replacement finished, so the aside is kept.
            Ok(entry) => entry.size.map_or(Standing::Other, |size| Standing::File {
                size,
                modified_at: entry.modified_at,
            }),
            Err(VolumeError::NotFound(_)) => Standing::Missing,
            Err(e) => {
                log::debug!(target: "copy", "couldn't read what's at {}: {e}", LogPrivate::path(path), e = LogError(&e));
                Standing::Unknown
            }
        }
    }

    async fn has_no_folder(&self, path: &AppPath) -> bool {
        match path.parent() {
            Some(folder) => matches!(self.0.get_metadata(folder).await, Err(VolumeError::NotFound(_))),
            None => false,
        }
    }

    async fn remove_file(&self, path: &AppPath) -> Removal {
        self.removed(path, self.0.delete(path).await)
    }

    async fn remove_temp(&self, path: &AppPath) -> Removal {
        // Its folder may have been renamed, or moved to ` (unfinished)` by this very sweep.
        self.removed(path, delete_left_temp(&*self.0, path).await)
    }

    /// A volume has no primitive that promises an empty-only removal, so it
    /// refuses rather than listing and racing.
    async fn remove_empty_dir(&self, path: &AppPath) -> Removal {
        log::warn!(
            target: "copy",
            "leaving the staging folder {}: only the local filesystem can promise an empty-only removal",
            LogPrivate::dir_path(path)
        );
        Removal::Refused
    }

    async fn rename_no_replace(&self, from: &AppPath, to: &AppPath) -> Renaming {
        // The backends' no-clobber rename, the same one `displaced_destination` leans on, and file
        // by file where a store has none for this entry.
        self.moved(carry(&*self.0, from, to, &ToTheEnd).await, from, to)
    }

    async fn gather(&self, aside: &AppPath, home: &AppPath) -> Renaming {
        if !self.0.renames_can_copy() {
            return Renaming::Refused;
        }
        self.moved(carry_back(&*self.0, aside, home, &ToTheEnd).await, aside, home)
    }

    async fn holds_all(&self, path: &AppPath, bytes: u64) -> Option<bool> {
        if bytes == 0 {
            return Some(false);
        }
        let mut found = 0u64;
        let mut waiting = vec![path.to_owned()];
        while let Some(folder) = waiting.pop() {
            for entry in self.0.list_directory(&folder, None).await.ok()? {
                let name = entry.name.wire();
                match EntryKind::of(&entry) {
                    EntryKind::Directory => waiting.push(entry.path.as_app_path().to_owned()),
                    // A link has the few bytes of its target, on both sides.
                    EntryKind::File | EntryKind::Symlink
                        if !OsJunkFiles::Skip.leaves_out_str(&name, false) && !is_staging_temp_name(&name) =>
                    {
                        found = found.saturating_add(entry.size.unwrap_or(0));
                    }
                    _ => {}
                }
            }
            if found >= bytes {
                return Some(true);
            }
        }
        Some(false)
    }

    async fn keep_unfinished(&self, path: &AppPath) -> Option<AppPathBuf> {
        if !matches!(self.0.entry_kind(path).await, Ok(EntryKind::Directory)) {
            return None;
        }
        keep_beside(&*self.0, path, path, Beside::Unfinished, &ToTheEnd, &NobodyToTell)
            .await
            .map(|kept| kept.at)
    }

    /// The name as a person reads it: each escape as U+FFFD, what its `std::path` value's
    /// `to_string_lossy` read for a name that isn't text.
    fn name_of(path: &AppPath) -> Option<String> {
        path.file_name().map(|name| name.shown().into_owned())
    }

    fn journal_name(path: &AppPath) -> Option<String> {
        path.file_name().map(|name| name.wire().into_owned())
    }

    fn log_text(path: &AppPath) -> &AppPath {
        path
    }

    fn recovered(destination: &AppPath) -> Option<AppPathBuf> {
        recovered_sibling_app(destination)
    }

    fn candidates(recovered: &AppPath) -> AppNameCandidates<'_> {
        AppNameCandidates::for_file(recovered)
    }
}

impl VolumeSurface {
    fn removed(&self, path: &AppPath, answer: Result<(), VolumeError>) -> Removal {
        match answer {
            Ok(()) => Removal::Removed,
            Err(VolumeError::NotFound(_)) => Removal::AlreadyGone,
            Err(e) => {
                log::debug!(target: "copy", "couldn't remove the leftover {}: {e}", LogPrivate::file_path(path), e = LogError(&e));
                Removal::Refused
            }
        }
    }

    fn moved(&self, carried: Result<Carried, VolumeError>, from: &AppPath, to: &AppPath) -> Renaming {
        match carried {
            Ok(Carried::Whole) => Renaming::Renamed,
            Ok(Carried::InPart) | Err(VolumeError::AlreadyExists(_)) => Renaming::Occupied,
            // ❌ Not `Occupied`: each further name would cost another whole copy.
            Ok(Carried::Stayed) => Renaming::Refused,
            Err(e) => {
                log::debug!(
                    target: "copy",
                    "couldn't put {} at {}: {e}",
                    LogPrivate::path(from),
                    LogPrivate::path(to), e = LogError(&e)
                );
                Renaming::Refused
            }
        }
    }
}

impl RescueNames<PathBuf> for NameCandidates<'_> {
    fn next_name(&mut self) -> Option<PathBuf> {
        let next = self.current();
        self.advance();
        Some(next)
    }

    fn attempts(&self) -> u32 {
        NameCandidates::attempts(self)
    }
}

impl RescueNames<AppPathBuf> for AppNameCandidates<'_> {
    fn next_name(&mut self) -> Option<AppPathBuf> {
        let next = self.current()?;
        self.advance();
        Some(next)
    }

    fn attempts(&self) -> u32 {
        AppNameCandidates::attempts(self)
    }
}
