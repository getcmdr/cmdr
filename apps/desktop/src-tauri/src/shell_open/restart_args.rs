//! Which of a launch's arguments its restart keeps.
//!
//! A restart starts Cmdr with the arguments it was started with, so a Cmdr that a link opened would
//! open Settings again after every Restart and update. A launch's request is for that launch only.
//!
//! On every OS, macOS included: its waiter passes arguments on too (`crate::quit::relaunch`).

use std::ffi::OsString;

use cmdr_cli::launch_mode::{BACKGROUND_ARG, LINK_FLAG};
use tauri::{Builder, Env, Runtime};

/// Show the path that follows. Repeatable.
pub(crate) const OPEN_FLAG: &str = "--open";

/// Run the jump-list task named next (`JumpTask::arg`).
pub(crate) const TASK_FLAG: &str = "--task";

/// `args` (program name first) without this launch's one-time request, for the next launch to take.
///
/// - The link flag and everything after it: a web page wrote that text (`platform/request.rs`). The
///   first link flag counts wherever it stands, so no arrangement lets any of it through.
/// - `--open` and `--task`, each with its value.
/// - `--background`: a restart is asked for by a click in a window, so it comes back with one. Kept,
///   a Cmdr started at login would answer Restart by disappearing into the menu bar.
///
/// Anything else is kept, in order.
fn args_for_restart(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut args = args.into_iter();
    let mut kept: Vec<OsString> = args.next().into_iter().collect();
    let mut rest = args.take_while(|arg| arg != LINK_FLAG);
    while let Some(arg) = rest.next() {
        if arg == OPEN_FLAG || arg == TASK_FLAG {
            // Its value goes with it.
            let _ = rest.next();
        } else if arg != BACKGROUND_ARG {
            kept.push(arg);
        }
    }
    kept
}

/// Makes every restart of this app keep only [`args_for_restart`] of `args`.
///
/// ❗ Through Tauri's managed `Env`, the one place every restart reads: `request_restart`,
/// `process::restart`, our macOS waiter, and the updater plugin, which on Windows puts them on the
/// NSIS installer's command line. Tauri manages its own `Env` as it builds the app, and keeps one
/// that's already there. Nothing reads the launch's own request from it: that's `args_os`.
pub(crate) fn drop_one_time_args<R: Runtime>(
    builder: Builder<R>,
    args: impl IntoIterator<Item = OsString>,
) -> Builder<R> {
    let mut env = Env::default();
    env.args_os = args_for_restart(args);
    builder.manage(env)
}

#[cfg(test)]
mod tests {
    use tauri::Manager as _;

    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(Into::into).collect()
    }

    fn kept(args: &[&str]) -> Vec<OsString> {
        args_for_restart(os(&[&["Cmdr"], args].concat()))
    }

    #[test]
    fn what_a_launch_asked_for_once_is_dropped() {
        for once in [
            &[LINK_FLAG, "cmdr://settings/a.b"][..],
            &[OPEN_FLAG, "/tmp/a", OPEN_FLAG, "/tmp/b"],
            &[TASK_FLAG, "settings"],
            &[BACKGROUND_ARG],
            &[LINK_FLAG],
            &[OPEN_FLAG],
            &[TASK_FLAG],
        ] {
            assert_eq!(kept(once), os(&["Cmdr"]), "{once:?}");
        }
    }

    #[test]
    fn the_rest_is_kept_in_order() {
        assert_eq!(
            kept(&["--x=1", OPEN_FLAG, "/tmp/a", "-psn_0_1", TASK_FLAG, "settings", "y"]),
            os(&["Cmdr", "--x=1", "-psn_0_1", "y"])
        );
        assert_eq!(kept(&[]), os(&["Cmdr"]));
        // The program's name is never an argument, whatever it is.
        assert_eq!(args_for_restart(os(&[OPEN_FLAG, "x"])), os(&[OPEN_FLAG, "x"]));
    }

    /// ❗ A web page wrote everything after the link flag, and on Windows these go to an installer.
    #[test]
    fn no_text_of_a_link_survives() {
        for hostile in [
            &["cmdr://settings/a.b", "/D=C:\\evil"][..],
            &["cmdr://settings/a.b\" /D=C:\\evil"],
            &["cmdr://settings/a.b", OPEN_FLAG, "x", "/S", "evil"],
            &["", LINK_FLAG, "evil"],
            &[TASK_FLAG, "evil", "evil"],
        ] {
            assert_eq!(kept(&[&["--x", LINK_FLAG], hostile].concat()), os(&["Cmdr", "--x"]));
        }
        // Even where a flag before it would take the link flag for its value.
        assert_eq!(kept(&[OPEN_FLAG, LINK_FLAG, "evil", "evil"]), os(&["Cmdr"]));
    }

    /// Holds Tauri to keeping an `Env` that's managed before it builds the app. A Tauri that starts
    /// to replace it brings every one-time request back on restart, without a word.
    #[test]
    fn the_app_restarts_with_what_was_kept() {
        let builder = drop_one_time_args(
            tauri::test::mock_builder(),
            os(&["Cmdr", "--x", LINK_FLAG, "cmdr://settings/a.b", "evil"]),
        );
        let app = builder
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .expect("a mock app");
        assert_eq!(app.env().args_os, os(&["Cmdr", "--x"]));
    }
}
