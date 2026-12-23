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
    fn at(&self, _path_text: &str, path: &Path) -> AtPath {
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

#[cfg(all(test, not(feature = "playwright-e2e")))]
mod tests {
    use super::*;
    use crate::platform::xdg_mime::command_of;
    use crate::test_support::{TestDir, wait_until_async};
    use std::time::Duration;

    /// A stand-in app that writes one line per file it was handed, each start to a file of its
    /// own, whole or not at all (`mv`).
    fn started_with(dir: &TestDir, code: &str, files: &[PathBuf]) -> std::io::Result<()> {
        let app = dir.join("app.sh");
        std::fs::write(
            &app,
            "out=$1; shift; printf '%s\\n' \"$@\" > \"$out/start.$$.tmp\"; mv \"$out/start.$$.tmp\" \"$out/start.$$\"\n",
        )?;
        std::fs::create_dir_all(dir.join("starts"))?;
        std::fs::create_dir_all(dir.join("share/applications"))?;
        std::fs::write(
            dir.join("share/applications/stand-in.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Stand-in\nExec=sh \"{}\" \"{}\" {code}\n",
                app.display(),
                dir.join("starts").display()
            ),
        )?;
        let env = XdgEnv {
            data_home: Some(dir.join("share")),
            ..XdgEnv::default()
        };
        let command = command_of(&env, "stand-in.desktop").expect("an entry with an Exec line");
        start(&command, files).expect("sh starts");
        Ok(())
    }

    fn starts(dir: &TestDir) -> Vec<String> {
        let mut texts: Vec<String> = cmdr_fs::dir_read::read_dir(dir.join("starts"))
            .expect("the folder")
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|e| e != "tmp"))
            .map(|entry| std::fs::read_to_string(entry.path()).expect("a finished file"))
            .collect();
        texts.sort();
        texts
    }

    #[tokio::test]
    async fn an_app_really_starts_once_with_every_file() {
        let dir = TestDir::new("open_selection_together");
        let files = [PathBuf::from("/x/b one.mkv"), PathBuf::from("/x/a \"two\".mkv")];
        started_with(&dir, "%F", &files).expect("fixture");
        wait_until_async(Duration::from_secs(30), "the app to write what it got", || {
            !starts(&dir).is_empty()
        })
        .await;
        assert_eq!(starts(&dir), vec!["/x/b one.mkv\n/x/a \"two\".mkv\n"]);
    }

    #[tokio::test]
    async fn an_app_for_one_file_really_starts_once_per_file() {
        let dir = TestDir::new("open_selection_each");
        let files = [PathBuf::from("/x/a.mkv"), PathBuf::from("/x/b.mkv")];
        started_with(&dir, "%f", &files).expect("fixture");
        wait_until_async(Duration::from_secs(30), "both starts to write what they got", || {
            starts(&dir).len() == 2
        })
        .await;
        assert_eq!(starts(&dir), vec!["/x/a.mkv\n", "/x/b.mkv\n"]);
    }
}
