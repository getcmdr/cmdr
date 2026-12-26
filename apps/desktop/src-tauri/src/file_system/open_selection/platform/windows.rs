//! Windows: the type's default Shell handler, handed every file in one data object
//! (`open_with::shell_handlers_windows`), and the Shell's default verb for a default no handler stands for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::super::plan::{AtPath, DefaultApp, Desktop};
use super::windows_programs::runs_on_windows;
use crate::file_system::default_app::OpenPathError;
use crate::file_system::from_app::SentPaths;
use crate::file_system::open_rules::RuleOpen;
use crate::file_system::open_with::shell_handlers_windows::{TypeDefault, type_default};

struct Shell {
    sent: SentPaths,
    /// Per lowercased extension: a type has one default.
    by_extension: RefCell<HashMap<String, DefaultApp>>,
}

pub(super) fn with_desktop<T: Send + 'static>(
    sent: SentPaths,
    ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
) -> Option<T> {
    cmdr_os_shell::platform::windows::shell::blocking_on_shell_thread("open-selection", move || {
        ask(&Shell {
            sent,
            by_extension: RefCell::default(),
        })
    })
}

impl Desktop for Shell {
    fn at(&self, path_text: &str, path: &Path) -> AtPath {
        if matches!(shell_paths_of(path_text, self.sent), Err(OpenPathError::NoPlainPath)) {
            return AtPath::NoPlainPath;
        }
        super::stat(path)
    }

    fn rule(&self, path_text: &str) -> RuleOpen {
        super::rule(path_text)
    }

    /// A file with no extension has no type, so Windows would ask which app opens it: one
    /// question a file, which a selection never raises.
    fn default_app(&self, path: &Path) -> DefaultApp {
        let Some(extension) = path.extension().map(|e| e.to_string_lossy().to_lowercase()) else {
            return DefaultApp::NoApp;
        };
        if let Some(known) = self.by_extension.borrow().get(&extension) {
            return known.clone();
        }
        let app = match type_default(&extension) {
            Ok(TypeDefault::Handler(id)) => DefaultApp::App(id),
            Ok(TypeDefault::VerbOnly { program }) => DefaultApp::OneByOne { program },
            Ok(TypeDefault::None) => DefaultApp::NoApp,
            Err(refusal) => {
                log::warn!(target: "file_actions", "The Shell's default-app lookup broke: {refusal:?}");
                DefaultApp::OneByOne { program: None }
            }
        };
        self.by_extension.borrow_mut().insert(extension, app.clone());
        app
    }

    fn runs(&self, extension: Option<&str>, _path: &Path, app: Option<&str>) -> bool {
        runs_on_windows(extension, app)
    }

    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        super::symlink_target(path)
    }
}

/// Hands `files` to the handler whose id is `app`. How many one start takes is the app's own
/// registration: one that takes a file at a time is started once per file, as in File Explorer.
#[cfg(not(feature = "playwright-e2e"))]
pub(super) async fn launch_together(app: String, files: Vec<String>, sent: SentPaths) -> Result<(), OpenPathError> {
    use crate::file_system::default_app::OPEN_TIMEOUT;
    use cmdr_os_shell::platform::windows::shell::{self, HANDOFF_LINGER};

    let extension = files
        .first()
        .and_then(|file| crate::file_system::open_rules::rules::extension_key(file))
        .ok_or(OpenPathError::NotOpened { exit_code: None })?;
    let items = files
        .iter()
        .map(|file| shell_paths_of(file, sent).map(|paths| paths.item))
        .collect::<Result<Vec<_>, _>>()?;
    let wait = shell::on_shell_thread_lingering("open-selection", OPEN_TIMEOUT, HANDOFF_LINGER, move || {
        crate::file_system::open_with::shell_handlers_windows::invoke(&extension, &app, &items)
    })
    .await;
    if !matches!(wait, shell::ShellWait::Answered(Ok(()))) {
        log::info!(target: "file_actions", "The Shell didn't hand over {} files: {wait:?}", files.len());
    }
    open_answer(wait)
}

/// What a Shell launch's answer means to whoever asked for the open, Enter's own
/// (`default_app.rs`) included: its Win32 code as the exit code, and a person's own "no" as
/// [`OpenPathError::Cancelled`].
#[cfg(not(feature = "playwright-e2e"))]
pub(in crate::file_system) fn open_answer(
    wait: cmdr_os_shell::platform::windows::shell::ShellWait<
        Result<(), cmdr_os_shell::platform::windows::shell::ShellRefusal>,
    >,
) -> Result<(), OpenPathError> {
    use cmdr_os_shell::platform::windows::shell::{ShellRefusal, ShellWait};
    use windows_sys::Win32::Foundation::ERROR_CANCELLED;

    match wait {
        ShellWait::Answered(Ok(())) => Ok(()),
        ShellWait::Answered(Err(ShellRefusal::Win32(ERROR_CANCELLED))) => Err(OpenPathError::Cancelled),
        ShellWait::Answered(Err(ShellRefusal::Win32(code))) => Err(OpenPathError::NotOpened {
            exit_code: i32::try_from(code).ok(),
        }),
        ShellWait::Answered(Err(ShellRefusal::Other(_) | ShellRefusal::NoHandler)) => {
            Err(OpenPathError::NotOpened { exit_code: None })
        }
        // No errno to carry: neither an apartment's `HRESULT` nor a gone thread is one.
        ShellWait::NoApartment(_) | ShellWait::NoThread => Err(OpenPathError::LaunchRefused { errno: None }),
        ShellWait::TimedOut => Err(OpenPathError::TimedOut),
    }
}

/// The Shell's paths for the wire text `path`: [`OpenPathError::NoPlainPath`] for a path whose
/// plain form would name another file or runs too long, [`OpenPathError::NotOnThisMac`] for text
/// that names no Windows file at all (a scheme path).
pub(in crate::file_system) fn shell_paths_of(
    path: &str,
    sent: SentPaths,
) -> Result<cmdr_os_shell::platform::windows_shell_path::ShellLaunchPaths, OpenPathError> {
    use cmdr_fs::app_path::NativeRefusal;

    let app_path = (sent.app_path)(path).ok_or(OpenPathError::NotOnThisMac)?;
    cmdr_os_shell::platform::windows_shell_path::shell_launch_paths(&app_path).map_err(|why| match why {
        NativeRefusal::NotPlainSafe(_) => OpenPathError::NoPlainPath,
        _ => OpenPathError::NotOnThisMac,
    })
}
