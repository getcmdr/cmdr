//! Volume mount/unmount watcher for Linux.
//!
//! Two watchers run concurrently:
//! - The mount table: a dedicated thread `poll()`s `/proc/self/mounts` for the kernel's
//!   change signal and re-reads `/proc/mounts` only when it wakes.
//! - GVFS SMB shares, which never appear in `/proc/mounts`: `gvfs_watcher.rs` hears about
//!   them from GVFS's mount tracker.
//!
//! Both diff against known state and emit `volume-mounted` / `volume-unmounted`
//! Tauri events. Also registers/unregisters volumes with the global `VolumeManager`.

use crate::ignore_poison::IgnorePoison;
use crate::volume_broadcast::{VolumeMounted, departures};
use cmdr_fs::log_private::LogPrivate;
use cmdr_local::linux_mounts::{self, MountEntry};
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use tauri::AppHandle;
use tauri_specta::Event as _;

/// The target these lines have always had: filters and past reports know it.
const LOG_TARGET: &str = "cmdr_lib::volumes::platform::imp::watcher";

/// The mount table the watcher diffs.
const PROC_MOUNTS: &str = "/proc/mounts";

/// The file whose `poll()` reports a mount-table change: `POLLPRI | POLLERR` once per
/// change in this process's mount namespace, and nothing in between.
const MOUNT_CHANGE_SIGNAL: &str = "/proc/self/mounts";

/// Global app handle for emitting events from the watcher.
static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

/// The watch on the mount table, kept until [`stop_volume_watcher`].
static WATCHER: Mutex<Option<MountTableWatch>> = Mutex::new(None);

/// Known mount points mapped to their filesystem type, for diffing.
static KNOWN_MOUNTS: OnceLock<Mutex<HashMap<String, RealMount>>> = OnceLock::new();

/// Start watching for volume mount/unmount events.
/// Call this once during app setup.
pub fn start_volume_watcher(app: &AppHandle) {
    if APP_HANDLE.set(app.clone()).is_err() {
        debug!(target: LOG_TARGET, "Linux volume watcher already initialized");
        return;
    }

    // Discovery read the same table at startup, so if it couldn't, the app knows no
    // attached volume either, and starting from nothing keeps the two in step: the
    // first readable check reports them as mounted.
    let initial = get_real_mounts().unwrap_or_default();
    let known = KNOWN_MOUNTS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = known.lock_ignore_poison();
    *guard = initial;
    debug!(target: LOG_TARGET, "Initial Linux mounts: {} entries", guard.len());
    drop(guard);

    info!(target: LOG_TARGET, "Starting Linux volume watcher on {MOUNT_CHANGE_SIGNAL}");

    match start_mount_table_watch(check_for_mount_changes) {
        Ok(watch) => {
            *WATCHER.lock_ignore_poison() = Some(watch);
            info!(target: LOG_TARGET, "Linux volume watcher started successfully");
        }
        Err(e) => error!(target: LOG_TARGET, "{e}"),
    }

    super::gvfs_watcher::start_gvfs_watcher();
}

/// Stops both mount watchers, waiting for the mount-table thread to finish. Idempotent.
pub fn stop_volume_watcher() {
    super::gvfs_watcher::stop_gvfs_watcher();
    // Taken out of its lock before dropping: the mount-table watch joins its thread.
    let watch = WATCHER.lock_ignore_poison().take();
    drop(watch);
}

/// A running watch on the mount table. Dropping it stops the thread and waits for it.
struct MountTableWatch {
    /// Closing this end hangs up the thread's end, which is the thread's stop signal.
    stop: Option<UnixStream>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for MountTableWatch {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            error!(target: LOG_TARGET, "The mount table watch thread panicked");
        }
    }
}

/// Starts watching the mount table on its own thread, calling `on_change` after each change.
///
/// ❌ Never inotify `/proc/mounts` instead: a mount raises no inotify event there, but every
/// open does, and the handler's own read is an open, so the watch feeds itself.
/// `volume_lifecycle/DETAILS.md` § "Linux: watching the mount table".
fn start_mount_table_watch(on_change: impl Fn() + Send + 'static) -> Result<MountTableWatch, String> {
    let table = File::open(MOUNT_CHANGE_SIGNAL).map_err(|e| format!("Failed to open {MOUNT_CHANGE_SIGNAL}: {e}"))?;
    let (stop, stop_signal) =
        UnixStream::pair().map_err(|e| format!("Failed to create the mount table watch's stop signal: {e}"))?;
    let thread = std::thread::Builder::new()
        .name("mount-table-watch".to_string())
        .spawn(move || watch_mount_table(&table, &stop_signal, &on_change))
        .map_err(|e| format!("Failed to start the mount table watch thread: {e}"))?;
    Ok(MountTableWatch {
        stop: Some(stop),
        thread: Some(thread),
    })
}

/// Blocks in `poll()` until the mount table changes or `stop_signal` hangs up, and calls
/// `on_change` after each change.
///
/// Returns, logged, on any `poll` failure but `EINTR` and on a hung-up or invalid table
/// descriptor. Both descriptors are owned for the thread's whole life, so neither is a
/// transient state, and retrying either in a loop would spin.
fn watch_mount_table(table: &File, stop_signal: &UnixStream, on_change: &dyn Fn()) {
    loop {
        let mut fds = [
            libc::pollfd {
                fd: table.as_raw_fd(),
                events: libc::POLLPRI,
                revents: 0,
            },
            libc::pollfd {
                fd: stop_signal.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: `fds` is a live, correctly-typed `pollfd` array whose length is passed as
        // `nfds`, and both descriptors are borrowed from `table` and `stop_signal`, which
        // outlive the call.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            error!(target: LOG_TARGET, "The mount table watch stopped: poll failed: {err}");
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        let table_events = fds[0].revents;
        if table_events & (libc::POLLHUP | libc::POLLNVAL) != 0 {
            error!(target: LOG_TARGET, "The mount table watch stopped: {MOUNT_CHANGE_SIGNAL} reported poll events {table_events:#x}");
            return;
        }
        if table_events & (libc::POLLPRI | libc::POLLERR) != 0 {
            on_change();
        }
    }
}

/// What one read of the mount table changed against `known`, and the state to keep.
#[derive(Debug, PartialEq)]
struct MountChanges {
    mounted: Vec<String>,
    unmounted: Vec<String>,
    current: HashMap<String, RealMount>,
}

/// What the watch keeps about a real mount.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RealMount {
    fstype: String,
    /// The mount table's source column: `/dev/sdb1`, `//server/share`, a FUSE daemon's name.
    device: String,
}

/// Whether the mount from `device` left because somebody unmounted it, ❌ not because the disk under
/// it was pulled: a pulled disk takes its device node along, and the kernel lets go of a mount with
/// no node (a share, a FUSE daemon) for nobody but an unmount.
fn was_unmounted(device: &str) -> bool {
    !device.starts_with("/dev/") || Path::new(device).exists()
}

/// Reads the mount table at `mounts_file` and diffs its real mounts against `known`.
///
/// `None` when the table can't be read: unknown, ❌ never "every volume unmounted".
fn check_mount_table(known: &HashMap<String, RealMount>, mounts_file: &Path) -> Option<MountChanges> {
    let current = real_mounts(linux_mounts::read_mount_table(mounts_file)?);
    let mounted = current
        .keys()
        .filter(|path| !known.contains_key(*path))
        .cloned()
        .collect();
    let unmounted = known
        .keys()
        .filter(|path| !current.contains_key(*path))
        .cloned()
        .collect();
    Some(MountChanges {
        mounted,
        unmounted,
        current,
    })
}

/// Diff current mounts against known state and emit events.
fn check_for_mount_changes() {
    let Some(known) = KNOWN_MOUNTS.get() else {
        return;
    };
    let mut known_guard = known.lock_ignore_poison();
    let Some(changes) = check_mount_table(&known_guard, Path::new(PROC_MOUNTS)) else {
        return;
    };

    for path in &changes.mounted {
        debug!(target: LOG_TARGET, "Volume mounted: {}", LogPrivate::dir_path(path));
        emit_volume_mounted(path);
    }
    for path in &changes.unmounted {
        debug!(target: LOG_TARGET, "Volume unmounted: {}", LogPrivate::dir_path(path));
        if known_guard.get(path).is_some_and(|mount| was_unmounted(&mount.device)) {
            departures::system_asked(path);
        }
        emit_volume_unmounted(path);
    }
    let changed = !changes.mounted.is_empty() || !changes.unmounted.is_empty();
    *known_guard = changes.current;

    // Broadcast updated volume list to frontend
    if changed {
        crate::volume_broadcast::emit_volumes_changed();
    }
    // A CIFS share's server joins the Servers list the moment it mounts, whoever mounted
    // it (the mount table and the stores only, no network). Off this thread: it reads
    // and maybe writes the store file.
    if !changes.mounted.is_empty() {
        std::thread::spawn(|| {
            crate::network::manual_servers::remember_mounted_servers(
                crate::network_host::network().data_dir.as_deref(),
                &*crate::network_host::network().live.news,
            )
        });
    }
}

/// Build a map of real (non-virtual) mount points from /proc/mounts, or `None` when it
/// can't be read.
fn get_real_mounts() -> Option<HashMap<String, RealMount>> {
    linux_mounts::parse_proc_mounts().map(real_mounts)
}

/// The real (non-virtual) mounts in `entries`, by mount point.
fn real_mounts(entries: Vec<MountEntry>) -> HashMap<String, RealMount> {
    let virtual_types: &[&str] = &[
        "proc",
        "sysfs",
        "devpts",
        "tmpfs",
        "cgroup",
        "cgroup2",
        "devtmpfs",
        "hugetlbfs",
        "mqueue",
        "debugfs",
        "tracefs",
        "securityfs",
        "pstore",
        "configfs",
        "fusectl",
        "binfmt_misc",
        "autofs",
        "efivarfs",
        "ramfs",
        "rpc_pipefs",
        "nfsd",
        "nsfs",
        "bpf",
    ];

    // Another account's own FUSE mount is never news here: discovery and the
    // registry sweep skip the same rows (`mounts::is_private_to_another_user`).
    let this_user = crate::volumes::this_user();

    entries
        .into_iter()
        .filter(|e| !virtual_types.contains(&e.fstype.as_str()))
        .filter(|e| !crate::volumes::is_private_to_another_user(e, this_user))
        .map(|e| {
            let mount = RealMount {
                fstype: e.fstype,
                device: e.device,
            };
            (e.mountpoint, mount)
        })
        .collect()
}

/// Emit a volume-mounted event and register with VolumeManager.
pub(super) fn emit_volume_mounted(volume_path: &str) {
    register_volume_with_manager(volume_path);
    super::super::note_arrival(volume_path);

    if let Some(app) = APP_HANDLE.get() {
        let payload = VolumeMounted {
            volume_path: volume_path.to_string(),
        };
        if let Err(e) = payload.emit(app) {
            error!(target: LOG_TARGET, "Failed to emit volume-mounted event: {}", e);
        } else {
            debug!(target: LOG_TARGET, "Emitted volume-mounted for {}", LogPrivate::dir_path(volume_path));
        }
    }
}

/// Emit a volume-unmounted event and unregister from VolumeManager.
pub(super) fn emit_volume_unmounted(volume_path: &str) {
    let Unmounted { gone, served } = unregister_volume_from_manager(volume_path);
    let gone_id = gone.then(|| served.clone()).flatten();
    crate::volume_broadcast::emit_volume_left(volume_path, gone_id, served.as_deref());
}

/// What an unmount meant for the volume that was mounted there.
#[derive(Debug, PartialEq, Eq)]
struct Unmounted {
    /// The volume itself is gone, ❌ not just one of its mounts.
    gone: bool,
    /// The volume that was mounted there, `None` when none was registered.
    served: Option<String>,
}

/// Register a volume with the global VolumeManager.
fn register_volume_with_manager(volume_path: &str) {
    use crate::volume_registry::get_volume_manager;

    let volume_id = crate::volumes::volume_id_for_mount(volume_path);

    // For GVFS SMB shares, extract the share name instead of the raw dirname
    let name = if let Some(dirname) = crate::volumes::os_mount_path(volume_path)
        .file_name()
        .and_then(|n| n.to_str())
    {
        if let Some(gvfs) = crate::volumes::parse_gvfs_smb_dirname(dirname) {
            gvfs.share
        } else {
            dirname.to_string()
        }
    } else {
        "Unknown".to_string()
    };

    let mount = crate::volumes::mount_class_at(crate::volumes::os_mount_path(volume_path));
    let Some(volume) = crate::network::smb_mount_gate::mount_volume(
        &name,
        crate::volumes::os_mount_path(volume_path),
        mount,
        &crate::network_host::network().host,
        &crate::network_host::network().live,
    ) else {
        return;
    };
    // ❌ Never `register`: the share's direct session may already serve this root (Cmdr's own
    // mounts are heard here too), and that would put the slow mount back in its place.
    if get_volume_manager().register_if_absent(&volume_id, volume) {
        debug!(
            target: LOG_TARGET,
            "Registered mounted volume: {} -> {}",
            volume_id,
            LogPrivate::dir_path(volume_path)
        );
    }
}

/// Drop a gone mount root from the volume that owned it.
///
/// Keyed by root (which works even after the mount is gone, when
/// `volume_id_for_mount`'s SMB branch can no longer recover the right ID), and
/// it unregisters only when that was the volume's LAST mount: one CIFS share can
/// be mounted at two paths and both derive one ID. A root no entry claims takes
/// nothing with it.
///
/// `volume-unmounted` names the volume only when it's gone itself: with the path alone, only a pane
/// under it moves (the volume may still serve from another root).
fn unregister_volume_from_manager(volume_path: &str) -> Unmounted {
    use crate::volume_registry::{RootRemoval, get_volume_manager};

    let manager = get_volume_manager();
    let stays = |id: &str| Unmounted {
        gone: false,
        served: Some(id.to_string()),
    };
    match manager.remove_root(crate::volumes::os_mount_path(volume_path)) {
        RootRemoval::Unregistered { id, volume } => {
            volume.on_unmount();
            // The frontend retires a slow-connection notice about this share now, so
            // its server's next genuine fallback has to be news again.
            crate::network::os_mount_notice::forget_unmounted_volume(id.as_str());
            debug!(target: LOG_TARGET, "Unregistered volume: {} ({})", id, LogPrivate::dir_path(volume_path));
            Unmounted {
                gone: true,
                served: Some(id.into_unswept()),
            }
        }
        RootRemoval::Promoted { id, new_root } => {
            info!(
                target: LOG_TARGET,
                "{volume_path} unmounted, but volume {id} is still mounted at {}; promoted it to that root.",
                LogPrivate::dir_path(&new_root),
                volume_path = LogPrivate::dir_path(volume_path),
            );
            stays(id.as_str())
        }
        RootRemoval::ActiveRootStranded { id } => {
            warn!(
                target: LOG_TARGET,
                "{volume_path} unmounted and volume {id} can't move to one of its other mounts, so it stays there.",
                volume_path = LogPrivate::dir_path(volume_path),
            );
            stays(id.as_str())
        }
        RootRemoval::SiblingDropped { id } => {
            debug!(
                target: LOG_TARGET,
                "{volume_path} unmounted; volume {id} still serves from its active root",
                volume_path = LogPrivate::dir_path(volume_path),
            );
            stays(id.as_str())
        }
        // ❌ Never `unregister` by the ID derived from the path: a GVFS folder's name still
        // gives the share's ID, and the share may be serving from its other mount.
        RootRemoval::Unknown => {
            debug!(
                target: LOG_TARGET,
                "{volume_path} unmounted; no volume was registered there",
                volume_path = LogPrivate::dir_path(volume_path),
            );
            Unmounted {
                gone: false,
                served: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{TestDir, wait_until};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn test_volume_event_payload_serialization() {
        let payload = VolumeMounted {
            volume_path: "/mnt/usb".to_string(),
        };
        let json = serde_json::to_string(&payload).unwrap();
        assert!(json.contains("volumePath"));
        assert!(json.contains("/mnt/usb"));
    }

    #[test]
    fn test_get_real_mounts_filters_virtual() {
        let mounts = get_real_mounts().expect("the test process can read its own mount table");
        // Should not contain virtual fs mount points
        for (path, RealMount { fstype, .. }) in &mounts {
            assert_ne!(fstype, "proc", "Should filter proc at {}", path);
            assert_ne!(fstype, "sysfs", "Should filter sysfs at {}", path);
            assert_ne!(fstype, "tmpfs", "Should filter tmpfs at {}", path);
        }
    }

    /// Another account's FUSE mount coming or going changes nothing this account
    /// can use, so the diff never sees it and no event fires.
    #[test]
    fn another_accounts_fuse_mount_is_no_mount_change() {
        let me = crate::volumes::this_user();
        let someone_else = me.wrapping_add(1);
        let table = linux_mounts::parse_proc_mounts_from_content(&format!(
            "\
/dev/sda1 / ext4 rw,relatime 0 0
pcloud /home/test_user_6/pCloudDrive fuse.pcloud rw,relatime,user_id={me},group_id={me} 0 0
pcloud /home/rin/pCloudDrive fuse.pcloud rw,relatime,user_id={someone_else},group_id={someone_else} 0 0
"
        ));
        let mut watched: Vec<String> = real_mounts(table).into_keys().collect();
        watched.sort();
        assert_eq!(watched, ["/", "/home/test_user_6/pCloudDrive"]);
    }

    /// Cmdr's own mount of a share is heard here too, and by the time it is, the direct
    /// connection may already serve it: hearing of the mount must not put the slow one back.
    #[test]
    fn hearing_of_a_mount_keeps_the_session_already_serving_it() {
        use crate::volume_registry::get_volume_manager;
        use crate::volume_registry::test_support::{RetiringVolume, TestVolumeRegistration};
        use cmdr_fs::volume::Volume;

        let path = "/run/user/1000/gvfs/smb-share:server=testnas.local,share=already-direct";
        let id = crate::volumes::volume_id_for_mount(path);
        let (direct, _) = RetiringVolume::at(path);
        let direct: Arc<dyn Volume> = direct;
        let _registered = TestVolumeRegistration::install(id.as_str(), Arc::clone(&direct));

        register_volume_with_manager(path);

        let serving = get_volume_manager().get(&id).expect("the share is still registered");
        assert!(Arc::ptr_eq(&serving, &direct), "the direct session was replaced");
    }

    /// A share mounted twice (as a guest and as an account) is one volume, and at launch only
    /// one of its mounts is registered. The other one going is no news about the volume.
    #[test]
    fn an_unregistered_second_mount_going_leaves_the_share_registered() {
        use crate::volume_registry::get_volume_manager;
        use crate::volume_registry::test_support::{RetiringVolume, TestVolumeRegistration};

        let as_guest = "/run/user/1000/gvfs/smb-share:server=testnas.local,share=mounted-twice";
        let as_account = "/run/user/1000/gvfs/smb-share:server=testnas.local,share=mounted-twice,user=test_user_1";
        let id = crate::volumes::volume_id_for_mount(as_guest);
        assert_eq!(id, crate::volumes::volume_id_for_mount(as_account), "one share, one id");
        let (volume, is_retired) = RetiringVolume::at(as_guest);
        let _registered = TestVolumeRegistration::install(id.as_str(), volume);

        assert!(!unregister_volume_from_manager(as_account).gone);

        assert!(get_volume_manager().get(&id).is_some(), "still mounted as a guest");
        assert!(!is_retired());
    }

    /// Regression anchor for the self-feeding watch: an inotify watch on
    /// `/proc/mounts` wakes on every OPEN of the file, and the handler's own read
    /// is an open, so it re-checked about a thousand times a second forever.
    #[test]
    fn watching_the_mount_table_doesnt_wake_itself() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let watch = start_mount_table_watch({
            let wakes = Arc::clone(&wakes);
            move || {
                wakes.fetch_add(1, Ordering::SeqCst);
                // What the real handler does on every wake: read the table.
                let _ = linux_mounts::parse_proc_mounts();
            }
        })
        .expect("the mount table is watchable on Linux");

        // Somebody else reading the table isn't a mount change either.
        let _ = linux_mounts::parse_proc_mounts();
        // allowed-test-sleep: a negative assertion over a window; nothing should wake the watch in it
        std::thread::sleep(Duration::from_millis(500));
        let seen = wakes.load(Ordering::SeqCst);
        drop(watch);

        // allowed-pluralize-noun: the message only prints when seen > 1, so "times" is always plural
        assert!(seen <= 1, "the watch woke {seen} times in 500 ms with no mount change");
    }

    #[test]
    fn an_unreadable_mount_table_reports_no_changes() {
        let known = real_mounts(linux_mounts::parse_proc_mounts_from_content(
            "/dev/sda1 / ext4 rw,relatime 0 0\n",
        ));
        let changes = check_mount_table(&known, Path::new("/proc/self/no-such-mount-table"));
        assert_eq!(
            changes, None,
            "an unreadable table must never read as every volume unmounted"
        );
    }

    /// A stick pulled out takes its `/dev` node along; one unmounted from a file manager or a
    /// terminal keeps it, and a share never had one.
    #[test]
    fn only_a_mount_whose_device_went_left_by_itself() {
        let dir = TestDir::new("mount-device-node");
        assert!(!was_unmounted("/dev/cmdr-test-no-such-disk1"), "the disk is gone");
        assert!(was_unmounted("/dev/null"), "the device is still there");
        assert!(was_unmounted("//testnas.local/media"));
        assert!(was_unmounted("pcloud"));
        assert!(was_unmounted(&dir.join("disk.img").to_string_lossy()));
    }

    #[test]
    fn dropping_the_watch_stops_its_thread() {
        let watch = start_mount_table_watch(|| {}).expect("the mount table is watchable on Linux");
        let stopped = Arc::new(AtomicBool::new(false));
        std::thread::spawn({
            let stopped = Arc::clone(&stopped);
            move || {
                drop(watch);
                stopped.store(true, Ordering::SeqCst);
            }
        });
        wait_until(Duration::from_secs(2), "the mount table watch thread to stop", || {
            stopped.load(Ordering::SeqCst)
        });
    }

    #[test]
    #[ignore = "mounts a tmpfs, so it needs CAP_SYS_ADMIN: run it in a privileged Linux container with --run-ignored=ignored-only"]
    fn a_real_mount_wakes_the_watch() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = TestDir::new("mount-table-watch");
        let target = CString::new(dir.as_os_str().as_bytes()).expect("a temp dir path has no NUL byte");
        let wakes = Arc::new(AtomicUsize::new(0));
        let watch = start_mount_table_watch({
            let wakes = Arc::clone(&wakes);
            move || {
                wakes.fetch_add(1, Ordering::SeqCst);
            }
        })
        .expect("the mount table is watchable on Linux");

        // SAFETY: every pointer is a NUL-terminated C string that lives for the call, and
        // tmpfs takes no mount data, so `data` is null.
        let mounted = unsafe {
            libc::mount(
                c"none".as_ptr(),
                target.as_ptr(),
                c"tmpfs".as_ptr(),
                0,
                std::ptr::null(),
            )
        };
        assert_eq!(mounted, 0, "mounting a tmpfs: {}", io::Error::last_os_error());
        wait_until(Duration::from_secs(2), "the watch to see the new mount", || {
            wakes.load(Ordering::SeqCst) >= 1
        });

        // SAFETY: `target` is the NUL-terminated path mounted above.
        unsafe { libc::umount(target.as_ptr()) };
        drop(watch);
    }
}
