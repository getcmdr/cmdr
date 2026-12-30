//! A same-volume move's Overwrite of a file by ONE forced rename, where the server replaces in
//! one step (`Volume::supports_atomic_replace_rename`: SMB, NFS). The name always holds the whole
//! old file or the whole new one, and a drop at any moment leaves it so.
//!
//! **Which files.** Two plain files the server PROVES are two, by node ([`Ends`]). ❗ A forced
//! rename between two names of one file (a hard link, a folder reached two ways) does nothing on
//! a POSIX server and says it worked, so the item would count as moved with its source still
//! there. Everything else takes the two steps it always took (`displaced_destination.rs`): a
//! link at either end, a Read-only file, a server that names no nodes, a volume over a local
//! path (a share the OS mounted hides its links), and any look that didn't answer.
//!
//! **A lost reply** (`../cut_off_call.rs`, [`Look`]). The unforced rename's rule, "the source is
//! gone and something is at the destination", proves nothing here: something was there all along.
//! A rename keeps the node, so the destination says which it is:
//!
//! - **The source's node**: it landed.
//! - **The old file's node, and the file is as it was** ([`Stamp`]): it never happened. The forced
//!   rename runs again. ❗ The node alone doesn't say so: a server hands a deleted file's number out
//!   again (ext4 at once), and a program can save into the old file.
//! - **Nothing at the name**: the old file went meanwhile. An UNFORCED rename runs, so whatever
//!   comes to the name after the look is refused, not replaced.
//! - **Anything else**: somebody's new file, or a link or a folder, which nobody agreed to replace.
//!   The item fails as a taken name.
//! - **No answer**: the item fails, ❌ never a guess.
//!
//! **A refusal** is read against the destination too, since a rename whose reply was lost can go
//! through after the look, or have its answer replaced by an error. Then a refusal that may be
//! about the replacing itself takes the two steps, and one that isn't (the source gone, the
//! disk full, a wait that gave up) fails with both files where they were.

use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{DosAttributes, ListedFlags, UserFlags};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use super::super::super::removal::{Stamp, StillThe};
use super::super::super::state::WriteOperationState;
use super::super::super::types::WriteOperationError;
use super::super::cut_off_call::{CutOff, Settled, ride_out_drops};
use super::super::volume_outage::OutageEnd;
use super::cut_off_rename::rename_failure;
use super::displaced_destination::{DisplacedDestination, displace_destination};
use super::transfer_error::failed_path_text;

/// How far [`replace_file`] took a move of one file over another.
#[allow(
    clippy::large_enum_variant,
    reason = "one short-lived value per replaced file, taken apart where it's returned: a box would buy nothing"
)]
pub(super) enum FileReplaced {
    /// The source is at the name, and what was there is gone.
    Landed,
    /// It takes two steps: the old file is set aside (`None` when nothing was there after all),
    /// and the caller's own unforced rename takes the name, then answers for the aside.
    SetAside(Option<DisplacedDestination>),
}

/// Moves the file at `source` over the file at `dest` in one step where that's safe, and
/// otherwise frees the name for the caller's rename.
///
/// # Errors
///
/// Nothing was set aside, and `dest` holds what it held (or, after a wait that gave up, the
/// moved file: the error says the connection went).
pub(super) async fn replace_file(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest: &AppPath,
) -> Result<FileReplaced, WriteOperationError> {
    if let Some(ends) = Ends::proven(volume.as_ref(), source, dest).await
        && in_one_step(state, volume, source, dest, ends).await?
    {
        state.placed.note_app(dest);
        return Ok(FileReplaced::Landed);
    }
    displace_destination(state, volume, dest, false)
        .await
        .map(FileReplaced::SetAside)
        .map_err(|e| e.into_write_error())
}

/// The nodes at the two names, proven to be two files, and how the one to be replaced looks.
#[derive(Clone, Copy)]
struct Ends {
    source: FileId,
    dest: FileId,
    dest_was: Stamp,
}

impl Ends {
    /// `None` for whatever a forced rename isn't proven safe for (module docs). The looks go out
    /// together, so they cost one round trip of waiting.
    async fn proven(volume: &dyn Volume, source: &AppPath, dest: &AppPath) -> Option<Self> {
        if !volume.supports_atomic_replace_rename() || volume.local_path().is_some() {
            return None;
        }
        let (source_kind, dest_kind, dest_entry, source_node, dest_node) = futures_util::join!(
            volume.entry_kind(source),
            volume.entry_kind(dest),
            volume.get_metadata(dest),
            volume.reached_node(source),
            volume.reached_node(dest),
        );
        let files = matches!((source_kind, dest_kind), (Ok(EntryKind::File), Ok(EntryKind::File)));
        let dest_entry = dest_entry.ok()?;
        let locked = match dest_entry.listed_flags {
            Some(ListedFlags::Dos(attributes)) => attributes.contains(DosAttributes::READ_ONLY),
            Some(ListedFlags::User(flags)) => flags.contains(UserFlags::LOCKED),
            None => false,
        };
        let ends = Self {
            source: source_node?,
            dest: dest_node?,
            dest_was: Stamp::of_listed(&dest_entry),
        };
        (files && !locked && ends.source != ends.dest).then_some(ends)
    }
}

/// What the last look after a drop found at the destination.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    /// Nothing dropped so far, or the old file is still there.
    OldFile,
    NameFree,
    /// Somebody else's file, or a server that wouldn't say.
    HandsOff,
}

/// Runs the forced rename. `Ok(false)`: refused with both files where they were, in a way two
/// steps may get past.
async fn in_one_step(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    source: &AppPath,
    dest: &AppPath,
    ends: Ends,
) -> Result<bool, WriteOperationError> {
    let look = Mutex::new(Look::OldFile);
    let ridden = ride_out_drops(
        state,
        volume,
        None,
        || {
            let force = *look.lock_ignore_poison() != Look::NameFree;
            volume.rename(source, dest, force)
        },
        || async {
            let (found, settled) = look_after_a_drop(volume.as_ref(), dest, ends).await;
            *look.lock_ignore_poison() = found;
            settled
        },
    )
    .await;
    let Err(CutOff { error, ended, in_doubt }) = ridden else {
        return Ok(true);
    };
    let found = *look.lock_ignore_poison();
    if ended == OutageEnd::NotWaitable && error.transport_fault().is_none() {
        if found != Look::HandsOff && volume.reached_node(dest).await == Some(ends.source) {
            log::info!(
                target: "move",
                "the replace of {} answered {}, but the moved file is there, so it landed",
                LogPrivate::path(dest),
                LogError(&error)
            );
            return Ok(true);
        }
        if found == Look::OldFile && may_be_about_replacing(&error) {
            log::debug!(
                target: "move",
                "{} can't be replaced in one step ({}), so it goes aside first",
                LogPrivate::path(dest),
                LogError(&error)
            );
            return Ok(false);
        }
    }
    let cut_off = CutOff { error, ended, in_doubt };
    Err(rename_failure(state, volume, (source, dest, false), cut_off).into_write_error())
}

/// What a drop left at `dest`, and what that says about the rename (module docs).
async fn look_after_a_drop(volume: &dyn Volume, dest: &AppPath, ends: Ends) -> (Look, Result<Settled, VolumeError>) {
    let run_again = |found| (found, Ok(Settled::RunAgain));
    let hands_off = |error| (Look::HandsOff, Err(error));
    let taken = || hands_off(VolumeError::AlreadyExists(failed_path_text(dest)));
    match volume.entry_kind(dest).await {
        Ok(EntryKind::File) => {}
        // ❗ A link's node is that of the file it leads to, which can be the source.
        Ok(_) => return taken(),
        Err(VolumeError::NotFound(_)) => return run_again(Look::NameFree),
        Err(error) => return hands_off(error),
    }
    match volume.reached_node(dest).await {
        Some(node) if node == ends.source => return (Look::OldFile, Ok(Settled::Landed)),
        Some(node) if node == ends.dest => {}
        Some(_) => return taken(),
        // It named the node before. A share that dropped again says so here, and is waited for.
        None => {
            return hands_off(match volume.entry_kind(dest).await {
                Err(error) if error.transport_fault().is_some() => error,
                _ => VolumeError::IoError {
                    message: "the server no longer says which file is at the destination".into(),
                    raw_os_error: None,
                },
            });
        }
    }
    match volume.get_metadata(dest).await {
        Ok(entry) if ends.dest_was.compare(&Stamp::of_listed(&entry)) == StillThe::Same => run_again(Look::OldFile),
        // ❗ Without a size or a date nothing says it's untouched, so it stays, too.
        Ok(_) => taken(),
        Err(VolumeError::NotFound(_)) => run_again(Look::NameFree),
        Err(error) => hands_off(error),
    }
}

/// Whether two steps may get past `refusal`: the server has no such rename, or another program
/// has the old file open. Not once the source is gone, the disk is full, or somebody stopped it.
fn may_be_about_replacing(refusal: &VolumeError) -> bool {
    !matches!(
        refusal,
        VolumeError::NotFound(_)
            | VolumeError::StorageFull { .. }
            | VolumeError::NoRoomOnThisComputer { .. }
            | VolumeError::ReadOnly(_)
            | VolumeError::Cancelled(_)
            | VolumeError::IsADirectory(_)
            | VolumeError::NotADirectory(_)
            | VolumeError::DirectConnectionOff(_)
    )
}

#[cfg(test)]
#[path = "one_step_replace_tests.rs"]
mod tests;
