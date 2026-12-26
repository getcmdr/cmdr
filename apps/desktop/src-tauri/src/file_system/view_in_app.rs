//! "View in app" (⌥F3): a file goes to the View app one of Cmdr's open rules (`open_rules/`)
//! names for its extension. With no such rule nothing launches here and the frontend runs "Open in
//! app", so both commands give a plain file the same answers and refusals.
//!
//! The launch is the open path's own (`default_app.rs`: `open -a`, the exit code, the E2E
//! recording). A file only a route serves (inside an archive) goes to the app as a read-only copy,
//! which "Open with" already makes; that sits above this module (`menu/open_with/`), so the command
//! hands it in.

use std::path::PathBuf;

use cmdr_fs::app_path::is_scheme_url;

use crate::file_system::default_app::{OpenPathError, launch, paths_reach_other_apps, rule_app, rule_for};
use crate::file_system::from_app::from_app;
use crate::file_system::open_rules::{RuleOpen, RuleRole};

/// What "View in app" (⌥F3) did with the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ViewInAppOutcome {
    /// The View app the file's open rule names got it, or gets a read-only copy once that's made
    /// (the `open-with-*` events say how that went).
    Opened,
    /// No open rule names a View app for the file, so nothing launched: "Open in app" is what
    /// the frontend runs instead.
    NoViewRule,
}

/// How the View app gets the file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ViewLaunch {
    /// The file itself.
    File(PathBuf),
    /// A read-only copy, for a file only a route serves.
    Copy(PathBuf),
}

/// What to launch, `None` with no View rule. As for "Open with", a file only a route serves needs no
/// volume other apps can read: the copy is what the app opens.
fn view_launch(
    rule: RuleOpen,
    path: &str,
    needs_copy: bool,
    volume_reaches_other_apps: bool,
) -> Result<Option<ViewLaunch>, OpenPathError> {
    if rule == RuleOpen::NoRule {
        return Ok(None);
    }
    // A row can carry `adb://…` with no volume to ask: a search result, an unplugged phone's file.
    if !needs_copy && (!volume_reaches_other_apps || is_scheme_url(path)) {
        return Err(OpenPathError::NotOnThisMac);
    }
    Ok(rule_app(rule, path)?.map(|app| {
        if needs_copy {
            ViewLaunch::Copy(app)
        } else {
            ViewLaunch::File(app)
        }
    }))
}

/// Opens `path` in the View app its open rule names. `volume_id` is the volume the row lives on, as
/// for `open_with_default_app`. `needs_copy` says only a route serves the file (inside an archive).
///
/// `launch_copy` sends the app at the given path a read-only copy of the file and answers whether
/// one is on its way. `false` (a folder inside an archive, which no app reads) reads as no View
/// rule, so "Open in app" says why it won't open rather than the key doing nothing.
pub async fn view_in_app(
    path: String,
    volume_id: Option<String>,
    needs_copy: bool,
    launch_copy: impl FnOnce(&str, PathBuf) -> bool,
) -> Result<ViewInAppOutcome, OpenPathError> {
    let host = from_app();
    let rule = rule_for(&path, RuleRole::View).await?;
    let reaches = volume_id
        .as_deref()
        .is_none_or(|id| paths_reach_other_apps((host.volumes)(), id));
    let opened = match view_launch(rule, &path, needs_copy, reaches)? {
        None => false,
        Some(ViewLaunch::File(app)) => {
            launch(path, Some(app), host.sent_paths).await?;
            true
        }
        Some(ViewLaunch::Copy(app)) => launch_copy(&path, app),
    };
    Ok(if opened {
        ViewInAppOutcome::Opened
    } else {
        ViewInAppOutcome::NoViewRule
    })
}

#[cfg(test)]
#[path = "view_in_app_test.rs"]
mod tests;
