//! What the Dock commands (`../commands/dock.rs`) answer with.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS has.

use serde::Serialize;

// Only a doc comment names it, and the comment is in `bindings.ts` word for word.
#[cfg(doc)]
use super::pin_cmdr;

/// Whether we may offer to put Cmdr in the Dock.
///
/// One state rather than two booleans: "already pinned" and "can't pin" are different answers and
/// the caller shouldn't be able to hold both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DockPinState {
    /// Cmdr is installed where a tile can point at it, and no Cmdr tile is there yet.
    Offerable,
    /// A Cmdr tile is already in the Dock. Nothing to offer.
    AlreadyPinned,
    /// We're staying quiet, for `reason`.
    Unavailable { reason: DockPinBlocker },
}

/// Why we won't offer, or why a pin can't go ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DockPinBlocker {
    /// Cmdr isn't running from a `.app` at all: a dev build out of `target/`, which conveniently
    /// keeps the whole feature out of development.
    NotABundle,
    /// The bundle is somewhere a Dock tile shouldn't point: `~/Downloads`, a mounted disk image,
    /// or a Gatekeeper-translocated copy. A tile there dies as soon as the copy moves.
    OutsideApplications,
    /// A configuration profile manages the Dock, so a write would be silently swallowed.
    ManagedDock,
    /// The Dock's `persistent-apps` couldn't be read, so we don't know what's down there.
    PreferencesUnreadable,
}

/// Why a pin didn't happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DockPinFailure {
    /// The pin was asked for in a situation where we'd never have offered it.
    Blocked { reason: DockPinBlocker },
    /// The new tile list didn't reach `cfprefsd`, so nothing changed.
    WriteRejected,
    /// The tile is stored, but the Dock didn't restart, so it won't show up until it next does.
    DockNotRestarted,
    /// The whole thing ran past its deadline, so nobody knows whether the tile landed. Minted by
    /// the IPC command rather than by [`pin_cmdr`], which has no deadline of its own.
    TimedOut,
}
