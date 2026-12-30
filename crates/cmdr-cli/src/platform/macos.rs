//! macOS: the Unix socket pump, `open` to start Cmdr, and the bundle's script for `cmdr <path>`.

use std::ffi::{CStr, OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use cmdr_cli::launch_mode::BACKGROUND_ARG;

use crate::locate::{Place, plist_value};
use crate::reach::Unreachable;

pub(crate) use super::unix::{
    Connection, SCOPE_ESCAPES, SEPARATOR, SEPARATORS, address, connect, end_as_ctrl_c_does, escaped_for_a_scope,
    on_ctrl_c, run, start_of,
};

/// The script, relative to the bundle. Pinned with `cli::install::BUNDLE_SCRIPT` in the app.
const BUNDLE_SCRIPT: &str = "Contents/Resources/bin/cmdr";

/// Where the script reads whether verbs run here: `verbs` or `paths`. Without it, it hands its line to this
/// binary first.
const TELLS_THE_SCRIPT: &str = "CMDR_BINARY_SAYS";

/// `open -g` (don't bring it forward) with [`BACKGROUND_ARG`], which LaunchServices hands only to a
/// fresh launch. The bundle this command ships in answers, or `CMDR_BUNDLE_ID`'s. A bare build
/// (`target/…/cmdr-cli`) starts nothing: it would otherwise start the installed Cmdr for whatever
/// data dir it was pointed at.
pub(crate) fn start(place: &Place) -> Result<(), Unreachable> {
    let mut open = Command::new("/usr/bin/open");
    open.arg("-g");
    match (&place.bundle_id_override, &place.bundle) {
        (Some(id), _) => open.arg("-b").arg(id),
        (None, Some(bundle)) => open.arg("-a").arg(bundle),
        (None, None) => return Err(Unreachable::CantStartHere),
    };
    open.args(["--args", BACKGROUND_ARG])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match open.status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err(Unreachable::NotFound),
    }
}

/// Whether a process runs this bundle's main executable. Unknown outside a bundle, where the answer
/// is `false` and a slow start reads as one that didn't happen.
pub(crate) fn already_running(place: &Place) -> bool {
    let Some(bundle) = &place.bundle else {
        return false;
    };
    let name = plist_value(bundle, "CFBundleExecutable").unwrap_or_else(|| "Cmdr".to_string());
    let main = bundle.join("Contents/MacOS").join(name);
    running_paths().any(|path| path == main)
}

fn running_paths() -> impl Iterator<Item = PathBuf> {
    let mut pids = vec![0 as libc::pid_t; 4096];
    let bytes = i32::try_from(pids.len() * size_of::<libc::pid_t>()).unwrap_or(i32::MAX);
    // SAFETY: `pids` is a writable buffer of exactly `bytes` bytes; the call writes at most that
    // many and returns how many pids it wrote.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    pids.into_iter().filter_map(path_of)
}

fn path_of(pid: libc::pid_t) -> Option<PathBuf> {
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let size = u32::try_from(buffer.len()).ok()?;
    // SAFETY: `buffer` is writable for `size` bytes, and `proc_pidpath` NUL-terminates what it
    // writes inside it.
    let written = unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), size) };
    if written <= 0 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&buffer).ok()?;
    Some(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

/// `exec` the bundle's script with the same arguments and `argv[0]` set to its own path, so it
/// finds its bundle exactly as when a link points straight at it.
pub(crate) fn delegate(args: &[OsString], verbs_run: bool) -> ExitCode {
    let place = Place::from_environment();
    let Some(bundle) = place.bundle else {
        let _ = writeln!(
            std::io::stderr(),
            "cmdr: this copy of the command isn't inside Cmdr.app, so it only knows `cmdr mcp`{}",
            if verbs_run { " and the verbs" } else { "" }
        );
        return ExitCode::from(2);
    };
    let script = bundle.join(BUNDLE_SCRIPT);
    // `exec` replaces this process, so it only returns when it couldn't.
    let err = Command::new(&script)
        .arg0(&script)
        .args(args)
        .env(TELLS_THE_SCRIPT, if verbs_run { "verbs" } else { "paths" })
        .exec();
    let _ = writeln!(std::io::stderr(), "cmdr: couldn't run {}: {err}", script.display());
    ExitCode::FAILURE
}

pub(crate) fn os_data_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        // allowed-native-text: `HOME` is a native path the OS hands over
        .map(PathBuf::from)?;
    Some(home.join("Library/Application Support"))
}
