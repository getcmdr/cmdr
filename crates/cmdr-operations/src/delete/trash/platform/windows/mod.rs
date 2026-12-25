//! Windows: the Recycle Bin, through the Shell's `IFileOperation` (Microsoft's
//! replacement for `SHFileOperationW` since Vista), one item per call.
//!
//! ❗ The Shell DELETES an item it can't recycle (a share, a removable or `subst`
//! drive, a bin that's full or turned off, an item too big for it), silently under
//! `FOF_NO_UI`. Three walls, each leaving the item where it is and saying why: no bin
//! (`NoTrashForVolume`), too big for it (`PastBinLimit`), or a bin that didn't take it
//! (`BinRefused`), where the UI offers no permanent delete:
//!
//! - `bin.rs`, before the Shell: a drive that keeps no bin (`cmdr_local::recycle_bin`, the
//!   answer the volume's `has_trash` and the volume list read too), and a FILE past the
//!   bin's size limit, which the Shell announces as a recycle and then deletes for good,
//!   so its flags don't tell the sink. A bin whose folders are damaged stops here too, since the
//!   Shell would raise its own dialog.
//! - `shell.rs`'s sink: every delete announced without `TSF_DELETE_RECYCLE_IF_POSSIBLE`,
//!   any delete past the first (the Shell fell back to a folder's children, which it does
//!   when the folder can't move whole), and a recycle `bin.rs` no longer agrees with.
//!
//! A veto of the item itself is asked again a few times ([`ask_until_settled`]): the Shell
//! also answers that way for a moment while another delete is making the drive's bin (#2161).
//!
//! ❌ Never pass `FOF_WANTNUKEWARNING` instead: it shows the Shell's own dialog.
//!
//! The in-trash location is the Shell's `$R…` item under
//! `<drive>\$Recycle.Bin\<SID>\`, returned in the app spelling, so the trash undo
//! renames it back; [`forget_restored`] then deletes its `$I…` record, without
//! which the Recycle Bin would list an entry whose item is gone.

mod bin;
mod shell;

use cmdr_fs::disk as fs;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, NativeRefusal, NotPlainSafe};
use cmdr_fs::volume::path_grammar::host_app_path;

use super::super::super::super::mutation_error::MutationError;
use super::super::super::super::types::TrashRefusalKind;

use super::folder_weight::FolderWeight;
use crate::trash_landing::TrashLanding;
use bin::Bin;
use shell::{Recycled, Refusal, Veto, VetoTrigger};

/// The Shell's file operation reports where each item landed (`reversibility.rs`).
pub(crate) const REPORTS_WHERE_IT_LANDS: bool = true;

/// [`move_to_trash_sync`]: there's no Finder to ask here.
pub(crate) fn move_to_trash_with(
    path: &Path,
    _finder: super::super::FinderFallback,
    _person: &dyn super::PersonWait,
) -> Result<TrashLanding, MutationError> {
    recycle(path)
}

/// [`recycle`] for a caller with nobody to tell where the item is.
pub fn move_to_trash_sync(path: &Path) -> Result<Option<PathBuf>, MutationError> {
    recycle(path).map(|landing| landing.path().map(Path::to_path_buf))
}

/// Moves `path` to the Recycle Bin. On a worker thread: the call blocks for as long
/// as the Shell takes (a rename on the same drive, so a folder costs one move).
fn recycle(path: &Path) -> Result<TrashLanding, MutationError> {
    if fs::symlink_metadata(path).is_err() {
        return Err(MutationError::NotFound {
            path: crate::wire_paths::engine_text(path),
        });
    }
    // The Shell parses a plain path, ❌ never the verbatim `\\?\` form the file APIs take. ❌ Nor
    // the plain spelling of a name it would rewrite: asked to recycle `notes.`, it takes `notes`.
    let plain = shell_spelling(path)?;
    let landed = match ask_until_settled(|| weigh_and_recycle(&plain), std::thread::sleep) {
        Ok(Recycled::InBin(landed)) => TrashLanding::At(host_app_path(landed)),
        // A success with no bin item is how the Shell reports a delete for good it chose
        // itself (an item past the bin's limit that `bin.rs` didn't catch). Nothing can
        // bring it back, so the person is told, and it's said loudly for a report to carry.
        Ok(Recycled::Unnamed) => {
            log::error!(
                target: "trash",
                "the Shell reported {} recycled but named no Recycle Bin item: it may be deleted for good",
                cmdr_fs::log_private::LogPrivate::path(path)
            );
            TrashLanding::MayBeDeleted
        }
        Err(refusal) => {
            return Err(MutationError::TrashRefused {
                reason: reason_for(refusal, || bin::weigh_folder(&plain)),
                detail: refusal.to_string(),
                codes: None,
            });
        }
    };
    // The Shell answers a skipped item with a success code too (`COPYENGINE_S_*`), so a
    // "recycled" item still in place wasn't: say so, ❌ never journal a trash that didn't happen.
    if fs::symlink_metadata(path).is_ok() {
        return Err(MutationError::TrashRefused {
            reason: TrashRefusalKind::Other,
            detail: "the Shell reported the item recycled, but it's still in place".into(),
            codes: None,
        });
    }
    Ok(landed)
}

/// Why an item stayed: a wall in front of the Shell, or the Shell's own answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stopped {
    /// `bin.rs`: the drive keeps no bin.
    KeepsNone,
    /// `bin.rs`: a file past the bin's size limit.
    PastLimit,
    /// `bin.rs`: the item couldn't be read, so it couldn't be weighed.
    Unread,
    /// `bin.rs`: the bin's folders are damaged, seen before the Shell or by the sink.
    BinDamaged,
    /// The Shell's own answer, or the sink's veto.
    Shell(Refusal),
}

/// The reason the person reads. The Shell refuses a folder too big for the bin exactly as it
/// refuses anything for a damaged one, so `weigh_folder` tells those two apart, and ❌ nothing
/// blames the bin while that isn't known.
fn reason_for(stopped: Stopped, weigh_folder: impl FnOnce() -> FolderWeight) -> TrashRefusalKind {
    match stopped.kind() {
        // Seen on the disk, so there's nothing to tell apart.
        kind if stopped == Stopped::BinDamaged => kind,
        TrashRefusalKind::BinRefused => match weigh_folder() {
            FolderWeight::Fits => TrashRefusalKind::BinRefused,
            FolderWeight::PastLimit => TrashRefusalKind::PastBinLimit,
            FolderWeight::Unknown => TrashRefusalKind::Other,
        },
        kind => kind,
    }
}

impl From<Refusal> for Stopped {
    /// The sink's second look at the bin (`bin.rs`) finds the same damage the first one does, so
    /// it's the same answer.
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::NoRecycleBin(Veto {
                trigger: VetoTrigger::NoLongerFits(Bin::Damaged),
                ..
            }) => Self::BinDamaged,
            refusal => Self::Shell(refusal),
        }
    }
}

impl Stopped {
    fn kind(self) -> TrashRefusalKind {
        match self {
            Self::KeepsNone => Bin::KeepsNone.refusal(),
            Self::PastLimit => Bin::PastLimit.refusal(),
            Self::Unread => Bin::Unread.refusal(),
            Self::BinDamaged => Bin::Damaged.refusal(),
            Self::Shell(refusal) => refusal.kind(),
        }
    }

    /// Whether the Shell offered no recycle for the item itself, on a drive `bin.rs` had just read
    /// a bin for, or the bin's folders didn't open: what both answer for a moment while a drive's
    /// bin is being made.
    fn may_pass(self) -> bool {
        matches!(
            self,
            Self::BinDamaged
                | Self::Shell(Refusal::NoRecycleBin(Veto {
                    trigger: VetoTrigger::NotRecycling,
                    ..
                }))
        )
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeepsNone => {
                f.write_str("this drive keeps no Recycle Bin (not a fixed disk, or its bin is turned off)")
            }
            Self::PastLimit => f.write_str("the item is past the Recycle Bin's size limit"),
            Self::Unread => f.write_str("the item can't be read, so it can't be held against the Recycle Bin's limit"),
            Self::BinDamaged => f.write_str("the drive's $Recycle.Bin can't be opened, so it's damaged"),
            Self::Shell(refusal) => refusal.fmt(f),
        }
    }
}

/// One try behind all three walls: the item weighed as it is now, then the Shell asked.
fn weigh_and_recycle(plain: &Path) -> Result<Recycled, Stopped> {
    // Asked before the Shell: a file too big for the bin is one whose flags don't tell the
    // sink (`bin.rs`), and a drive with no bin at all gets a second wall in front of the veto.
    match bin::verdict(plain) {
        Bin::Takes => shell::recycle(plain).map_err(Stopped::from),
        Bin::KeepsNone => Err(Stopped::KeepsNone),
        Bin::PastLimit => Err(Stopped::PastLimit),
        Bin::Unread => Err(Stopped::Unread),
        Bin::Damaged => Err(Stopped::BinDamaged),
    }
}

/// How long to wait before each further try at a refusal that may pass. Short, since a bin that
/// stays broken costs it for every item (the measurements: `DETAILS.md` § Windows).
const WAITS: [Duration; 3] = [
    Duration::from_millis(10),
    Duration::from_millis(50),
    Duration::from_millis(100),
];

/// Runs `attempt`, and again after each of [`WAITS`] while the Shell says it wouldn't recycle an
/// item on a drive that keeps a bin (`DETAILS.md` § Windows, "The first delete on a drive"). ❗ Each
/// try passes every wall afresh: this asks again, ❌ it never relaxes the veto, and the last answer
/// stands.
fn ask_until_settled<T>(
    mut attempt: impl FnMut() -> Result<T, Stopped>,
    mut wait: impl FnMut(Duration),
) -> Result<T, Stopped> {
    let mut answer = attempt();
    for (retry, pause) in WAITS.into_iter().enumerate() {
        match &answer {
            Err(stopped) if stopped.may_pass() => {
                log::warn!(target: "trash", "asking the Shell again (retry {}): {stopped}", retry + 1);
            }
            _ => break,
        }
        wait(pause);
        answer = attempt();
    }
    answer
}

/// Never reached: [`trash_dir_for_path`] names no folder here.
pub(in super::super) fn trash_folder_facts(_trash: &Path) -> String {
    "no trash folder to read".to_string()
}

/// `None`: the Recycle Bin is a Shell folder with no path a pane can list (its
/// `$Recycle.Bin\<SID>` folder shows only the `$R` and `$I` names), so "Go to Recycle
/// Bin" opens it in File Explorer instead (the app's `open_trash_view`).
pub fn trash_dir_for_path(_path: &Path) -> Option<PathBuf> {
    None
}

/// Deletes the `$I…` record beside a `$R…` item a restore renamed back out, so the
/// Recycle Bin stops listing it. A path that isn't a Recycle Bin item, or a record
/// already gone, is left alone.
pub(crate) fn forget_restored(in_trash: &Path) {
    let Some(record) = recycle_record_of(in_trash) else {
        return;
    };
    if let Err(e) = fs::remove_file(&record)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!(
            target: "trash",
            "couldn't remove the Recycle Bin record {}: {}",
            cmdr_fs::log_private::LogPrivate::path(&record),
            cmdr_fs::log_error::LogError(&cmdr_fs::error_detail::ErrorDetail::from_io(&e))
        );
    }
}

/// The plain Win32 spelling the Shell parses (`C:\Users\x`, `\\server\share\x`), from
/// an app path or a native one.
///
/// # Errors
///
/// `TrashRefused` when there's none that names this very item: `NameNotRecyclable` for a name
/// Win32 rewrites, here or in a folder above, and `Other` for the rest (a path past `MAX_PATH`).
fn shell_spelling(path: &Path) -> Result<PathBuf, MutationError> {
    let refused = |reason, detail: &'static str| MutationError::TrashRefused {
        reason,
        detail: detail.into(),
        codes: None,
    };
    let app = AppPathBuf::from_native(path)
        .map_err(|_| refused(TrashRefusalKind::Other, "the Shell can't name this path"))?;
    app.to_native_plain().map_err(|why| match why {
        NativeRefusal::NotPlainSafe(NotPlainSafe::TrailingDotOrSpace | NotPlainSafe::ReservedName) => refused(
            TrashRefusalKind::NameNotRecyclable,
            "the Shell would read this name as another item's",
        ),
        _ => refused(TrashRefusalKind::Other, "the Shell can't name this path (too long)"),
    })
}

/// The `$I…` record of the Recycle Bin item `$R…` at `item`, when `item` sits in a
/// `$Recycle.Bin\<SID>\` folder: the same name with its second character flipped.
fn recycle_record_of(item: &Path) -> Option<PathBuf> {
    let name = item.file_name()?.to_str()?;
    let suffix = name.strip_prefix("$R")?;
    let sid_folder = item.parent()?;
    let bin = sid_folder.parent()?.file_name()?.to_str()?;
    if !bin.eq_ignore_ascii_case("$Recycle.Bin") {
        return None;
    }
    // allowed-std-join: the Recycle Bin's native folder
    Some(sid_folder.join(format!("$I{suffix}")))
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
