//! The last-resort trash route: asking Finder, through a spawned `osascript`, to
//! move a cloud-drive item to the Trash after `trashItemAtURL` and CarbonCore both
//! refused (cmdr-reports#164).
//!
//! Finder never calls `trashItemAtURL`: it takes a file-coordination claim, moves
//! the item into `~/.Trash`, and writes Put Back, so `fileproviderd`'s per-app
//! check never runs (verified on macOS 27.2.1 with OneDrive 26.228.1122,
//! `log stream` of fileproviderd and Finder, 2026-12-17).
//!
//! Runs only with the person's go (`FinderFallback::On`: their "Ask Finder to
//! delete" click or the "Always do this" setting), because the first ask raises
//! macOS's one-time "Cmdr wants access to control Finder" prompt, which must never
//! come as a surprise. `osascript` and not an in-process Apple Event for the reason
//! the app's `crates/cmdr-file-tools/src/get_info.rs` gives: the hardened runtime refuses an
//! in-process sender without an entitlement Cmdr doesn't carry, and never prompts.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use cmdr_fs::finder_automation::{FinderAutomation, finder_automation};

use super::super::PersonWait;

/// How long one ask may take before the route gives up on it. Long, because the
/// first ask waits on a PERSON reading macOS's automation prompt, and Finder
/// materializes an online-only item before it moves it.
const FINDER_DEADLINE: Duration = Duration::from_secs(300);
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Why Finder didn't take an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FinderRefusal {
    /// The person turned Cmdr's control of Finder off, so nothing was asked.
    AutomationDenied,
    /// `osascript` couldn't be spawned (its errno when there is one).
    LaunchRefused(Option<i32>),
    /// `osascript` ended without success (its exit code); Finder said no, or the
    /// person answered macOS's prompt with Don't Allow.
    Refused(Option<i32>),
    /// The ask outlived [`FINDER_DEADLINE`].
    TimedOut,
}

impl FinderRefusal {
    /// The refusal's code, for the error-code chain a report reads.
    pub(super) fn code(self) -> String {
        match self {
            Self::AutomationDenied => "automation denied".to_string(),
            Self::LaunchRefused(errno) => format!("osascript launch errno {errno:?}"),
            Self::Refused(exit) => format!("osascript exit {exit:?}"),
            Self::TimedOut => "timed out".to_string(),
        }
    }
}

/// Asks Finder to move `path` to the Trash, returning the in-trash location Finder
/// reports (`None` when its answer can't be read as one).
pub(super) fn move_to_trash(path: &Path, person: &dyn PersonWait) -> Result<Option<PathBuf>, FinderRefusal> {
    let automation = finder_automation();
    if automation == FinderAutomation::Denied {
        log::info!(target: "trash", "Finder automation is turned off for Cmdr, so not asking Finder");
        return Err(FinderRefusal::AutomationDenied);
    }
    // macOS's prompt is up until the person answers, so the batch's clock pauses
    // for exactly that long (`human_wait.rs`).
    let _waiting = asks_a_person(automation).then(|| PersonWaiting::open(person));

    // The path goes in as an argument via `on run argv`, ❌ never spliced into the
    // script text, so a quote in a filename can't inject AppleScript. ❗ The file
    // reference is made OUTSIDE Finder's `tell`: inside it, Finder evaluates
    // `POSIX file` itself and answers -1728. (The routing never sends a symlink here:
    // Finder would act on its target.) (verified on macOS 27.2.1 with a TextEdit-made
    // OneDrive file `trashItemAtURL` refused: it landed in `~/.Trash` and the script
    // printed that path, 2026-12-17.)
    let script = r#"on run argv
        set theItem to POSIX file (item 1 of argv)
        tell application "Finder"
            set trashed to delete theItem
        end tell
        return POSIX path of (trashed as alias)
    end run"#;

    let mut child = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| FinderRefusal::LaunchRefused(e.raw_os_error()))?;

    let started = crate::rt::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if crate::rt::since(started) >= FINDER_DEADLINE => {
                // Finder may still finish the move; the trash then reads as gone
                // at the next listing, which is what the person asked for.
                let _ = child.kill();
                let _ = child.wait();
                return Err(FinderRefusal::TimedOut);
            }
            Ok(None) => std::thread::sleep(POLL_INTERVAL),
            Err(e) => return Err(FinderRefusal::LaunchRefused(e.raw_os_error())),
        }
    };
    if !status.success() {
        return Err(FinderRefusal::Refused(status.code()));
    }
    let mut answer = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut answer);
    }
    Ok(in_trash_from_answer(&answer))
}

/// Whether this ask raises macOS's one-time "control Finder" prompt: only while
/// nobody has answered it yet.
fn asks_a_person(automation: FinderAutomation) -> bool {
    automation == FinderAutomation::NotAskedYet
}

/// An open person wait, closed on drop, so every way out of the ask closes it.
struct PersonWaiting<'a>(&'a dyn PersonWait);

impl<'a> PersonWaiting<'a> {
    fn open(person: &'a dyn PersonWait) -> Self {
        person.set_waiting(true);
        Self(person)
    }
}

impl Drop for PersonWaiting<'_> {
    fn drop(&mut self) {
        self.0.set_waiting(false);
    }
}

/// The in-trash location from `osascript`'s answer: one POSIX path and a newline.
/// A folder's path ends in `/`, which the journal's dest must not carry.
fn in_trash_from_answer(answer: &str) -> Option<PathBuf> {
    let line = answer.trim_end_matches('\n');
    if !line.starts_with('/') {
        return None;
    }
    let trimmed = line.trim_end_matches('/');
    Some(PathBuf::from(if trimmed.is_empty() { "/" } else { trimmed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the first ask, before anyone answered, waits on a person; the rest is
    /// Finder's own time and counts toward the trash's speed.
    #[test]
    fn only_an_unanswered_automation_question_waits_on_a_person() {
        assert!(asks_a_person(FinderAutomation::NotAskedYet));
        assert!(!asks_a_person(FinderAutomation::Allowed));
        assert!(!asks_a_person(FinderAutomation::Unknown));
        assert!(!asks_a_person(FinderAutomation::Denied));
    }

    #[test]
    fn a_person_wait_closes_on_every_way_out() {
        use std::cell::RefCell;
        struct Recorder(RefCell<Vec<bool>>);
        impl PersonWait for Recorder {
            fn set_waiting(&self, waiting: bool) {
                self.0.borrow_mut().push(waiting);
            }
        }
        let recorder = Recorder(RefCell::new(Vec::new()));
        {
            let _waiting = PersonWaiting::open(&recorder);
        }
        assert_eq!(*recorder.0.borrow(), vec![true, false]);
    }

    #[test]
    fn reads_the_in_trash_location_from_finders_answer() {
        assert_eq!(
            in_trash_from_answer("/Users/test_user_1/.Trash/report.txt\n"),
            Some(PathBuf::from("/Users/test_user_1/.Trash/report.txt"))
        );
        // A folder comes back with a trailing slash.
        assert_eq!(
            in_trash_from_answer("/Users/test_user_1/.Trash/photos/\n"),
            Some(PathBuf::from("/Users/test_user_1/.Trash/photos"))
        );
        assert_eq!(in_trash_from_answer(""), None);
        assert_eq!(in_trash_from_answer("missing value\n"), None);
    }
}
