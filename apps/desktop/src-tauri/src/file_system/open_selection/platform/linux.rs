//! Linux: the freedesktop default app (`platform/xdg_mime`), started from its own desktop entry,
//! since `xdg-open` takes one file at a time.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

#[cfg(not(feature = "playwright-e2e"))]
use std::path::PathBuf;

use super::super::plan::{AtPath, DefaultApp, Desktop};
use super::super::programs;
#[cfg(not(feature = "playwright-e2e"))]
use crate::file_system::default_app::{OPEN_TIMEOUT, OpenPathError, launch_alone};
use crate::file_system::open_rules::RuleOpen;
#[cfg(not(feature = "playwright-e2e"))]
use crate::platform::xdg_mime::AppCommand;
use crate::platform::xdg_mime::{XdgEnv, default_command, looks_like_text};

struct Freedesktop {
    env: XdgEnv,
    /// Per extension: two files of one type have one default app. A name with no extension is
    /// asked each time, since its content may decide.
    by_extension: RefCell<HashMap<String, DefaultApp>>,
}

pub(super) fn with_desktop<T: Send + 'static>(ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static) -> Option<T> {
    Some(ask(&Freedesktop {
        env: XdgEnv::of_this_process(),
        by_extension: RefCell::default(),
    }))
}

impl Freedesktop {
    fn look_up(&self, path: &Path) -> DefaultApp {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match default_command(&self.env, &name, || looks_like_text(path)) {
            Some(command) => DefaultApp::App(command.id),
            // `xdg-open` knows more than the globs do (a type told by content, an app that runs in
            // a terminal), and refuses by itself when nothing opens the file.
            None => DefaultApp::OneByOne,
        }
    }
}

impl Desktop for Freedesktop {
    fn at(&self, path: &Path) -> AtPath {
        super::stat(path)
    }

    fn rule(&self, path_text: &str) -> RuleOpen {
        super::rule(path_text)
    }

    fn default_app(&self, path: &Path) -> DefaultApp {
        let Some(extension) = path.extension().map(|e| e.to_string_lossy().into_owned()) else {
            return self.look_up(path);
        };
        if let Some(known) = self.by_extension.borrow().get(&extension) {
            return known.clone();
        }
        let app = self.look_up(path);
        self.by_extension.borrow_mut().insert(extension, app.clone());
        app
    }

    fn runs(&self, extension: Option<&str>, _path: &Path, _app: Option<&str>) -> bool {
        programs::runs_on_linux(extension)
    }
}

/// Starts the entry `app` names on `files`. One file goes the way Enter alone sends it, so the
/// desktop's own opener has the last word.
#[cfg(not(feature = "playwright-e2e"))]
pub(super) async fn launch_together(app: String, files: Vec<String>) -> Result<(), OpenPathError> {
    if let [file] = files.as_slice() {
        return launch_alone(file.clone()).await;
    }
    // Small local reads, off the async workers; a home folder on a mount that stopped answering is
    // what the deadline is for.
    let command = cmdr_fs::deadline::blocking_with_timeout(OPEN_TIMEOUT, None, move || {
        crate::platform::xdg_mime::command_of(&XdgEnv::of_this_process(), &app)
    })
    .await
    .ok_or(OpenPathError::NotOpened { exit_code: None })?;
    let paths: Vec<PathBuf> = files
        .iter()
        .filter_map(|file| crate::commands::wire_path::native(file).ok())
        .collect();
    start(&command, &paths)
}

/// Starts `command` on `files` and leaves it running: the app outlives Cmdr, writes nothing to
/// Cmdr's own output, and a Ctrl+C meant for Cmdr isn't its. The runtime reaps it.
#[cfg(not(feature = "playwright-e2e"))]
fn start(command: &AppCommand, files: &[PathBuf]) -> Result<(), OpenPathError> {
    use std::process::Stdio;

    for words in command.for_files(files) {
        let Some((program, args)) = words.split_first() else {
            continue;
        };
        let mut child = tokio::process::Command::new(program);
        child
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        if let Some(dir) = &command.working_dir {
            child.current_dir(dir);
        }
        child.spawn().map_err(|e| OpenPathError::LaunchRefused {
            errno: e.raw_os_error(),
        })?;
    }
    Ok(())
}
