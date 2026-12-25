//! How the leftover sweep gives bytes a name again: their own when it's free, or a ` (recovered)`
//! one beside whatever holds it, and says so. ❗ Every rename here refuses a taken name.
//! `DETAILS.md` § "What the sweep does with each kind".

use std::borrow::Borrow;

use super::notices::announce_original_kept;
use super::surface::{Renaming, RescueNames, Surface};
use super::{Outcome, Tell};
use crate::unique_name::RESCUE_NAME_ATTEMPTS;
use cmdr_fs::log_private::{LogKind, LogPrivate};

/// Puts an aside back at its own name, the destination having been free.
pub(super) async fn restore<S: Surface>(
    surface: &S,
    aside: &S::Path,
    destination: &S::Path,
    tell: Tell<'_>,
) -> Outcome {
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
pub(super) async fn finish_landing<S: Surface>(
    surface: &S,
    temp: &S::Path,
    destination: &S::Path,
    tell: Tell<'_>,
) -> Outcome {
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
pub(super) enum Rescued {
    /// An aside: bytes that were already the user's.
    Aside,
    /// A landing's temp: the complete new bytes a transfer was putting there.
    Landing,
    /// A landing's temp that isn't the size it was recorded at.
    UnprovenLanding,
    /// An item a batch rename parked under a private name.
    Parked,
}

/// Keeps an aside's (or a landing's) bytes under a ` (recovered)` name beside
/// where they belong, because something else is standing at their own name.
///
/// The same convention `DisplacedEntry::keep_as_recovered_sibling` and the
/// volume engine's rescue use, so a person meets one shape of rescued file
/// rather than three.
///
/// An aside's new name is said out loud: the person's own file or folder isn't where they left it.
pub(super) async fn recover<S: Surface>(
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
pub(super) async fn keep_beside<S: Surface>(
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
                    Rescued::Parked => log::warn!(
                        target: "copy",
                        "a batch rename that was cut off left {} under a private name, and both its names are taken, \
                         so it's kept at {}",
                        LogPrivate::new(LogKind::Path, S::log_text(destination)),
                        LogPrivate::new(LogKind::Path, S::log_text(candidate.borrow()))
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
