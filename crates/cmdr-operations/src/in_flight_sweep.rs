//! What a launch, and a drive coming back, do with what the ledger recorded.
//!
//! One set of rules, run from three places: the engine's ledger claim at startup
//! (`Operations::claim_ledger`), the volume registry's arrival announcement
//! whenever a volume a record waits on shows up, and a pane listing a folder
//! that holds a waiting ASIDE (`Operations::on_folder_listed`). All run on the
//! claiming engine's host, which they're handed, and the last two share one tail
//! ([`settle_in_background`]). ❗ They must stay ONE set. A leftover on a USB stick meets whichever
//! happens first, and rules that drifted apart would mean the drive's
//! fate depended on whether it was plugged in at launch.
//!
//! Why a listing may write at all, and what it may settle (asides and landings): `in_flight_listeners.rs`.
//!
//! ## The rules, and the one thing none of them may do
//!
//! - A **temp** holds bytes on their way in. Nothing else has them, so it goes.
//! - A **landing** is a complete temp whose way to its name may have been
//!   cleared, so it can be the only copy. ❌ Never removed: its temp is read
//!   first (gone means the landing went through, and the record retires), then
//!   a whole one takes its free name, or a ` (recovered)` one beside whatever
//!   holds it. One at any other size isn't provably the file, so it never takes
//!   the name: it gets a ` (recovered)` name too, with a notice saying where
//!   (left on its scratch name, the name+age reap would take it once the record
//!   retired). A path recorded as both a temp and a landing (a crash inside the
//!   kind change) settles as the landing.
//! - An **aside** holds bytes that were already the user's. It goes back to its
//!   own name when that name is free; it is removed ONLY when the replacement
//!   that displaced it is provably complete, which for a file means a regular
//!   file of exactly the recorded size; and in every other case it keeps the
//!   bytes under a ` (recovered)` name beside where they belong.
//! - A file **held for a folder** (`HeldForFolder`) is an aside whose replacement is
//!   a folder that provably didn't finish: the run changes the record's kind once it
//!   did. A folder at the name moves beside it as ` (unfinished)`, ❌ never removed,
//!   and the file goes back, unless the folder holds all it was to hold by now:
//!   somebody finished it. That, and anything else at the name, is the aside's rule.
//! - A **staging directory** is a cross-filesystem move's half-built tree. It is
//!   only ever `remove_dir`'d, ❌ never recursively: a destination that left
//!   before Phase 3 leaves the whole staged tree in there, on a drive that comes
//!   back later, and the user's originals can already be gone.
//!
//! ❌ **Nothing here may remove something it hasn't looked at.** Every removal
//! is gated on a presence read, and a read that FAILS is never treated as
//! "nothing there" — it defers. `Standing::Unknown` exists for exactly that.
//!
//! ❌ **Neither entry point may run on a runtime worker.** These rules are
//! `async` so the `VolumeSurface` can await a backend, but every
//! `LocalSurface` rule is plain blocking `std::fs` — pointed at a removable
//! drive, which is exactly where a `stat` or an `unlink` can sit for 30-120 s on
//! a slow or wedged mount. The launch sweep gets its own thread and the arrival
//! sweep a `spawn_blocking`; both `block_on` from there.
//!
//! ## Which filesystem answers
//!
//! [`Surface`] is the four primitives the rules need, pointed at either this
//! machine's filesystem or one volume's own namespace. The record says which
//! ([`ItemHome`]), and ❗ that is never re-derived here: a direct SMB session
//! roots at `/` in its own namespace, so guessing from the path is how a sweep
//! points `remove_file` at the user's Mac.

use std::borrow::{Borrow, Cow};
use std::path::Path;
use std::sync::Arc;

use super::{ItemHome, ItemKind, Ledger, Record, RecordedTemp, SweepTally, TrackedItem, records};
use crate::host::EngineHost;
use crate::transfer_sides::root_is_listed;
use crate::unique_name::RESCUE_NAME_ATTEMPTS;
use cmdr_fs::app_path::{AppPath, Namer, PathArithmetic};
use cmdr_fs::log_private::{LogKind, LogPrivate};

/// Settles the records an earlier run left that the local filesystem can answer
/// for on its own, then takes whatever pending volume is already reachable.
///
/// Runs on its own thread (`Operations::claim_ledger` says why nothing waits on it), so
/// blocking filesystem calls inside the async rules are free here.
#[cfg(not(target_family = "wasm"))]
pub(super) fn persisted_orphans(ledger: &Ledger, host: &EngineHost, locals: &[Record]) -> SweepTally {
    // Legal here and only here: this is the sweep's own thread, never a runtime
    // worker, so `block_on` parks nothing the app shares.
    let runtime = host.runtime();
    let mut tally = SweepTally::default();
    for record in &without_superseded(ledger, locals.to_vec()) {
        runtime.block_on(settle_and_record(ledger, host, record, &mut tally));
    }

    // A volume registered before the sweep thread got here (the boot volume, an
    // external disk) can be served right away; everything else waits for its
    // arrival. Asking the registry whether an ID is present is a lock and a hash
    // lookup, so a dead NAS costs nothing and blocks nobody.
    for volume_id in ledger.pending_volume_ids() {
        if host.volumes().get(&volume_id).is_none() {
            continue;
        }
        let claimed = ledger.claim_pending(&volume_id);
        tally.add(runtime.block_on(on_volume(ledger, host, &volume_id, claimed)));
    }
    // ASSIGNED, not added: a record a reachable volume then refused is already
    // back in `pending`, so counting both would report it twice. What's still
    // waiting when the launch finishes is the one honest number. A LOCAL record
    // the sweep couldn't settle has nothing to wait for and is counted as left
    // alone instead.
    tally.deferred = ledger.pending_count();

    report(&tally);
    tally
}

/// The volume registry took on `volume_id`: settle whatever the ledger has been
/// holding for it.
///
/// Cheap when there's nothing waiting, which is every registration after the
/// first launch that had a leftover. The work goes elsewhere, so a registration
/// never waits on a share (the listener runs INSIDE the registration).
///
/// ❗ `spawn_blocking`, ❌ never `spawn`. Every `LocalSurface` rule is ordinary
/// blocking `std::fs`, and the drive it runs against has just this moment
/// arrived — the one place a `stat` or an `unlink` can sit on a slow or wedged
/// mount for 30-120 s. On a runtime worker that parks a thread the whole app
/// shares. "It's only a handful of records" is today's shape, not a property: a
/// drive back from a long trip can carry many.
pub(super) fn on_volume_arrival(ledger: &Ledger, host: &Arc<EngineHost>, volume_id: &str) {
    let claimed = ledger.claim_pending(volume_id);
    settle_in_background(ledger, host, volume_id, claimed);
}

/// Settles `claimed`, records waiting on `volume_id`, off the caller's thread:
/// the arrival's and a folder listing's shared tail, so the two can't drift.
#[cfg(not(target_family = "wasm"))]
pub(super) fn settle_in_background(ledger: &Ledger, host: &Arc<EngineHost>, volume_id: &str, claimed: Vec<Record>) {
    if claimed.is_empty() {
        return;
    }
    let volume_id = volume_id.to_string();
    let ledger = ledger.clone();
    let host = Arc::clone(host);
    let runtime = host.runtime();
    runtime.clone().spawn_blocking(move || {
        // The same shape the launch sweep runs in: a blocking context that
        // `block_on`s the volume-backed rules. One shape for both entry points
        // is what keeps the rules themselves a single set. A blocking-pool
        // thread is no runtime worker, so `block_on` is legal here.
        let tally = runtime.block_on(on_volume(&ledger, &host, &volume_id, claimed));
        report(&tally);
    });
}

/// The browser build's launch sweep: it never has persisted records (its ledger
/// runs unpersisted), and it has no thread to `block_on` from.
#[cfg(target_family = "wasm")]
pub(super) fn persisted_orphans(_ledger: &Ledger, _host: &EngineHost, _locals: &[Record]) -> SweepTally {
    SweepTally::default()
}

/// The browser build's background settle: the same rules, awaited on the
/// page's event loop (no blocking pool, no `block_on`).
#[cfg(target_family = "wasm")]
pub(super) fn settle_in_background(ledger: &Ledger, host: &Arc<EngineHost>, volume_id: &str, claimed: Vec<Record>) {
    if claimed.is_empty() {
        return;
    }
    let volume_id = volume_id.to_string();
    let ledger = ledger.clone();
    let host = Arc::clone(host);
    drop(host.runtime().spawn(async move {
        let tally = on_volume(&ledger, &host, &volume_id, claimed).await;
        report(&tally);
    }));
}

/// Settles `records` against the volume that owns them.
///
/// Anything it can't settle goes back to pending, so the next time that volume
/// arrives (this session or a later launch) the sweep tries again. ❌ Never
/// reconnects or authenticates: the volume is used exactly as the registry hands
/// it over.
async fn on_volume(ledger: &Ledger, host: &EngineHost, volume_id: &str, records: Vec<Record>) -> SweepTally {
    let mut tally = SweepTally::default();
    let records = without_superseded(ledger, records);
    // ❗ In the set's order: a landing before the aside its swap left
    // (`in_flight_records.rs::ItemKind`).
    for record in &records {
        settle_and_record(ledger, host, record, &mut tally).await;
    }
    log::debug!(target: "copy", "settled {} recorded leftovers on `{volume_id}`: {tally:?}", records.len());
    tally
}

/// Retires every `Temp` record whose path the same batch also records under
/// another kind, and every `HeldForFolder` one whose path it also records as a
/// `VolumeAside` (the folder was complete when that was written), and answers the rest.
///
/// ❗ A kind change writes its new record BEFORE it retires the `Temp` one
/// (`in_flight_temps::hold_for_landing`), so a crash between the two leaves
/// both. The path is then settled once, by the kind that knows it may be the
/// only copy: settled as a temp, it would be deleted. Not counted on its own:
/// the tally counts paths, and the other record answers for this one.
fn without_superseded(ledger: &Ledger, records: Vec<Record>) -> Vec<Record> {
    let (superseded, kept): (Vec<Record>, Vec<Record>) = records.iter().cloned().partition(|record| {
        let Record::Tracked(first) = record else {
            return false;
        };
        let replaced_by = |kind: &ItemKind| match first.kind {
            ItemKind::Temp => !matches!(kind, ItemKind::Temp),
            ItemKind::HeldForFolder { .. } => matches!(kind, ItemKind::VolumeAside { .. }),
            _ => false,
        };
        records.iter().any(|other| {
            matches!(other, Record::Tracked(item)
                if replaced_by(&item.kind) && item.home == first.home && item.path == first.path)
        })
    });
    for record in &superseded {
        ledger.retire_record(record);
    }
    kept
}

/// Settles one record and puts the ledger in step with what happened.
async fn settle_and_record(ledger: &Ledger, host: &EngineHost, record: &Record, tally: &mut SweepTally) {
    match settle(host, record).await {
        Outcome::Deferred => {
            ledger.defer(vec![record.clone()]);
            // A volume-homed record is counted once at the end, by what's still
            // waiting. A local one has no arrival to wait for — it's re-recorded
            // for the next launch — so it's counted here.
            if record.volume_id().is_none() {
                tally.left_alone += 1;
            }
        }
        settled => {
            ledger.retire_record(record);
            settled.tally_into(tally);
        }
    }
}

/// How one record ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Removed, because nothing else had those bytes.
    Swept,
    /// Not there any more, which for a temp is the healthy case.
    AlreadyGone,
    /// Put back at its own name.
    Restored,
    /// Kept under a ` (recovered)` name, because its own was taken.
    Recovered,
    /// Left exactly where it is, with nothing more to try.
    LeftAlone,
    /// Left where it is, with the record kept for a later try.
    Deferred,
}

impl Outcome {
    fn tally_into(self, tally: &mut SweepTally) {
        match self {
            Self::Swept => tally.swept += 1,
            Self::AlreadyGone => tally.already_gone += 1,
            Self::Restored => tally.restored += 1,
            Self::Recovered => tally.recovered += 1,
            Self::LeftAlone => tally.left_alone += 1,
            // Counted by its caller, which knows whether anything will come back
            // for it.
            Self::Deferred => {}
        }
    }
}

/// Decides one record's fate without touching the ledger.
async fn settle(host: &EngineHost, record: &Record) -> Outcome {
    match record {
        Record::Legacy(temp) => settle_legacy(host, temp).await,
        Record::Tracked(item) => settle_tracked(host, item).await,
    }
}

/// A `+` line: a staged partial, and nothing else.
///
/// ❗ Only a `.cmdr-tmp-` name is removed here. The old shared name test also
/// accepted the ASIDE marker, which would have made this the one path that
/// deletes a user's original on sight — an aside says the replacement that
/// displaced it never landed. A kinded record is the only way to ask for
/// anything but a plain removal.
async fn settle_legacy(host: &EngineHost, temp: &RecordedTemp) -> Outcome {
    match temp {
        RecordedTemp::Local(path) => {
            if !is_a_staged_partial::<LocalSurface>(path) {
                return Outcome::LeftAlone;
            }
            LocalSurface.remove_temp(path).await.into_outcome()
        }
        RecordedTemp::OnVolume(temp) => {
            if !is_a_staged_partial::<VolumeSurface>(&temp.path) {
                return Outcome::LeftAlone;
            }
            // `resolve`, not `get`: the site is passing a path, and a read-only
            // routed volume (an archive, a git snapshot) is one this sweep must
            // never delete through.
            let resolved = host.volumes().resolve(&temp.volume_id, &temp.path).await;
            let is_routed = resolved.is_routed();
            let Some(volume) = resolved.volume.filter(|_| !is_routed) else {
                return Outcome::Deferred;
            };
            VolumeSurface(volume).remove_temp(&resolved.path).await.into_outcome()
        }
    }
}

/// Whether a legacy record really names a staged partial.
fn is_a_staged_partial<S: Surface>(path: &S::Path) -> bool {
    let named = S::name_of(path).is_some_and(|n| n.contains(cmdr_fs::staging::STAGING_TEMP_MARKER));
    if !named {
        log::warn!(
            target: "copy",
            "the in-flight ledger holds a plain-removal record that isn't a staged partial, leaving it: {}",
            LogPrivate::new(LogKind::FilePath, S::log_text(path))
        );
    }
    named
}

/// An `A` line: the kind decides.
async fn settle_tracked(host: &EngineHost, item: &TrackedItem) -> Outcome {
    match locate(host, item).await {
        Located::Local(at) => settle_at(host, &item.kind, at).await,
        Located::Volume(at) => settle_at(host, &item.kind, at).await,
        Located::Unreachable => Outcome::Deferred,
        Located::OutOfItsSpace => {
            log::warn!(
                target: "copy",
                "the in-flight ledger holds a {:?} record whose paths aren't in its home's space, leaving it",
                item.kind
            );
            Outcome::LeftAlone
        }
    }
}

/// [`settle_tracked`] once the record's thing is located on a surface `S`.
async fn settle_at<S: Surface>(host: &EngineHost, kind: &ItemKind, at: At<S>) -> Outcome {
    let path: &S::Path = at.path.borrow();
    if !name_matches_kind(kind, S::name_of(path)) {
        log::warn!(
            target: "copy",
            "the in-flight ledger holds a {:?} record whose name isn't that shape, leaving it: {}",
            kind,
            LogPrivate::new(LogKind::Path, S::log_text(path))
        );
        return Outcome::LeftAlone;
    }
    let destination = at.destination.as_ref().map(Borrow::borrow);
    settle_kind(host, &at.surface, kind, path, destination, at.drive_name.as_deref()).await
}

/// Where a record's thing is right now, and what may be pointed at it.
enum Located {
    /// On this machine's filesystem: a local or a mount home.
    Local(At<LocalSurface>),
    /// In a volume's own namespace.
    Volume(At<VolumeSurface>),
    /// The volume isn't here, so nothing can be decided yet.
    Unreachable,
    /// A path the record holds isn't in its home's space (a native path in a
    /// volume's namespace, or the other way): no producer makes one, and no
    /// surface may be pointed at it.
    OutOfItsSpace,
}

/// A record's thing on the surface `S` answers for.
struct At<S: Surface> {
    surface: S,
    path: S::Owned,
    /// Where the thing belongs, for the kinds that displaced something.
    destination: Option<S::Owned>,
    /// The drive's display name, for the one rule that says something out
    /// loud. `None` for a Mac-internal path, which names no drive.
    drive_name: Option<String>,
}

/// Resolves a record's stored paths into paths some filesystem can answer for.
async fn locate(host: &EngineHost, item: &TrackedItem) -> Located {
    match &item.home {
        ItemHome::Local => {
            let (Some(path), Some(destination)) = (item.path.native(), native_destination(item)) else {
                return Located::OutOfItsSpace;
            };
            Located::Local(At {
                surface: LocalSurface,
                path: path.to_path_buf(),
                destination: destination.map(Path::to_path_buf),
                drive_name: None,
            })
        }
        ItemHome::Mount { volume_id } => {
            let (Some(path), Some(destination)) = (item.path.native(), native_destination(item)) else {
                return Located::OutOfItsSpace;
            };
            // Plain `get`: only the mount's root is read; the item is reached at `root.join(path)`.
            let Some(volume) = host.volumes().get(volume_id) else {
                return Located::Unreachable;
            };
            let Some(root) = records::native(volume.root()) else {
                return Located::Unreachable;
            };
            // The registry can be a step ahead of the mount table on a drive
            // that is leaving again. An unreadable table is not evidence of
            // leaving, so only a definite "gone" holds the record back.
            if root_is_listed(&root) == Some(false) {
                return Located::Unreachable;
            }
            // A path `RecordHome` couldn't make relative was stored whole, and
            // joining an absolute path replaces the root, so both shapes land
            // where they belong.
            Located::Local(At {
                surface: LocalSurface,
                // allowed-std-join: a local drive's ledger record, rebased on its native root
                path: root.join(path),
                // allowed-std-join: a local drive's ledger record, rebased on its native root
                destination: destination.map(|d| root.join(d)),
                drive_name: Some(volume.name().to_string()),
            })
        }
        ItemHome::VolumeSpace { volume_id } => {
            // A pre-flip line's text reads through its volume's namer, so it waits for the
            // volume (`RecordPath::PreFlip`); every other path is its own already.
            let namer = if item.holds_pre_flip_text() {
                let Some(volume) = host.volumes().get(volume_id) else {
                    return Located::Unreachable;
                };
                volume.namer()
            } else {
                Namer::HOST
            };
            let (Some(path), Some(destination)) = (item.path.in_volume(namer), app_destination(item, namer)) else {
                return Located::OutOfItsSpace;
            };
            let resolved = host.volumes().resolve(volume_id, &path).await;
            let is_routed = resolved.is_routed();
            let Some(volume) = resolved.volume.filter(|_| !is_routed) else {
                return Located::Unreachable;
            };
            // An external drive that came back at another place (`/Volumes/Backup 1`), where this path
            // leads nowhere: it waits for the drive to be back at its own.
            if volume.local_path().is_some() && !resolved.path.starts_with(volume.root()) {
                return Located::Unreachable;
            }
            let drive_name = Some(volume.name().to_string());
            Located::Volume(At {
                surface: VolumeSurface(volume),
                path: resolved.path,
                destination: destination.map(Cow::into_owned),
                drive_name,
            })
        }
    }
}

/// The item's destination as a native path: `Some(None)` for a kind with none, `None`
/// when it isn't native.
fn native_destination(item: &TrackedItem) -> Option<Option<&Path>> {
    item.kind.destination().map_or(Some(None), |d| d.native().map(Some))
}

/// The item's destination as an app path in the volume `namer` spells, as
/// [`native_destination`] answers.
fn app_destination(item: &TrackedItem, namer: Namer) -> Option<Option<Cow<'_, AppPath>>> {
    item.kind
        .destination()
        .map_or(Some(None), |d| d.in_volume(namer).map(Some))
}

/// Whether the thing really wears the name its kind must wear.
///
/// The sweep removes and renames, and it follows a RECORD to decide what, so a
/// corrupted or hand-edited store must not become a delete-anything primitive.
/// Each kind gets the strict test for its own shape.
fn name_matches_kind(kind: &ItemKind, name: Option<String>) -> bool {
    let Some(name) = name else {
        return false;
    };
    match kind {
        ItemKind::Temp | ItemKind::Landing { .. } => name.contains(cmdr_fs::staging::STAGING_TEMP_MARKER),
        ItemKind::FileAside { .. }
        | ItemKind::DisplacedFile { .. }
        | ItemKind::DirOverwriteAside { .. }
        | ItemKind::HeldForFolder { .. } => name.contains(cmdr_fs::staging::STAGING_ASIDE_MARKER),
        ItemKind::VolumeAside { .. } => {
            name.contains(cmdr_fs::staging::STAGING_ASIDE_MARKER)
                || name.starts_with(cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX)
        }
        ItemKind::StagingDir => cmdr_fs::staging::is_staging_dir_name(&name),
    }
}

/// Whom the sweep tells what it kept, and the drive it names. `None` for a Mac-internal path, which
/// names no drive.
#[derive(Clone, Copy)]
struct Tell<'a> {
    host: &'a EngineHost,
    drive_name: Option<&'a str>,
}

/// The rules themselves, one arm per kind.
async fn settle_kind<S: Surface>(
    host: &EngineHost,
    surface: &S,
    kind: &ItemKind,
    path: &S::Path,
    destination: Option<&S::Path>,
    drive_name: Option<&str>,
) -> Outcome {
    let tell = Tell { host, drive_name };
    match kind {
        ItemKind::Temp => surface.remove_temp(path).await.into_outcome(),
        // ❌ Never a removal: from the moment it was recorded the way may have
        // been cleared, and then the temp is the destination's only copy. The
        // temp is read FIRST, so one the landing rename already moved retires
        // rather than deferring at every launch.
        ItemKind::Landing { expected_size, .. } => {
            let Some(destination) = destination else {
                return Outcome::LeftAlone;
            };
            match surface.standing_at(path).await {
                Standing::Missing => Outcome::AlreadyGone,
                Standing::Unknown => Outcome::Deferred,
                Standing::File { size } if size == *expected_size => match surface.standing_at(destination).await {
                    Standing::Missing => finish_landing(surface, path, destination, tell).await,
                    // What a crash before the clearing delete leaves: the name
                    // still holds what it held, and the temp is a spare copy.
                    Standing::File { .. } | Standing::Other => {
                        recover(surface, path, destination, Rescued::Landing, tell).await
                    }
                    Standing::Unknown => Outcome::Deferred,
                },
                // Not the bytes the landing recorded, so nothing proves they're
                // the file: they never take its name, and they don't stay on a
                // scratch one either.
                Standing::File { .. } | Standing::Other => {
                    let Some(kept) = keep_beside(surface, path, destination, Rescued::UnprovenLanding).await else {
                        return Outcome::Deferred;
                    };
                    announce_landing_kept::<S>(host, drive_name, destination, kept.borrow());
                    Outcome::Recovered
                }
            }
        }
        ItemKind::StagingDir => match surface.remove_empty_dir(path).await {
            Removal::Removed => Outcome::Swept,
            Removal::AlreadyGone => Outcome::AlreadyGone,
            // ❗ The `remove_dir` REFUSING is the safety net working, not a
            // failure: what's inside can be the only copy of a move's files.
            Removal::Refused => {
                log::warn!(
                    target: "copy",
                    "an unfinished move's staging folder still holds files, so it stays where it is: {}",
                    LogPrivate::new(LogKind::DirPath, S::log_text(path))
                );
                announce_leftovers_kept::<S>(host, drive_name, path);
                Outcome::LeftAlone
            }
        },
        ItemKind::FileAside { expected_size, .. } => {
            let Some(destination) = destination else {
                return Outcome::LeftAlone;
            };
            let aside = match surface.standing_at(path).await {
                Standing::Missing => return Outcome::AlreadyGone,
                Standing::Unknown => return Outcome::Deferred,
                aside => aside,
            };
            match surface.standing_at(destination).await {
                Standing::Missing => restore(surface, path, destination, tell).await,
                // The one case where the aside is provably redundant: the
                // replacement is a whole file of exactly the size it was
                // supposed to reach.
                Standing::File { size } if size == *expected_size => match aside {
                    Standing::File { .. } => surface.remove_file(path).await.into_outcome(),
                    // A file→folder overwrite sets a whole DIRECTORY aside. The
                    // replacement is provably complete, so the user did get what
                    // they asked for — but removing a directory means recursing,
                    // and ❌ no sweep here recurses over something that was the
                    // user's. It gets a real name instead, and they decide.
                    _ => recover(surface, path, destination, Rescued::Aside, tell).await,
                },
                Standing::File { .. } | Standing::Other => {
                    recover(surface, path, destination, Rescued::Aside, tell).await
                }
                Standing::Unknown => Outcome::Deferred,
            }
        }
        // The three kinds whose replacement can't be checked against a number: a
        // directory that filled leaf by leaf, or one a closure materialized. The
        // original is kept whatever is standing there. The aside is read FIRST,
        // as a landing's temp is: one whose rename never happened (a rename
        // aside the transport cut off, recorded because it may have) retires
        // rather than deferring at every launch.
        ItemKind::DisplacedFile { .. }
        | ItemKind::DirOverwriteAside { .. }
        | ItemKind::VolumeAside { .. }
        | ItemKind::HeldForFolder { .. } => {
            let Some(destination) = destination else {
                return Outcome::LeftAlone;
            };
            let aside = match surface.standing_at(path).await {
                // A drive with no ID of its own goes by where it's mounted, so another one can answer
                // for it. Forgetting the record then would leave the file under a scratch name.
                Standing::Missing if drive_name.is_some() && surface.has_no_folder(path).await => {
                    return Outcome::Deferred;
                }
                Standing::Missing => return Outcome::AlreadyGone,
                Standing::Unknown => return Outcome::Deferred,
                aside => aside,
            };
            match surface.standing_at(destination).await {
                Standing::Missing => restore(surface, path, destination, tell).await,
                Standing::Unknown => Outcome::Deferred,
                Standing::Other if let ItemKind::HeldForFolder { expected_size, .. } = kind => {
                    match surface.holds_all(destination, *expected_size).await {
                        // Somebody finished it since: it isn't the sweep's to take apart.
                        Some(true) => return recover(surface, path, destination, Rescued::Aside, tell).await,
                        Some(false) => {}
                        None => return Outcome::Deferred,
                    }
                    let Some(kept) = surface.keep_unfinished(destination).await else {
                        return recover(surface, path, destination, Rescued::Aside, tell).await;
                    };
                    let outcome = restore(surface, path, destination, tell).await;
                    if matches!(outcome, Outcome::Restored) {
                        announce_replacement_undone::<S>(host, drive_name, destination, kept.borrow());
                    }
                    outcome
                }
                // A folder whose move aside stopped partway has files at both names. Where a
                // folder moves whole, this changes nothing.
                Standing::Other if matches!(aside, Standing::Other) => match surface.gather(path, destination).await {
                    Renaming::Renamed => Outcome::Restored,
                    Renaming::Occupied | Renaming::Refused => {
                        recover(surface, path, destination, Rescued::Aside, tell).await
                    }
                },
                Standing::File { .. } | Standing::Other => {
                    recover(surface, path, destination, Rescued::Aside, tell).await
                }
            }
        }
    }
}

/// Puts an aside back at its own name, the destination having been free.
async fn restore<S: Surface>(surface: &S, aside: &S::Path, destination: &S::Path, tell: Tell<'_>) -> Outcome {
    match surface.rename_no_replace(aside, destination).await {
        Renaming::Renamed => {
            log::info!(
                target: "copy",
                "put {} back at {}: the copy that was replacing it never finished",
                LogPrivate::new(LogKind::Path, S::log_text(aside)),
                LogPrivate::new(LogKind::Path, S::log_text(destination))
            );
            Outcome::Restored
        }
        // Something appeared between the read and the rename. The bytes are
        // still the user's, so they go beside it rather than over it.
        Renaming::Occupied => recover(surface, aside, destination, Rescued::Aside, tell).await,
        Renaming::Refused => Outcome::Deferred,
    }
}

/// Gives a landing's temp the name it was on its way to, the destination having
/// been free: the landing rename the crash (or the give-up) cut off.
async fn finish_landing<S: Surface>(surface: &S, temp: &S::Path, destination: &S::Path, tell: Tell<'_>) -> Outcome {
    match surface.rename_no_replace(temp, destination).await {
        Renaming::Renamed => {
            log::info!(
                target: "copy",
                "landed {} at {}: its landing was cut off after the way was cleared",
                LogPrivate::new(LogKind::FilePath, S::log_text(temp)),
                LogPrivate::new(LogKind::FilePath, S::log_text(destination))
            );
            Outcome::Restored
        }
        // Something took the name between the read and the rename: the new
        // bytes go beside it, ❌ never over it.
        Renaming::Occupied => recover(surface, temp, destination, Rescued::Landing, tell).await,
        Renaming::Refused => Outcome::Deferred,
    }
}

/// Whose bytes [`recover`] is keeping, for the line it logs.
#[derive(Clone, Copy)]
enum Rescued {
    /// An aside: bytes that were already the user's.
    Aside,
    /// A landing's temp: the complete new bytes a transfer was putting there.
    Landing,
    /// A landing's temp that isn't the size it was recorded at.
    UnprovenLanding,
}

/// Keeps an aside's (or a landing's) bytes under a ` (recovered)` name beside
/// where they belong, because something else is standing at their own name.
///
/// The same convention `DisplacedEntry::keep_as_recovered_sibling` and the
/// volume engine's rescue use, so a person meets one shape of rescued file
/// rather than three.
///
/// An aside's new name is said out loud: the person's own file or folder isn't where they left it.
async fn recover<S: Surface>(
    surface: &S,
    aside: &S::Path,
    destination: &S::Path,
    rescued: Rescued,
    tell: Tell<'_>,
) -> Outcome {
    let Some(kept) = keep_beside(surface, aside, destination, rescued).await else {
        return Outcome::Deferred;
    };
    if matches!(rescued, Rescued::Aside) {
        announce_original_kept::<S>(tell.host, tell.drive_name, destination, kept.borrow());
    }
    Outcome::Recovered
}

/// [`recover`], answering the name the bytes are kept under, or `None` when
/// they couldn't move and stay where they are (the record kept for a later try).
///
/// The names split and join as the surface's paths do (`Surface::recovered`): a
/// volume's by the app path, so on Windows a POSIX server's `a\b.txt` stays one
/// name (`std::path` read it as `b.txt` in `a`, and the rescue went into a
/// folder `a`); the local disk's by the OS's own rules.
async fn keep_beside<S: Surface>(
    surface: &S,
    aside: &S::Path,
    destination: &S::Path,
    rescued: Rescued,
) -> Option<S::Owned> {
    let recovered = S::recovered(destination)?;
    let mut candidates = S::candidates(recovered.borrow());
    // The bare ` (recovered)` name first; the candidates start at ` (1)`.
    let mut candidate = recovered.clone();
    loop {
        match surface.rename_no_replace(aside, candidate.borrow()).await {
            Renaming::Renamed => {
                match rescued {
                    Rescued::Aside => log::warn!(
                        target: "copy",
                        "{} was displaced by something that never finished landing, and its own name is taken, \
                         so it's kept at {}",
                        LogPrivate::new(LogKind::Path, S::log_text(destination)),
                        LogPrivate::new(LogKind::Path, S::log_text(candidate.borrow()))
                    ),
                    Rescued::Landing => log::warn!(
                        target: "copy",
                        "the new bytes for {} never finished landing, and the name is taken, so they're kept at {}",
                        LogPrivate::new(LogKind::FilePath, S::log_text(destination)),
                        LogPrivate::new(LogKind::FilePath, S::log_text(candidate.borrow()))
                    ),
                    Rescued::UnprovenLanding => log::warn!(
                        target: "copy",
                        "an unfinished landing for {} isn't the size it was recorded at, so it's kept at {}",
                        LogPrivate::new(LogKind::FilePath, S::log_text(destination)),
                        LogPrivate::new(LogKind::FilePath, S::log_text(candidate.borrow()))
                    ),
                }
                return Some(candidate);
            }
            Renaming::Occupied => {}
            // A read-only destination or a dead mount refuses every candidate
            // identically, so trying more of them buys nothing.
            Renaming::Refused => return None,
        }
        if candidates.attempts() >= RESCUE_NAME_ATTEMPTS {
            log::warn!(
                target: "copy",
                "every ` (N)` variant of {} is taken, so {} keeps its scratch name for now",
                LogPrivate::new(LogKind::Path, S::log_text(recovered.borrow())),
                LogPrivate::new(LogKind::Path, S::log_text(aside))
            );
            return None;
        }
        candidate = candidates.next_name()?;
    }
}

/// Says what the sweep did, so a leftover that survives leaves a trail.
fn report(tally: &SweepTally) {
    if tally.is_empty() {
        return;
    }
    log::info!(
        target: "copy",
        "recorded transfer leftovers: {} swept, {} already gone, {} restored, {} recovered, \
         {} waiting for their volume, {} left alone",
        tally.swept, tally.already_gone, tally.restored, tally.recovered, tally.deferred, tally.left_alone
    );
}

#[path = "in_flight_sweep_notices.rs"]
mod notices;
#[path = "in_flight_sweep_surface.rs"]
mod surface;
use notices::{announce_landing_kept, announce_leftovers_kept, announce_original_kept, announce_replacement_undone};
use surface::{LocalSurface, Removal, Renaming, RescueNames, Standing, Surface, VolumeSurface};

#[cfg(test)]
#[path = "in_flight_sweep_tests.rs"]
mod tests;
