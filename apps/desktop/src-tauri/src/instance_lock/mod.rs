//! Single-instance guard: exactly one Cmdr process per data dir, cache dir, and log dir.
//!
//! Two processes sharing one data dir means two index writers on one SQLite file. They seed their
//! entry-ID counter independently, hand out the same IDs, and the loser drowns in
//! `UNIQUE constraint failed: entries.id` plus a `SQLITE_BUSY` storm. That's silent index
//! corruption, so it has to be structurally impossible rather than merely unlikely. The cache dir
//! holds the drive index and the log dir the rotating `cmdr.log`, and each can be redirected on its
//! own (`CMDR_CACHE_DIR`, `CMDR_LOG_DIR`), so each gets its own lock: two processes that resolved
//! different data dirs but one cache or log dir corrupted the index and split each other's logs
//! (#812). A lock held on ANY of the three refuses the launch.
//!
//! The mechanism is an advisory whole-file lock (`std::fs::File::try_lock`, `flock` on unix and
//! `LockFileEx` on Windows) on `.instance.lock` in each dir. The kernel owns the lock, so it's
//! released when the process dies for ANY reason, `SIGKILL` and a panic included. There is no such
//! thing as a stale lock to clean up, which is exactly why this isn't a PID file.
//!
//! The pid we write beside it (`.instance.pid`) is diagnostics only: it names the holder in the
//! refusal line. Nothing branches on it, and unreadable or garbage content is treated as "unknown
//! holder". It lives in a file of its own because `LockFileEx` is mandatory on Windows: another
//! handle can't even read a locked file, so a pid inside the lock file named no holder there. A
//! file of its own can outlive its holder (a crash), so it carries the process's start time too,
//! and a refusal names the pid only while that process still runs with that start time; the
//! holder removes it on release.
//!
//! The claim runs BEFORE the logger is installed (`lib.rs`), so a refused instance never opens the
//! shared log files: it used to append to `cmdr.log`, and near 50 MB it could rotate the running
//! app's live file (#812). So nothing here logs during the claim. A refusal goes to stderr and the
//! alert; every other outcome comes back as a [`Claim`] that `lib.rs` logs once the logger is up.

mod platform;

use cmdr_fs::log_private::LogPrivate;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Runtime};

/// Lock filename inside each claimed dir.
const LOCK_FILE_NAME: &str = ".instance.lock";

/// The holder's pid, beside the lock (module docs).
const PID_FILE_NAME: &str = ".instance.pid";

/// How long we keep retrying before declaring a dir taken. One budget for all three dirs, not
/// one each: the overlap it waits out is the same old process holding all of them.
///
/// A bounded retry, not a single attempt: two legitimate flows briefly overlap two processes
/// against one data dir, and both must survive.
///
/// - `scripts/i18n-capture.ts` relaunches the app repeatedly without waiting for the previous exit.
/// - A Tauri restart (`open -n`, the dev and non-macOS fallback of `quit::relaunch`) starts the
///   new process before the old one is gone.
///
/// A user quitting and immediately relaunching lands in the same window. The macOS bundle's
/// Restart (`quit::relaunch`) doesn't overlap: its waiter opens the app only once our pid is
/// gone, unless the old process hangs past the waiter's bound.
const ACQUIRE_WINDOW: Duration = Duration::from_secs(5);

/// Poll interval inside [`ACQUIRE_WINDOW`].
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// The acquired lock files, parked for the process lifetime.
///
/// Dropping a `File` closes the descriptor, and closing it releases the kernel lock. So the
/// handles must outlive everything that touches the dirs, which in practice means "forever":
/// a second Cmdr could otherwise walk in mid-session and start writing the same index.
static HELD_LOCKS: OnceLock<Vec<HeldLock>> = OnceLock::new();

/// One held lock: the locked file, plus the pid stamp beside it, which goes before the lock does.
#[derive(Debug)]
struct HeldLock {
    _file: File,
    pid_file: PathBuf,
}

impl Drop for HeldLock {
    fn drop(&mut self) {
        // Runs before `_file` closes, so no claimant ever reads our stamp over an unheld lock.
        // Best-effort: a stamp left behind (a crash, or this failing) is caught on read, by the
        // start-time check in `read_holder_pid`.
        let _ = std::fs::remove_file(&self.pid_file);
    }
}

/// Catalog key for the alert title shown when another instance owns the data dir.
///
/// Resolved through [`crate::intl::menu_t`] rather than the webview's `t()`,
/// because this alert is the strongest reason the catalog lookup lives in Rust
/// at all: it fires BEFORE a webview exists, so a frontend-supplied string could
/// never reach it.
const ALERT_TITLE_KEY: &str = "main.instanceLock.alertTitle";

/// Catalog key for the alert body. See [`ALERT_TITLE_KEY`].
const ALERT_BODY_KEY: &str = "main.instanceLock.alertBody";

/// How long the refusal alert waits for a click before giving up and letting the process exit.
///
/// Long enough that someone who launched Cmdr and glanced away still gets to read it; short enough
/// that a dialog nobody comes back to doesn't sit on screen (with a refused process behind it) for
/// the rest of the session. There's no decision to make in it, only an "OK" to acknowledge.
const ALERT_TIMEOUT: Duration = Duration::from_secs(60);

/// Extra slack the watchdog gives the alert to return on its own before ending the process anyway.
const ALERT_WATCHDOG_GRACE: Duration = Duration::from_secs(10);

/// Which of the app's dirs a lock guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirKind {
    Data,
    Cache,
    Logs,
}

impl DirKind {
    fn label(self) -> &'static str {
        match self {
            DirKind::Data => "data dir",
            DirKind::Cache => "cache dir",
            DirKind::Logs => "log dir",
        }
    }
}

/// One dir to claim, or why it couldn't be resolved.
#[derive(Debug)]
pub struct Target {
    kind: DirKind,
    dir: Result<PathBuf, String>,
}

/// Path of the lock file for a given dir.
fn lock_path(dir: &Path) -> PathBuf {
    dir.join(LOCK_FILE_NAME)
}

/// Path of the holder's pid file for a given dir.
fn pid_path(dir: &Path) -> PathBuf {
    dir.join(PID_FILE_NAME)
}

/// Why we couldn't take a lock.
#[derive(Debug)]
enum AcquireError {
    /// Another process holds it. `holder_pid` is best-effort diagnostics.
    Busy { holder_pid: Option<u32> },
    /// We couldn't create, open, or lock the file at all (permissions, read-only mount, ...).
    Io(std::io::Error),
}

/// Pure core: read `(pid, start)` out of a pid stamp, `start` being the process's start time in
/// whole seconds since the epoch, as `sysinfo` reports it.
///
/// Anything else is "unknown holder", an older build's bare pid included (it can't be checked).
/// The file is diagnostics, so a truncated or half-written value must never turn into a wrong
/// claim in the log.
fn parse_holder_stamp(contents: &str) -> Option<(u32, u64)> {
    let mut parts = contents.trim().split(' ');
    let pid = parts.next()?.parse::<u32>().ok().filter(|&pid| pid > 0)?;
    let start = parts.next()?.parse::<u64>().ok()?;
    parts.next().is_none().then_some((pid, start))
}

/// When process `pid` started, in whole seconds since the epoch, or `None` when no such process
/// runs (or the OS won't say).
fn process_start_secs(pid: u32) -> Option<u64> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let pid = Pid::from_u32(pid);
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing());
    sys.process(pid).map(sysinfo::Process::start_time)
}

/// Pure core: how we name the holder in the refusal line.
fn holder_description(holder_pid: Option<u32>) -> String {
    match holder_pid {
        Some(pid) => format!("process {pid}"),
        None => "an unknown process".to_string(),
    }
}

/// Best-effort, diagnostics-only: stamp our pid beside the lock we hold in `dir`. A failure only
/// leaves a refused second instance naming "an unknown process". Nothing to log it to yet (module
/// docs).
fn write_pid(dir: &Path) {
    let pid = std::process::id();
    let stamp = process_start_secs(pid).map(|start| format!("{pid} {start}"));
    // Best-effort: the pid is diagnostics only, and the logger isn't up yet to report a failure.
    // With no start time to vouch for it, the stamp is emptied rather than left to an older holder.
    let _ = std::fs::write(pid_path(dir), stamp.unwrap_or_default());
}

/// One line to stderr, for the stretch of startup before the logger exists. Best-effort: a closed
/// stderr has nobody to tell.
fn to_stderr(line: impl fmt::Display) {
    // Best-effort: stderr is the last resort; there's nowhere to report its failure.
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// Best-effort: who holds the lock right now, per the stamp beside it. ❗ Only a stamp whose
/// process is still running with the start time it recorded names anyone: a stamp that outlived
/// its process (a crash, a failed write, an older build's bare pid) would otherwise name a
/// stranger who reused the pid.
fn read_holder_pid(dir: &Path) -> Option<u32> {
    let contents = std::fs::read_to_string(pid_path(dir)).ok()?;
    let (pid, start) = parse_holder_stamp(&contents)?;
    (process_start_secs(pid)? == start).then_some(pid)
}

/// Takes the lock in `dir` (creating the dir if needed), retrying until `deadline`.
fn acquire_until(dir: &Path, deadline: Instant) -> Result<HeldLock, AcquireError> {
    std::fs::create_dir_all(dir).map_err(AcquireError::Io)?;
    let path = lock_path(dir);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(AcquireError::Io)?;

    loop {
        match file.try_lock() {
            Ok(()) => {
                write_pid(dir);
                return Ok(HeldLock {
                    _file: file,
                    pid_file: pid_path(dir),
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= deadline {
                    return Err(AcquireError::Busy {
                        holder_pid: read_holder_pid(dir),
                    });
                }
                std::thread::sleep(RETRY_INTERVAL);
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(AcquireError::Io(e)),
        }
    }
}

/// One dir's outcome, for the log.
#[derive(Debug)]
enum Outcome {
    Held,
    /// We couldn't open or lock the file at all, so this dir runs unlocked.
    Unlocked(std::io::Error),
    /// We couldn't resolve the dir, so there was nothing to lock.
    Unresolved(String),
    /// Same dir as an earlier target (say `CMDR_LOG_DIR` pointing at the data dir): its lock
    /// already covers it, and a second `flock` from this process would refuse ourselves.
    SameAsEarlier,
}

/// What claiming the dirs found, held until the logger is up. `lib.rs` calls [`Claim::log`]
/// right after `logging::startup::init`.
#[must_use = "log the claim once the logger is up"]
#[derive(Debug)]
pub struct Claim {
    outcomes: Vec<(DirKind, Option<PathBuf>, Outcome)>,
    /// A lock set was already parked (a second call keeps the first).
    twice: bool,
}

impl Claim {
    /// Records the claim in the log. Call once, after the logger is installed.
    pub fn log(self) {
        if self.twice {
            log::warn!(target: "instance_lock", "Instance locks claimed twice; keeping the first set.");
        }
        for (kind, dir, outcome) in self.outcomes {
            let label = kind.label();
            let dir = dir.unwrap_or_default();
            match outcome {
                Outcome::Held => log::debug!(
                    target: "instance_lock",
                    // allowed-log-private: `label` is a fixed dir-kind name, not a user value
                    "Instance lock held for the {label} {}",
                    LogPrivate::dir_path(&dir)
                ),
                Outcome::SameAsEarlier => log::debug!(
                    target: "instance_lock",
                    // allowed-log-private: `label` is a fixed dir-kind name, not a user value
                    "The {label} {} is already locked as another of the app's dirs",
                    LogPrivate::dir_path(&dir)
                ),
                Outcome::Unlocked(error) => log::warn!(
                    target: "instance_lock",
                    // allowed-log-private: `label` is a fixed dir-kind name, not a user value
                    "Couldn't take the instance lock in the {label} {}: {error}. Continuing without it; don't run a second Cmdr on this dir.",
                    LogPrivate::dir_path(&dir)
                ),
                Outcome::Unresolved(error) => log::warn!(
                    target: "instance_lock",
                    // allowed-log-private: `label` is a fixed dir-kind name, not a user value
                    "Couldn't resolve the {label} for the instance lock: {error}. Continuing without it."
                ),
            }
        }
    }
}

/// A refused claim: which dir another process holds, and who.
#[derive(Debug)]
struct Refusal {
    kind: DirKind,
    dir: PathBuf,
    holder_pid: Option<u32>,
}

/// Pure core: the operator-facing line for a refused claim. It goes to stderr, never the log
/// (see the module docs), so the dir is plain text: nothing here reaches an error report.
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Another Cmdr instance ({}) already owns the {} {}. Two processes on one {} corrupt the index or the logs, so this one is stopping.",
            holder_description(self.holder_pid),
            self.kind.label(),
            self.dir.display(),
            self.kind.label()
        )
    }
}

/// Takes every target's lock within one `window`, in order. The first busy one refuses the
/// claim, and the locks taken so far drop with the returned error. An I/O problem on one dir
/// runs that dir unlocked and keeps going.
fn claim_within(targets: Vec<Target>, window: Duration) -> Result<(Vec<HeldLock>, Claim), Refusal> {
    let deadline = Instant::now() + window;
    let mut files = Vec::new();
    let mut locked: Vec<PathBuf> = Vec::new();
    let mut outcomes = Vec::new();
    for Target { kind, dir } in targets {
        let dir = match dir {
            Ok(dir) => dir,
            Err(error) => {
                outcomes.push((kind, None, Outcome::Unresolved(error)));
                continue;
            }
        };
        // Compare real paths, so a symlinked or `..`-spelled duplicate is caught too. A dir that
        // doesn't exist yet can't be a duplicate of one we've locked (those exist).
        let real = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if locked.contains(&real) {
            outcomes.push((kind, Some(dir), Outcome::SameAsEarlier));
            continue;
        }
        match acquire_until(&dir, deadline) {
            Ok(file) => {
                files.push(file);
                locked.push(std::fs::canonicalize(&dir).unwrap_or(real));
                outcomes.push((kind, Some(dir), Outcome::Held));
            }
            Err(AcquireError::Busy { holder_pid }) => return Err(Refusal { kind, dir, holder_pid }),
            Err(AcquireError::Io(error)) => outcomes.push((kind, Some(dir), Outcome::Unlocked(error))),
        }
    }
    Ok((files, Claim { outcomes, twice: false }))
}

/// The three dirs this process writes: data (`config::resolved_app_data_dir`), cache
/// (`config::app_cache_dir`), and logs (`config::app_log_dir`), each honoring its env override.
fn app_targets<R: Runtime>(app: &AppHandle<R>) -> Vec<Target> {
    vec![
        Target {
            kind: DirKind::Data,
            dir: crate::config::resolved_app_data_dir(app),
        },
        Target {
            kind: DirKind::Cache,
            dir: crate::config::app_cache_dir().ok_or_else(|| "the OS has no cache dir".to_string()),
        },
        Target {
            kind: DirKind::Logs,
            dir: Ok(crate::config::app_log_dir()),
        },
    ]
}

/// Claims the app's data, cache, and log dirs for this process, or tells the user and exits.
///
/// Call this once at startup, BEFORE the logger and before anything opens a database: a refused
/// instance must touch neither the shared log files nor a single index file. It logs nothing
/// itself; log the returned [`Claim`] once the logger is up.
///
/// Tauri has already created the config-declared main window by the time `setup` runs, so this is
/// not "before a window exists". It is before one is ever shown: that window is `"visible": false`
/// and only gets shown later in startup, which the refusal path never reaches.
///
/// An I/O problem (unwritable dir, exotic filesystem with no `flock`) is NOT treated as refusal:
/// that would turn an unrelated filesystem fault into "Cmdr won't start". That dir runs unlocked,
/// logged loudly, which is exactly the behavior we had before this guard existed.
pub fn claim_app_dirs_or_exit<R: Runtime>(app: &AppHandle<R>) -> Claim {
    let targets = app_targets(app);
    let data_dir = targets
        .iter()
        .find(|target| target.kind == DirKind::Data)
        .and_then(|target| target.dir.as_ref().ok().cloned());
    match claim_within(targets, ACQUIRE_WINDOW) {
        Ok((files, mut claim)) => {
            claim.twice = HELD_LOCKS.set(files).is_err();
            claim
        }
        Err(refusal) => {
            // The running Cmdr may have been starting its launch pipe on the first try
            // (`lib.rs`); it's up by now, so hand this launch over rather than refuse it.
            if crate::shell_open::hand_off(app) {
                std::process::exit(0);
            }
            write_refusal(&mut std::io::stderr(), &refusal);
            // Under E2E nobody is there to click OK, and a modal that waits forever turns a clear
            // "dir already taken" into an opaque harness timeout. The stderr line above is what a
            // test run needs; exit straight away.
            if !crate::test_mode::is_e2e_mode() {
                if let Some(language) = data_dir.as_deref().and_then(read_saved_language) {
                    // The "did it move" answer is for rebuilding a menu bar, which never exists in this process.
                    let _ = crate::intl::set_language_preference(Some(language));
                }
                show_already_running_alert();
            }
            std::process::exit(1);
        }
    }
}

/// The largest `settings.json` the refusal alert reads for the language. Real ones are a few kB.
const SETTINGS_READ_CAP: u64 = 1024 * 1024;

/// How long the refusal waits for that read before speaking the OS language instead.
const SETTINGS_READ_TIMEOUT: Duration = Duration::from_millis(500);

/// The language the user pinned in Cmdr, read READ-ONLY from the data dir's `settings.json`, so
/// the refusal alert speaks it. `menu_t` otherwise only knows the OS language: the frontend pushes
/// the pin after startup, which a refused copy never reaches. Bounded on both size and time (on a
/// worker thread, so a stalled data dir can't hold the alert), and `None` for anything off:
/// missing, unreadable, or slow file, or no usable pin (see [`saved_language`]).
fn read_saved_language(data_dir: &Path) -> Option<String> {
    use std::io::Read as _;
    let path = data_dir.join("settings.json");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut contents = String::new();
        let read = File::open(&path).and_then(|file| file.take(SETTINGS_READ_CAP).read_to_string(&mut contents));
        // Best-effort: a receiver that timed out has stopped listening, which is fine.
        let _ = tx.send(read.ok().map(|_| contents));
    });
    rx.recv_timeout(SETTINGS_READ_TIMEOUT)
        .ok()
        .flatten()
        .and_then(|contents| saved_language(&contents))
}

/// Pure core of [`read_saved_language`]: the pinned `appearance.language` in a `settings.json`
/// (flat dot-notation keys, `settings::loader`), when it's a catalog this build ships. `'system'`,
/// an unknown tag, a non-string, or unparseable JSON means "speak the OS language", today's
/// behavior.
fn saved_language(settings_json: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(settings_json).ok()?;
    let language = json.get("appearance.language")?.as_str()?;
    (language != "system" && crate::intl::is_shipped_locale(language)).then(|| language.to_string())
}

/// The refusal, for a dev's terminal or a test harness's captured stderr. Not the log: a refused
/// instance never installs one (module docs).
fn write_refusal(out: &mut impl Write, refusal: &Refusal) {
    // Best-effort: stderr is the last resort; there's nowhere to report its failure.
    let _ = writeln!(out, "{refusal}");
}

/// Native "already running" alert, shown without ever pumping our own run loop, then back to the
/// caller, which exits.
///
/// A signed `.app` or a GUI-subsystem `.exe` has no visible stderr, so the dialog is the only thing
/// the user actually sees. Each OS draws it its own way (`platform::show_alert`).
///
/// ❌ Don't swap in `tauri-plugin-dialog` here, on any OS: its `blocking_show` must not run on the
/// main thread (it hands the dialog to `run_on_main_thread` and waits), which is exactly where
/// `setup` lives, so it would deadlock. Pumping the main thread's own loop is out too: a refused
/// process kept booting behind the unanswered alert (macOS `runModal`, `platform/macos.rs`).
fn show_already_running_alert() {
    spawn_exit_watchdog(ALERT_TIMEOUT + ALERT_WATCHDOG_GRACE);
    // The catalog lookup is safe here: it reads a compiled-in table plus the OS
    // preference, with no Tauri app, no webview, and no settings store needed.
    let title = crate::intl::menu_t(ALERT_TITLE_KEY);
    let body = crate::intl::menu_t(ALERT_BODY_KEY);
    platform::show_alert(&title, &body, ALERT_TIMEOUT);
}

/// Ends the process after `after`, whatever the alert is doing.
///
/// An alert can outlive its own timeout (macOS's depends on a separate system agent that could
/// wedge; Windows' message box has none). A process that has been refused the data dir must never
/// be able to linger, so this thread ends it unconditionally.
fn spawn_exit_watchdog(after: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(after);
        to_stderr("The already-running alert never returned; exiting anyway.");
        std::process::exit(1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Duration = Duration::from_millis(0);
    const BRIEFLY: Duration = Duration::from_millis(120);

    fn targets(data: &Path, cache: &Path, logs: &Path) -> Vec<Target> {
        vec![
            Target {
                kind: DirKind::Data,
                dir: Ok(data.to_path_buf()),
            },
            Target {
                kind: DirKind::Cache,
                dir: Ok(cache.to_path_buf()),
            },
            Target {
                kind: DirKind::Logs,
                dir: Ok(logs.to_path_buf()),
            },
        ]
    }

    /// Two `File` handles opened independently in the SAME process DO conflict under POSIX
    /// `flock`: the lock belongs to the open file description, not the process. That's what makes
    /// the contention path testable in-process, without spawning a second binary.
    #[test]
    fn second_acquisition_is_refused_while_the_first_lives() {
        let dir = tempfile::tempdir().expect("create temp dir");

        let first = acquire_until(dir.path(), Instant::now()).expect("first acquire");

        let second = acquire_until(dir.path(), Instant::now() + BRIEFLY);
        assert!(
            matches!(second, Err(AcquireError::Busy { .. })),
            "a second acquisition must be refused while the first handle is alive, got {second:?}"
        );

        drop(first);
    }

    #[test]
    fn acquisition_succeeds_again_after_the_first_guard_drops() {
        let dir = tempfile::tempdir().expect("create temp dir");

        let first = acquire_until(dir.path(), Instant::now()).expect("first acquire");
        drop(first);

        // The kernel released the lock on close, so this must go through immediately.
        acquire_until(dir.path(), Instant::now()).expect("re-acquire after drop");
    }

    #[test]
    fn acquiring_stamps_our_pid_and_names_the_holder() {
        let dir = tempfile::tempdir().expect("create temp dir");

        let held = acquire_until(dir.path(), Instant::now()).expect("acquire");
        assert_eq!(read_holder_pid(dir.path()), Some(std::process::id()));

        drop(held);
    }

    /// #812: two apps with different data dirs shared one cache and one log dir. A lock held on
    /// ANY of the three dirs refuses a second claim, and names the dir it found taken.
    #[test]
    fn a_lock_held_on_any_one_of_the_three_dirs_refuses_a_second_claim() {
        for taken in [DirKind::Data, DirKind::Cache, DirKind::Logs] {
            let root = tempfile::tempdir().expect("create temp dir");
            let (data, cache, logs) = (
                root.path().join("data"),
                root.path().join("cache"),
                root.path().join("logs"),
            );
            let held_dir = match taken {
                DirKind::Data => &data,
                DirKind::Cache => &cache,
                DirKind::Logs => &logs,
            };
            let _other_app = acquire_until(held_dir, Instant::now()).expect("the other app's lock");

            let refused = claim_within(targets(&data, &cache, &logs), BRIEFLY);

            match refused {
                Err(refusal) => {
                    assert_eq!(refusal.kind, taken);
                    assert_eq!(&refusal.dir, held_dir);
                    assert_eq!(refusal.holder_pid, Some(std::process::id()));
                }
                Ok(_) => panic!("a claim went through while the {} was taken", taken.label()),
            }
        }
    }

    #[test]
    fn a_free_set_is_claimed_whole_and_then_refuses_a_second_claim() {
        let root = tempfile::tempdir().expect("create temp dir");
        let (data, cache, logs) = (
            root.path().join("data"),
            root.path().join("cache"),
            root.path().join("logs"),
        );

        let (files, claim) = claim_within(targets(&data, &cache, &logs), NOW).expect("first claim");
        assert_eq!(files.len(), 3);
        assert!(claim.outcomes.iter().all(|(_, _, o)| matches!(o, Outcome::Held)));
        assert!(
            logs.join(LOCK_FILE_NAME).exists(),
            "a missing dir is created to hold its lock"
        );

        assert!(claim_within(targets(&data, &cache, &logs), BRIEFLY).is_err());
    }

    /// `CMDR_LOG_DIR` pointed at the data dir: one lock covers both. A second `flock` from this
    /// same process would conflict with the first and refuse ourselves.
    #[test]
    fn the_same_dir_named_twice_is_locked_once_and_never_refuses_itself() {
        let root = tempfile::tempdir().expect("create temp dir");
        let data = root.path().join("data");
        let spelled_differently = root.path().join("data/../data");

        let (files, claim) = claim_within(targets(&data, &root.path().join("cache"), &spelled_differently), NOW)
            .expect("one dir named twice still claims");

        assert_eq!(files.len(), 2);
        assert!(matches!(claim.outcomes[2].2, Outcome::SameAsEarlier));
    }

    #[test]
    fn an_unresolved_dir_runs_unlocked_and_the_rest_are_still_claimed() {
        let root = tempfile::tempdir().expect("create temp dir");
        let mut targets = targets(
            &root.path().join("data"),
            &root.path().join("cache"),
            &root.path().join("logs"),
        );
        targets[1].dir = Err("no cache dir".to_string());

        let (files, claim) = claim_within(targets, NOW).expect("claim");

        assert_eq!(files.len(), 2);
        assert!(matches!(claim.outcomes[1].2, Outcome::Unresolved(_)));
    }

    /// The refusal alert speaks the language the user pinned in Cmdr, else the OS's.
    #[test]
    fn the_alert_language_is_a_shipped_pin_and_nothing_else() {
        assert_eq!(saved_language(r#"{"appearance.language":"hu"}"#).as_deref(), Some("hu"));
        assert_eq!(
            saved_language(r#"{"appearance.language":"zh-Hant","x":1}"#).as_deref(),
            Some("zh-Hant")
        );
        assert_eq!(saved_language(r#"{"appearance.language":"system"}"#), None);
        assert_eq!(saved_language(r#"{"appearance.language":"tlh"}"#), None, "not shipped");
        assert_eq!(saved_language(r#"{"appearance.language":null}"#), None);
        assert_eq!(saved_language(r#"{"listing.showHiddenFiles":true}"#), None);
        assert_eq!(saved_language("{not json"), None);
        assert_eq!(saved_language(""), None);
    }

    #[test]
    fn a_missing_settings_file_reads_as_no_pin() {
        let dir = tempfile::tempdir().expect("create temp dir");
        assert_eq!(read_saved_language(dir.path()), None);
        std::fs::write(dir.path().join("settings.json"), r#"{"appearance.language":"de"}"#).expect("seed");
        assert_eq!(read_saved_language(dir.path()).as_deref(), Some("de"));
    }

    #[test]
    fn a_stamp_parses_only_as_a_positive_pid_and_a_start_time() {
        assert_eq!(parse_holder_stamp("1234 1700000000"), Some((1234, 1_700_000_000)));
        assert_eq!(parse_holder_stamp(" 1234 1700000000\n"), Some((1234, 1_700_000_000)));
        assert_eq!(
            parse_holder_stamp("1234"),
            None,
            "an older build's bare pid can't be checked"
        );
        assert_eq!(parse_holder_stamp("0 1700000000"), None);
        assert_eq!(parse_holder_stamp(""), None);
        assert_eq!(parse_holder_stamp("1234 1700000000 9"), None);
        assert_eq!(parse_holder_stamp("pid=1234 1"), None);
        assert_eq!(parse_holder_stamp("-1 1700000000"), None);
    }

    /// ❗ A refusal never names the wrong process: a stamp that outlived its holder, whose pid now
    /// belongs to someone else or to no one, reads as unknown.
    #[test]
    fn a_stamp_that_outlived_its_process_names_no_one() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let ours = std::process::id();
        let started = process_start_secs(ours).expect("this process has a start time");
        let stamp = |contents: String| std::fs::write(pid_path(dir.path()), contents).expect("write the stamp");

        stamp(format!("{ours} {started}"));
        assert_eq!(read_holder_pid(dir.path()), Some(ours), "a live holder is named");
        stamp(format!("{ours} {}", started - 1));
        assert_eq!(read_holder_pid(dir.path()), None, "the pid was reused since");
        stamp(format!("{ours}"));
        assert_eq!(read_holder_pid(dir.path()), None, "an older build's bare pid");
        stamp(format!("{} {started}", u32::MAX - 1));
        assert_eq!(read_holder_pid(dir.path()), None, "no such process");
    }

    /// Releasing a lock takes its stamp with it, so the next holder's refusals start clean.
    #[test]
    fn releasing_the_lock_removes_its_stamp() {
        let dir = tempfile::tempdir().expect("create temp dir");
        let held = acquire_until(dir.path(), Instant::now()).expect("acquire");
        assert!(pid_path(dir.path()).exists(), "the holder stamps itself");
        drop(held);
        assert!(!pid_path(dir.path()).exists(), "and the stamp goes with the lock");
    }

    #[test]
    fn holder_description_falls_back_to_unknown() {
        assert_eq!(holder_description(Some(42)), "process 42");
        assert_eq!(holder_description(None), "an unknown process");
    }

    /// The refusal is a plain stderr line, with no log markers: a refused instance never installs
    /// the logger, so nothing would ever read them (#812).
    #[test]
    fn the_refusal_is_one_plain_line_naming_the_dir_and_the_holder() {
        let mut out = Vec::new();
        let refusal = Refusal {
            kind: DirKind::Logs,
            dir: PathBuf::from("/tmp/cmdr-logs"),
            holder_pid: Some(42),
        };
        write_refusal(&mut out, &refusal);
        assert_eq!(
            String::from_utf8(out).expect("utf-8"),
            "Another Cmdr instance (process 42) already owns the log dir /tmp/cmdr-logs. \
             Two processes on one log dir corrupt the index or the logs, so this one is stopping.\n"
        );
    }
}
