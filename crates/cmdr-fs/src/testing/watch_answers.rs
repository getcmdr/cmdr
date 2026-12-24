//! [`Heard`]: what a LIVE watch answered to each thing done under it, with no sleep.
//!
//! "The watch said nothing about X" needs an end: a marker file created after X. Once the
//! watch names the marker, everything before it has been heard, however slow the machine is.
//! Every watcher's `watch_answers` cells sit on this. They arm real OS streams, so they're
//! `#[ignore]`d on macOS, where a busy `fseventsd` starves them, and run by hand there.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use super::TestDir;

/// How long one [`Heard::up_to_now`] may take: under the 20 s cap the `watch_answers` cells
/// get in `.config/nextest.toml`, so the panic here names what was heard.
const BUDGET: Duration = Duration::from_secs(15);

/// How long one marker gets before the next is written: a stream that's still arming
/// (FSEvents) never hears the first.
const MARKER_WAIT: Duration = Duration::from_secs(1);

const MARKER_PREFIX: &str = "marker-";

/// A folder to watch and a neighbor on the same drive, to rename things out to and in from.
pub struct Folders {
    /// The folder the watch goes on, resolved: under `/private/` on macOS, verbatim
    /// (`\\?\C:\…`) on Windows, which is how the watchers that resolve theirs spell it.
    pub watched: PathBuf,
    /// Its neighbor.
    pub outside: PathBuf,
    /// Holds both, and removes them.
    _scratch: TestDir,
}

impl Folders {
    /// Both folders, empty.
    #[track_caller]
    pub fn new(label: &str) -> Self {
        let scratch = TestDir::new(label);
        let root = std::fs::canonicalize(&scratch).expect("resolve the scratch folder");
        let (watched, outside) = (root.join("watched"), root.join("outside"));
        for dir in [&watched, &outside] {
            std::fs::create_dir(dir).expect("create a folder");
        }
        Self {
            watched,
            outside,
            _scratch: scratch,
        }
    }
}

/// Everything a live watch reports, read up to a marker at a time.
pub struct Heard<T> {
    reports: Receiver<T>,
    /// The watched folder the markers go in.
    dir: PathBuf,
    paths_of: fn(&T) -> Vec<PathBuf>,
    markers: usize,
}

impl<T: std::fmt::Debug> Heard<T> {
    /// Reads `reports` of a watch on `dir`, once the watch has proven it's live.
    #[track_caller]
    pub fn on(dir: &Path, reports: Receiver<T>, paths_of: fn(&T) -> Vec<PathBuf>) -> Self {
        let mut heard = Self {
            reports,
            dir: dir.to_path_buf(),
            paths_of,
            markers: 0,
        };
        heard.up_to_now();
        heard
    }

    /// Every report since the last call, in order, markers left out.
    ///
    /// # Panics
    ///
    /// When no marker is heard in [`BUDGET`], or the watch hung up.
    #[track_caller]
    pub fn up_to_now(&mut self) -> Vec<T> {
        let first_marker = self.markers;
        let deadline = Instant::now() + BUDGET;
        let mut heard = Vec::new();
        while Instant::now() < deadline {
            let marker = self.dir.join(format!("{MARKER_PREFIX}{}", self.markers));
            std::fs::write(marker, b"x").expect("write a marker into the watched folder");
            self.markers += 1;
            let next_marker = Instant::now() + MARKER_WAIT;
            loop {
                match self
                    .reports
                    .recv_timeout(next_marker.saturating_duration_since(Instant::now()))
                {
                    Ok(report) => match self.marker_in(&report) {
                        // A marker of an EARLIER call may still trickle in: it ends nothing.
                        Some(marker) if marker >= first_marker => return heard,
                        Some(_) => {}
                        None => heard.push(report),
                    },
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => panic!("the watch hung up after {heard:?}"),
                }
            }
        }
        panic!("the watch never named a marker in {BUDGET:?}; it said {heard:?}");
    }

    /// Reads on, writing nothing, until `is_it` holds for a report, and returns that one. For
    /// a watched folder that itself went away, where a marker has nowhere to go.
    #[track_caller]
    pub fn next_where(&mut self, is_it: impl Fn(&T) -> bool) -> T {
        let deadline = Instant::now() + BUDGET;
        let mut heard = Vec::new();
        loop {
            match self
                .reports
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(report) if is_it(&report) => return report,
                Ok(report) => heard.push(report),
                Err(why) => panic!("the watch never said it ({why}); it said {heard:?}"),
            }
        }
    }

    /// Waits for the watch's end: everything that could still report is gone.
    #[track_caller]
    pub fn hung_up(self) {
        let deadline = Instant::now() + BUDGET;
        loop {
            match self
                .reports
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(_) => {}
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => panic!("the watch never ended"),
            }
        }
    }

    fn marker_in(&self, report: &T) -> Option<usize> {
        (self.paths_of)(report)
            .iter()
            .find_map(|path| path.file_name()?.to_str()?.strip_prefix(MARKER_PREFIX)?.parse().ok())
    }
}
