//! The OS's own trash, one arm per OS (`docs/guides/platform-seams.md`): macOS's
//! `trashItemAtURL`, the `trash` crate's XDG trash on Linux, and the Shell's
//! `IFileOperation` Recycle Bin on Windows. The browser build has no trash: `delete::trash`
//! isn't compiled there at all.

use std::path::{Path, PathBuf};

use super::super::super::event_sinks::OperationEventSink;
use super::super::super::mutation_error::MutationError;
use super::super::super::state::WriteOperationState;
use super::super::super::trash_landing::TrashLanding;

/// The fallback routes after `trashItemAtURL` refuses a cloud-drive item: macOS's
/// arm runs them, and their decisions are pure, so every OS tests them.
#[cfg(any(target_os = "macos", test))]
mod routes;

/// How much a folder holds, against the Recycle Bin's limit: Windows' arm asks, and it's plain
/// file reading, so every OS tests it.
#[cfg(any(target_os = "windows", test))]
mod folder_weight;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows/mod.rs")]
mod imp;

/// The freedesktop.org trash layout Linux's arm reads back; plain file layout, so its tests
/// run on every Unix.
#[cfg(any(target_os = "linux", all(test, unix)))]
mod xdg;

/// Hears when a trash starts and stops waiting on a PERSON: macOS's one-time "control
/// Finder" prompt, which the Finder route raises the first time it asks. A batch
/// pauses its progress clock for it (`human_wait.rs`), so the ETA stays honest.
// Only macOS's Finder route ever waits on a person; the other arms take the listener and
// never call it.
#[cfg_attr(
    any(target_os = "linux", target_os = "windows"),
    allow(dead_code, reason = "only macOS's Finder route waits on a person")
)]
pub(crate) trait PersonWait {
    /// The prompt opened (`true`) or was answered (`false`).
    fn set_waiting(&self, waiting: bool);
}

/// Nobody listens: a trash with no running operation around it.
pub(crate) struct NoPersonWait;

impl PersonWait for NoPersonWait {
    fn set_waiting(&self, _waiting: bool) {}
}

/// A batch's listener: the operation's human-wait clock, re-announced at each edge
/// like every other person wait (`WriteOperationState::announce_human_wait`).
#[cfg_attr(
    any(target_os = "linux", target_os = "windows"),
    allow(dead_code, reason = "only macOS's Finder route reads it")
)]
pub(crate) struct BatchPersonWait<'a> {
    pub(crate) state: &'a WriteOperationState,
    pub(crate) events: &'a dyn OperationEventSink,
}

impl PersonWait for BatchPersonWait<'_> {
    fn set_waiting(&self, waiting: bool) {
        self.state
            .human_wait
            .set(crate::human_wait::HumanWaitSource::FinderPrompt, waiting);
        self.state.announce_human_wait(self.events);
    }
}

const _: fn(&Path) -> Result<Option<PathBuf>, MutationError> = move_to_trash_sync;
/// [`move_to_trash_with`]'s shape, the same on every arm.
type TrashWith = fn(&Path, super::FinderFallback, &dyn PersonWait) -> Result<TrashLanding, MutationError>;
const _: TrashWith = move_to_trash_with;
const _: fn(&Path) -> Option<PathBuf> = trash_dir_for_path;
const _: fn(&Path) = forget_restored;
const _: fn(&Path) -> String = trash_folder_facts;

/// What a trash folder [`trash_dir_for_path`] answered says about itself, as log text: home or
/// volume trash, owner uid against our euid, mode, symlink, and `st_flags`, all numbers, never a
/// name. Only macOS has such a folder to read; the other arms' `None` from `trash_dir_for_path`
/// never reaches theirs.
pub(super) use imp::trash_folder_facts;

/// Whether this OS's trash reports where each item landed, so an undo can find it
/// before anything is trashed (`reversibility.rs`): macOS and Windows do, Linux's
/// XDG trash doesn't.
pub(crate) use imp::REPORTS_WHERE_IT_LANDS;
/// Tidies what the OS keeps beside an item it trashed, once a restore has renamed
/// the item at `in_trash` back out: Windows' `$I` record beside a `$R` item, and
/// Linux's `info/<name>.trashinfo` beside `files/<name>`. macOS keeps nothing.
pub(crate) use imp::forget_restored;
/// Moves ONE item (a whole tree for a folder) to the OS's trash, atomically: a
/// refusal leaves it exactly where it was. Returns the item's **in-trash location**
/// when the OS reports one: the journal records it as the trash row's dest, so a
/// later restore knows where to move it back from. `None` means "trashed, but no
/// restore location recorded". A missing item is [`MutationError::NotFound`]
/// (`symlink_metadata`, so a dangling link counts as there); a refusal is
/// [`MutationError::TrashRefused`] with a typed reason, ❌ never a permanent delete.
pub use imp::move_to_trash_sync;
/// [`move_to_trash_sync`], with the person's say on asking Finder for a cloud-drive
/// item the in-process routes refused (macOS: `macos/mod.rs`, cmdr-reports#164), and the full
/// answer on where the item is ([`TrashLanding`]), which `move_to_trash_sync` cuts to a path.
/// Only macOS has a Finder to ask.
pub(crate) use imp::move_to_trash_with;
/// The trash folder that holds items trashed from `path`'s volume, or `None` when
/// there's no single folder to show ("nowhere to go", never a failure).
pub use imp::trash_dir_for_path;
