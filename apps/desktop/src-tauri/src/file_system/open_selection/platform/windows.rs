//! Windows: the type's default Shell handler, handed every file in one data object
//! (`platform::assoc`), and the Shell's default verb for a default no handler stands for.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::super::plan::{AtPath, DefaultApp, Desktop};
use super::windows_programs::runs_on_windows;
use crate::file_system::default_app::OpenPathError;
use crate::file_system::open_rules::RuleOpen;
use crate::platform::assoc::{TypeDefault, type_default};

// DEFAULT-OK: an empty cache of answers asked for so far, which claims nothing.
#[derive(Default)]
struct Shell {
    /// Per lowercased extension: a type has one default.
    by_extension: RefCell<HashMap<String, DefaultApp>>,
}

pub(super) fn with_desktop<T: Send + 'static>(ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static) -> Option<T> {
    crate::platform::shell::blocking_on_shell_thread("open-selection", || ask(&Shell::default()))
}

impl Desktop for Shell {
    fn at(&self, path_text: &str, path: &Path) -> AtPath {
        if matches!(
            crate::platform::shell::shell_paths_of(path_text),
            Err(OpenPathError::NoPlainPath)
        ) {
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
pub(super) async fn launch_together(app: String, files: Vec<String>) -> Result<(), OpenPathError> {
    use crate::file_system::default_app::OPEN_TIMEOUT;
    use crate::platform::shell::{self, HANDOFF_LINGER};

    let extension = files
        .first()
        .and_then(|file| crate::file_system::open_rules::rules::extension_key(file))
        .ok_or(OpenPathError::NotOpened { exit_code: None })?;
    let items = files
        .iter()
        .map(|file| shell::shell_paths_of(file).map(|paths| paths.item))
        .collect::<Result<Vec<_>, _>>()?;
    let wait = shell::on_shell_thread_lingering("open-selection", OPEN_TIMEOUT, HANDOFF_LINGER, move || {
        crate::platform::assoc::invoke(&extension, &app, &items)
    })
    .await;
    if !matches!(wait, shell::ShellWait::Answered(Ok(()))) {
        log::info!(target: "file_actions", "The Shell didn't hand over {} files: {wait:?}", files.len());
    }
    shell::open_answer(wait)
}
