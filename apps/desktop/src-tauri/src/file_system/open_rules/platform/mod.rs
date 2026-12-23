//! Each OS's answers for the open rules. macOS finds apps through LaunchServices; Linux offers
//! no rules, and Windows is #729's O4 (the Shell's handlers, like `open_with_windows.rs`), so
//! both find no app and list none (`none.rs`), and `openWithRules` hides every surface there.

use std::path::{Path, PathBuf};

use super::{OpenRuleAppChoice, RuleApp};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(any(target_os = "linux", target_os = "windows"), path = "none.rs")]
mod imp;

/// Where a rule's app is: the bundle id first, the saved path second. The order is portable and
/// tested everywhere; only macOS asks it until Windows' arm does.
#[cfg_attr(
    any(target_os = "linux", target_os = "windows"),
    allow(dead_code, reason = "only macOS finds rule apps until #729's O4")
)]
pub(crate) mod resolve;
#[cfg(test)]
mod resolve_test;

/// The context menu's "Cmdr rule for .ext files" as data (the rows, the pick an ID names). Pure and
/// tested everywhere; only the macOS menu draws it.
#[cfg_attr(
    any(target_os = "linux", target_os = "windows"),
    allow(
        dead_code,
        reason = "only the macOS context menu offers \"Cmdr rule for .ext files\""
    )
)]
pub(crate) mod always;
#[cfg(test)]
mod always_test;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&RuleApp) -> Option<PathBuf> = find_app;
    let _: fn(&Path) -> Option<String> = app_icon;
    let _: fn() -> u64 = apps_generation;
    let _: fn(&[String]) -> Vec<OpenRuleAppChoice> = app_choices;
    let _: fn(&tauri::AppHandle) -> Option<RuleApp> = pick_app;
}

/// Where the rule's app is now, or `None` when it's gone (or this OS offers no rules). Blocking:
/// a lookup, and a `stat` of a saved path that can hang on a dead mount.
pub(crate) use imp::find_app;

/// The app's icon as a WebP data URL, for a Settings row. Blocking (a local file read).
pub(crate) use imp::app_icon;

/// Moves on each time the set of installed apps may have changed (macOS: an app launched or
/// quit), so a cache of found apps knows to look again. Always `0` where no app is ever found.
pub(crate) use imp::apps_generation;

/// The apps that open every one of `extensions` (forgiving dots and case; entries that aren't
/// plain extensions are skipped), installed copies only, sorted by name. Blocking.
pub(crate) use imp::app_choices;

/// The app at a `.app` path as a rule app (bundle id, path, Finder's name). Blocking: reads the
/// bundle's `Info.plist`. macOS only: the one "Cmdr rule for .ext files" menu is its caller.
#[cfg(target_os = "macos")]
pub(crate) use imp::rule_app_at;

/// Shows the "Choose an app" open panel and answers the pick, or `None` for a cancel. Blocking
/// until the person chooses: call it off the main thread, since the panel runs on it.
pub(crate) use imp::pick_app;
