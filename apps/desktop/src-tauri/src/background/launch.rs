//! Whether this launch starts with no window. Two things ask for one:
//!
//! - **`--background`** ([`cmdr_cli::launch_mode::BACKGROUND_ARG`], so the app and `cmdr` can't
//!   spell it differently): `cmdr mcp` starting a Cmdr nobody runs (getcmdr/cmdr#1992), and the Windows
//!   and Linux login entries. Honored while background mode is on, or while agents can reach
//!   this Cmdr (the MCP server starts at launch): an agent woke it, so it comes up windowless
//!   even with the mode off. With neither, nothing could use a windowless Cmdr, so the window
//!   opens as for any launch.
//! - **A macOS login launch** (David's call on #1991: the login item starts Cmdr in the menu bar).
//!   Honored only while the mode is on, so a Cmdr someone added to Login Items by hand still opens
//!   its window.
//!
//! A windowless Cmdr always shows the menu bar item (`super::shows_item`), the mode on or not:
//! it's the way back in, and the way out. So where the system can't show one (Linux with no tray
//! library, `platform::tray_available`), every launch opens the window.

/// What this launch asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct LaunchAsk {
    /// The command line carries `--background`.
    pub(super) by_argument: bool,
    /// macOS started Cmdr as a login item.
    pub(super) by_login: bool,
}

/// What the running process was asked for.
pub(super) fn this_launch() -> LaunchAsk {
    LaunchAsk {
        by_argument: asked_by_args(std::env::args_os()),
        by_login: super::platform::launched_as_login_item(),
    }
}

/// Whether a launch that asked for `ask` starts with no window (see the module docs).
pub(super) fn starts_windowless(
    ask: LaunchAsk,
    mode_on: bool,
    agents_reach: bool,
    tray_available: impl FnOnce() -> bool,
) -> bool {
    ((ask.by_argument && (mode_on || agents_reach)) || (ask.by_login && mode_on)) && tray_available()
}

fn asked_by_args(args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    cmdr_cli::launch_mode::asks_for_background(args.skip(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> impl Iterator<Item = std::ffi::OsString> {
        list.iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>()
            .into_iter()
    }

    const BY_ARGUMENT: LaunchAsk = LaunchAsk {
        by_argument: true,
        by_login: false,
    };
    const BY_LOGIN: LaunchAsk = LaunchAsk {
        by_argument: false,
        by_login: true,
    };

    #[test]
    fn the_background_argument_asks_for_no_window() {
        assert!(asked_by_args(args(&[
            "/Applications/Cmdr.app/Contents/MacOS/Cmdr",
            "--background"
        ])));
    }

    #[test]
    fn a_plain_launch_wants_a_window() {
        assert!(!asked_by_args(args(&["/Applications/Cmdr.app/Contents/MacOS/Cmdr"])));
    }

    /// The program's own path is never an argument, whatever it's called.
    #[test]
    fn the_program_path_is_not_an_argument() {
        assert!(!asked_by_args(args(&["--background"])));
    }

    #[test]
    fn a_launch_that_asked_for_nothing_opens_the_window() {
        for mode_on in [false, true] {
            for agents_reach in [false, true] {
                assert!(!starts_windowless(LaunchAsk::default(), mode_on, agents_reach, || true));
            }
        }
    }

    /// `cmdr mcp` woke Cmdr for an agent: no window flashes up, whatever the mode says.
    #[test]
    fn an_agent_wake_starts_windowless_with_the_mode_off() {
        assert!(starts_windowless(BY_ARGUMENT, false, true, || true));
        assert!(starts_windowless(BY_ARGUMENT, true, true, || true));
    }

    /// The Windows and Linux login entries pass the argument too, and only exist with the mode on.
    #[test]
    fn the_argument_starts_windowless_with_the_mode_on_and_no_agents() {
        assert!(starts_windowless(BY_ARGUMENT, true, false, || true));
    }

    /// Nothing could use a windowless Cmdr: no agent can reach it and the mode is off.
    #[test]
    fn the_argument_opens_the_window_when_nothing_could_use_it_windowless() {
        assert!(!starts_windowless(BY_ARGUMENT, false, false, || true));
    }

    /// No tray library: a windowless Cmdr would have no way back in or out.
    #[test]
    fn no_launch_starts_windowless_where_the_item_cant_show() {
        assert!(!starts_windowless(BY_ARGUMENT, true, true, || false));
        assert!(!starts_windowless(BY_LOGIN, true, true, || false));
    }

    #[test]
    fn a_login_launch_starts_windowless_only_with_the_mode_on() {
        assert!(starts_windowless(BY_LOGIN, true, false, || true));
        assert!(
            !starts_windowless(BY_LOGIN, false, true, || true),
            "a Cmdr added to Login Items by hand opens its window"
        );
    }
}
