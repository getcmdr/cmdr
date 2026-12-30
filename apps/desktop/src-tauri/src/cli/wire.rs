//! What the `cmdr` command's IPC commands (`commands.rs`) answer with.
//!
//! Types and nothing else: test builds on the other OSes compile this file too, for the
//! `bindings.ts` export (`ipc_stand_ins_test.rs`), so it can't name anything only macOS has.

use serde::{Deserialize, Serialize};

/// Where the command stands, read through to the filesystem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CliCommandState {
    /// Nothing at `/usr/local/bin/cmdr`, and no Homebrew install either.
    NotInstalled,
    /// Our link: `/usr/local/bin/cmdr` points at a Cmdr bundle's script. Any Cmdr copy's, so a
    /// link made from an older location still reads as installed and can be removed.
    Installed,
    /// The Homebrew cask put `cmdr` on PATH. We leave it alone: `brew` owns that link, and
    /// uninstalling the cask removes it.
    InstalledByHomebrew,
    /// Something else is at `/usr/local/bin/cmdr`. ❌ Never touched: it's someone else's `cmdr`.
    TakenByOther,
}

/// Why this copy of Cmdr won't install the command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CliCommandBlocker {
    /// A debug build or a dev / worktree / E2E instance (`prod_instance::platform::macos::own_bundle_id`).
    /// Its link would point into a `target/` dir that comes and goes. Holds in both directions:
    /// such a build doesn't remove the installed copy's link either.
    NotProductionBuild,
    /// This copy isn't in an Applications folder, so it's one that gets moved or deleted, and the
    /// link would dangle (`crate::install_location`). Blocks installing only, never removing.
    NotInApplications,
}

/// What the menu item and the palette row show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CliCommandStatus {
    pub state: CliCommandState,
    /// Why a click on the item would be refused, or `None` when it would go ahead.
    pub blocked_by: Option<CliCommandBlocker>,
}

/// What an install or uninstall did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CliCommandOutcome {
    Installed,
    Uninstalled,
    /// It was already the way the click asked for.
    Unchanged,
    /// The user dismissed the administrator prompt.
    Canceled,
    /// Refused without touching anything. The returned status says why (its state or its
    /// `blocked_by`), so the frontend words it from one place.
    Refused,
    /// The OS said no. `code` is an errno or an AppleScript error number, for the log.
    Failed {
        code: Option<i32>,
    },
}

/// An outcome plus the state it left things in, so the caller renders the truth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CliCommandResult {
    pub outcome: CliCommandOutcome,
    pub status: CliCommandStatus,
}
