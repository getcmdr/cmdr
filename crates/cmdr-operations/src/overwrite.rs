//! How a local write lands: the bytes always go to a `.cmdr-tmp-*` sibling and
//! take the destination's real name by a single same-directory `rename(2)`. An
//! existing file or link is replaced by that same rename, so its name always
//! holds the whole old file or the whole new one. A folder in the way, or a disk
//! that doesn't promise such a rename, sets the original aside first, so it
//! survives every failure up to the swap.
//!
//! **The invariant.** A local destination path must never hold a partial file.
//! Whatever a crash, a force-quit, or an abandoned worker thread leaves behind
//! wears a `.cmdr-tmp-*` name nobody mistakes for their data. Staging is what
//! makes abandoning a worker safe: it is writing to a temp nobody will rename.
//!
//! [`stage_and_land_file`] is the single landing for every local file copy —
//! APFS clone, chunked copy, `copy_file_range`, and the `std::fs::copy`
//! fallback all hand it a closure that puts bytes at a path.
//! [`safe_overwrite_dir`] is its type-agnostic sibling, for a materializer that
//! creates a directory rather than a file.
//!
//! **Rename-blocking metadata goes on AFTER the landing rename.** `uchg` or a
//! `deny delete` ACL on the temp makes the rename refuse (`EPERM`/`EACCES`), so
//! the closure hands that set back instead of writing it ([`Staged::landed`]),
//! and a temp that arrives wearing one anyway (an APFS clone copies the source's
//! flags and ACL in the same call) is cleared and retried once. Either way the
//! set lands on the FINAL name through `cmdr_fs::metadata::apply_landed`, or
//! goes back to a caller that renames the item again later ([`PostLanding`]).

use cmdr_fs::disk as fs;
use std::path::Path;
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{LandedMetadata, Unblock, apply_landed, clear_blockers};

use super::conflict::Onto;
use super::error_classification::classify_io_error;
use super::host::{Announced, AsideAttempt, OperationErrorReport};
use super::in_flight_temps::{self, ItemKind, TrackedRecord};
use super::mount_boundary::refuse_a_mount_inside;
use super::put_back::{is_in_use, put_back_local};
use super::removal::placeholder::{Cleared, clear_locally};
use super::share_links::FolderRemoval;
use super::state::WriteOperationState;
use super::types::{KeptAsideReason, RecoveredOriginal, WriteOperationError};
use cmdr_fs::staging::StagingTemp;

use super::displaced_entry::{DisplacedEntry, name_in_the_failure};
pub(super) use super::displaced_entry::{displace_with_directory, rename_no_replace};

/// What a write closure put at the staging path.
pub(super) struct Staged {
    pub bytes: u64,
    /// What has to go on after the landing rename (an ACL a chunked copy read
    /// off its source), so the temp never wears it. Empty for most files.
    pub landed: LandedMetadata,
}

impl Staged {
    /// A write with nothing to put on after landing.
    #[cfg_attr(
        all(any(target_os = "linux", target_os = "windows"), not(test)),
        expect(
            dead_code,
            reason = "both Linux arms and both Windows arms hand their source's ACL (and flags) to the landing"
        )
    )]
    pub(super) fn bytes(bytes: u64) -> Self {
        Staged {
            bytes,
            landed: LandedMetadata::default(),
        }
    }
}

/// Who puts the rename-blocking set on the landed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PostLanding {
    /// The landing does, on the final name. Every copy that lands where it stays.
    Apply,
    /// The caller does, after it renames the item again: a cross-FS move's
    /// staging landing, which Phase 3 still has to rename (and which a Locked or
    /// `deny delete` item would refuse).
    HandBack,
}

/// An Overwrite, or a free name.
impl From<bool> for Onto {
    fn from(replacing: bool) -> Self {
        if replacing { Self::Replaced } else { Self::FreeName }
    }
}

impl Onto {
    /// Clears `dest` of Cmdr's own empty file where one holds it: right before a landing takes the
    /// name, or where nothing will land and the name goes back. ❗ Only a landing that refuses a
    /// taken name may follow, and ❌ never a second call: by then an empty file there is somebody
    /// else's.
    pub(super) fn make_way(self, dest: &Path) {
        if self == (Self::HeldName { placeholder: true }) && clear_locally(dest) != Cleared::Yes {
            log::warn!(
                target: "copy",
                "the held name {} isn't Cmdr's empty file any more, so it stays",
                LogPrivate::path(dest)
            );
        }
    }
}

/// What [`stage_and_land_file`] landed.
pub(super) struct Landed {
    pub bytes: u64,
    /// The rename-blocking set the caller owes the item, under
    /// [`PostLanding::HandBack`]. Always empty under [`PostLanding::Apply`].
    pub handed_back: LandedMetadata,
}

/// Lands one local file write at `dest` through a staging sibling, replacing an
/// existing entry only when `onto` says so.
///
/// `write_bytes` is handed the STAGING path and must put the complete file
/// there; it never sees `dest`. That is the whole point: whatever it leaves
/// behind on a failure, a cancel, or a thread that never returns is a
/// recognizable temp, not a truncated file wearing the user's filename.
///
/// Steps:
/// 1. Run `write_bytes` against `dest.cmdr-tmp-{uuid}` (a sibling, so the
///    landing rename stays same-directory and therefore atomic).
/// 2. [`Onto::Replaced`] only: hand the temp's bytes to the drive
///    (`DeviceBarriers::hand_over`; a new file's sync waits for the barrier
///    pass). A file or a link then goes by ONE replacing rename
///    ([`replace_in_one_step`]), and steps 3 and 4 have nothing to do. For a
///    folder, a disk or a name that can't be replaced so, or a refusal two steps
///    may get past, rename the existing entry to `dest.cmdr-temp-{uuid}` (the
///    aside).
/// 3. Rename the temp onto `dest`, a [`Onto::HeldName`] cleared of Cmdr's own empty
///    file first. Only a replacing one clobbers: any other refuses an entry that
///    appeared underneath us ([`rename_no_replace`]), keeping the
///    `O_EXCL`-shaped guarantee a direct create used to give. A refusal the temp
///    itself causes (`uchg` or a `deny delete` ACL, which an APFS clone carries
///    over) is cleared and the rename retried ONCE; a second refusal surfaces the
///    first error, and the temp, now cleared, is removable.
/// 4. [`Onto::Replaced`] only: delete the aside.
/// 5. The rename-blocking set (the closure's plus whatever step 3 cleared) goes
///    on `dest` under [`PostLanding::Apply`], or back to the caller. Best effort:
///    a refusal is logged, the file stays landed. A crash between step 3 and
///    here leaves the file without its ACL or flags, and nothing records that.
///
/// A failure at any step before 3 completes leaves the original `dest`
/// untouched. The temp is registered as an in-flight partial for exactly as
/// long as it exists ([`super::in_flight_temps`]), so a quit or a crash mid-copy
/// leaves a swept-at-next-launch leftover rather than permanent litter.
///
/// **File→folder overwrite (incoming source file, existing dest folder).**
/// Local FS `rename(2)` happily swaps a directory aside under a new name, and
/// step 3 lands the source file at the original path. The aside is then removed
/// via `remove_dir_all`. The window during which the original directory is
/// gone-but-replaceable is bounded by step 3 (a single `rename` syscall). A
/// crash between step 2 and step 3 leaves a stray `dest.cmdr-temp-<uuid>/` that
/// a user can recognize and restore from.
pub(super) fn stage_and_land_file<F>(
    state: &Arc<WriteOperationState>,
    dest: Announced<'_>,
    onto: impl Into<Onto>,
    post_landing: PostLanding,
    write_bytes: F,
) -> Result<Landed, WriteOperationError>
where
    F: FnOnce(&Path) -> Result<Staged, WriteOperationError>,
{
    let dest = dest.path();
    let onto = onto.into();
    let replacing = onto == Onto::Replaced;
    replacing.then(|| refuse_a_mount_inside(dest)).transpose()?; // step 4 removes a replaced folder as a tree
    let replaced_folder = replacing.then(|| FolderRemoval::of(state, dest)).transpose()?;
    // A Locked destination the OS would let step 2 carry aside (Windows' read-only file)
    // stays, refused before a byte is written, as macOS's own rename refusal keeps one.
    if replacing && crate::local_disk::locked_against_removal(dest) {
        return Err(WriteOperationError::FileLocked {
            path: crate::wire_paths::engine_text(dest),
        });
    }
    // The temp's guard lives to the end of this function (and the aside's too,
    // when there is one), keeping the scratch out of the pane for as long as
    // it's on disk. One uuid covers both, so a crash leftover reads as two
    // halves of one overwrite.
    let uuid = cmdr_fs::staging::scratch_uuid();
    let owner = state.liveness_token();
    let temp = StagingTemp::mint_with_uuid(dest, uuid, owner.clone());
    let temp_path = temp.path();

    // Both halves of the write go into the downloads watcher's ignore set: the
    // CREATE lands on the temp and the RENAME carries it to the final name, and
    // the watcher keys on exact paths. Registering only the final name would let
    // a copy into ~/Downloads toast its own `.cmdr-tmp-*`. No-ops elsewhere.
    // The caller announced `dest` already (it's an `Announced`); the second
    // announce, right beside the landing, is a no-op bump.
    state.scope().host().announce(temp_path);
    state.scope().host().announce(dest);

    // Findable from the moment the file can exist until the moment it can't:
    // unlike the async cross-volume path (`transfer/staged_write.rs`), landing
    // here is one synchronous syscall, so there is no window in which the temp
    // holds the only complete copy of anything.
    let temp_record = in_flight_temps::track(state, ItemKind::Temp, temp_path);

    // Step 1: fill the temp.
    let Staged { bytes, mut landed } = match write_bytes(temp_path) {
        Ok(staged) => staged,
        Err(e) => {
            discard_temp(state, &temp_record);
            onto.make_way(dest);
            // The temp is a name the user never saw: the failure is about `dest`
            // (and the transfer tree finds its row by it).
            return Err(e.on_item_instead(temp_path, dest));
        }
    };

    // Replacing only: the bytes reach the drive BEFORE the user's file steps
    // aside. A new file's sync waits for the operation's next barrier pass,
    // but renaming unsynced bytes over the user's file means an OS crash can
    // leave neither version. Every strategy's temp, a clone's too (cheap: its
    // extents are the source's), so none can skip it.
    if replacing && let Err(e) = state.barriers.hand_over(temp_path) {
        discard_temp(state, &temp_record);
        return Err(WriteOperationError::WriteError {
            path: crate::wire_paths::engine_text(dest),
            message: format!("Couldn't flush destination to disk: {e}").into(),
        });
    }

    // Step 2, in one go where it can: the temp takes the name over the old file.
    if replacing && goes_in_one_step(dest) {
        match replace_in_one_step(state, temp_path, dest, &mut landed) {
            OneStep::Landed => {
                in_flight_temps::retire(state, &temp_record);
                state.barriers.note_renamed(temp_path, dest);
                return Ok(put_on_landed(dest, bytes, landed, post_landing));
            }
            // The old file is at its name, whole.
            OneStep::Failed(e) => {
                discard_temp(state, &temp_record);
                return Err(landing_failure(&e, dest));
            }
            OneStep::TakesTwo => {}
        }
    }

    // Step 2: move the existing entry out of the way (overwrite only).
    //
    // Recorded BEFORE the rename, with the size the replacement is about to
    // reach: a crash between the rename and the record would leave the user's
    // original wearing a scratch name with nothing that knows what it is. A
    // record for a rename that then fails is retired a line later, and would
    // have cost one `already gone` either way.
    // The aside is a third name this landing creates (the rename below), so the
    // host hears it first, same as the temp.
    let aside = replacing.then(|| StagingTemp::mint_aside(dest, uuid, owner));
    if let Some(aside) = &aside {
        state.scope().host().announce(aside.path());
    }
    let aside_record = aside.as_ref().map(|aside| {
        in_flight_temps::track(
            state,
            ItemKind::FileAside {
                destination: dest.to_path_buf(),
                expected_size: bytes,
                only: None,
            },
            aside.path(),
        )
    });
    if let Some(aside) = &aside
        && let Err(e) = fs::rename(dest, aside.path())
    {
        if let Some(record) = &aside_record {
            in_flight_temps::retire(state, record);
        }
        discard_temp(state, &temp_record);
        // Another program holding the destination open (Windows' sharing or lock
        // violation; no Unix code has the class) is the typed, retryable refusal.
        if cmdr_fs::os_error::OsErrorClass::of_io(&e) == Some(cmdr_fs::os_error::OsErrorClass::InUseByAnotherApp) {
            return Err(WriteOperationError::FileInUse {
                path: crate::wire_paths::engine_text(dest),
            });
        }
        return Err(WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(dest),
            message: format!("Failed to set aside existing destination: {}", e).into(),
        });
    }

    // Test seam: hold the overwrite open with the user's original sitting under
    // its scratch name, which is the exact window this file's ledger exists for.
    // No-op in production, which installs no park.
    #[cfg(test)]
    if aside.is_some() {
        state.scope().aside_park().park_if_armed();
    }

    // Step 3: give the bytes their real name.
    onto.make_way(dest);
    if let Err(e) = land_clearing_blockers(temp_path, &mut landed, || land_temp(temp_path, dest, replacing)) {
        // Restore the aside if we set one. If the restore ALSO fails, the user's
        // original survives orphaned under the recognizable `.cmdr-temp-<uuid>`
        // name, and its RECORD survives with it, so the next launch (or the
        // drive's return) puts it back rather than leaving it for someone to
        // find by hand (AGENTS.md principle 1: protect the user's data).
        //
        // Through the no-replace primitive, so putting the original back can't
        // itself destroy something that took the name while this write was in
        // flight: the original goes beside it then. One something else holds is
        // tried again first (`put_back.rs`). Wherever it ends up but home, the
        // person hears.
        if let (Some(aside), Some(record)) = (aside, aside_record) {
            let attempt = AsideAttempt::LandingRestore {
                original: dest.to_path_buf(),
            };
            let kept = DisplacedEntry::new(aside, dest, record, state).restore_reporting(attempt);
            name_in_the_failure(state, kept);
        }
        discard_temp(state, &temp_record);
        return Err(landing_failure(&e, dest));
    }
    // The temp is gone (it IS `dest` now), so it stops being a partial, and
    // its pending sync follows it to the final name.
    in_flight_temps::retire(state, &temp_record);
    state.barriers.note_renamed(temp_path, dest);

    // Step 4: Delete the renamed-aside original (non-critical, ignore errors).
    // Use remove_dir_all for directory asides (file-over-folder overwrite).
    //
    // Intentional: we do NOT retain a backup of the overwritten original for
    // rollback. Keeping per-file backups for the whole operation risks
    // unexpectedly filling the user's drive on a large Overwrite. Consequence:
    // rollback removes new files but can't restore overwritten originals.
    // Revisit if users complain. See transfer/volume/DETAILS.md § "Overwrite isn't reversible".
    //
    // The record only retires when the removal really happened. One that didn't
    // leaves the user's original on disk under a scratch name, and the sweep's
    // exact-size rule then settles it against the file that took its place.
    if let Some(aside) = &aside {
        let removed = if fs::is_dir(aside.path()) {
            replaced_folder
                .as_ref()
                .unwrap_or(&FolderRemoval::OnDisk)
                .remove(aside.path())
        } else {
            fs::remove_file(aside.path())
        };
        match (removed, aside_record) {
            (_, None) => {}
            (Ok(()), Some(record)) => in_flight_temps::retire(state, &record),
            (Err(e), Some(record)) => {
                log::debug!(
                    target: "copy",
                    "couldn't remove the replaced original at {}: {e}. It keeps its record.",
                    LogPrivate::file_path(aside.path())
                );
                in_flight_temps::keep_for_arrival(state, record);
            }
        }
    }

    Ok(put_on_landed(dest, bytes, landed, post_landing))
}

/// What the landing rename's refusal says about `dest`.
///
/// A destination that appeared underneath a non-replacing write is a typed
/// outcome the caller acts on, not an opaque IO failure. So is a name the
/// destination can't hold: the temp is shortened to fit
/// (`cmdr_fs::staging::names`), so a too-long final name surfaces HERE, and it
/// must still tell the user to pick a shorter one.
fn landing_failure(e: &std::io::Error, dest: &Path) -> WriteOperationError {
    let path = crate::wire_paths::engine_text(dest);
    match e.kind() {
        std::io::ErrorKind::AlreadyExists => WriteOperationError::DestinationExists { path },
        std::io::ErrorKind::InvalidFilename => classify_io_error(e, path),
        _ => WriteOperationError::IoError {
            path,
            message: format!("Failed to finalize the copy: {e}").into(),
        },
    }
}

/// Step 5 of [`stage_and_land_file`]: the rename-blocking set, on the name the
/// file now has, or back to the caller.
fn put_on_landed(dest: &Path, bytes: u64, landed: LandedMetadata, post_landing: PostLanding) -> Landed {
    let handed_back = match post_landing {
        _ if landed.is_empty() => landed,
        PostLanding::HandBack => landed,
        PostLanding::Apply => {
            let report = apply_landed(dest, &landed);
            if report.any_refused() {
                log::warn!(
                    target: "copy",
                    "{} landed without some of its metadata: {report:?}",
                    LogPrivate::file_path(dest)
                );
            }
            LandedMetadata::default()
        }
    };
    Landed { bytes, handed_back }
}

/// How [`replace_in_one_step`] went.
enum OneStep {
    /// The new file is at the name.
    Landed,
    /// Refused, with both files where they were, in a way setting the original
    /// aside may get past.
    TakesTwo,
    /// It didn't land and two steps wouldn't help: the old file stays at its name.
    Failed(std::io::Error),
}

/// Whether one rename may replace what's at `dest`: a file or a link, on a disk
/// that promises it ([`crate::local_disk::replaces_in_one_step`]), under the very
/// name it's stored by.
///
/// ❗ The name, because a disk that ignores case keeps the OLD file's capitals
/// through a replacing rename (verified on APFS, macOS 27.2.1, `rename(2)`,
/// 2026-12-27), and an Overwrite gives the new one's. Anything that can't be told
/// is a no: two steps are right everywhere.
fn goes_in_one_step(dest: &Path) -> bool {
    let (Ok(there), Some(folder), Some(name)) = (fs::symlink_metadata(dest), dest.parent(), dest.file_name()) else {
        return false;
    };
    // A folder on any OS, a Windows junction included.
    if there.is_dir() || !crate::local_disk::replaces_in_one_step(folder) {
        return false;
    }
    if there.is_symlink() {
        // Resolving it would name its target, so the folder says.
        return cmdr_fs::dir_read::read_dir(folder)
            .is_ok_and(|mut entries| entries.any(|entry| entry.is_ok_and(|entry| entry.file_name() == name)));
    }
    fs::canonicalize(dest).is_ok_and(|stored| stored.file_name() == Some(name))
}

/// Renames `temp` over `dest`: the name holds the whole old file until it holds
/// the whole new one.
///
/// ❗ Only a refusal that's about the replacing itself earns the two steps (a
/// file another program holds open on Windows, a filesystem without the call),
/// and only while the temp is still there to land. A full disk or a failing drive
/// would refuse the second of them too, with the original already off its name.
fn replace_in_one_step(
    state: &Arc<WriteOperationState>,
    temp: &Path,
    dest: &Path,
    landed: &mut LandedMetadata,
) -> OneStep {
    use cmdr_fs::os_error::OsErrorClass;

    #[cfg(not(test))]
    let _ = state;
    let refused = match land_clearing_blockers(temp, landed, || {
        #[cfg(test)]
        if let Some(refusal) = state.scope().replace_hook().run(temp, dest) {
            return Err(refusal);
        }
        land_temp(temp, dest, true)
    }) {
        Ok(()) => return OneStep::Landed,
        Err(e) => e,
    };
    let about_replacing = refused.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(
            OsErrorClass::of_io(&refused),
            Some(
                OsErrorClass::InUseByAnotherApp
                    | OsErrorClass::Busy
                    | OsErrorClass::AlreadyExists
                    | OsErrorClass::InvalidArgument
                    | OsErrorClass::NotImplemented
                    | OsErrorClass::Unsupported
                    | OsErrorClass::OperationNotSupported
            )
        );
    if about_replacing && fs::symlink_metadata(temp).is_ok() {
        log::debug!(
            target: "copy",
            "{} can't be replaced in one step ({refused}), so it goes aside first",
            LogPrivate::file_path(dest)
        );
        OneStep::TakesTwo
    } else {
        OneStep::Failed(refused)
    }
}

/// Lands a symlink at `dest` over the file or link standing there, or on a held name:
/// `make_link` creates it under a `.cmdr-tmp-*` sibling, and one same-directory rename puts
/// it at `dest`, over what's there only for [`Onto::Replaced`]. A folder in the way of an
/// Overwrite goes through [`safe_overwrite_dir`] instead.
///
/// ❗ The point is the refusal: a drive that holds no links (a share with no link
/// operation, Windows today) or a folder that refuses the write refuses at `make_link`, before anything
/// touched `dest`, so the person's file stays as it was. Deleting `dest` first and
/// then making the link lost it. No aside and no flush: the rename replaces `dest`
/// in one step, and a link has no bytes to reach the drive.
pub(super) fn stage_and_land_link<F>(
    state: &Arc<WriteOperationState>,
    dest: Announced<'_>,
    onto: Onto,
    make_link: F,
) -> Result<(), WriteOperationError>
where
    F: FnOnce(&Path) -> Result<(), WriteOperationError>,
{
    let dest = dest.path();
    let temp = StagingTemp::mint_with_uuid(dest, cmdr_fs::staging::scratch_uuid(), state.liveness_token());
    let temp_path = temp.path();
    state.scope().host().announce(temp_path);
    state.scope().host().announce(dest);
    // A crash between the link and its rename leaves a recognizable temp, which
    // the next launch's sweep removes.
    let temp_record = in_flight_temps::track(state, ItemKind::Temp, temp_path);
    if let Err(e) = make_link(temp_path) {
        discard_temp(state, &temp_record);
        onto.make_way(dest);
        return Err(e.on_item_instead(temp_path, dest));
    }
    onto.make_way(dest);
    if let Err(e) = land_temp(temp_path, dest, onto == Onto::Replaced) {
        discard_temp(state, &temp_record);
        let path = crate::wire_paths::engine_text(dest);
        return Err(match e.kind() {
            std::io::ErrorKind::AlreadyExists => WriteOperationError::DestinationExists { path },
            _ => WriteOperationError::IoError {
                path,
                message: format!("Failed to finalize the copy: {e}").into(),
            },
        });
    }
    in_flight_temps::retire(state, &temp_record);
    Ok(())
}

/// Makes a link on a `.cmdr-tmp-*` sibling of `dest` and takes it away again: whether the
/// destination holds links, asked while what stands at `dest` is untouched. Tracked like any
/// staged write, so a crash in between leaves a name the sweep clears.
pub(super) fn try_out_link(
    state: &Arc<WriteOperationState>,
    dest: Announced<'_>,
    make_link: impl FnOnce(&Path) -> Result<(), WriteOperationError>,
) -> Result<(), WriteOperationError> {
    let temp = StagingTemp::mint_with_uuid(dest.path(), cmdr_fs::staging::scratch_uuid(), state.liveness_token());
    state.scope().host().announce(temp.path());
    let temp_record = in_flight_temps::track(state, ItemKind::Temp, temp.path());
    let made = make_link(temp.path());
    discard_temp(state, &temp_record);
    made
}

/// `land` ([`land_temp`]), and when the TEMP refuses it (`uchg`, a `deny delete` ACL):
/// clear those, retry once, and fold what was cleared into `landed` so it goes
/// back on the landed file. The landing rename is the probe, so an ordinary
/// temp costs exactly one rename.
///
/// A second refusal (the folder itself refuses) answers the FIRST error, the
/// one that names why the landing couldn't happen.
fn land_clearing_blockers(
    temp: &Path,
    landed: &mut LandedMetadata,
    land: impl Fn() -> std::io::Result<()>,
) -> std::io::Result<()> {
    let refused = match land() {
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => e,
        other => return other,
    };
    let Unblock::Cleared(cleared) = clear_blockers(temp) else {
        return Err(refused);
    };
    // Off the temp from here on, whichever rename lands it in the end.
    landed.merge(cleared);
    match land() {
        Ok(()) => Ok(()),
        Err(retry) => {
            log::debug!(
                target: "copy",
                "{} still refused its landing after clearing its flags and ACL: {retry}",
                LogPrivate::file_path(temp)
            );
            Err(refused)
        }
    }
}

/// Removes a temp whose write or landing failed, and stops tracking it.
///
/// The bytes there are a partial (or a complete copy whose source is still on
/// disk, since the caller reports the item failed and never deletes a source),
/// so there is nothing to preserve. Best-effort: a temp a wedged thread still
/// holds open may refuse to go, which is why it wears a recognizable name.
///
/// ❗ The record only retires on a removal that HAPPENED. A `NotFound` is the
/// settled answer only while the destination drive is still listed: on a drive
/// that was pulled, "not found" is the mount being gone, and the partial is
/// still sitting on the drive in the user's hand. That record stays, and joins
/// the pending set, so plugging the drive back in this same session sweeps it.
fn discard_temp(state: &Arc<WriteOperationState>, temp: &TrackedRecord) {
    // A temp thrown away owes no sync.
    state.barriers.forget(temp.absolute());
    // `remove_leaf`, since the temp may be a link: Windows removes a folder link as a folder.
    let settled = match crate::local_disk::platform::remove_leaf(temp.absolute()) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => !destination_has_left(state),
        Err(e) => {
            log::debug!(
                target: "copy",
                "couldn't remove the partial at {}: {e}. It keeps its record.",
                LogPrivate::file_path(temp.absolute())
            );
            false
        }
    };
    if settled {
        in_flight_temps::retire(state, temp);
    } else {
        in_flight_temps::keep_for_arrival(state, temp.clone());
    }
}

/// Whether the mount table SAYS this operation's destination drive is gone.
///
/// `false` for an operation with no second side and for a table that couldn't be
/// read: neither is evidence of leaving.
fn destination_has_left(state: &WriteOperationState) -> bool {
    state.sides.as_ref().is_some_and(|sides| sides.destination.has_left())
}

/// Renames `temp` onto `dest`, refusing to replace an existing entry unless
/// `replacing`.
fn land_temp(temp: &Path, dest: &Path, replacing: bool) -> std::io::Result<()> {
    if replacing {
        fs::rename(temp, dest)
    } else {
        rename_no_replace(temp, dest)
    }
}

/// Performs a safe overwrite of `dest` by setting the existing entry aside
/// under `dest.cmdr-temp-{uuid}`, then running the caller's `materialize`
/// closure to land the new content at `dest`. On materialize failure or
/// cancellation the aside is rolled back, restoring the original entry.
///
/// For a landing that ISN'T finished when the closure returns, reach for
/// [`displace_with_directory`] instead.
///
/// The helper is type-agnostic: `dest` may hold a file or a directory before
/// the call, and `materialize` may create either a file or a directory. The
/// two cmdr-cross-type cases that motivated it:
///
/// - **Folder→file overwrite (copy/move):** source is a directory whose
///   contents will be materialized at `dest`, which currently holds a file.
///   The closure creates a fresh directory and populates it; on success the
///   blocking file is removed via `remove_file`.
/// - **File→folder overwrite (copy/move):** source is a file whose bytes
///   will be materialized at `dest`, which currently holds a directory. The
///   closure writes the file; on success the existing folder is removed via
///   `remove_dir_all`.
///
/// Steps:
/// 1. Sets aside the existing `dest` as `dest.cmdr-temp-{uuid}` via a single
///    `rename(2)`.
/// 2. Runs `materialize(dest)` to land the new content. The closure decides
///    whether `dest` becomes a file or a directory.
/// 3. On `Ok`, removes the aside (`remove_dir_all` for directory asides,
///    `remove_file` for file asides).
/// 4. On `Err`, removes whatever the closure left at `dest` and renames the
///    aside back to `dest`, then propagates the error.
///
/// **Atomicity guarantee:** at every observable moment after this function
/// is called and before it returns, `dest` is either the original
/// (untouched) or the new materialized content. The closure may briefly
/// leave a half-written entry at `dest`, but the original is recoverable
/// from the aside even on a crash — the aside has the recognizable
/// `cmdr-temp-` prefix so a user can restore it by hand.
pub(super) fn safe_overwrite_dir<F>(
    state: &Arc<WriteOperationState>,
    dest: &Path,
    materialize: F,
) -> Result<(), WriteOperationError>
where
    F: FnOnce(&Path) -> Result<(), WriteOperationError>,
{
    refuse_a_mount_inside(dest)?; // step 3 removes a folder aside as a tree
    let replaced_folder = FolderRemoval::of(state, dest)?;
    // The guard lives to the end of this function, keeping the aside out of the
    // pane for as long as it's on disk.
    let aside = StagingTemp::mint_aside(dest, cmdr_fs::staging::scratch_uuid(), None);
    let aside_path = aside.path();
    // And the ledger outlives the function, which is what the guard can't do: a
    // force-quit while `materialize` is halfway through a subtree leaves this
    // aside holding the only copy of whatever was at `dest`.
    let record = in_flight_temps::track(
        state,
        ItemKind::DirOverwriteAside {
            destination: dest.to_path_buf(),
        },
        aside_path,
    );

    // Step 1: Rename existing dest aside. This survives a crash: the original
    // is recognizable on next launch and the sweep puts it back.
    if let Err(e) = fs::rename(dest, aside_path) {
        in_flight_temps::retire(state, &record);
        return Err(WriteOperationError::IoError {
            path: crate::wire_paths::engine_text(dest),
            message: format!("Failed to set aside existing destination: {}", e).into(),
        });
    }

    // Step 2: Run the caller's materialize step. The caller is responsible
    // for creating the dest directory and populating it.
    let materialize_result = materialize(dest);

    match materialize_result {
        Ok(()) => {
            // Step 3: Remove the aside. Best-effort; a leftover is recognizable
            // and keeps its record, so a sweep gives it a real name.
            let removed = if fs::is_dir(aside_path) {
                replaced_folder.remove(aside_path)
            } else {
                fs::remove_file(aside_path)
            };
            settle_aside_record(state, record, removed, aside_path);
            Ok(())
        }
        Err(e) => {
            // Failure or cancellation: clean up whatever materialize created at
            // dest and rename the aside back.
            let restored =
                restore_after_materialize_failure(state, aside_path, dest, |path| fs::symlink_metadata(path));
            // Something took the name meanwhile: the original goes beside it.
            if restored
                .as_ref()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
            {
                let kept = DisplacedEntry::new(aside, dest, record, state).keep_as_recovered_sibling();
                name_in_the_failure(state, Some(kept));
                return Err(e);
            }
            if let Err(restore_err) = &restored {
                let kept =
                    is_in_use(restore_err).then(|| RecoveredOriginal::new(dest, aside_path, KeptAsideReason::InUse));
                name_in_the_failure(state, kept);
                state
                    .scope()
                    .host()
                    .events()
                    .error_report(OperationErrorReport::AsideStranded {
                        attempt: AsideAttempt::DirOverwriteRestore {
                            original: dest.to_path_buf(),
                        },
                        aside: aside_path.to_path_buf(),
                        error: restore_err.to_string(),
                    });
            }
            settle_aside_record(state, record, restored, aside_path);
            Err(e)
        }
    }
}

/// Removes what a failed materializer left behind and restores the original.
///
/// The metadata read is injected so a test can model a transient stat failure:
/// on a real filesystem, permissions that make this read fail generally make
/// the adjacent remove and rename fail too.
///
/// Only `NotFound` proves the name is free. Any other failed stat leaves the
/// original aside for the in-flight sweep rather than risking a rename over an
/// entry the filesystem would not describe. The exclusive rename closes the
/// separate race in which something takes the name after cleanup.
fn restore_after_materialize_failure(
    state: &WriteOperationState,
    aside: &Path,
    dest: &Path,
    metadata: impl FnOnce(&Path) -> std::io::Result<fs::Metadata>,
) -> std::io::Result<()> {
    match metadata(dest) {
        Ok(metadata) if metadata.is_dir() => cmdr_fs::dir_read::remove_dir_all(dest)?,
        Ok(_) => fs::remove_file(dest)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    put_back_local(state, aside, dest)
}

/// Retires an aside's record when the thing that was meant to happen to it
/// really did, and keeps it for a sweep when it didn't.
///
/// ❗ The asymmetry is the point: a record that stays costs one line in a log
/// file, and a record retired over a removal that silently failed costs the user
/// their file.
fn settle_aside_record(
    state: &Arc<WriteOperationState>,
    record: TrackedRecord,
    outcome: std::io::Result<()>,
    aside_path: &Path,
) {
    match outcome {
        Ok(()) => in_flight_temps::retire(state, &record),
        Err(e) => {
            log::debug!(
                target: "copy",
                "the aside at {} is still there ({e}), so it keeps its record",
                LogPrivate::path(aside_path)
            );
            in_flight_temps::keep_for_arrival(state, record);
        }
    }
}

/// Test seam: holds a safe-overwrite open between its two renames.
#[cfg(test)]
#[path = "overwrite_aside_park.rs"]
pub(crate) mod aside_park;

/// The staged file landing, the folder landing, and what `displace_with_directory`
/// leaves behind.
#[cfg(test)]
#[path = "overwrite_tests.rs"]
mod tests;

/// What a landing sets aside or takes back when it's a link to a folder.
#[cfg(test)]
#[path = "overwrite_folder_link_tests.rs"]
mod folder_link_tests;

/// The one-step replace: what's on the disk around it, and when it isn't taken.
#[cfg(test)]
#[path = "overwrite_one_step_tests.rs"]
mod one_step_tests;
