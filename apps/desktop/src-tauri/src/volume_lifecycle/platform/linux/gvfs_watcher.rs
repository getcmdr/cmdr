//! Notices GVFS SMB shares mounting and unmounting, whoever does it.
//!
//! GVFS serves every share as a folder of ONE FUSE mount (`/run/user/<uid>/gvfs`), so the
//! mount table never changes, and inotify sees nothing there either: the folders come and
//! go inside `gvfsd-fuse`, not through the kernel. What does say so is GVFS's mount
//! tracker, over the session bus. Each signal it sends means "look at the folder again",
//! and the folder names stay the one source of what's mounted.
//!
//! `volume_lifecycle/DETAILS.md` § "Linux: watching GVFS shares".

use super::watcher::{emit_volume_mounted, emit_volume_unmounted};
use crate::ignore_poison::IgnorePoison;
use crate::volume_registry::get_volume_manager;
use crate::volumes::gvfs_tracker::{TRACKER_IFACE, TRACKER_NAME, TRACKER_PATH};
use cmdr_fs::log_private::LogPrivate;
use futures_util::{Stream, StreamExt};
use log::{debug, error, info};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The target these lines have always had: filters and past reports know it.
const LOG_TARGET: &str = "cmdr_lib::volumes::platform::imp::gvfs_watcher";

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

/// The folder the running watch reads.
static FOLDER: OnceLock<Arc<ShareFolder>> = OnceLock::new();

/// What waits for the watch's first read.
static FIRST_READ: FirstRead = FirstRead::new();

/// Starts watching for GVFS shares on a background task. Where there's no session bus,
/// there's no GVFS either: that's logged once, and nothing is watched.
pub(super) fn start_gvfs_watcher() {
    let watch = tauri::async_runtime::spawn(watch_gvfs(crate::volumes::gvfs_shares::gvfs_dir()));
    *WATCH.lock_ignore_poison() = Some(watch);
}

/// Stops the watch. Idempotent.
pub(super) fn stop_gvfs_watcher() {
    if let Some(watch) = WATCH.lock_ignore_poison().take() {
        watch.abort();
    }
}

async fn watch_gvfs(gvfs_dir: String) {
    let folder = Arc::clone(FOLDER.get_or_init(|| Arc::new(ShareFolder::new(gvfs_dir))));
    // What's mounted already is discovery's to register, so it's no news here.
    on_blocking_pool(&folder, ShareFolder::take_stock).await;
    FIRST_READ.done();
    match keep_watching(subscribe, || look_and_connect(&folder)).await {
        Ok(()) => {
            info!(target: LOG_TARGET, "Stopped watching for GVFS shares: the session bus closed and didn't come back")
        }
        Err(why) => info!(target: LOG_TARGET, "Not watching for GVFS shares: {why}"),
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
        info!(target: LOG_TARGET, "Watching for GVFS shares through {TRACKER_IFACE}");
        look_after_signals(signals, &mut look).await;
        debug!(target: LOG_TARGET, "The session bus closed, and the GVFS shares with it");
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

/// Runs `pass` once the watch has read which shares were mounted before Cmdr started, or right away
/// when it has. For what startup does with every mounted share: it can't wait for that read, which
/// a frozen `gvfsd-fuse` never answers.
pub(crate) fn once_late_shares_are_known(pass: impl FnOnce() + Send + 'static) {
    FIRST_READ.then(Box::new(pass));
}

type Pass = Box<dyn FnOnce() + Send>;

/// The passes waiting for the first read, or `None` once it's done.
struct FirstRead(Mutex<Option<Vec<Pass>>>);

impl FirstRead {
    const fn new() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }

    fn then(&self, pass: Pass) {
        if let Some(waiting) = &mut *self.0.lock_ignore_poison() {
            waiting.push(pass);
            return;
        }
        pass();
    }

    fn done(&self) {
        let waiting = self.0.lock_ignore_poison().take();
        for pass in waiting.into_iter().flatten() {
            pass();
        }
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

/// Looks at the folder. The server of a share that came joins the Servers list, and the share gets
/// Cmdr's direct connection.
async fn look_and_connect(folder: &Arc<ShareFolder>) {
    let came = on_blocking_pool(folder, ShareFolder::look).await.unwrap_or_default();
    if !came.is_empty() {
        // Whoever mounted it, as for a CIFS share (`watcher.rs`). No network.
        std::thread::spawn(|| {
            crate::network::manual_servers::remember_mounted_servers(
                crate::network_host::network().data_dir.as_deref(),
                &*crate::network_host::network().live.news,
            )
        });
    }
    if !crate::network::smb_switches::is_direct_smb_enabled() {
        return;
    }
    for path in came {
        tauri::async_runtime::spawn(try_direct_connection(path));
    }
}

/// Tries Cmdr's direct connection to a share that mounted, as macOS does for a share Finder
/// mounts (`platform/lifecycle.rs`): best-effort, and from what this run already
/// knows, since a mount is no request to sign in.
///
/// ❗ Not left to the pane-open upgrade: a copy waiting for a share that was unmounted needs it
/// too, since it carries on only once a direct connection serves the share again.
async fn try_direct_connection(path: String) {
    let Some(share) = crate::volumes::get_smb_mount_info(&path) else {
        return;
    };
    crate::network::smb_upgrade::resolve_and_register_smb_volume(
        crate::network_host::network(),
        &share,
        &path,
        crate::network::os_mount_notice::FallbackNotice::Announce,
        crate::network::smb_server_address::CredentialLookup::SessionOnly,
        let_go_if_unmounted,
    )
    .await;
}

/// Lets go of the GVFS share at `mount_path` if it unmounted while a direct connection to it was
/// being made. Nothing for any other mount. Returns at once: letting go waits for the session.
pub(crate) fn let_go_if_unmounted(mount_path: &str) {
    if !crate::volumes::is_gvfs_share(mount_path) {
        return;
    }
    if let Some(folder) = FOLDER.get().cloned() {
        let path = mount_path.to_string();
        tauri::async_runtime::spawn_blocking(move || folder.drop_if_gone(&path));
    }
}

/// Runs `job` off the async runtime: a dead share can block a read of the folder, and
/// letting go of a share waits for its session. `None` when it panicked.
async fn on_blocking_pool<T: Send + 'static>(
    folder: &Arc<ShareFolder>,
    job: impl FnOnce(&ShareFolder) -> T + Send + 'static,
) -> Option<T> {
    let folder = Arc::clone(folder);
    match tokio::task::spawn_blocking(move || job(&folder)).await {
        Ok(answer) => Some(answer),
        Err(e) => {
            error!(target: LOG_TARGET, "Reading the GVFS shares didn't finish: {e}");
            None
        }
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
    /// `gvfs_shares::read`, except where a test stands in for a frozen `gvfsd-fuse`.
    read: fn(&str) -> Option<BTreeSet<String>>,
    known: Mutex<BTreeSet<String>>,
}

impl ShareFolder {
    fn new(dir: String) -> Self {
        Self {
            dir,
            read: crate::volumes::gvfs_shares::read,
            known: Mutex::new(BTreeSet::new()),
        }
    }

    /// Records what's mounted now, telling nobody.
    fn take_stock(&self) {
        if let Some(current) = self.read() {
            debug!(target: LOG_TARGET, "Initial GVFS SMB mounts: {} entries", current.len());
            let mut known = self.known.lock_ignore_poison();
            crate::volumes::gvfs_shares::note_listed(&current);
            *known = current;
        }
    }

    /// Registers the shares that came since the last read, drops the ones that went, and
    /// tells the frontend. Answers the ones that came.
    ///
    /// ❗ Reads before it locks: a frozen `gvfsd-fuse` never answers, and everyone after `known`
    /// ([`drop_if_gone`](Self::drop_if_gone), one blocking thread per connection made) would pile
    /// up behind it.
    fn look(&self) -> Vec<String> {
        let Some(current) = self.read() else {
            return Vec::new();
        };
        let mut known = self.known.lock_ignore_poison();
        crate::volumes::gvfs_shares::note_listed(&current);
        if current == *known {
            return Vec::new();
        }
        let came: Vec<String> = current.difference(&known).cloned().collect();
        for path in &came {
            debug!(target: LOG_TARGET, "GVFS SMB share mounted: {}", LogPrivate::dir_path(path));
            emit_volume_mounted(path);
        }
        for path in known.difference(&current) {
            debug!(target: LOG_TARGET, "GVFS SMB share unmounted: {}", LogPrivate::dir_path(path));
            // GVFS keeps a share whose server went quiet, so one that left was unmounted.
            crate::volume_broadcast::departures::system_asked(path);
            emit_volume_unmounted(path);
        }
        *known = current;
        crate::volume_broadcast::emit_volumes_changed();
        came
    }

    /// Lets go of the share at `path` when it unmounted while a direct connection to it was
    /// being made: [`look`](Self::look) has dropped it by then, and the connection put it back.
    fn drop_if_gone(&self, path: &str) {
        // Held to the end, so a `look` can't bring the share back in between.
        let known = self.known.lock_ignore_poison();
        let is_registered = || get_volume_manager().find_by_root(crate::volumes::os_mount_path(path));
        if known.contains(path) || is_registered().is_none() {
            return;
        }
        debug!(
            target: LOG_TARGET,
            "GVFS SMB share unmounted while Cmdr was connecting to it: {}",
            LogPrivate::dir_path(path)
        );
        emit_volume_unmounted(path);
        crate::volume_broadcast::emit_volumes_changed();
    }

    fn read(&self) -> Option<BTreeSet<String>> {
        (self.read)(&self.dir)
    }
}

#[cfg(test)]
#[path = "gvfs_watcher_test.rs"]
mod tests;
