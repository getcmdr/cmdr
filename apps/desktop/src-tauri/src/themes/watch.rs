//! The theme file watcher: while a file theme is selected (and the webview can paint themes),
//! the themes FOLDER is watched non-recursively, since editors save through temp + rename, which
//! replaces the file. A symlinked selection also watches its target's folder. Only events naming
//! the selected file (or its target) count, compared by file name ignoring case, since FSEvents
//! may spell the folder another way (`/tmp` vs `/private/tmp`). An event that lost its paths (an
//! OS overflow) counts too.
//!
//! Each burst that counts re-stats the selected file on the watch's own worker thread (never the
//! debouncer's): present and changed → [`Change::Changed`]; absent → wait [`GRACE`] and look again
//! (vim's `backupcopy=no` renames the original away before it writes the new one), then
//! [`Change::Gone`], or [`Change::Renamed`] when a `.toml` from the same bursts is the same file
//! under a new name. A re-stat that finds the file as it last was reports nothing, which is what
//! makes a save burst (temp write, rename, attribute change) one reload however the OS splits it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::log_private::LogPrivate;
use notify_debouncer_full::notify::{EventKind, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{Config, DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};

use super::folder::locate;
use super::selection::has_toml_extension;

/// How long a burst of events settles before it's read: an editor's save (temp write, rename,
/// attribute change) lands well inside it.
pub const DEBOUNCE: Duration = Duration::from_millis(150);

/// How long a vanished file gets to come back before it counts as gone.
pub const GRACE: Duration = Duration::from_secs(1);

/// The most rename candidates kept between re-stats; a folder churning more `.toml` names than
/// this at once isn't a rename anyone needs followed.
const MAX_CANDIDATES: usize = 64;

const LOG_TARGET: &str = "themes";

/// What to watch: the selection, its folder, and where a symlinked selection points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchSpec {
    /// The `theme.active` value the watch serves.
    pub selection: String,
    /// The themes folder, canonical.
    pub folder: PathBuf,
    /// The selected file's bare name.
    pub name: String,
    /// The file a symlinked selection points at (canonical), when it isn't `folder/name` itself.
    pub target: Option<PathBuf>,
}

impl WatchSpec {
    /// The folders to watch: the themes folder, plus a symlink target's folder.
    fn dirs(&self) -> Vec<&Path> {
        let mut dirs = vec![self.folder.as_path()];
        if let Some(parent) = self.target.as_deref().and_then(Path::parent)
            && parent != self.folder
        {
            dirs.push(parent);
        }
        dirs
    }

    /// The names an event must name to count, lowercased: the file's, its target's, and the
    /// watched folders' own. The debouncer drops what it still held for a folder's children
    /// when the folder goes, so a folder that was replaced says so only about itself.
    fn names(&self) -> Vec<String> {
        let beside = self
            .target
            .as_deref()
            .into_iter()
            .chain(self.dirs())
            .filter_map(Path::file_name)
            .filter_map(|name| name.to_str());
        std::iter::once(self.name.as_str())
            .chain(beside)
            .map(str::to_lowercase)
            .collect()
    }
}

/// What a re-stat found, for the host to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The file is there and differs from the last look: read it.
    Changed,
    /// The file is gone, past the grace.
    Gone,
    /// The file is gone from its name and lives on as this `.toml` in the folder.
    Renamed(String),
}

/// What one debounced batch means for the watch.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Signal {
    /// Re-stat the selected file: an event named it, or the OS lost events.
    pub restat: bool,
    /// Other `.toml` files the batch named: where a renamed selection may have gone.
    pub candidates: Vec<PathBuf>,
}

/// Sorts a debounced batch: does it concern the selected file (`names`, lowercased)? Access
/// events never count: reading the theme opens it, and inotify reports opens.
pub fn classify(result: &DebounceEventResult, names: &[String]) -> Signal {
    let Ok(events) = result else {
        // notify stops a watch on a fatal error; the selected file is worth a look either way.
        return Signal {
            restat: true,
            candidates: Vec::new(),
        };
    };
    let mut signal = Signal::default();
    for event in events {
        if event.need_rescan() || event.paths.is_empty() {
            signal.restat = true;
            continue;
        }
        if matches!(event.kind, EventKind::Access(_)) {
            continue;
        }
        for path in &event.paths {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if names.contains(&name.to_lowercase()) {
                signal.restat = true;
            } else if has_toml_extension(name) {
                signal.candidates.push(path.clone());
            }
        }
    }
    signal
}

/// The selected file as one look saw it. A different fingerprint means a save landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    id: Option<FileId>,
    len: u64,
    modified: Option<SystemTime>,
}

/// The selected file now (through a symlink), or `None` when it isn't there to read.
fn fingerprint(spec: &WatchSpec) -> Option<Fingerprint> {
    let path = locate(&spec.folder, &spec.name).ok()?;
    let metadata = std::fs::metadata(&path).ok()?;
    Some(Fingerprint {
        id: FileId::at(&path, Follow::Links),
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// A live watch: the OS stream, and the worker that re-stats. Dropping it stops both (the
/// debouncer's stop doesn't wait, so a drop is safe on any thread, the worker's own included).
pub struct Watch {
    spec: WatchSpec,
    signals: Sender<Signal>,
    alive: Arc<AtomicBool>,
    _stream: Option<Debouncer<RecommendedWatcher, NoCache>>,
}

impl Watch {
    /// Watches `spec`'s folders; `sink` hears each [`Change`] on the worker thread. `None` when
    /// the OS refused the watch (logged): the theme still paints, it only won't follow saves.
    pub fn start(spec: WatchSpec, grace: Duration, sink: impl Fn(Change) + Send + 'static) -> Option<Self> {
        let (signals, received) = channel();
        let names = spec.names();
        let forward = signals.clone();
        let stream = new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
            Config::default().with_timeout(DEBOUNCE),
            move |result: DebounceEventResult| send(&forward, classify(&result, &names)),
            NoCache,
        );
        let mut stream = stream
            .map_err(|e| log::warn!(target: LOG_TARGET, "Couldn't watch the theme file: {e}"))
            .ok()?;
        for dir in spec.dirs() {
            if let Err(e) = stream.watch(dir, RecursiveMode::NonRecursive) {
                log::warn!(target: LOG_TARGET, "Couldn't watch {}: {e}", LogPrivate::dir_path(dir));
                return None;
            }
        }
        let alive = spawn_worker(&spec, grace, sink, received)?;
        log::debug!(
            target: LOG_TARGET,
            "Watching the theme file {}",
            LogPrivate::file_path(&spec.folder.join(&spec.name))
        );
        Some(Self {
            spec,
            signals,
            alive,
            _stream: Some(stream),
        })
    }

    /// A watch with no OS stream: a test delivers its events ([`Watch::deliver`]).
    #[cfg(test)]
    pub fn scripted(spec: WatchSpec, grace: Duration, sink: impl Fn(Change) + Send + 'static) -> Self {
        let (signals, received) = channel();
        let alive = spawn_worker(&spec, grace, sink, received).expect("spawn the theme watch worker");
        Self {
            spec,
            signals,
            alive,
            _stream: None,
        }
    }

    /// Hands the worker a debounced batch, as the OS stream does.
    #[cfg(test)]
    pub fn deliver(&self, result: &DebounceEventResult) {
        send(&self.signals, classify(result, &self.spec.names()));
    }

    /// Looks at the selected file once more, as if an event named it: events can be lost across
    /// sleep, so the app asks again when it comes back to the front.
    pub fn restat(&self) {
        send(
            &self.signals,
            Signal {
                restat: true,
                candidates: Vec::new(),
            },
        );
    }
}

/// Passes a signal that says anything to the worker.
fn send(signals: &Sender<Signal>, signal: Signal) {
    if signal.restat || !signal.candidates.is_empty() {
        // A send fails only once the watch is gone, and then nobody's listening.
        let _ = signals.send(signal);
    }
}

/// Starts the worker on its own thread, its first look taken now. Answers its liveness flag.
fn spawn_worker(
    spec: &WatchSpec,
    grace: Duration,
    sink: impl Fn(Change) + Send + 'static,
    received: Receiver<Signal>,
) -> Option<Arc<AtomicBool>> {
    let alive = Arc::new(AtomicBool::new(true));
    let worker = Worker {
        known: fingerprint(spec),
        spec: spec.clone(),
        sink,
        alive: Arc::clone(&alive),
        grace,
        candidates: BTreeSet::new(),
    };
    std::thread::Builder::new()
        .name("theme-watch".into())
        .spawn(move || worker.run(&received))
        .map_err(|e| log::warn!(target: LOG_TARGET, "Couldn't start the theme watch: {e}"))
        .ok()?;
    Some(alive)
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

/// Re-stats the selected file per signal and tells the sink what changed.
struct Worker<S> {
    spec: WatchSpec,
    sink: S,
    alive: Arc<AtomicBool>,
    grace: Duration,
    /// The file at the last look (`None`: it wasn't there).
    known: Option<Fingerprint>,
    /// `.toml` paths seen since the last look.
    candidates: BTreeSet<PathBuf>,
}

impl<S: Fn(Change)> Worker<S> {
    /// Runs until the watch drops (the channel disconnects).
    fn run(mut self, signals: &Receiver<Signal>) {
        while let Ok(signal) = signals.recv() {
            let mut restat = self.take(signal);
            // Everything already queued is part of the same look.
            while let Ok(more) = signals.try_recv() {
                restat |= self.take(more);
            }
            if !restat {
                continue;
            }
            let Some(change) = self.settle(signals) else {
                continue;
            };
            if !self.alive.load(Ordering::Acquire) {
                return;
            }
            (self.sink)(change);
        }
    }

    /// Keeps `signal`'s candidates; answers whether it asks for a re-stat.
    fn take(&mut self, signal: Signal) -> bool {
        for candidate in signal.candidates {
            if self.candidates.len() < MAX_CANDIDATES {
                self.candidates.insert(candidate);
            }
        }
        signal.restat
    }

    /// One look at the selected file, with the grace when it's missing.
    fn settle(&mut self, signals: &Receiver<Signal>) -> Option<Change> {
        if let Some(now) = fingerprint(&self.spec) {
            return self.saw(now);
        }
        let deadline = Instant::now() + self.grace;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match signals.recv_timeout(left) {
                // The file came back (the editor's new write landed): no need to wait out the rest.
                Ok(signal) => {
                    if self.take(signal)
                        && let Some(now) = fingerprint(&self.spec)
                    {
                        return self.saw(now);
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
        if let Some(now) = fingerprint(&self.spec) {
            return self.saw(now);
        }
        let candidates = std::mem::take(&mut self.candidates);
        // Already gone at the last look: nothing new to say.
        let was = self.known.take()?;
        let renamed = was.id.and_then(|id| self.renamed_to(id, &candidates));
        Some(renamed.map_or(Change::Gone, Change::Renamed))
    }

    /// The file is there as `now`: a change if it differs from the last look.
    fn saw(&mut self, now: Fingerprint) -> Option<Change> {
        self.candidates.clear();
        if self.known == Some(now) {
            return None;
        }
        self.known = Some(now);
        Some(Change::Changed)
    }

    /// The candidate in the themes folder that IS the vanished file (same file id), by name.
    fn renamed_to(&self, id: FileId, candidates: &BTreeSet<PathBuf>) -> Option<String> {
        candidates.iter().find_map(|candidate| {
            let in_folder = candidate
                .parent()
                .and_then(|parent| dunce::canonicalize(parent).ok())
                .is_some_and(|parent| parent == self.spec.folder);
            let name = candidate.file_name()?.to_str()?;
            (in_folder && FileId::at(candidate, Follow::Links) == Some(id)).then(|| name.to_owned())
        })
    }
}

/// The one watch the app runs, following what the host wants.
#[derive(Default)]
pub struct Watching {
    current: Option<Watch>,
}

impl Watching {
    pub const fn new() -> Self {
        Self { current: None }
    }

    /// Makes the running watch match `wanted`: keeps it when it already does, else stops it and
    /// starts `wanted` (through `start`) if there's one.
    pub fn follow(&mut self, wanted: Option<WatchSpec>, start: impl FnOnce(WatchSpec) -> Option<Watch>) {
        if self.current.as_ref().map(|watch| &watch.spec) == wanted.as_ref() {
            return;
        }
        if self.current.take().is_some() {
            log::debug!(target: LOG_TARGET, "Stopped watching the theme file");
        }
        self.current = wanted.and_then(start);
    }

    /// Re-stats the watched file once, if a watch runs.
    pub fn restat(&self) {
        if let Some(watch) = &self.current {
            watch.restat();
        }
    }

    /// Stops the watch (on quit).
    pub fn stop(&mut self) {
        self.follow(None, |_| None);
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
