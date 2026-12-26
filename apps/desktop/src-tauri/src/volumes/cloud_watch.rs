//! Notices a cloud drive set up, or removed, while Cmdr runs: it watches the folder macOS keeps the
//! providers' folders in (`~/Library/CloudStorage`), since a plain folder posts no mount news, and
//! asks for a fresh volume list, whose discovery registers what's new (`cloud_drives.rs`).
//!
//! What a change means is decided by looking, ❌ not by reading the events: each burst lists the
//! folder again, and only a different set of drives counts. So a sync client's own churn costs one
//! small listing, and a drive counts once its folder can be read, which is after its provider's
//! extension is switched on. Everything here builds on every OS; only macOS names a folder to watch.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use cmdr_fs::cloud_provider::cloud_storage_drives;
use cmdr_fs::log_private::LogPrivate;
use notify_debouncer_full::notify::{self, EventKindMask, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{Config, DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};

use cmdr_fs::ignore_poison::IgnorePoison;

const LOG_TARGET: &str = "volumes";

/// How long a burst settles before the folder is read: a provider makes its folder in a few steps.
const DEBOUNCE: Duration = Duration::from_millis(300);

/// Watches for cloud drives from here on, if this OS keeps them in one folder and the Full Disk
/// Access question is answered. Called whenever that may have become possible: at launch, once the
/// question is answered, and when the main window gains focus, which is how the folder of a first
/// provider ever is found. Returns at once: arming and reading happen on a thread of their own.
/// `on_change` is told whenever the set of drives changed; the first call's is the one kept.
pub(crate) fn keep_watching(fda_pending: bool, on_change: fn()) {
    static WATCH: OnceLock<Arc<CloudWatch>> = OnceLock::new();
    if fda_pending {
        return;
    }
    if let Some(storage) = super::cloud_storage_folder() {
        WATCH.get_or_init(|| CloudWatch::new(storage, on_change)).keep_armed();
    }
}

/// Whether the folder is being watched.
enum Arm {
    Off,
    Arming,
    On(#[expect(dead_code, reason = "held to keep the OS watch alive")] Box<Debouncer<RecommendedWatcher, NoCache>>),
}

struct CloudWatch {
    /// The folder the providers' folders are in.
    storage: PathBuf,
    /// Told when the set of drives changed.
    on_change: Box<dyn Fn() + Send + Sync>,
    arm: Mutex<Arm>,
    /// The drives' folders at the last look that could tell, `None` before the first.
    seen: Mutex<Option<BTreeSet<PathBuf>>>,
}

impl CloudWatch {
    fn new(storage: PathBuf, on_change: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            storage,
            on_change: Box::new(on_change),
            arm: Mutex::new(Arm::Off),
            seen: Mutex::new(None),
        })
    }

    /// Arms the watch on its own thread, unless it's armed or arming.
    fn keep_armed(self: &Arc<Self>) {
        if !self.claim_arming() {
            return;
        }
        let watch = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("cloud-drive-watch".into())
            .spawn(move || watch.arm_claimed());
        if let Err(error) = spawned {
            log::warn!(target: LOG_TARGET, "Couldn't start the cloud drive watch: {error}");
            *self.arm.lock_ignore_poison() = Arm::Off;
        }
    }

    /// Whether arming is this caller's to do.
    fn claim_arming(&self) -> bool {
        let mut arm = self.arm.lock_ignore_poison();
        let is_off = matches!(*arm, Arm::Off);
        if is_off {
            *arm = Arm::Arming;
        }
        is_off
    }

    /// Arms the claimed watch, or leaves it off for the next [`Self::keep_armed`]. Blocking: an
    /// arm can take seconds on a busy Mac.
    fn arm_claimed(self: &Arc<Self>) {
        // Before arming and after it, so a drive set up in between isn't missed. The first look
        // ever only takes note: launch lists the volumes by itself.
        self.look();
        let armed = self.start();
        let is_on = armed.is_ok();
        *self.arm.lock_ignore_poison() = match armed {
            Ok(debouncer) => Arm::On(Box::new(debouncer)),
            Err(error) => {
                // Expected on a Mac no provider ever ran on: the folder isn't there.
                log::debug!(target: LOG_TARGET, "Not watching for cloud drives yet: {error}");
                Arm::Off
            }
        };
        if is_on {
            log::debug!(target: LOG_TARGET, "Watching {} for cloud drives", LogPrivate::dir_path(&self.storage));
            self.look();
        }
    }

    /// The OS watch on the folder's own entries, looking again after every burst.
    fn start(self: &Arc<Self>) -> notify::Result<Debouncer<RecommendedWatcher, NoCache>> {
        // Weak: the watch owns the debouncer that owns this handler.
        let watch: Weak<Self> = Arc::downgrade(self);
        let on_burst = move |result: DebounceEventResult| {
            if let Err(errors) = &result {
                log::debug!(target: LOG_TARGET, "The cloud drive watch reported {} problem(s)", errors.len());
            }
            // Lost events and problems count too: looking is what settles it.
            if let Some(watch) = watch.upgrade() {
                watch.look();
            }
        };
        let config = Config::default()
            .with_timeout(DEBOUNCE)
            // ❌ Never opens or reads: each look would ask for the next.
            .with_notify_config(notify::Config::default().with_event_kinds(EventKindMask::CORE));
        let mut debouncer = new_debouncer_opt::<_, RecommendedWatcher, _>(config, on_burst, NoCache)?;
        debouncer.watch(&self.storage, RecursiveMode::NonRecursive)?;
        Ok(debouncer)
    }

    /// Lists the drives, and reports it if they aren't the ones the last look found. A folder that
    /// can't be read says nothing, so it changes nothing; one that isn't there holds no drives.
    fn look(&self) {
        let has_changed = {
            // Held across the read, so of two looks at once the later one has the last word.
            let mut seen = self.seen.lock_ignore_poison();
            let now: BTreeSet<PathBuf> = match cloud_storage_drives(&self.storage) {
                Ok(drives) => drives.into_iter().map(|drive| drive.root).collect(),
                Err(error) if error.kind() == ErrorKind::NotFound => BTreeSet::new(),
                Err(error) => {
                    log::debug!(target: LOG_TARGET, "Couldn't list the cloud drives: {error}");
                    return;
                }
            };
            let has_changed = seen.as_ref().is_some_and(|before| *before != now);
            *seen = Some(now);
            has_changed
        };
        if has_changed {
            log::debug!(target: LOG_TARGET, "The cloud drives changed; refreshing the volume list");
            (self.on_change)();
        }
    }
}

#[cfg(test)]
mod watch_answers_test;

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use cmdr_fs::testing::TestDir;

    /// A `CloudStorage` folder that isn't there yet, and how often its watch reported a change.
    fn unwatched(label: &str) -> (TestDir, Arc<CloudWatch>, Arc<AtomicUsize>) {
        let home = TestDir::new(label);
        let told = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&told);
        let watch = CloudWatch::new(home.join("CloudStorage"), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        (home, watch, told)
    }

    #[test]
    fn a_drive_that_comes_or_goes_is_reported_once_and_other_churn_never() {
        let (_home, watch, told) = unwatched("cloud-watch-looks");
        let times = || told.load(Ordering::SeqCst);
        let drive = watch.storage.join("OneDrive-Personal");
        std::fs::create_dir_all(watch.storage.join("Dropbox")).expect("an existing drive");
        watch.look();
        assert_eq!(times(), 0, "the first look takes note");

        std::fs::create_dir(&drive).expect("a new drive");
        watch.look();
        watch.look();
        assert_eq!(times(), 1, "a new drive, once");

        std::fs::write(drive.join("notes.md"), "x").expect("a synced file");
        std::fs::write(watch.storage.join(".DS_Store"), "x").expect("a plain file");
        watch.look();
        assert_eq!(times(), 1, "nothing about the drives changed");

        std::fs::remove_file(drive.join("notes.md")).expect("clean up");
        std::fs::remove_dir(&drive).expect("signed out");
        watch.look();
        assert_eq!(times(), 2, "a drive that left");
    }

    /// Nothing makes `~/Library/CloudStorage` until the first provider is set up, so there's
    /// nothing to arm on at launch. Coming back to Cmdr afterwards tries again, and reports it.
    #[test]
    fn the_first_provider_ever_is_found_by_the_next_try() {
        let (_home, watch, told) = unwatched("cloud-watch-first");
        assert!(watch.claim_arming());
        watch.arm_claimed();
        assert!(
            watch.claim_arming(),
            "no folder, so it stays off, ready for another try"
        );
        assert_eq!(told.load(Ordering::SeqCst), 0);

        std::fs::create_dir_all(watch.storage.join("OneDrive-Personal")).expect("the first provider");
        // As the arm's own first look does.
        watch.look();
        assert_eq!(told.load(Ordering::SeqCst), 1);
    }

    /// Focus asks on every window switch, so two asks in a row must not arm twice.
    #[test]
    fn a_watch_that_is_arming_is_not_armed_again() {
        let (_home, watch, _told) = unwatched("cloud-watch-claims");
        assert!(watch.claim_arming());
        assert!(!watch.claim_arming());
    }
}
