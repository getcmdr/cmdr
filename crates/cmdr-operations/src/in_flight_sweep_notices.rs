//! What the sweep tells the person: one engine-wide notice per thing it kept or put back.
//! `DETAILS.md` § "What the sweep does with each kind".

use super::Surface;
use crate::host::EngineHost;
use crate::types::{KeptLeftover, LeftoversKeptEvent};

/// Tells the frontend a staging folder is staying where it is, so the files
/// inside it have a findable home rather than being a silent absence at the
/// source.
///
/// The sweep runs off the launch thread and, later, inside a volume-arrival
/// task, so it has no operation and no event sink to speak through: the notice
/// is an engine-wide fact (`EngineEvents::leftovers_kept`).
///
/// Silent when the record doesn't name a drive: the copy names one, and a
/// Mac-internal staging folder (a move whose destination is the boot volume)
/// gets the `warn` alone. Its disk never goes away, so it meets this rule again
/// at the next launch.
pub(super) fn announce_leftovers_kept<S: Surface>(host: &EngineHost, drive_name: Option<&str>, path: &S::Path) {
    let Some(volume_name) = drive_name else {
        return;
    };
    let Some(folder_name) = S::name_of(path) else {
        return;
    };
    host.events().leftovers_kept(LeftoversKeptEvent {
        volume_name: volume_name.to_string(),
        kept: KeptLeftover::StagingFolder { folder_name },
    });
}

/// Tells the frontend an unfinished landing it couldn't prove whole is kept
/// under `kept`, beside `destination`, the way [`announce_leftovers_kept`]
/// tells it about a staging folder (and silent for a Mac-internal path, which
/// names no drive).
pub(super) fn announce_landing_kept<S: Surface>(
    host: &EngineHost,
    drive_name: Option<&str>,
    destination: &S::Path,
    kept: &S::Path,
) {
    announce_under_another_name::<S>(host, drive_name, destination, kept, |names| {
        KeptLeftover::UnfinishedLanding {
            file_name: names.wanted,
            kept_name: names.kept,
        }
    });
}

/// Tells the frontend an original set aside for a replacement is kept under `kept`, since something
/// else has its name now (silent for a Mac-internal path, which names no drive).
pub(super) fn announce_original_kept<S: Surface>(
    host: &EngineHost,
    drive_name: Option<&str>,
    destination: &S::Path,
    kept: &S::Path,
) {
    announce_under_another_name::<S>(host, drive_name, destination, kept, |names| {
        KeptLeftover::OriginalKept {
            name: names.wanted,
            kept_name: names.kept,
        }
    });
}

/// Tells the frontend a file is back at `destination`, and what had landed of the folder
/// that was replacing it is at `kept` (silent for a Mac-internal path, which names no drive).
pub(super) fn announce_replacement_undone<S: Surface>(
    host: &EngineHost,
    drive_name: Option<&str>,
    destination: &S::Path,
    kept: &S::Path,
) {
    announce_under_another_name::<S>(host, drive_name, destination, kept, |names| {
        KeptLeftover::ReplacementUndone {
            name: names.wanted,
            kept_name: names.kept,
        }
    });
}

/// The name an item was meant to have, and the one it's kept under.
struct BothNames {
    wanted: String,
    kept: String,
}

/// One notice about an item kept under another name than its own, silent without a drive to name.
fn announce_under_another_name<S: Surface>(
    host: &EngineHost,
    drive_name: Option<&str>,
    destination: &S::Path,
    kept: &S::Path,
    notice: impl FnOnce(BothNames) -> KeptLeftover,
) {
    let (Some(volume_name), Some(wanted), Some(kept)) = (drive_name, S::name_of(destination), S::name_of(kept)) else {
        return;
    };
    host.events().leftovers_kept(LeftoversKeptEvent {
        volume_name: volume_name.to_string(),
        kept: notice(BothNames { wanted, kept }),
    });
}
