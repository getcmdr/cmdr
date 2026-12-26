//! Linux: the freedesktop default app (`platform/xdg_mime`), started from its own desktop entry,
//! since `xdg-open` takes one file at a time.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::super::plan::{AtPath, DefaultApp, Desktop};
use super::super::programs;
#[cfg(not(feature = "playwright-e2e"))]
use crate::file_system::default_app::{OPEN_TIMEOUT, OpenPathError, launch_alone};
use crate::file_system::from_app::SentPaths;
use crate::file_system::open_rules::RuleOpen;
#[cfg(not(feature = "playwright-e2e"))]
use cmdr_os_shell::platform::xdg_mime::AppCommand;
use cmdr_os_shell::platform::xdg_mime::{XdgEnv, default_command, holds_a_program, looks_like_text, mime_type_of};

struct Freedesktop {
    env: XdgEnv,
    /// Per MIME type, ❌ never per extension: `a.tar.gz` and `a.gz` end alike and are two types, and
    /// for a name no type claims, the content decides.
    by_type: RefCell<HashMap<String, DefaultApp>>,
}

pub(super) fn with_desktop<T: Send + 'static>(
    _sent: SentPaths,
    ask: impl FnOnce(&dyn Desktop) -> T + Send + 'static,
) -> Option<T> {
    Some(ask(&Freedesktop {
        env: XdgEnv::of_this_process(),
        by_type: RefCell::default(),
    }))
}

impl Desktop for Freedesktop {
    fn at(&self, _path_text: &str, path: &Path) -> AtPath {
        super::stat(path)
    }

    fn rule(&self, path_text: &str) -> RuleOpen {
        super::rule(path_text)
    }

    fn default_app(&self, path: &Path) -> DefaultApp {
        // `xdg-open` knows more than the globs do (a type told by content, an app that runs in a
        // terminal), and refuses by itself when nothing opens the file.
        const ASK_XDG_OPEN: DefaultApp = DefaultApp::OneByOne { program: None };

        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let Some(mime_type) = mime_type_of(&self.env, &name, || looks_like_text(path)) else {
            return ASK_XDG_OPEN;
        };
        self.by_type
            .borrow_mut()
            .entry(mime_type)
            .or_insert_with_key(|mime_type| {
                default_command(&self.env, mime_type).map_or(ASK_XDG_OPEN, |command| DefaultApp::App(command.id))
            })
            .clone()
    }

    /// A file `xdg-open` gets is told by its content there, so a program with no telling name (an
    /// AppImage called `Editor-2.1`) would start: its first bytes are looked at here too.
    fn runs(&self, extension: Option<&str>, path: &Path, app: Option<&str>) -> bool {
        programs::runs_on_linux(extension) || (app.is_none() && holds_a_program(path))
    }

    fn link_target(&self, path: &Path) -> Option<PathBuf> {
        super::symlink_target(path)
    }
}

/// Starts the entry `app` names on `files`. One file goes the way Enter alone sends it, so the
/// desktop's own opener has the last word.
#[cfg(not(feature = "playwright-e2e"))]
pub(super) async fn launch_together(app: String, files: Vec<String>, sent: SentPaths) -> Result<(), OpenPathError> {
    if let [file] = files.as_slice() {
        return launch_alone(file.clone(), sent).await;
    }
    // Small local reads, off the async workers; a home folder on a mount that stopped answering is
    // what the deadline is for.
    let command = cmdr_fs::deadline::blocking_with_timeout(OPEN_TIMEOUT, None, move || {
        cmdr_os_shell::platform::xdg_mime::command_of(&XdgEnv::of_this_process(), &app)
    })
    .await
    .ok_or(OpenPathError::NotOpened { exit_code: None })?;
    let paths: Vec<PathBuf> = files.iter().filter_map(|file| (sent.native)(file)).collect();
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

#[cfg(test)]
mod plan_tests {
    use super::*;
    use crate::file_system::open_selection::StayedClosed;
    use crate::file_system::open_selection::plan::{Launch, Plan, plan};
    use crate::test_support::TestDir;

    /// [`plan`], reading path texts as the frontend's are read.
    fn plan_of(files: &[String], desktop: &dyn Desktop) -> Plan {
        plan(
            files,
            desktop,
            crate::file_system::from_app::from_app().sent_paths.native,
        )
    }

    /// Plans `files` (name and content) over a real folder and a small freedesktop setup: an editor
    /// for text, a player for videos, and an app each for `.gz` and `.tar.gz`.
    fn plan_over(dir: &TestDir, files: &[(&str, &[u8])]) -> Plan {
        let write = |relative: &str, bytes: &[u8]| {
            let path = dir.join(relative);
            std::fs::create_dir_all(path.parent().expect("a folder")).expect("fixture folder");
            std::fs::write(path, bytes).expect("fixture file");
        };
        write(
            "share/mime/globs2",
            b"50:text/plain:*.txt\n50:video/x-matroska:*.mkv\n50:application/gzip:*.gz\n50:application/x-compressed-tar:*.tar.gz\n",
        );
        for (app, mime_type) in [
            ("editor", "text/plain"),
            ("player", "video/x-matroska"),
            ("gunzip", "application/gzip"),
            ("untar", "application/x-compressed-tar"),
        ] {
            let entry = format!("[Desktop Entry]\nType=Application\nName={app}\nExec=sh %F\nMimeType={mime_type};\n");
            write(&format!("share/applications/{app}.desktop"), entry.as_bytes());
        }
        for (name, bytes) in files {
            write(&format!("files/{name}"), bytes);
        }
        let env = XdgEnv {
            data_home: Some(dir.join("share")),
            path: vec!["/bin".into(), "/usr/bin".into()],
            ..XdgEnv::default()
        };
        let paths: Vec<String> = files.iter().map(|(name, _)| text(dir, name)).collect();
        plan_paths(env, &paths)
    }

    fn plan_paths(env: XdgEnv, paths: &[String]) -> Plan {
        plan_of(
            paths,
            &Freedesktop {
                env,
                by_type: RefCell::default(),
            },
        )
    }

    fn text(dir: &TestDir, name: &str) -> String {
        dir.join("files").join(name).to_string_lossy().into_owned()
    }

    fn apps(plan: &Plan) -> Vec<(&str, &[usize])> {
        plan.launches
            .iter()
            .map(|group| {
                let app = match &group.launch {
                    Launch::Together { app } => app.as_str(),
                    Launch::Alone => "alone",
                };
                (app, group.files.as_slice())
            })
            .collect()
    }

    #[test]
    fn two_types_with_one_last_extension_go_to_their_own_apps() {
        let dir = TestDir::new("open_selection_types");
        let plan = plan_over(&dir, &[("a.gz", b"x"), ("b.tar.gz", b"x"), ("c.gz", b"x")]);
        assert_eq!(
            apps(&plan),
            vec![("gunzip.desktop", &[0, 2][..]), ("untar.desktop", &[1])]
        );
    }

    /// `notes.v2` reads as text and `scan.v2` doesn't, so one's answer says nothing about the other.
    #[test]
    fn a_name_no_type_claims_is_told_by_its_own_content() {
        let dir = TestDir::new("open_selection_content");
        let plan = plan_over(&dir, &[("notes.v2", b"hello"), ("scan.v2", b"\0\x01")]);
        assert_eq!(apps(&plan), vec![("editor.desktop", &[0][..]), ("alone", &[1])]);
    }

    /// `xdg-open` tells an AppImage by its content, and may start it.
    #[test]
    fn a_program_with_no_telling_name_stays_closed() {
        let dir = TestDir::new("open_selection_elf");
        let plan = plan_over(
            &dir,
            &[
                ("Editor-2.1", b"\x7fELF\x02\x01\x01"),
                ("setup", b"MZ\x90\0"),
                ("a.mkv", b"x"),
            ],
        );
        let runs = Some(StayedClosed::RunsWhenOpened);
        assert_eq!(plan.closed, vec![runs.clone(), runs, None]);
    }

    #[test]
    fn a_link_to_a_program_stays_closed() {
        let dir = TestDir::new("open_selection_links");
        plan_over(&dir, &[("app.AppImage", b"x"), ("real.mkv", b"x")]);
        for (link, target) in [("holiday.mkv", "app.AppImage"), ("best.mkv", "real.mkv")] {
            std::os::unix::fs::symlink(dir.join("files").join(target), dir.join("files").join(link)).expect("link");
        }
        let env = XdgEnv {
            data_home: Some(dir.join("share")),
            path: vec!["/bin".into(), "/usr/bin".into()],
            ..XdgEnv::default()
        };
        let plan = plan_paths(env, &[text(&dir, "holiday.mkv"), text(&dir, "best.mkv")]);
        assert_eq!(plan.closed, vec![Some(StayedClosed::RunsWhenOpened), None]);
    }
}

#[cfg(all(test, not(feature = "playwright-e2e")))]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, wait_until_async};
    use cmdr_os_shell::platform::xdg_mime::command_of;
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
