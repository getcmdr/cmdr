//! What the leftover sweep does with an item a batch rename left parked under a private name
//! (`in_flight_parked.rs`): it gets a name back, the history follows, and the person hears it.
//!
//! - **Its old name is free**: it goes back there, as if its part of the rename never began.
//! - **Only its new one is**: it takes that. That's a crash right before the last step of a swap,
//!   whose other item has the old name by now.
//! - **Both are taken**: it gets a ` (recovered)` name beside the old one.
//!
//! ❌ Nothing is ever replaced (every rename here refuses a taken name) or removed. Where the
//! drive can't say what's at a name, nothing happens and the record waits.

use std::borrow::Borrow;

use cmdr_operation_log::writer::BackFromPrivateName;

use super::surface::{Renaming, Standing, Surface};
use super::{At, ItemHome, Ledger, Located, Outcome, Rescued, TrackedItem, keep_beside, locate, name_matches_kind};
use crate::host::EngineHost;
use crate::types::RenamedItemBack;
use cmdr_fs::log_private::{LogKind, LogPrivate};

/// Gives `item` its name back.
pub(super) async fn settle(ledger: &Ledger, host: &EngineHost, item: &TrackedItem) -> Outcome {
    match locate(host, item).await {
        // A drive under a path of the startup disk's own (`/Volumes/USB`) leaves no folder
        // behind, and then "not there" says nothing about the item.
        Located::Local(at) if item.home == ItemHome::Local && !folder_is_there(&at.path) => Outcome::Deferred,
        Located::Local(at) => settle_at(ledger, host, item, at).await,
        Located::Volume(at) => settle_at(ledger, host, item, at).await,
        Located::Unreachable => Outcome::Deferred,
        Located::OutOfItsSpace => Outcome::LeftAlone,
    }
}

fn folder_is_there(path: &std::path::Path) -> bool {
    path.parent()
        .is_some_and(|folder| cmdr_fs::disk::symlink_metadata(folder).is_ok())
}

async fn settle_at<S: Surface>(ledger: &Ledger, host: &EngineHost, item: &TrackedItem, at: At<S>) -> Outcome {
    let path: &S::Path = at.path.borrow();
    let (Some(before), Some(onward)) = (&at.destination, &at.onward) else {
        return Outcome::LeftAlone;
    };
    if !name_matches_kind(&item.kind, S::name_of(path)) {
        log::warn!(
            target: "copy",
            "the in-flight ledger holds a parked item whose name isn't a batch rename's, leaving it: {}",
            LogPrivate::new(LogKind::Path, S::log_text(path))
        );
        return Outcome::LeftAlone;
    }
    match at.surface.standing_at(path).await {
        // It never moved, or it left before the record could say so.
        Standing::Missing => return Outcome::AlreadyGone,
        Standing::Unknown => return Outcome::Deferred,
        Standing::File { .. } | Standing::Other => {}
    }
    let (now, outcome) = match name_again(&at.surface, path, [before.borrow(), onward.borrow()]).await {
        Named::At(0) => (before.clone(), Outcome::Restored),
        Named::At(_) => (onward.clone(), Outcome::Restored),
        Named::BothTaken => match keep_beside(&at.surface, path, before.borrow(), Rescued::Parked).await {
            Some(kept) => (kept, Outcome::Recovered),
            None => return Outcome::Deferred,
        },
        Named::CantTell => return Outcome::Deferred,
    };
    let now: &S::Path = now.borrow();
    log::info!(
        target: "copy",
        "a batch rename that was cut off left {} under a private name; it's at {} now",
        LogPrivate::new(LogKind::Path, S::log_text(before.borrow())),
        LogPrivate::new(LogKind::Path, S::log_text(now))
    );
    if let (Some(private), Some(now)) = (S::journal_name(path), S::journal_name(now)) {
        ledger
            .0
            .history
            .note_back_from_private_name(BackFromPrivateName { private, now });
    }
    if let (Some(name_before), Some(name_now)) = (S::name_of(before.borrow()), S::name_of(now)) {
        host.events()
            .renamed_item_back(RenamedItemBack { name_before, name_now });
    }
    outcome
}

/// Where [`name_again`] put an item.
enum Named {
    /// At the name of this index.
    At(usize),
    BothTaken,
    /// The drive didn't answer, or refused.
    CantTell,
}

/// Moves what's at `parked` to the first of `names` that's free.
async fn name_again<S: Surface>(surface: &S, parked: &S::Path, names: [&S::Path; 2]) -> Named {
    for (index, name) in names.into_iter().enumerate() {
        match surface.standing_at(name).await {
            Standing::Missing => {}
            Standing::Unknown => return Named::CantTell,
            Standing::File { .. } | Standing::Other => continue,
        }
        match surface.rename_no_replace(parked, name).await {
            Renaming::Renamed => return Named::At(index),
            // Something took it in between.
            Renaming::Occupied => {}
            Renaming::Refused => return Named::CantTell,
        }
    }
    Named::BothTaken
}

#[cfg(test)]
#[path = "in_flight_sweep_parked_tests.rs"]
mod tests;
