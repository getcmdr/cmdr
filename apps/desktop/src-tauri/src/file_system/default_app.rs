//! Handing a file to its default app (Enter, double-click, the context menu's Open,
//! MCP `open_under_cursor`), and saying so when that didn't happen.
//!
//! Two answers the launch used to swallow, both now typed:
//!
//! 1. **The path isn't one other apps can open.** A direct SMB volume browses on
//!    over its own smb2 session after its macOS mount is gone, so its rows still
//!    read `/Volumes/<share>/…` while nothing lives there
//!    (`Volume::paths_are_os_visible`). The registry knows; the frontend can't,
//!    since a stranded volume has no switcher row to read. So the caller names the
//!    volume and this asks it before anything launches.
//! 2. **`open` said no.** It exits non-zero for a missing file or a file no app
//!    takes, and the launch used to `spawn` and walk away. Now it waits for the
//!    exit status, under a deadline (`cmdr_os_shell::subprocess`), off the IPC thread.
//!
//! ❌ Never read `open`'s stderr to tell those apart: its wording is the OS's, and
//! a missing file and an app-less one both exit 1. The exit code is the answer.
//!
//! Windows has no opener program: the Shell's default verb runs in-process
//! (`cmdr_os_shell::platform::windows::shell`), on its own thread under the same deadline, and its Win32 error
//! code stands in for the exit code. The path goes over in its plain spelling, so one
//! with none (too long, a trailing dot, `CON`) is refused as `NoPlainPath` first.
//!
//! macOS: Cmdr's own open rules come first (`open_rules/`). A file whose extension a rule
//! names an Open app for opens with that app (`open -a`), and when that app is gone nothing opens and
//! the answer says so (`RuleAppMissing`), never the default app in its place. The toast's "Open
//! with default app" comes back through
//! [`open_with_default_app_ignoring_rules`](crate::file_system::default_app::open_with_default_app_ignoring_rules).
//!
//! The `playwright-e2e` build asks the same volume question (and the same rule question), then
//! records the path in `crate::open_mock` instead of launching, so a suite run piles up no
//! windows.

use crate::file_system::open_rules::{RuleOpen, RuleRole, host::rule_open_for};

/// How long `open` gets to say whether LaunchServices took the file. A normal open
/// answers in well under a second; a wedged mount can hold LaunchServices' read of
/// the file far longer, and then no answer is coming.
#[cfg(not(feature = "playwright-e2e"))]
pub(super) const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// How long finding an open rule's app may take: a LaunchServices lookup, and a `stat` of the
/// saved path, which is the one that can hang (an app saved on a mount that stopped answering).
const RULE_APP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Why a file didn't go to its default app. The frontend words every variant.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type, thiserror::Error)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpenPathError {
    /// The file's volume hands out paths no other app can open right now (a direct
    /// SMB share whose macOS mount is gone). Nothing was launched.
    #[error("its volume's paths aren't visible to other apps")]
    NotOnThisMac,
    /// The opener ran and refused: the file isn't there, or no app takes it.
    /// `exit_code` is `None` when a signal ended it.
    #[error("the opener refused (exit code {exit_code:?})")]
    NotOpened { exit_code: Option<i32> },
    /// The opener couldn't be started. Carries the OS errno where there is one.
    #[error("the opener couldn't start (errno {errno:?})")]
    LaunchRefused { errno: Option<i32> },
    /// The opener didn't answer inside the deadline and was stopped. The app may
    /// still open the file.
    #[error("the opener didn't answer in time")]
    TimedOut,
    /// Windows: the path has no plain spelling another app reads as this same file (past 259
    /// characters, a name ending in a dot or space, or a device name like `CON`), so nothing
    /// was launched (`cmdr_os_shell::platform::windows_shell_path`).
    #[error("the path has no plain form other apps read")]
    NoPlainPath,
    /// Windows: the person said no on the way (a cancelled UAC prompt, a dismissed "How do you
    /// want to open this file?" picker). They know; nothing to say.
    #[error("the person cancelled on the way")]
    Cancelled,
    /// There's no opener on this platform. No desktop build answers it any more; the browser
    /// demo does (`lib/demo/answers.ts`), so the shape stays shared.
    #[error("no opener on this platform")]
    Unsupported,
    /// macOS: one of Cmdr's open rules names an app for this file's extension (its Open app, or its
    /// View app for "View in app"), and neither the app's bundle id nor its saved path finds it any
    /// more. Nothing was launched: another app opening it instead would break the rule silently.
    /// `extension` is the rule's key (lowercase, no dot), `app_name` the name the rule saved.
    #[error("the open rule's app for .{extension} is gone")]
    RuleAppMissing { extension: String, app_name: String },
}

/// Whether an open follows Cmdr's open rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    Follow,
    /// The rule's app is gone and the person asked for the default app anyway.
    Ignore,
}

/// Opens `path` with its default app, unless `volume_id` names a registered volume
/// whose paths other apps can't open.
///
/// `volume_id` is the volume the ROW lives on. `None`, or an id nothing is
/// registered under (the search-results snapshot, a favorite), skips the check:
/// the opener then answers for the path itself.
///
/// A file one of Cmdr's open rules names an Open app for opens with that app instead (macOS).
pub async fn open_with_default_app(path: String, volume_id: Option<String>) -> Result<(), OpenPathError> {
    open(path, volume_id, Rules::Follow).await
}

/// [`open_with_default_app`] past Cmdr's open rules: the default app, whatever a rule says. For
/// the "Open in {app}" button on the toast that says a rule's app is gone.
pub async fn open_with_default_app_ignoring_rules(
    path: String,
    volume_id: Option<String>,
) -> Result<(), OpenPathError> {
    open(path, volume_id, Rules::Ignore).await
}

async fn open(path: String, volume_id: Option<String>, rules: Rules) -> Result<(), OpenPathError> {
    if let Some(id) = volume_id.as_deref()
        && !paths_reach_other_apps(id)
    {
        log::info!(
            target: "file_actions",
            "Not opening {}: volume {id} has no macOS mount behind its paths right now",
            cmdr_fs::log_private::LogPrivate::path(&path)
        );
        return Err(OpenPathError::NotOnThisMac);
    }
    let app = match rules {
        Rules::Follow => rule_app(rule_for(&path, RuleRole::Open).await?, &path)?,
        Rules::Ignore => None,
    };
    launch(path, app).await
}

/// What the open rules say about `path` for `role` (`open_rules::host::rule_open_for`), under
/// [`RULE_APP_TIMEOUT`]. Past the deadline the rule's app wasn't found, and another app opening the
/// file would break the rule, so the answer is `TimedOut` and nothing opens.
pub(super) async fn rule_for(path: &str, role: RuleRole) -> Result<RuleOpen, OpenPathError> {
    let owned = path.to_string();
    cmdr_fs::deadline::blocking_with_timeout(RULE_APP_TIMEOUT, None, move || Some(rule_open_for(&owned, role)))
        .await
        .ok_or_else(|| {
            log::warn!(target: "file_actions", "Finding an open rule's app took over {RULE_APP_TIMEOUT:?}");
            OpenPathError::TimedOut
        })
}

/// The app `rule` sends `path` to, `None` with no rule, or the refusal when its app is gone.
pub(super) fn rule_app(rule: RuleOpen, path: &str) -> Result<Option<std::path::PathBuf>, OpenPathError> {
    match rule {
        RuleOpen::NoRule => Ok(None),
        RuleOpen::App(app) => Ok(Some(app)),
        RuleOpen::Missing { extension, app_name } => {
            log::info!(
                target: "file_actions",
                "Not opening {}: the app of the open rule for .{extension} is gone",
                cmdr_fs::log_private::LogPrivate::path(path)
            );
            Err(OpenPathError::RuleAppMissing { extension, app_name })
        }
    }
}

/// Whether the volume registered under `id` hands out paths other apps can open.
/// An unregistered id answers `true`: there's no volume to ask.
pub(super) fn paths_reach_other_apps(id: &str) -> bool {
    crate::volume_registry::get_volume_manager()
        .get(id)
        .is_none_or(|volume| volume.paths_are_os_visible())
}

/// [`paths_reach_other_apps`] for the volume a listing reads through, the question
/// an "Open with" click asks (`menu/open_with/mod.rs::launch_with`): the menu knows the
/// pane's listing, not its volume. No listing, or one that's gone, answers
/// `true`, leaving the launch to go ahead as it always did. macOS and Windows, like "Open with".
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) fn listing_paths_reach_other_apps(listing_id: Option<&cmdr_listing::ListingId>) -> bool {
    listing_id
        .and_then(|id| crate::listing_host::listings().location(id))
        .is_none_or(|(volume_id, _)| paths_reach_other_apps(volume_id.as_str()))
}

/// `open-with-not-on-this-mac`: an "Open with" click on a file whose volume hands
/// out paths no other app can open right now, so no app was launched. The main
/// window says so in a toast; without it, the app would open on a file that isn't
/// there, or the click would do nothing.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithNotOnThisMac {
    /// The chosen app's display name (its bundle name without `.app`, the name Windows lists
    /// it under). `None` for Windows' "Choose another app", which hadn't picked one yet.
    pub app_name: Option<String>,
}

/// `open-with-no-plain-path`, Windows: an "Open with" click on a file whose path has no plain
/// spelling another app reads as this same file (past 259 characters, a name ending in a dot or
/// space, a device name like `CON`), so nothing launched. The toast is Enter's own for the same
/// refusal (`fileExplorer.open.noPlainPath`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type, tauri_specta::Event)]
#[serde(rename_all = "camelCase")]
pub struct OpenWithNoPlainPath {
    /// The first row's own name.
    pub file_name: String,
}

/// `open <file>`, or with an open rule's `app`, `open -a <app> <file>`: the file goes to that app
/// whatever LaunchServices' default is, with the same exit-code answers and deadline.
#[cfg(all(target_os = "macos", not(feature = "playwright-e2e")))]
pub(super) async fn launch(path: String, app: Option<std::path::PathBuf>) -> Result<(), OpenPathError> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    if let Some(app) = app {
        args.push("-a".into());
        args.push(app.into_os_string());
    }
    run_opener("open", args, &[path]).await
}

/// No open rules on Linux (`open_rules`' seam answers none), so `_app` is always `None`.
#[cfg(all(target_os = "linux", not(feature = "playwright-e2e")))]
pub(super) async fn launch(path: String, _app: Option<std::path::PathBuf>) -> Result<(), OpenPathError> {
    run_opener("xdg-open", Vec::new(), &[path]).await
}

/// The Shell's default verb (`cmdr_os_shell::platform::windows::shell::open_with_default_app`), under [`OPEN_TIMEOUT`]: the
/// Shell's paths first ([`OpenPathError::NoPlainPath`], nothing launched, for a path with no
/// faithful plain form), then the open on a Shell thread. A cancelled UAC prompt or a dismissed
/// picker is [`OpenPathError::Cancelled`]. No open rules on Windows yet, so `_app` is always `None`
/// (#729's O4 launches it through the rule app's Shell handler).
#[cfg(all(target_os = "windows", not(feature = "playwright-e2e")))]
pub(super) async fn launch(path: String, _app: Option<std::path::PathBuf>) -> Result<(), OpenPathError> {
    use crate::file_system::open_selection::platform::{open_answer, shell_paths_of};
    use cmdr_os_shell::platform::windows::shell::{self, ShellWait, on_shell_thread};

    let paths = shell_paths_of(&path)?;
    let wait = on_shell_thread("open-default-app", OPEN_TIMEOUT, move || {
        shell::open_with_default_app(&paths)
    })
    .await;
    if !matches!(wait, ShellWait::Answered(Ok(()))) {
        log::info!(
            target: "file_actions",
            "The Shell didn't open {}: {wait:?}",
            cmdr_fs::log_private::LogPrivate::path(&path)
        );
    }
    open_answer(wait)
}

/// E2E: record the open request instead of launching an external app, so the suite
/// never floods the desktop with orphan TextEdit/Preview windows. A rule's app, resolved the
/// same way as a real open, isn't recorded: every recorder keeps the file alone.
#[cfg(feature = "playwright-e2e")]
pub(super) async fn launch(path: String, _app: Option<std::path::PathBuf>) -> Result<(), OpenPathError> {
    crate::open_mock::record(path);
    Ok(())
}

/// Opens `path` as Enter opens it alone when no rule names it: for a file of a selection whose app
/// can't be handed several (`open_selection`).
#[cfg_attr(
    feature = "playwright-e2e",
    allow(dead_code, reason = "the E2E build records a selection's files itself")
)]
pub(super) async fn launch_alone(path: String) -> Result<(), OpenPathError> {
    launch(path, None).await
}

/// Runs `program args… paths…` to its exit, under [`OPEN_TIMEOUT`].
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[cfg(not(feature = "playwright-e2e"))]
pub(super) async fn run_opener(
    program: &str,
    args: Vec<std::ffi::OsString>,
    paths: &[String],
) -> Result<(), OpenPathError> {
    use cmdr_os_shell::subprocess::{SubprocessError, output_within};

    let mut command = tokio::process::Command::new(program);
    command.args(args);
    command.args(paths);
    match output_within(program, OPEN_TIMEOUT, &mut command).await {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            log::info!(
                target: "file_actions",
                "{program} didn't open {} (exit code {:?})",
                cmdr_fs::log_private::LogPrivate::path_list(paths),
                output.status.code()
            );
            Err(OpenPathError::NotOpened {
                exit_code: output.status.code(),
            })
        }
        Err(SubprocessError::Spawn(e)) => Err(OpenPathError::LaunchRefused {
            errno: e.raw_os_error(),
        }),
        Err(SubprocessError::TimedOut { .. }) => Err(OpenPathError::TimedOut),
    }
}

#[cfg(test)]
#[path = "default_app_test.rs"]
mod tests;
