//! Linux: the Unix socket pump. No bundle ships this command yet, so it can't start Cmdr or hand
//! off `cmdr <path>`; both say so.

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use crate::locate::Place;
use crate::reach::Unreachable;

pub(crate) use super::unix::{
    Connection, SCOPE_ESCAPES, SEPARATOR, SEPARATORS, address, connect, end_as_ctrl_c_does, escaped_for_a_scope,
    on_ctrl_c, run, start_of,
};

/// No package ships this command here yet, so there's nothing it knows how to start. A
/// `CMDR_BUNDLE_ID` names an app this OS has no way to find by id.
pub(crate) fn start(place: &Place) -> Result<(), Unreachable> {
    match place.bundle_id_override {
        Some(_) => Err(Unreachable::NotFound),
        None => Err(Unreachable::CantStartHere),
    }
}

pub(crate) fn already_running(_place: &Place) -> bool {
    false
}

pub(crate) fn delegate(_args: &[OsString], verbs_run: bool) -> ExitCode {
    let _ = writeln!(
        std::io::stderr(),
        "cmdr: on this system the command {}",
        match verbs_run {
            true => "knows `cmdr mcp` and its verbs so far, and can't open a path yet",
            false => "only knows `cmdr mcp` so far",
        }
    );
    ExitCode::from(2)
}

/// `$XDG_DATA_HOME` when it's absolute, else `~/.local/share`, as `dirs::data_dir()` reads it.
pub(crate) fn os_data_dir() -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            // allowed-native-text: XDG_DATA_HOME and HOME are native paths the OS hands over
            .map(PathBuf::from)
    };
    env("XDG_DATA_HOME")
        .filter(|dir| dir.is_absolute())
        .or_else(|| env("HOME").map(|home| home.join(".local/share")))
}
