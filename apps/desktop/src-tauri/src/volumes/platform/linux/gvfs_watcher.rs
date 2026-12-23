//! Notices GVFS SMB shares mounting and unmounting, whoever does it.
//!
//! GVFS serves every share as a folder of ONE FUSE mount (`/run/user/<uid>/gvfs`), so the
//! mount table never changes, and inotify sees nothing there either: the folders come and
//! go inside `gvfsd-fuse`, not through the kernel. What does say so is GVFS's mount
//! tracker, over the session bus. Each signal it sends means "look at the folder again",
//! and the folder names stay the one source of what's mounted.
//!
//! `DETAILS.md` § "Watching GVFS shares".

use super::watcher::{emit_volume_mounted, emit_volume_unmounted};
use crate::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use futures_util::{Stream, StreamExt};
use log::{debug, error, info};
use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Who sends the mount signals: `gvfsd`, on the session bus.
const TRACKER_NAME: &str = "org.gtk.vfs.Daemon";
const TRACKER_PATH: &str = "/org/gtk/vfs/mounttracker";
const TRACKER_IFACE: &str = "org.gtk.vfs.MountTracker";

/// How long the session bus gets to take the subscription. A half-configured one (an
/// address with no daemon behind it) never answers.
const SUBSCRIBE_LIMIT: Duration = Duration::from_secs(5);

/// How long a session bus that closed has to come back: the wait before each try, and how
/// many there are. Bounded, since a bus usually closes because the person logged out.
const BUS_RETRY_PAUSE: Duration = Duration::from_secs(5);
const BUS_RETRIES: u32 = 12;

/// How long after the latest signal the folder is read, each time counted from the read
/// before. More than once because `gvfsd-fuse` hears the same signal we do, so the first
/// read can still list a share that's going, or miss one that's coming.
const LOOKS: [Duration; 3] = [Duration::ZERO, Duration::from_millis(250), Duration::from_secs(1)];

/// The running watch, kept until [`stop_gvfs_watcher`].
static WATCH: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);

/// Starts watching for GVFS shares on a background task. Where there's no session bus,
/// there's no GVFS either: that's logged once, and nothing is watched.
pub(super) fn start_gvfs_watcher() {
    // SAFETY: `getuid` reads the process's real UID; always safe, no args or pointers.
    let uid = unsafe { libc::getuid() };
    let watch = tauri::async_runtime::spawn(watch_gvfs(format!("/run/user/{uid}/gvfs")));
    *WATCH.lock_ignore_poison() = Some(watch);
}

/// Stops the watch. Idempotent.
pub(super) fn stop_gvfs_watcher() {
    if let Some(watch) = WATCH.lock_ignore_poison().take() {
        watch.abort();
    }
}

async fn watch_gvfs(gvfs_dir: String) {
    let folder = Arc::new(ShareFolder::new(gvfs_dir));
    // What's mounted already is discovery's to register, so it's no news here.
    on_blocking_pool(&folder, ShareFolder::take_stock).await;
    match keep_watching(subscribe, || on_blocking_pool(&folder, ShareFolder::look)).await {
        Ok(()) => info!("Stopped watching for GVFS shares: the session bus closed and didn't come back"),
        Err(why) => info!("Not watching for GVFS shares: {why}"),
    }
}

/// Looks after the signals of each subscription, making a new one when the bus closes: it
/// can restart under a running app, and `gvfsd` starts again on the new one.
///
/// Returns once a closed bus stays closed, or with the error of the first subscription,
/// which means there's no bus to wait for.
async fn keep_watching<Signals, Subscribed, Looked, E>(
    mut subscribe: impl FnMut() -> Subscribed,
    mut look: impl FnMut() -> Looked,
) -> Result<(), E>
where
    Signals: Stream<Item = ()> + Unpin,
    Subscribed: Future<Output = Result<Signals, E>>,
    Looked: Future<Output = ()>,
{
    let mut signals = subscribe().await?;
    loop {
        info!("Watching for GVFS shares through {TRACKER_IFACE}");
        look_after_signals(signals, &mut look).await;
        debug!("The session bus closed, and the GVFS shares with it");
        let mut retries = 0..BUS_RETRIES;
        signals = loop {
            if retries.next().is_none() {
                return Ok(());
            }
            tokio::time::sleep(BUS_RETRY_PAUSE).await;
            if let Ok(signals) = subscribe().await {
                break signals;
            }
        };
    }
}

/// Why there's nothing to hear about GVFS shares on.
#[derive(Debug, thiserror::Error)]
enum NoSignals {
    #[error("no session bus to hear about them on ({0})")]
    NoBus(#[from] zbus::Error),
    #[error("the session bus didn't answer within {SUBSCRIBE_LIMIT:?}")]
    Silent(#[from] tokio::time::error::Elapsed),
}

/// Connects to the session bus and subscribes, within [`SUBSCRIBE_LIMIT`].
async fn subscribe() -> Result<impl Stream<Item = ()> + Unpin, NoSignals> {
    let signals = tokio::time::timeout(SUBSCRIBE_LIMIT, async {
        mount_signals(&zbus::Connection::session().await?).await
    });
    Ok(signals.await??)
}

/// Runs `read` off the async runtime: a dead share can block a read of the folder.
async fn on_blocking_pool(folder: &Arc<ShareFolder>, read: fn(&ShareFolder)) {
    let folder = Arc::clone(folder);
    if let Err(e) = tokio::task::spawn_blocking(move || read(&folder)).await {
        error!("Reading the GVFS shares didn't finish: {e}");
    }
}

/// One item per reason to look at the folder again: a mount, an unmount, or `gvfsd` coming
/// or going. The last because a crashed `gvfsd` takes every share with it and sends no
/// `Unmounted` for any of them.
///
/// Doesn't start `gvfsd`, and doesn't need it running yet: it usually starts with the
/// first mount.
async fn mount_signals(bus: &zbus::Connection) -> zbus::Result<impl Stream<Item = ()> + Unpin + use<>> {
    let tracker = zbus::Proxy::new(bus, TRACKER_NAME, TRACKER_PATH, TRACKER_IFACE).await?;
    let mounted = tracker.receive_signal("Mounted").await?.map(drop);
    let unmounted = tracker.receive_signal("Unmounted").await?.map(drop);
    let daemon = tracker.receive_owner_changed().await?.map(drop);
    Ok(futures_util::stream::select(
        futures_util::stream::select(mounted, unmounted),
        daemon,
    ))
}

/// Calls `look` at each of [`LOOKS`] after a signal, starting over when another one comes
/// in, so a burst costs one round and its last signal still gets a full one. The first
/// round needs no signal: it covers what changed while the subscription was being made.
///
/// Returns when `signals` ends, after one last round: `gvfsd` leaves with the bus, taking
/// every share with it.
async fn look_after_signals<Looked: Future<Output = ()>>(
    mut signals: impl Stream<Item = ()> + Unpin,
    mut look: impl FnMut() -> Looked,
) {
    let mut looks_left = LOOKS.iter();
    loop {
        let signal = match looks_left.next() {
            Some(&wait) => match tokio::time::timeout(wait, signals.next()).await {
                Ok(signal) => signal,
                Err(_) => {
                    look().await;
                    continue;
                }
            },
            None => signals.next().await,
        };
        if signal.is_none() {
            for wait in LOOKS {
                tokio::time::sleep(wait).await;
                look().await;
            }
            return;
        }
        looks_left = LOOKS.iter();
    }
}

/// GVFS's folder, and the SMB shares it held at the last read.
struct ShareFolder {
    dir: String,
    known: Mutex<HashSet<String>>,
}

impl ShareFolder {
    fn new(dir: String) -> Self {
        Self {
            dir,
            known: Mutex::new(HashSet::new()),
        }
    }

    /// Records what's mounted now, telling nobody.
    fn take_stock(&self) {
        if let Some(current) = self.read() {
            debug!("Initial GVFS SMB mounts: {} entries", current.len());
            *self.known.lock_ignore_poison() = current;
        }
    }

    /// Registers the shares that came since the last read, drops the ones that went, and
    /// tells the frontend.
    fn look(&self) {
        let mut known = self.known.lock_ignore_poison();
        let Some(current) = self.read() else {
            return;
        };
        if current == *known {
            return;
        }
        for path in current.difference(&known) {
            debug!("GVFS SMB share mounted: {}", LogPrivate::dir_path(path));
            emit_volume_mounted(path);
        }
        for path in known.difference(&current) {
            debug!("GVFS SMB share unmounted: {}", LogPrivate::dir_path(path));
            emit_volume_unmounted(path);
        }
        *known = current;
        crate::volume_broadcast::emit_volumes_changed();
    }

    /// The SMB share folders GVFS lists. No folder at all is no shares (GVFS hasn't
    /// started). `None` when it can't be read: unknown, ❌ never "every share unmounted".
    fn read(&self) -> Option<HashSet<String>> {
        let listed = match cmdr_fs::dir_read::read_dir(&self.dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(HashSet::new()),
            listed => listed.and_then(|entries| entries.collect::<io::Result<Vec<_>>>()),
        };
        match listed {
            Ok(entries) => Some(
                entries
                    .iter()
                    .filter(|entry| super::parse_gvfs_smb_dirname(&entry.file_name().to_string_lossy()).is_some())
                    .map(|entry| entry.path().to_string_lossy().into_owned())
                    .collect(),
            ),
            Err(e) => {
                debug!("Can't read {}: {e}", LogPrivate::dir_path(&self.dir));
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "gvfs_watcher_test.rs"]
mod tests;
