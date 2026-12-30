//! Rename validation and the managed rename mutation.
//!
//! The command layer (`commands/rename.rs`) is a thin pass-through: it expands
//! tilde, resolves the `volume_id`, and calls into here wrapped in its IPC
//! timeout tiers (2 s validity/permission, 5 s rename). All the business logic
//! lives here per "smart backend / thin frontend".
//!
//! - **Validation** (`check_rename_permission_for_volume` here, and
//!   `check_rename_validity_impl` in `rename/validity.rs`) is the snappy,
//!   UNMANAGED path: read-only, runs per-keystroke / on-commit, never touches
//!   the operation manager.
//! - **The mutation** (`rename_managed`) is a managed instant op: it runs the
//!   actual rename inside `manager::run_instant`, so it registers a `Running`
//!   record + marks its volume busy (eject guard) for its sub-second duration,
//!   yet still runs inline and returns its `Result` to the caller. It does NOT
//!   reserve a lane or queue behind transfers (see `manager::run_instant`). An
//!   entry whose rename copies (`Volume::rename_work`) starts a background move
//!   instead (`start_rename_as_move`).

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use std::path::Path;
use std::sync::Arc;

use super::archive_edit::{self, ArchiveEditRequest};
use super::host::{self, InstantMutationFact, InstantOp, InstantTarget};
use super::look_alike::{NewEntry, place_new_entry};
use super::manager::{OperationDescriptor, OperationSummaryText};
use super::mutation_error::MutationError;
use super::routed_writes::route_serving;
use super::twin_names::{refuse_shared_rename_source, refuse_unreachable_look_alike};
use super::types::{ReadOnlySide, WriteOperationType};
use as_move::start_rename_as_move;
use cmdr_archive::mutator::Changeset;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::{RenameWork, Volume, VolumeId};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId};
use landing::{ForcedLanding, Landing, forced_landing};

mod as_move;
mod bulk;
mod landing;
mod preflight;
mod target;
mod validity;

pub use bulk::{BulkRenameRow, RenameStartError, RenamesStarted};
pub use target::RenameTarget;
#[cfg(test)]
pub(crate) use validity::RenameByMove;
pub use validity::{RenameValidityResult, same_local_file};

impl super::Operations {
    /// Renames a file or directory as a managed instant op. When `force` is true,
    /// proceeds even if the destination exists: a file there is replaced by a
    /// background move under Overwrite, which answers once it has started
    /// (`forced_landing`, #2100).
    ///
    /// Runs inside `manager::run_instant`, so the volume is marked busy for the
    /// mutation's (sub-second) duration and the op shows briefly in the queue, while
    /// the rename still runs inline and its `Result` is returned to the caller. The
    /// closure announces BOTH halves of the rename as own writes (a must-know
    /// invariant: `to` so the rename-arrival event is suppressed, `from` so a
    /// Cmdr-initiated move OUT of Downloads is also suppressed) BEFORE the syscall,
    /// then notifies the listing cache.
    ///
    /// `from`/`to` are already tilde-expanded (root) or volume-relative (non-root)
    /// by the command layer. `volume_id` is `"root"` for the local filesystem.
    ///
    /// Test door: it mints its own operation id. The app names one up front
    /// through the `_as` twin, so its `StillRunning` reply can carry it.
    #[cfg(any(test, feature = "testing", feature = "golden"))]
    pub async fn rename_managed(
        &self,
        from: AppPathBuf,
        to: RenameTarget,
        force: bool,
        volume_id: VolumeId,
        initiator: Initiator,
    ) -> Result<(), MutationError> {
        self.rename_managed_as(
            cmdr_operation_log::new_operation_id(),
            from,
            to,
            force,
            volume_id,
            initiator,
        )
        .await
    }

    /// [`Self::rename_managed`] as the operation `operation_id`: the command layer
    /// names it up front, so a `StillRunning` reply can say which queue operation
    /// the rename is (`mutation_reply.rs`). An archive edit keeps this id.
    /// A move on an object store starts under its own id.
    pub async fn rename_managed_as(
        &self,
        operation_id: OperationId,
        from: AppPathBuf,
        to: RenameTarget,
        force: bool,
        volume_id: VolumeId,
        initiator: Initiator,
    ) -> Result<(), MutationError> {
        // Both go at the root their share answers at now (`serving_root.rs`).
        let root = self.serving_root(&volume_id).await;
        // An edited name reads over the source's own, in its volume's alphabet
        // (`RenameTarget::edited_path`); a `.` or `..` refuses here, before anything runs.
        let to = to.resolve(&from, self.namer_of_volume(&volume_id))?;
        let asked = super::wire_paths::start_key(&from);
        let (from, to) = (root.place(from), root.place(to));
        // `x/link/` names the link, ❌ never its target (`wire_paths.rs`).
        let typed = RenameEnds { from, to, asked };
        // Kept for the refusal line below: `rename_managed_inner` consumes both, and a
        // refusal nobody can place is a refusal nobody can diagnose.
        let attempted = super::wire_paths::start_key(&typed.from);
        let attempted_volume = volume_id.clone();

        // The emit wraps the whole driver rather than sitting at its ends: the archive
        // route is an early return, so a per-branch emit would count the filesystem
        // renames and quietly miss every in-zip one.
        let (result, target) = rename_managed_inner(self, operation_id, typed, force, volume_id, initiator).await;
        if let Err(error) = &result {
            log_rename_refusal(RenameStage::Rename, &*attempted.wire(), &attempted_volume, error);
        }
        let fact = InstantMutationFact::of(InstantOp::Rename, initiator, target, &result);
        self.host().events().instant_mutation_settled(fact);
        result
    }
}

/// Which of the two points a rename can be refused at.
///
/// Both reach the user as the same one-line message under the name field, so a
/// log line that doesn't say which one answered sends the next reader to the
/// wrong half of the flow.
#[derive(Clone, Copy)]
enum RenameStage {
    /// `check_rename_permission_for_volume`, before the editor opens.
    Preflight,
    /// `rename_managed`, the rename itself.
    Rename,
}

impl RenameStage {
    fn label(self) -> &'static str {
        match self {
            Self::Preflight => "rename pre-flight",
            Self::Rename => "rename",
        }
    }
}

/// Writes the one line that says why a rename didn't happen.
///
/// ❗ **A typed refusal is not a silent one.** Every word the user sees is
/// rendered on the frontend from the variant alone, and the inline editor shows
/// no technical-details disclosure, so without this the errno inside a
/// `Volume` refusal reached nobody: ERR-8RFN4 arrived as the sentence "The
/// volume couldn't finish that" over a log with nothing in it.
///
/// A name that's taken or empty is an ordinary answer to an ordinary typo, so it
/// stays at debug; the rest mean something went wrong and carry the detail
/// (errno included) that says what.
fn log_rename_refusal(
    stage: RenameStage,
    from: &(impl AsRef<std::ffi::OsStr> + ?Sized),
    volume_id: &VolumeId,
    error: &MutationError,
) {
    let expected = matches!(
        error,
        MutationError::AlreadyExists { .. }
            | MutationError::NameOutOfReach { .. }
            | MutationError::NameEmpty
            | MutationError::NameNotAllowed { .. }
            | MutationError::CantRenameVolumeRoot
            | MutationError::HomeFolder { .. }
    );
    let stage = stage.label();
    if expected {
        log::debug!(target: "volume", "{stage} refused on '{volume_id}': {error} ({})", LogPrivate::path(from), error = LogError(error));
    } else {
        log::warn!(target: "volume", "{stage} refused on '{volume_id}': {error} ({})", LogPrivate::path(from), error = LogError(error));
    }
}

/// A rename's two ends as typed, for the route gates beside the bodies' `std::path` ones.
struct RenameEnds {
    from: AppPathBuf,
    to: AppPathBuf,
    /// The source as the caller spelled it, before its share's root moved it.
    asked: AppPathBuf,
}

/// The refusal of a link its mount acts through, as an instant rename says it.
fn link_refusal(refusal: super::types::WriteOperationError) -> MutationError {
    match refusal {
        super::types::WriteOperationError::LinkOnMount { path, share, why, .. } => {
            MutationError::LinkOnMount { path, share, why }
        }
        other => MutationError::Unexpected {
            detail: cmdr_fs::error_detail::ErrorDetail::of(other),
        },
    }
}

/// The rename itself. Returns where it landed alongside its result so the wrapper
/// above can label the event without re-deriving the route.
async fn rename_managed_inner(
    engine: &super::Operations,
    operation_id: OperationId,
    typed: RenameEnds,
    force: bool,
    volume_id: VolumeId,
    initiator: Initiator,
) -> (Result<(), MutationError>, InstantTarget) {
    // Renaming a path INSIDE an archive is a zip mutation: route it to the
    // managed archive-edit driver. The `.zip` file itself is a regular file —
    // renaming it must work like any other file — so only a genuinely-inner path
    // routes here. Parent-aware detection (not the `std::fs`-only sync predicate)
    // so a rename inside a REMOTE zip (direct SMB / MTP) routes too. Every
    // `manager.get` below passes `from`: plain `get`, as this gate sent an in-zip
    // rename away.
    let host = engine.host();
    // Never the person's own home folder, nor a folder holding it (`home_folder.rs`).
    if let Err(refusal) = engine.home_folder_rename_guard(&volume_id, &typed.from) {
        return (Err(refusal), InstantTarget::Volume);
    }
    let manager = host.volumes();
    if manager.path_is_inside_archive(&volume_id, &typed.from).await
        || manager.path_is_inside_archive(&volume_id, &typed.to).await
    {
        return (
            route_archive_rename(engine, operation_id, &typed.from, &typed.to, &volume_id, initiator).await,
            InstantTarget::Archive,
        );
    }
    // Inside a repo's `.git/<category>/` trees the portal serves the path read-only;
    // the drive underneath would rename a real entry in the repository's `.git`.
    for path in [&typed.from, &typed.to] {
        if let Some(routed) = route_serving(host, &volume_id, path).await {
            return (Err(routed.mutation_refusal()), InstantTarget::Volume);
        }
    }

    // A picked link on a mounted share would send its target to the new name (`share_links.rs`).
    manager.connect_share_soon(&volume_id).await;
    if let Some(volume) = manager.get(&volume_id) {
        let picked = [super::wire_paths::start_key(&typed.from)];
        if let Err(refusal) =
            crate::share_links::refuse_links_given_away(host, &volume_id, &*volume, &picked, || false).await
        {
            return (Err(link_refusal(refusal)), InstantTarget::Volume);
        }
    }

    // A name the destination doesn't take is refused here too, not only by the
    // editor's validity check: an agent's rename never asked that check. A `.` or
    // `..` new name never gets here: `RenameTarget::read` refused its text (#1229).
    // Split by the app path: Windows' `Path` read a POSIX server's `c\d.txt` as `d.txt`.
    if let (Some(dir), Some(name)) = (typed.to.parent(), crate::transfer::volume::label_of(&typed.to))
        && let Err(refusal) = crate::name_rules::check_new_name(host, &volume_id, dir, &name).await
    {
        return (Err(refusal), InstantTarget::Volume);
    }

    // Never the other of two files one name shows, and never a look-alike beside a file no
    // replace reaches (`twin_names.rs`).
    if let Err(refusal) = refuse_shared_rename_source(host, &volume_id, &typed.from).await {
        return (Err(refusal), InstantTarget::Volume);
    }
    if let Some(volume) = manager.get(&volume_id)
        && let Err(refusal) =
            refuse_unreachable_look_alike(host, volume.as_ref(), &typed.to, std::slice::from_ref(&typed.from)).await
    {
        return (Err(refusal), InstantTarget::Volume);
    }

    // The `std::fs` rename runs only on the host's local disk (the capability
    // `OperationVolumes::local_disk` hands out); every other id renames through its
    // volume, the browser demo's `"root"` included.
    let on_local_disk = manager.local_disk(&volume_id).is_some();
    // The target is a NEW name: spelled the way the volume wants new names, and
    // taken when the folder holds it under another Unicode spelling (a byte-exact
    // share would rename a twin in beside it). Settled before the journal and the
    // descriptor, so both record where the entry really lands.
    // Both ends at their canonical twin (`x/link/` names the link, ❌ never its target).
    let from_app = super::wire_paths::start_key(&typed.from);
    let to_app = super::wire_paths::start_key(&typed.to);
    let to_app = if on_local_disk {
        to_app
    } else {
        match manager.get(&volume_id) {
            Some(volume) => match rename_target(host, volume.as_ref(), &volume_id, &from_app, to_app, force).await {
                Ok(target) => target,
                Err(refusal) => return (Err(refusal), InstantTarget::Volume),
            },
            // The closure below refuses an unregistered volume in its own words.
            None => to_app,
        }
    };
    // The local rename's one crossing for each end (`wire_paths::start_native`): its syscall,
    // its stat, and the announce. Every other volume renames through its own calls.
    let natives = if on_local_disk {
        match (local_end(&from_app), local_end(&to_app)) {
            (Ok(from), Ok(to)) => Some((from, to)),
            (Err(refusal), _) | (_, Err(refusal)) => return (Err(refusal), InstantTarget::Volume),
        }
    } else {
        None
    };
    // ❗ A confirmed replace of a file never runs as a plain rename: that
    // destroys the original with nothing set aside and journals an undo that
    // can't bring it back (#2100). It runs as a move under Overwrite, which
    // sets the original aside until the landing and journals `Overwrote`.
    let landing = if force {
        match forced_landing(host, &volume_id, natives.as_ref(), &from_app, &to_app).await {
            ForcedLanding::Instant(landing) => landing,
            ForcedLanding::ReplaceByMove => {
                return (
                    start_rename_as_move(engine, &from_app, &to_app, true, &volume_id, initiator).await,
                    InstantTarget::Volume,
                );
            }
        }
    } else if natives.as_ref().is_some_and(|(from, to)| from == to) {
        Landing::OntoItself
    } else {
        Landing::Exclusive
    };
    // ❗ An entry whose rename isn't one call here (an object store's folder or
    // big file) never reaches `Volume::rename`: it starts a background move,
    // with progress and cancel, and this answers once that has started, the
    // way an in-zip rename does.
    if !on_local_disk && let Some(volume) = manager.get(&volume_id) {
        match volume.rename_work(&from_app).await {
            Ok(RenameWork::OneCall) => {}
            Ok(RenameWork::CopyThenDelete) => {
                return (
                    start_rename_as_move(engine, &from_app, &to_app, force, &volume_id, initiator).await,
                    InstantTarget::Volume,
                );
            }
            Err(error) => {
                return (Err(MutationError::Volume { error }), InstantTarget::Volume);
            }
        }
    }
    let descriptor = rename_descriptor(operation_id, &from_app, &to_app, &volume_id, on_local_disk);
    // Journal the rename as a single-item op under the REAL volume id. Snapshot the
    // source BEFORE the closure moves `from`/`to` and the rename fires: local reads
    // size + mtime from `symlink_metadata`; a volume asks `get_metadata` once (the
    // one probe this op makes, where `is_directory` used to be) for the kind, size,
    // and mtime. The planner verifies an undo against that size and mtime, so
    // without them every volume rename's undo skipped as unverifiable.
    let op_id = descriptor.operation_id.clone();
    // Cloned: the closure takes `volume_id`, and the record after the op needs it.
    let journal_volume_id = volume_id.clone();
    // On the blocking pool: a "local" path can be a network mount (smbfs, NFS), where a stat
    // can block for minutes and would stall a runtime worker. A probe that didn't finish
    // journals no kind, size, or mtime, the same fail-safe as a failed one.
    let local_meta = match natives.as_ref() {
        Some((from, _)) => {
            let from = from.clone();
            host.runtime()
                .spawn_blocking(move || cmdr_fs::disk::symlink_metadata(&from).ok())
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    let volume_snapshot = if on_local_disk {
        None
    } else {
        match manager.get(&volume_id) {
            // A failed probe journals no kind, size, or mtime: the row reads as a
            // file and its undo skips as unverifiable, the fail-safe answer. It
            // reaches no destructive branch.
            Some(v) => v.get_metadata(&from_app).await.ok().map(|entry| VolumeSnapshot {
                is_dir: entry.is_directory,
                size: entry.size.map(|s| s as i64),
                mtime: entry.modified_at.map(|m| m as i64),
            }),
            None => None,
        }
    };
    // The op's own scope on the engine, which journals it: an instant op has no
    // state to carry one.
    let scope = engine.op_scope();
    super::journal::open_volume_op(&scope, &op_id, OpKind::Rename, initiator, &journal_volume_id, None, 1);
    let journal_snapshot = Some((from_app.clone(), to_app.clone(), local_meta, volume_snapshot));

    // The op's own state, which a share that drops under the rename waits with,
    // and where it says so.
    let state = engine.instant_state();
    let events = engine.host().operation_sink();
    let announce = super::instant_outage::instant_announce(events.as_deref(), &op_id, WriteOperationType::Rename);
    let rename_state = Arc::clone(&state);
    let state_for_journal = Arc::clone(&state);
    let rename = async move {
        // Register both halves of the rename with the downloads watcher's
        // ignore set BEFORE the syscall (no-ops outside ~/Downloads, and for a
        // volume with no local twin).
        if let Some((from, to)) = &natives {
            host.announce(from);
            host.announce(to);
        } else if let Some(volume) = host.volumes().get(&volume_id) {
            let _from = host.announce_app_on(volume.as_ref(), &from_app);
            let _to = host.announce_app_on(volume.as_ref(), &to_app);
        }

        let Some((from, to)) = natives else {
            // Volume-aware rename (MTP, SMB, and other non-local volumes).
            // The volume's `rename` calls `notify_mutation` internally, so
            // the listing cache updates automatically.
            // Plain `get`, not `resolve`: a rename INSIDE an archive is rejected
            // upstream, so this is a normal file (incl. the `.zip` itself), which
            // renames through its own volume, never the ArchiveVolume.
            let Some(volume) = host.volumes().get(&volume_id) else {
                return Err(super::mutation_error::unregistered_volume_refusal(
                    host.volumes(),
                    volume_id.clone(),
                    from_app.wire().into_owned(),
                )
                .await);
            };
            // A share that drops under the rename is waited for, and the rename
            // settled from both ends once it's back (`instant_outage.rs`). A taken
            // name is reported by the NAME, matching the local branch and the live
            // validation the user just saw; everything else rides as the volume's
            // own typed answer.
            let renamed = super::instant_outage::rename_riding_out_drops(
                &rename_state,
                announce.as_ref(),
                &volume,
                &from_app,
                &to_app,
                landing.may_land_on_an_entry(),
            )
            .await;
            return renamed.map_err(|e| match e {
                cmdr_fs::volume::VolumeError::AlreadyExists(_) => MutationError::AlreadyExists {
                    name: app_name_of(&to_app),
                },
                other => MutationError::Volume { error: other },
            });
        };
        {
            // Local filesystem rename on the blocking pool.
            let (from_syscall, to_syscall) = (from, to);
            host.runtime()
                .spawn_blocking(move || {
                    // The kernel decides whether the name is free, in the same
                    // syscall that takes it. A stat first and a plain
                    // `std::fs::rename` after are two operations, and POSIX
                    // rename replaces its target without a word: a file created
                    // in between would be destroyed with no prompt and no way
                    // back. `rename_no_replace` refuses instead.
                    //
                    // A self-rename (a case-only change on a case-insensitive
                    // filesystem folds onto one entry) has to be allowed to land
                    // on its own target, and so does a confirmed replace of a
                    // folder (`Landing::MayReplace`), which `rename(2)` refuses
                    // while the folder holds anything.
                    let renamed = if landing.may_land_on_an_entry() {
                        cmdr_fs::disk::rename(&from_syscall, &to_syscall)
                    } else {
                        super::displaced_entry::rename_no_replace(&from_syscall, &to_syscall)
                    };
                    // The two paths mean different things: `ENOENT` is the source
                    // that's gone, `EEXIST` the destination that isn't free. A
                    // taken name is reported BY NAME (the frontend words it in
                    // ten locales), matching the volume branch above.
                    renamed.map_err(|e| {
                        if e.kind() == std::io::ErrorKind::AlreadyExists {
                            return MutationError::AlreadyExists {
                                name: name_of(&to_syscall),
                            };
                        }
                        MutationError::Volume {
                            error: crate::local_disk::rename_error(&e, &from_syscall, &to_syscall),
                        }
                    })
                })
                .await
                .map_err(|e| MutationError::Unexpected {
                    detail: format!("the rename task didn't finish: {e}").into(),
                })??;

            // Notify the listing cache about the rename (the volume path does
            // this itself via `notify_mutation`; the local path must do it
            // explicitly).
            notify_rename_in_listing(host, &volume_id, &from_app, &to_app).await;
            Ok(())
        }
    };
    // Journaled inside the instant op, so the queue never drops an operation the
    // history still calls running (`DETAILS.md` § "Managed instant ops").
    let renamed_and_journaled = async {
        let result = rename.await;
        // Journal the rename as a single-item op: source → dest, one row (the whole
        // subtree moves by one rename). Rollbackable iff unchanged (rechecked at
        // rollback time) and nothing was replaced (`Landing::MayReplace`).
        if let Some((from_path, to_path, meta, volume_snapshot)) = journal_snapshot {
            use super::endings::ItemEnding;
            use cmdr_operation_log::types::{EntryType, ItemOutcome, NotRollbackableReason, OpKind};
            match &result {
                Ok(()) => {
                    let (is_dir, size, mtime) = match (&meta, &volume_snapshot) {
                        (Some(m), _) => (m.is_dir(), Some(m.len() as i64), super::journal::mtime_secs(m)),
                        (None, Some(v)) => (v.is_dir, v.size, v.mtime),
                        (None, None) => (false, None, None),
                    };
                    let entry_type = if is_dir { EntryType::Dir } else { EntryType::File };
                    // Split by the app path, so `a\b.txt` journals as one name on Windows (#1381).
                    super::journal::record_volume_leaf(
                        &scope,
                        entry_type,
                        &journal_volume_id,
                        &from_path,
                        Some((&journal_volume_id, &to_path)),
                        size,
                        mtime,
                        false,
                        ItemOutcome::Done,
                    );
                    // A replace the rename may have made took the original with it. A
                    // `Rename` op's eligibility ignores the row's `overwrote`, so it's noted.
                    if landing == Landing::MayReplace {
                        super::journal::note_not_rollbackable(&scope, NotRollbackableReason::Overwrote);
                    }
                    super::journal::finalize_one_item(&scope, OpKind::Rename, Some(ItemEnding::landed(0)));
                }
                Err(failed) => {
                    state_for_journal.endings.mutation_failed(Some(failed));
                    super::journal::finalize_refused_item(&scope, OpKind::Rename, &state_for_journal.endings);
                }
            }
        }
        result
    };
    let result = engine
        .manager()
        .run_instant(descriptor, state, renamed_and_journaled)
        .await;
    if result.is_ok() && landing != Landing::OntoItself {
        engine.host().events().item_left(&typed.asked);
    }
    (result, InstantTarget::Volume)
}

/// What a volume rename's one `get_metadata` probe read about its source, for
/// the journal row the undo verifies against.
struct VolumeSnapshot {
    is_dir: bool,
    size: Option<i64>,
    mtime: Option<i64>,
}

/// Where a volume rename of `from` to `to` really lands (`look_alike.rs`).
///
/// A look-alike of `to` refuses a plain rename as the taken name it is. A
/// rename the user confirmed (`force`) replaces the look-alike under ITS
/// spelling, so the folder ends with one entry. `from` itself as the look-alike
/// is a respell, which is free.
async fn rename_target(
    host: &host::EngineHost,
    volume: &dyn Volume,
    volume_id: &VolumeId,
    from: &AppPath,
    to: AppPathBuf,
    force: bool,
) -> Result<AppPathBuf, MutationError> {
    match place_new_entry(host.listings(), volume, volume_id, &to, Some(from)).await {
        Ok(NewEntry::Free(target)) => Ok(target),
        // The look-alike's own name, joined typed; one with no typed join stays taken.
        Ok(NewEntry::Taken(entry)) if force => to
            .parent()
            .and_then(|dir| crate::wire_paths::app_child(dir, &entry.name.wire()).ok())
            .ok_or_else(|| MutationError::AlreadyExists { name: app_name_of(&to) }),
        Ok(NewEntry::Taken(_) | NewEntry::Ambiguous) => Err(MutationError::AlreadyExists { name: app_name_of(&to) }),
        Err(error) => Err(MutationError::Volume { error }),
    }
}

/// Routes an in-archive rename to the managed archive-edit driver. Both `from`
/// and `to` must resolve to the SAME archive (a rename within the zip). A
/// cross-boundary rename (in↔out of the archive) is a move, not a rename, and is
/// refused here — the FE routes those through copy/move.
///
/// Returns `Ok(())` once the managed op has STARTED (it runs asynchronously and
/// emits `write-progress`/`write-complete`), unlike a plain rename which
/// completes inline. The op id rides on the `operations-changed` queue snapshot.
async fn route_archive_rename(
    engine: &super::Operations,
    operation_id: OperationId,
    from: &AppPath,
    to: &AppPath,
    volume_id: &VolumeId,
    initiator: Initiator,
) -> Result<(), MutationError> {
    // Confirmation happened at the routing site (parent-aware `path_is_inside_archive`),
    // so a pure string split suffices — and it works for a REMOTE zip, where the
    // `std::fs` confirm would wrongly fail. A `to` with no archive component means a
    // rename OUT of the archive (a move), which is refused here.
    let (from_archive, from_inner) = archive_edit::archive_and_inner(from).ok_or(MutationError::ArchiveNotEditable)?;
    let (to_archive, to_inner) = archive_edit::archive_and_inner(to).ok_or(MutationError::RenameOutOfArchive)?;
    if from_archive != to_archive {
        return Err(MutationError::RenameAcrossArchives);
    }
    // Only zip archives are writable; tar and 7z are browse + extract only.
    archive_edit::ensure_archive_writable(engine.host(), volume_id, &from_archive, ReadOnlySide::Destination)
        .await
        .map_err(|_| MutationError::ArchiveReadOnly)?;

    // An entry name is text: a `from` whose name isn't names no entry, and a typed new name
    // always is (the crossing decodes it to its own text).
    let from_inner = archive_edit::normalize_inner_path(&from_inner).ok_or_else(|| MutationError::NotFound {
        path: crate::transfer::volume::failed_path_text(from),
    })?;
    let to_inner = archive_edit::normalize_inner_path(&to_inner).ok_or_else(|| MutationError::NotFound {
        path: crate::transfer::volume::failed_path_text(to),
    })?;
    if from_inner.is_empty() || to_inner.is_empty() {
        return Err(MutationError::ArchiveNotEditable);
    }

    // Reject renaming onto an existing inner name up front with the same friendly
    // message the real-FS rename uses, so the FE shows the standard "already
    // exists" copy instead of the raw `zip` "Duplicate filename" the mutator would
    // hit at write time — and no temp is built.
    if to_inner != from_inner
        && archive_edit::archive_inner_exists(engine.host(), volume_id, &from_archive, &to_inner).await
    {
        return Err(MutationError::AlreadyExists { name: leaf(&to_inner) });
    }

    let events = engine
        .host()
        .operation_sink()
        .ok_or(MutationError::ArchiveEditNotReady)?;
    let parent = engine.host().volumes().get(volume_id);
    let summary = OperationSummaryText {
        source: Some(leaf(&from_inner)),
        destination: Some(leaf(&to_inner)),
        items: Some(crate::summary::zip_entry_items(
            parent.as_deref(),
            &from_archive,
            [from_inner.as_str()].into_iter(),
            WriteOperationType::Rename,
        )),
    };
    let request = ArchiveEditRequest {
        archive_path: from_archive,
        parent_volume_id: volume_id.clone(),
        changeset: Changeset {
            renames: if from_inner == to_inner {
                Vec::new()
            } else {
                vec![(from_inner, to_inner)]
            },
            ..Default::default()
        },
        summary,
        // No scan preview: nothing walked a tree to plan this edit.
        preview_id: None,
        packed_by: None,
        initiator,
    };
    engine
        .archive_edit_start_as(operation_id, events, request, 200)
        .map_err(|e| MutationError::ArchiveEditCouldntStart {
            detail: cmdr_fs::error_detail::ErrorDetail::of(e),
        })?;
    Ok(())
}

/// The final component of a path, for the "already taken" message the rename
/// editor shows inline (which quotes the NAME, never the whole path).
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// [`name_of`] for an app path: its last name as the lossy native text `name_of` showed (the
/// app path's own split, so a POSIX server's `a\b.txt` is one name on every host), else the
/// path's text.
fn app_name_of(path: &AppPath) -> String {
    crate::transfer::volume::label_of(path).unwrap_or_else(|| crate::transfer::volume::failed_path_text(path))
}

/// A local rename's end as the OS takes it (`wire_paths::start_native`), refused as the local
/// volume refuses a path it can't open.
fn local_end(path: &AppPath) -> Result<std::path::PathBuf, MutationError> {
    crate::wire_paths::start_native_io(path).map_err(|refusal| MutationError::Volume {
        error: cmdr_fs::volume::VolumeError::from_io_at(&refusal, &*path.wire()),
    })
}

/// The last `/`-separated component of an inner path (for the queue summary).
fn leaf(inner_path: &str) -> String {
    inner_path.rsplit('/').next().unwrap_or(inner_path).to_string()
}

/// Builds the instant-op descriptor for a rename: no lanes, a `from → to`
/// basename summary, and the volume marked busy for its duration unless it's the
/// local disk, which is never ejectable, so it marks nothing busy (no eject-menu
/// churn for local renames).
fn rename_descriptor(
    operation_id: OperationId,
    from: &AppPath,
    to: &AppPath,
    volume_id: &VolumeId,
    on_local_disk: bool,
) -> OperationDescriptor {
    let name = app_name_of;
    let volume_ids = if on_local_disk { vec![] } else { vec![volume_id.clone()] };
    OperationDescriptor {
        operation_id,
        operation_type: WriteOperationType::Rename,
        lanes: vec![],
        volume_ids,
        summary: OperationSummaryText {
            source: Some(name(from)),
            destination: Some(name(to)),
            items: None,
        },
        footprint: crate::manager::Footprint::nothing(),
        // An instant metadata op has no partial state, and no cancel path that
        // could catch it mid-flight.
        rollback_support: crate::types::RollbackSupport::InstantChange,
        // No scan preview: nothing walked a tree to plan this op.
        preview_id: None,
        reverses: None,
    }
}

/// Notifies the listing cache about a rename via the volume's `notify_mutation`, naming each
/// end by its app spelling (`AppName::wire`), the text a row and the volume's patch read a
/// name as. ❗ ❌ Never the native name's `to_string_lossy`: the patch re-stats the name it's
/// handed, so a lossy or re-read spelling (`caf\u{FFFD}.md`, or a literal U+10FEE9 read back
/// as the byte `E9`) stats another file, finds nothing, and leaves the pane stale until the
/// watcher re-reads it.
async fn notify_rename_in_listing(host: &host::EngineHost, volume_id: &VolumeId, from: &AppPath, to: &AppPath) {
    use cmdr_fs::volume::MutationEvent;

    // Plain `get`, not `resolve`: a rename INSIDE an archive is rejected upstream,
    // so this only ever runs for a normal file (incl. the `.zip` file itself),
    // which must notify through its own volume — never route to the ArchiveVolume.
    let volume = match host.volumes().get(volume_id) {
        Some(v) => v,
        None => return,
    };

    let (Some(from_parent), Some(from_name), Some(to_parent), Some(to_name)) =
        (from.parent(), from.file_name(), to.parent(), to.file_name())
    else {
        return;
    };
    let (from_name, to_name) = (from_name.wire().into_owned(), to_name.wire().into_owned());
    if from_parent == to_parent {
        // Same-directory rename
        volume
            .notify_mutation(
                volume_id,
                from_parent,
                MutationEvent::Renamed {
                    from: from_name,
                    to: to_name,
                },
            )
            .await;
    } else {
        // Cross-directory move
        volume
            .notify_mutation(volume_id, from_parent, MutationEvent::Deleted(from_name))
            .await;
        volume
            .notify_mutation(volume_id, to_parent, MutationEvent::Created(to_name))
            .await;
    }
}

#[cfg(test)]
mod batch_order_tests;
#[cfg(all(test, target_os = "macos"))]
mod real_image;
#[cfg(test)]
mod replace_tests;
#[cfg(test)]
mod single_as_move_tests;
#[cfg(test)]
mod tests;
