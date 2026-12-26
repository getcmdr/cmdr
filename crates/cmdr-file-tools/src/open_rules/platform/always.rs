//! The context menu's "Cmdr rule for .ext files" submenu as data: whether a selection gets one, the
//! rows it holds, and what a click on one of them means. Pure, so every OS tests it; the native
//! submenu is drawn from it in `menu/open_with/platform/macos.rs`, and a pick is handled in
//! `menu/open_with/platform/macos_always.rs`.

use std::path::{Path, PathBuf};

use super::super::rules::{extension_key, normalize_extension};
use super::super::store::RuleStore;
use super::super::{OPEN_RULES, RuleApp, RuleRole};

/// Menu item ID prefix for an app in "Cmdr rule for .ext files". Followed by the app's bundle ID.
pub const ALWAYS_ID_PREFIX: &str = "open-with-always:";

/// Menu item ID for "Cmdr rule for .ext files → Other…" (the open panel).
pub const ALWAYS_OTHER_ID: &str = "open-with-always-other";

/// Menu item ID for the rule's own app when "Open with" doesn't list it (LaunchServices doesn't
/// count it as a handler of the type, like Zed for `.ini`): opens the files with it.
pub const ALWAYS_CURRENT_ID: &str = "open-with-always-current";

/// Menu item ID for "Remove the rule".
pub const ALWAYS_STOP_ID: &str = "open-with-always-stop";

/// The submenu's own ID.
pub const ALWAYS_SUBMENU_ID: &str = "open-with-always-submenu";

/// What a selection offers: the one extension all its files share, and the rule that has it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlwaysOpenOffer {
    /// Lowercase, no dot: a valid rule extension.
    pub extension: String,
    /// The app a rule opens this extension in, if one does. A rule with only a View or Edit app is
    /// none: this submenu is about Open.
    pub current: Option<RuleApp>,
}

/// The one extension every one of `paths` has (`extension_cache_key`'s form), or `None` when a
/// file has none, they differ, there are no files, or it isn't one a rule can hold.
pub(crate) fn shared_extension(paths: &[PathBuf]) -> Option<String> {
    shared_key(paths.iter().map(|path| extension_of(path)))
}

/// The file's extension as a rule key: what `open_with::extension_cache_key` answers (which
/// isn't built on Linux, where this module is tested).
fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
}

/// [`shared_extension`] over the rows' text as the app handed it (`/a/b/song.flac`), which is what
/// a pick has: no row crosses to a native path for it.
pub fn shared_extension_of_rows(rows: &[String]) -> Option<String> {
    shared_key(rows.iter().map(|row| extension_key(row)))
}

fn shared_key(mut keys: impl Iterator<Item = Option<String>>) -> Option<String> {
    let first = keys.next()??;
    for key in keys {
        if key.as_deref() != Some(first.as_str()) {
            return None;
        }
    }
    // A key a rule would refuse (`normalize_extension` is stricter than a last-dot tail) gets no
    // submenu rather than one whose picks all fail.
    (normalize_extension(&first).as_deref() == Some(first.as_str())).then_some(first)
}

/// The offer for a selection: its one shared extension and the app a rule opens it in. Blocking: the
/// first call reads the rules file, so the menu asks it off the main thread
/// (`menu/context_menu_facts.rs`).
pub fn offer_for(paths: &[PathBuf]) -> Option<AlwaysOpenOffer> {
    offer_in(&OPEN_RULES, paths)
}

/// [`offer_for`] from an explicit store, which tests hand their own.
pub(in crate::open_rules) fn offer_in(store: &RuleStore, paths: &[PathBuf]) -> Option<AlwaysOpenOffer> {
    let extension = shared_extension(paths)?;
    let current = store.app_for_extension(&extension, RuleRole::Open);
    Some(AlwaysOpenOffer { extension, current })
}

/// An app the submenu may list: the "Open with" candidate's facts this module reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListedApp<'a> {
    /// The app's bundle id.
    pub bundle_id: &'a str,
    /// What to call the app.
    pub name: &'a str,
    /// Where the app is.
    pub app_path: &'a Path,
}

/// One row of the submenu, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlwaysRow<'a> {
    /// A candidate app, checked when it is the rule's app now.
    App {
        /// The app's bundle id.
        bundle_id: &'a str,
        /// What to call the app.
        name: &'a str,
        /// Whether the rule names this app now.
        checked: bool,
    },
    /// The rule's app when no candidate is it, always checked: a rule may name an app
    /// LaunchServices doesn't list for the type, and the submenu must still show which one it is.
    Current {
        /// What to call the app.
        name: &'a str,
    },
    /// A line between groups.
    Separator,
    /// "Other…": the open panel.
    Other,
    /// "Remove the rule".
    Stop,
}

/// The submenu's rows: the rule's app first when no candidate is it, the candidates, a separator
/// when there are any, "Other…", and, when a rule opens this extension, a separator and its "Stop".
/// "Stop" removes the Open app only, so a rule's View and Edit apps outlive it.
pub fn rows<'a>(offer: &'a AlwaysOpenOffer, candidates: &[ListedApp<'a>]) -> Vec<AlwaysRow<'a>> {
    let unlisted_current = offer
        .current
        .as_ref()
        .filter(|current| !candidates.iter().any(|candidate| is_rule_app(current, candidate)));
    let mut rows: Vec<AlwaysRow<'a>> = unlisted_current
        .map(|current| AlwaysRow::Current {
            name: &current.display_name,
        })
        .into_iter()
        .collect();
    rows.extend(candidates.iter().map(|candidate| {
        AlwaysRow::App {
            bundle_id: candidate.bundle_id,
            name: candidate.name,
            checked: offer
                .current
                .as_ref()
                .is_some_and(|current| is_rule_app(current, candidate)),
        }
    }));
    if !rows.is_empty() {
        rows.push(AlwaysRow::Separator);
    }
    rows.push(AlwaysRow::Other);
    if offer.current.is_some() {
        rows.push(AlwaysRow::Separator);
        rows.push(AlwaysRow::Stop);
    }
    rows
}

/// Whether the rule's app is this candidate: the bundle id (case-insensitively, as
/// `rules::same_app` compares them) when the rule has one, else the saved path.
fn is_rule_app(current: &RuleApp, candidate: &ListedApp<'_>) -> bool {
    match &current.bundle_id {
        Some(id) => id.eq_ignore_ascii_case(candidate.bundle_id),
        None => current.path == candidate.app_path,
    }
}

/// What a click on one of the submenu's items asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlwaysPick<'a> {
    /// A listed app, by bundle id.
    App(&'a str),
    /// The rule's own app, unlisted ([`ALWAYS_CURRENT_ID`]).
    Current,
    /// "Other…": pick an app that isn't listed.
    Other,
    /// Drop the rule.
    Stop,
}

/// The pick an item ID names, or `None` for any other ID.
pub fn parse_pick(id: &str) -> Option<AlwaysPick<'_>> {
    if id == ALWAYS_OTHER_ID {
        return Some(AlwaysPick::Other);
    }
    if id == ALWAYS_STOP_ID {
        return Some(AlwaysPick::Stop);
    }
    if id == ALWAYS_CURRENT_ID {
        return Some(AlwaysPick::Current);
    }
    id.strip_prefix(ALWAYS_ID_PREFIX).map(AlwaysPick::App)
}
