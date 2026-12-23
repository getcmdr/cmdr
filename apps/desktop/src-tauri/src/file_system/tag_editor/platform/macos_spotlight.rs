//! The rename dialog's widest scope: every item Spotlight finds carrying a tag on one local
//! disk. Spotlight finds; the operation re-reads every hit before it writes, since the index
//! can lag a fresh write, and the shared name rule decides what really matches.
//!
//! The query is `kMDItemUserTags == '<name>'cd`: `c` makes it case-insensitive and `d`
//! diacritic-insensitive, a superset of Finder's rule (case and Unicode form only), so no
//! spelling is missed and the re-read drops the extra hits (verified on macOS 27.2.1:
//! `== 'work'` misses a file tagged `Work`, `== 'work'c` finds it, `mdfind`, 2026-12-20).
//!
//! `mdfind` runs bounded ([`run_bounded`]): a hung `mds` would otherwise hold the dialog's count
//! and the rename's start forever. Past [`SPOTLIGHT_DEADLINE`], or on the dialog's cancel, the
//! process is killed and the answer says which.

use std::time::Duration;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::volume::BackendKind;
use tokio_util::sync::CancellationToken;

use super::super::super::TagRenameCountRefusal;

/// Why Spotlight has no hits to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SpotlightRefusal {
    /// Not a local disk: Spotlight doesn't index it.
    NotHere,
    /// `mdfind` couldn't start or ended unsuccessfully.
    Unavailable,
    /// It outlasted its deadline and was killed.
    TimedOut,
    /// The dialog stopped it, and it was killed.
    Cancelled,
}

impl From<SpotlightRefusal> for TagRenameCountRefusal {
    fn from(refusal: SpotlightRefusal) -> Self {
        match refusal {
            SpotlightRefusal::NotHere => Self::NotSearchableHere,
            SpotlightRefusal::Unavailable => Self::SpotlightUnavailable,
            SpotlightRefusal::TimedOut => Self::SpotlightTimedOut,
            SpotlightRefusal::Cancelled => Self::Stopped,
        }
    }
}

/// How long a Spotlight search may take before it's stopped. A tag query on an indexed disk
/// answers in about a second; this leaves room for a busy index without holding the dialog.
const SPOTLIGHT_DEADLINE: Duration = Duration::from_secs(30);

/// Spotlight's hits for items carrying `name` on `volume_id`'s disk.
///
/// # Errors
///
/// [`SpotlightRefusal`]: not a local disk, `mdfind` didn't run or failed, it outlasted the
/// deadline, or `cancel` fired. The last two kill the process.
pub(crate) async fn spotlight_items(
    volume_id: &str,
    name: &str,
    cancel: &CancellationToken,
) -> Result<Vec<AppPathBuf>, SpotlightRefusal> {
    let manager = crate::file_system::volume::manager::get_volume_manager();
    let volume = manager.get(volume_id).ok_or(SpotlightRefusal::NotHere)?;
    if volume.backend_kind() != BackendKind::Local {
        return Err(SpotlightRefusal::NotHere);
    }
    let root = volume.root().to_native().map_err(|_| SpotlightRefusal::NotHere)?;
    let mut command = tokio::process::Command::new("/usr/bin/mdfind");
    command.arg("-0").arg("-onlyin").arg(&root).arg(query_for(name));
    let output = run_bounded(command, SPOTLIGHT_DEADLINE, cancel).await?;
    let volumes = manager.list_volumes_with_handles();
    let hits = output
        .split(|byte| *byte == 0)
        .filter(|hit| !hit.is_empty())
        .filter_map(|hit| std::str::from_utf8(hit).ok())
        // `mdfind` prints native paths, crossed once here.
        .filter_map(|hit| AppPathBuf::from_native(cmdr_fs::native_text::os_path(hit)).ok())
        // Another drive mounted inside this one's root belongs to that drive's volume.
        .filter(|hit| {
            volumes
                .iter()
                .filter(|(_, other)| hit.starts_with(other.root()))
                .max_by_key(|(_, other)| other.root().names().count())
                .is_some_and(|(id, _)| id.as_str() == volume_id)
        })
        .collect();
    Ok(hits)
}

/// Runs `command` to its end and answers its stdout, or stops it: past `deadline`
/// ([`SpotlightRefusal::TimedOut`]) or when `cancel` fires ([`SpotlightRefusal::Cancelled`]),
/// the process is killed (`kill_on_drop`). One that can't start or ends unsuccessfully is
/// [`SpotlightRefusal::Unavailable`].
async fn run_bounded(
    mut command: tokio::process::Command,
    deadline: Duration,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, SpotlightRefusal> {
    command
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let run = command.output();
    let output = tokio::select! {
        output = run => output,
        () = tokio::time::sleep(deadline) => {
            log::warn!(target: "tags", "Spotlight's search for a tag outlasted {deadline:?}, so it was stopped");
            return Err(SpotlightRefusal::TimedOut);
        }
        () = cancel.cancelled() => return Err(SpotlightRefusal::Cancelled),
    };
    match output {
        Ok(output) if output.status.success() => Ok(output.stdout),
        Ok(output) => {
            log::warn!(target: "tags", "Spotlight's search for a tag ended with {:?}", output.status.code());
            Err(SpotlightRefusal::Unavailable)
        }
        Err(e) => {
            log::warn!(target: "tags", "Spotlight's search for a tag didn't start: {:?}", e.kind());
            Err(SpotlightRefusal::Unavailable)
        }
    }
}

/// The Spotlight query for items carrying `name`, its quote, backslash, and wildcard escaped.
fn query_for(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\\' | '\'' | '"' | '*') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    format!("kMDItemUserTags == '{escaped}'cd")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_escaped_inside_its_quotes() {
        assert_eq!(query_for("Work"), "kMDItemUserTags == 'Work'cd");
        assert_eq!(query_for("it's *big*"), "kMDItemUserTags == 'it\\'s \\*big\\*'cd");
        assert_eq!(query_for("a\\b\"c"), "kMDItemUserTags == 'a\\\\b\\\"c'cd");
    }

    /// A `sleep` standing in for a hung `mds`, its pid written where the test can find it.
    fn hanging(pid_file: &std::path::Path) -> tokio::process::Command {
        let mut command = tokio::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(format!("echo $$ > '{}'; exec /bin/sleep 60", pid_file.display()));
        command
    }

    /// Whether `pid` still runs: a killed child tokio hasn't reaped yet is a zombie (`Z`), not running.
    fn is_running(pid: i32) -> bool {
        let state = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps runs");
        let state = String::from_utf8_lossy(&state.stdout);
        let state = state.trim();
        !state.is_empty() && !state.starts_with('Z')
    }

    async fn pid_from(pid_file: &std::path::Path) -> i32 {
        crate::test_support::wait_until_async(Duration::from_secs(5), "the child to write its pid", || {
            std::fs::read_to_string(pid_file).is_ok_and(|text| text.trim().parse::<i32>().is_ok())
        })
        .await;
        std::fs::read_to_string(pid_file)
            .expect("pid file")
            .trim()
            .parse()
            .expect("a pid")
    }

    #[tokio::test]
    async fn a_search_past_its_deadline_is_stopped_and_killed() {
        let dir = crate::test_support::TestDir::new("spotlight_deadline");
        let pid_file = dir.join("pid");
        let answer = run_bounded(
            hanging(&pid_file),
            Duration::from_millis(300),
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(answer, Err(SpotlightRefusal::TimedOut));
        let pid = pid_from(&pid_file).await;
        crate::test_support::wait_until_async(Duration::from_secs(5), "the hung search to be killed", || {
            !is_running(pid)
        })
        .await;
    }

    #[tokio::test]
    async fn a_cancelled_search_is_stopped_and_killed() {
        let dir = crate::test_support::TestDir::new("spotlight_cancel");
        let pid_file = dir.join("pid");
        let cancel = CancellationToken::new();
        let stopper = cancel.clone();
        let file = pid_file.clone();
        tokio::spawn(async move {
            pid_from(&file).await;
            stopper.cancel();
        });
        let answer = run_bounded(hanging(&pid_file), Duration::from_secs(30), &cancel).await;
        assert_eq!(answer, Err(SpotlightRefusal::Cancelled));
        let pid = pid_from(&pid_file).await;
        crate::test_support::wait_until_async(Duration::from_secs(5), "the cancelled search to be killed", || {
            !is_running(pid)
        })
        .await;
    }

    #[tokio::test]
    async fn a_search_that_fails_is_unavailable_and_one_that_answers_gives_its_output() {
        let mut failing = tokio::process::Command::new("/bin/sh");
        failing.arg("-c").arg("exit 3");
        let cancel = CancellationToken::new();
        assert_eq!(
            run_bounded(failing, Duration::from_secs(5), &cancel).await,
            Err(SpotlightRefusal::Unavailable)
        );
        let mut answering = tokio::process::Command::new("/usr/bin/printf");
        answering.arg("a\\0b");
        assert_eq!(
            run_bounded(answering, Duration::from_secs(5), &cancel).await,
            Ok(b"a\0b".to_vec())
        );
    }
}
