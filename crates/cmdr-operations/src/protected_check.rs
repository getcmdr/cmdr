//! Judging one entry of an agent's walk by the host's protected-entries check
//! ([`ProtectedEntries`]), and what happens when the check can't be made (#2594).
//!
//! The check looks at the place on this computer's disks (a link above it may lead into private
//! ground), so it can't be made while the share it's on is gone. "Can't tell" was once answered
//! as "private": a move whose share dropped then said it was done, with whole folders left out.
//!
//! - **A walk that can wait, waits**: [`through_outages`] takes the wait every step on a volume
//!   takes (`transfer/volume_outage.rs`), so a Cancel, a switched-off connection, and a server
//!   that's lost for good end it.
//! - ❗ **No answer never lets an entry through.** The operation stops there and says why, and the
//!   entry stays where it is.
//! - What the NAME alone says is enough to keep an entry out, so a `.ssh` never waits.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{Volume, VolumeError};

use crate::host::{Grounds, ProtectedEntries};
use crate::state::WriteOperationState;
use crate::transfer::volume::failed_path_text;
use crate::transfer::volume_outage;
use crate::types::SkipCause;

/// Why nobody could look at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unchecked {
    /// It gave no answer, and may give one later.
    NoAnswer,
    /// It can't be read, now or later.
    Refused,
}

impl Unchecked {
    /// `None` when `grounds` are all there is to know.
    pub(crate) fn of(grounds: Grounds) -> Option<Self> {
        match (grounds.no_answer, grounds.refused) {
            (true, _) => Some(Self::NoAnswer),
            (false, true) => Some(Self::Refused),
            (false, false) => None,
        }
    }
}

/// Which end of the transfer a place is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Source,
    Destination,
}

/// What the check says about an entry.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// Nothing keeps it out.
    Goes,
    /// Protected ground nobody agreed to.
    StaysOut,
    /// Nobody could look at `at`, so nothing says it may go.
    CantTell { end: End, at: AppPathBuf, why: Unchecked },
}

/// What the host sees of an entry, where it would land and where it sits. Blocking: a dead mount
/// holds it for as long as the host waits for one.
#[derive(Debug, Clone, Copy)]
struct Seen {
    lands: Grounds,
    sits: Grounds,
}

impl Seen {
    fn of(protected: &dyn ProtectedEntries, source: &AppPath, landing: &AppPath, is_folder: bool) -> Self {
        Self {
            lands: protected.lands_in(landing, is_folder),
            sits: protected.sits_in(source, is_folder),
        }
    }

    fn verdict(self, source: &AppPath, landing: &AppPath, lands_out: impl Fn(&AppPath, Grounds) -> bool) -> Verdict {
        if lands_out(landing, self.lands.known()) || self.sits.known().any() {
            return Verdict::StaysOut;
        }
        let cant_tell = |end, at: &AppPath, why| Verdict::CantTell {
            end,
            at: at.to_owned(),
            why,
        };
        match (Unchecked::of(self.lands), Unchecked::of(self.sits)) {
            (Some(why), _) => cant_tell(End::Destination, landing, why),
            (None, Some(why)) => cant_tell(End::Source, source, why),
            (None, None) => Verdict::Goes,
        }
    }
}

/// Judges the entry at `source`, which would land at `landing` (`None`: a name the destination
/// can't hold, which stays out). `lands_out` says whether ground of these kinds there keeps it out.
pub(crate) fn judge(
    protected: &dyn ProtectedEntries,
    source: &AppPath,
    is_folder: bool,
    landing: Option<&AppPath>,
    lands_out: impl Fn(&AppPath, Grounds) -> bool,
) -> Verdict {
    match landing {
        Some(landing) => Seen::of(protected, source, landing, is_folder).verdict(source, landing, lands_out),
        None => Verdict::StaysOut,
    }
}

/// [`judge`] for an entry that lands nowhere a rule names.
pub(crate) fn judge_where_it_sits(protected: &dyn ProtectedEntries, source: &AppPath, is_folder: bool) -> Verdict {
    let seen = Seen {
        lands: Grounds::NONE,
        sits: protected.sits_in(source, is_folder),
    };
    seen.verdict(source, source, |_, _| false)
}

/// A check that couldn't be made at `at`, as the failed call it was: an outage wait judges it like
/// any other, and one that isn't waited for ends the operation with it.
pub(crate) fn no_answer(at: &AppPath, why: Unchecked) -> VolumeError {
    match why {
        Unchecked::NoAnswer => VolumeError::ConnectionTimeout("the place couldn't be checked".into()),
        Unchecked::Refused => VolumeError::PermissionDenied {
            path: at.wire().into_owned(),
            raw_os_error: None,
        },
    }
}

/// Whether the entry at `source` stays out for where it sits, for a walk that lands nothing in a
/// folder (a compress).
///
/// # Errors
///
/// Nobody could look, as the failed read an outage wait judges.
pub(crate) fn sits_out(state: &WriteOperationState, source: &AppPath, is_folder: bool) -> Result<bool, VolumeError> {
    let Some(protected) = &state.protected else {
        return Ok(false);
    };
    let sits = protected.sits_in(source, is_folder);
    match Unchecked::of(sits) {
        Some(why) if !sits.known().any() => Err(no_answer(source, why)),
        _ => Ok(sits.any()),
    }
}

/// Names an entry [`sits_out`] kept out in the skip list.
pub(crate) fn note_left_out(state: &WriteOperationState, source: &AppPath, is_folder: bool) {
    let shown = failed_path_text(source);
    match is_folder {
        true => state.skips.record_folder(shown, SkipCause::Protected, None),
        false => state.skips.record(shown, SkipCause::Protected),
    }
}

/// An entry of a volume walk, and where it would land.
pub(crate) struct Entry<'a> {
    pub(crate) source: &'a AppPath,
    pub(crate) is_folder: bool,
    /// `None` for a name the destination can't hold.
    pub(crate) landing: Option<&'a AppPath>,
    /// The folder it lands in is one this operation made.
    pub(crate) into_a_new_folder: bool,
}

/// Whether an agent's transfer leaves `entry` out, waiting for a share that has to come back
/// before anyone can tell. A person's transfer leaves nothing out.
///
/// ❗ An answer given while an end's connection is down is no answer either: a mount that went
/// away with it reads as a folder nobody made yet.
///
/// # Errors
///
/// The wait ended without an answer. `failed_at` makes the caller's error of it.
pub(crate) async fn stays_out<E: volume_outage::OutageFailure>(
    state: &Arc<WriteOperationState>,
    source_volume: &Arc<dyn Volume>,
    dest_volume: &Arc<dyn Volume>,
    entry: &Entry<'_>,
    failed_at: impl Fn(End, &AppPath, VolumeError) -> E,
) -> Result<bool, E> {
    let Some(protected) = &state.protected else {
        return Ok(false);
    };
    let Some(landing) = entry.landing else {
        return Ok(true);
    };
    let is_folder = entry.is_folder;
    let decide = |seen: Seen| {
        let verdict = seen.verdict(entry.source, landing, |landing, grounds| {
            state.landing_stays_out(landing, grounds, || !entry.into_a_new_folder)
        });
        let down = |end, at: &AppPath| Verdict::CantTell {
            end,
            at: at.to_owned(),
            why: Unchecked::NoAnswer,
        };
        match verdict {
            Verdict::Goes if is_down(dest_volume) => down(End::Destination, landing),
            Verdict::Goes if is_down(source_volume) => down(End::Source, entry.source),
            // Refused by a share that's gone means only that it's gone.
            Verdict::CantTell {
                end: End::Destination, ..
            } if is_down(dest_volume) => down(End::Destination, landing),
            Verdict::CantTell { end: End::Source, .. } if is_down(source_volume) => down(End::Source, entry.source),
            verdict => verdict,
        }
    };
    let answer = |verdict| match verdict {
        Verdict::Goes => Ok(false),
        Verdict::StaysOut => Ok(true),
        Verdict::CantTell { end, at, why } => Err(failed_at(end, &at, no_answer(&at, why))),
    };
    // Almost every entry is answered here, from what the host remembers of its folder.
    let first = decide(Seen::of(&**protected, entry.source, landing, is_folder));
    if !matches!(first, Verdict::CantTell { .. }) {
        return answer(first);
    }
    volume_outage::through_outages(state, &[dest_volume, source_volume], || {
        let (protected, source, landing) = (Arc::clone(protected), entry.source.to_owned(), landing.to_owned());
        let asked = state
            .scope()
            .host()
            .runtime()
            .spawn_blocking(move || Seen::of(&*protected, &source, &landing, is_folder));
        async {
            // Off this thread, so a dead mount never holds a Cancel. A look that died saw nothing.
            let nothing = Grounds::NO_ANSWER;
            answer(decide(asked.await.unwrap_or(Seen {
                lands: nothing,
                sits: nothing,
            })))
        }
    })
    .await
}

/// Whether `volume` has a connection, and it's down.
pub(crate) fn is_down(volume: &Arc<dyn Volume>) -> bool {
    volume.connection_state().is_some_and(|state| !state.is_live())
}

#[cfg(test)]
#[path = "protected_check_tests.rs"]
mod tests;
