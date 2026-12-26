//! "Send to" (#772): the apps a person handed a folder or a mixed selection to through "Open
//! with", or picked with its "Other…", remembered so they head the submenu next time, for
//! folders too. At most five, most recently used first. Settings lists them and removes one.
//!
//! - `list.rs`: the pure list rules (use an app, remove one by identity, tidy a loaded file), and
//!   `remember.rs`: which picks join it. Both tested on every OS.
//! - `store.rs`: `send-to-apps.json` in the app data dir, read lazily through
//!   the app's `state_files`, cached, written temp+rename, with a revision per change.
//! - `host.rs`: what the app asks: the views Settings shows and a change, each carrying the
//!   revision it shows, with whom to tell handed in. Each OS's app lookup is the
//!   open rules' seam (`open_rules/platform/`): macOS finds an app by bundle id, else its path;
//!   elsewhere nothing is ever remembered, since only macOS's menu remembers a pick.
//! - `lookup.rs`: those lookups bounded in time and cached, so an app saved on a stalled mount
//!   holds neither the menu nor Settings.
//!
//! An app is the open rules' [`RuleApp`](crate::open_rules::RuleApp), and two are
//! the same app by `rules::same_app`.
//! `file_system/DETAILS.md` § "Send to" has the decisions.

pub mod host;
pub mod list;
pub mod lookup;
pub mod remember;
pub mod store;

#[cfg(test)]
mod host_test;
#[cfg(test)]
mod list_test;
#[cfg(test)]
mod lookup_test;
#[cfg(test)]
mod remember_test;
#[cfg(test)]
mod store_test;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::open_rules::RuleApp;
pub use store::SEND_TO;

// Only macOS's "Open with" menu draws the apps and remembers a pick
// (`menu/open_with/platform/macos_send_to.rs`, `file_system/open_with_macos.rs`), so off macOS
// nothing else names these.
const _: fn(host::Tell, RuleApp, u64) = host::note_used_blocking;
const _: fn(remember::PickedFrom, bool) -> bool = remember::should_remember;
const _: [remember::PickedFrom; 3] = [
    remember::PickedFrom::SendTo,
    remember::PickedFrom::Listed,
    remember::PickedFrom::Other,
];
const _: fn(Vec<cmdr_fs::file_extension::NameKind>) -> bool = remember::rows_hold_a_folder;
const _: fn(&str, bool) -> cmdr_fs::file_extension::NameKind = remember::kind_by_name;
/// `Lookup::get` with its generics filled in, to name it here.
type PlainGet = fn(&lookup::Lookup<u32, u32>, u32, std::time::Duration, fn() -> u32) -> lookup::Answer<u32>;
const _: PlainGet = lookup::Lookup::<u32, u32>::get::<fn() -> u32>;
const _: fn(lookup::Answer<u32>) -> Option<u32> = lookup::Answer::latest;

/// One remembered app.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendToEntry {
    pub app: RuleApp,
    /// Unix seconds of the last time it was picked from the menu.
    pub last_used: u64,
}

/// An entry as Settings shows it.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendToView {
    pub app: RuleApp,
    /// Whether the app was found, and where.
    pub status: SendToAppStatus,
    /// The app's icon as a WebP data URL, when it's found and has one.
    pub icon: Option<String>,
}

/// What looking for a remembered app found, for Settings.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SendToAppStatus {
    /// Its bundle id or its saved path finds it, at `path`.
    Found { path: PathBuf },
    /// Neither its bundle id nor its saved path finds it (uninstalled, moved, or its disk is gone).
    NotFound,
    /// The lookup didn't answer in time (an app saved on a disk that isn't responding), or another
    /// was still running. When it lands, `send-to-changed` brings the checked list.
    NotCheckedYet,
}

/// The whole list as of one revision: what `send_to_list` and `send_to_remove` answer.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SendToList {
    /// Counts the list's changes this session. An answer and an event can arrive in either
    /// order, so a window keeps the list with the highest revision it has seen.
    pub revision: u32,
    /// Counts the lists built this session. Two at the same revision can differ in what the
    /// lookup knew (a late lookup's list corrects "not checked yet"), so of those a window keeps
    /// the higher `seq`.
    pub seq: u32,
    /// Every entry, most recently used first.
    pub apps: Vec<SendToView>,
}

/// Why changing the list was refused. Nothing is written.
#[derive(Clone, Debug, Serialize, specta::Type, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SendToRefusal {
    /// The app isn't in the list (already removed, from another click or window).
    NotListed,
}
