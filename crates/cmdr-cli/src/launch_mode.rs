//! How `cmdr` asks for a Cmdr with no window: when nobody's running it, `cmdr mcp` starts the
//! app with [`BACKGROUND_ARG`] and waits for the socket. The app reads it through
//! [`asks_for_background`]; acting on it (staying windowless, keeping the socket up) is
//! background mode's job (getcmdr/cmdr#1991).

use std::ffi::OsStr;

/// The argument that asks a starting Cmdr to come up with no window. On macOS it travels as
/// `open -g -a <bundle> --args --background`, which LaunchServices hands only to a fresh launch:
/// a Cmdr that's already running ignores it.
pub const BACKGROUND_ARG: &str = "--background";

/// The argument the OS's `cmdr://` handler puts before a link (the Windows registry key and MSIX
/// manifest, the Linux desktop entry). ❗ Everything after it is the link's text, which a web page
/// chose, so nothing that reads a launch's arguments may look past it.
pub const LINK_FLAG: &str = "--link";

/// Whether a launch's arguments (the program name included or not) ask for no window. Stops at
/// [`LINK_FLAG`]: a web page can't start Cmdr windowless.
pub fn asks_for_background<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .take_while(|arg| arg.as_ref() != OsStr::new(LINK_FLAG))
        .any(|arg| arg.as_ref() == OsStr::new(BACKGROUND_ARG))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_exact_argument_asks_for_background() {
        assert!(asks_for_background([
            "/Applications/Cmdr.app/Contents/MacOS/Cmdr",
            "--background"
        ]));
        assert!(!asks_for_background(["/Applications/Cmdr.app/Contents/MacOS/Cmdr"]));
        assert!(!asks_for_background(["Cmdr", "--background=1", "-psn_0_1234"]));
    }

    /// A quote in a link can end the argument the OS put it in (`"%1"` on Windows), which makes
    /// the rest of the link look like arguments.
    #[test]
    fn a_link_never_asks_for_background() {
        assert!(!asks_for_background([
            "Cmdr",
            LINK_FLAG,
            "cmdr://settings/a.b",
            BACKGROUND_ARG
        ]));
        assert!(!asks_for_background(["Cmdr", LINK_FLAG, BACKGROUND_ARG]));
        assert!(asks_for_background([
            "Cmdr",
            BACKGROUND_ARG,
            LINK_FLAG,
            "cmdr://settings"
        ]));
    }
}
