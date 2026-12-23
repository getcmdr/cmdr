use super::*;
use crate::file_system::volume::manager::test_support::{RetiringVolume, TestVolumeRegistration};
use crate::test_support::{TestDir, wait_until_async};
use std::cell::RefCell;
use std::fs;
use tokio::sync::mpsc;
use tokio::time::Instant;

const SHARE: &str = "smb-share:server=testnas.local,share=public";
const OTHER_SHARE: &str = "smb-share:server=testnas.local,share=private,user=test_user_1";

/// A stand-in for `/run/user/<uid>/gvfs`, and the path of a share in it.
fn gvfs_dir(label: &str) -> (TestDir, ShareFolder) {
    let dir = TestDir::new(label);
    let folder = ShareFolder::new(dir.to_str().expect("a scratch path is Unicode").to_string());
    (dir, folder)
}

fn share_path(folder: &ShareFolder, share: &str) -> String {
    format!("{}/{share}", folder.dir)
}

/// #348: a share unmounted outside Cmdr stayed registered, direct session and all, which
/// hid its saved row and made a favorite on it read as forgotten.
#[test]
fn a_share_whose_folder_went_leaves_the_registry() {
    let (dir, folder) = gvfs_dir("gvfs-unmount");
    fs::create_dir(dir.join(SHARE)).unwrap();
    fs::create_dir(dir.join(OTHER_SHARE)).unwrap();
    let (gone_path, stays_path) = (share_path(&folder, SHARE), share_path(&folder, OTHER_SHARE));
    let (gone, gone_is_retired) = RetiringVolume::at(&gone_path);
    let (stays, stays_is_retired) = RetiringVolume::at(&stays_path);
    let _gone = TestVolumeRegistration::install("test-gvfs-unmount-gone", gone);
    let _stays = TestVolumeRegistration::install("test-gvfs-unmount-stays", stays);
    folder.take_stock();

    fs::remove_dir(dir.join(SHARE)).unwrap();
    folder.look();

    assert!(get_volume_manager().get("test-gvfs-unmount-gone").is_none());
    assert!(gone_is_retired());
    assert!(get_volume_manager().get("test-gvfs-unmount-stays").is_some());
    assert!(!stays_is_retired());
}

/// A share mounted after startup has to enter the known set, or its unmount goes unseen.
#[test]
fn a_share_mounted_later_is_registered_and_its_unmount_noticed() {
    let (dir, folder) = gvfs_dir("gvfs-mount-later");
    let path = share_path(&folder, SHARE);
    let id = crate::volumes::volume_id_for_mount(&path);
    folder.take_stock();

    fs::create_dir(dir.join(SHARE)).unwrap();
    folder.look();
    assert!(
        get_volume_manager().get(id.as_str()).is_some(),
        "the new share is registered"
    );

    fs::remove_dir(dir.join(SHARE)).unwrap();
    folder.look();
    assert!(
        get_volume_manager().get(id.as_str()).is_none(),
        "and gone with its folder"
    );
}

/// Only a share that came gets a direct connection, one that comes back included: a copy
/// that was running when it went is waiting for exactly that.
#[test]
fn a_look_answers_the_shares_that_came() {
    let (dir, folder) = gvfs_dir("gvfs-came");
    fs::create_dir(dir.join(OTHER_SHARE)).unwrap();
    folder.take_stock();
    assert!(folder.look().is_empty(), "there at startup");
    let path = share_path(&folder, SHARE);

    fs::create_dir(dir.join(SHARE)).unwrap();
    assert_eq!(folder.look(), std::slice::from_ref(&path));
    assert!(folder.look().is_empty(), "already told");

    fs::remove_dir(dir.join(SHARE)).unwrap();
    assert!(folder.look().is_empty(), "gone is no arrival");
    fs::create_dir(dir.join(SHARE)).unwrap();
    assert_eq!(folder.look(), [path]);
}

/// A mount and an unmount close together: the direct connection the mount started lands
/// after the unmount, and would keep a gone share registered for good.
#[test]
fn a_connection_that_lands_after_the_unmount_is_let_go() {
    let (dir, folder) = gvfs_dir("gvfs-late-connection");
    fs::create_dir(dir.join(OTHER_SHARE)).unwrap();
    folder.take_stock();
    let (gone_path, stays_path) = (share_path(&folder, SHARE), share_path(&folder, OTHER_SHARE));
    let (late, late_is_retired) = RetiringVolume::at(&gone_path);
    let (stays, stays_is_retired) = RetiringVolume::at(&stays_path);
    let _late = TestVolumeRegistration::install("test-gvfs-late-gone", late);
    let _stays = TestVolumeRegistration::install("test-gvfs-late-stays", stays);

    folder.drop_if_gone(&gone_path);
    folder.drop_if_gone(&stays_path);

    assert!(get_volume_manager().get("test-gvfs-late-gone").is_none());
    assert!(late_is_retired());
    assert!(get_volume_manager().get("test-gvfs-late-stays").is_some());
    assert!(!stays_is_retired());
}

#[test]
fn only_smb_share_folders_count() {
    let (dir, folder) = gvfs_dir("gvfs-other-backends");
    fs::create_dir(dir.join(SHARE)).unwrap();
    fs::create_dir(dir.join("sftp:host=testnas.local")).unwrap();
    assert_eq!(folder.read(), Some(HashSet::from([share_path(&folder, SHARE)])));
}

#[test]
fn a_gvfs_that_never_started_has_no_shares() {
    let (dir, _) = gvfs_dir("gvfs-absent");
    let folder = ShareFolder::new(dir.join("gvfs").to_str().unwrap().to_string());
    assert_eq!(folder.read(), Some(HashSet::new()));
}

#[test]
fn an_unreadable_folder_unmounts_nothing() {
    let dir = TestDir::new("gvfs-unreadable");
    let gvfs = dir.join("gvfs");
    fs::create_dir_all(gvfs.join(SHARE)).unwrap();
    let folder = ShareFolder::new(gvfs.to_str().unwrap().to_string());
    folder.take_stock();
    let path = share_path(&folder, SHARE);
    let (volume, is_retired) = RetiringVolume::at(&path);
    let _registered = TestVolumeRegistration::install("test-gvfs-unreadable", volume);

    // Not a folder any more, so listing it is refused with something other than "not found".
    fs::remove_dir(gvfs.join(SHARE)).unwrap();
    fs::remove_dir(&gvfs).unwrap();
    fs::write(&gvfs, b"").unwrap();
    folder.look();

    assert!(get_volume_manager().get("test-gvfs-unreadable").is_some());
    assert!(!is_retired());
    assert_eq!(folder.known.lock_ignore_poison().len(), 1, "the share is still known");
}

/// Runs the loop against `script`, which sends signals, and answers when it looked, in
/// milliseconds since the start.
async fn looks_during<Script: Future<Output = ()>>(
    script: impl FnOnce(mpsc::UnboundedSender<()>) -> Script,
) -> Vec<u128> {
    let (signal, mut signals) = mpsc::unbounded_channel();
    let started = Instant::now();
    let looks = RefCell::new(Vec::new());
    let watching = look_after_signals(futures_util::stream::poll_fn(move |cx| signals.poll_recv(cx)), || {
        looks.borrow_mut().push(started.elapsed().as_millis());
        std::future::ready(())
    });
    tokio::join!(watching, script(signal));
    looks.into_inner()
}

/// Moves the paused clock on, firing every timer due on the way.
async fn clock_moves(by: Duration) {
    // allowed-test-sleep: the clock is paused, so this takes no real time
    tokio::time::sleep(by).await;
}

#[tokio::test(start_paused = true)]
async fn it_looks_at_once_and_twice_more_for_a_folder_that_lags_the_signal() {
    let looks = looks_during(|signal| async move {
        clock_moves(Duration::from_secs(10)).await;
        signal.send(()).unwrap();
        clock_moves(Duration::from_secs(10)).await;
    })
    .await;
    // The first round is for what changed while subscribing.
    assert_eq!(looks[..6], [0, 250, 1250, 10_000, 10_250, 11_250]);
}

#[tokio::test(start_paused = true)]
async fn a_burst_costs_one_round_counted_from_its_last_signal() {
    let looks = looks_during(|signal| async move {
        clock_moves(Duration::from_secs(10)).await;
        signal.send(()).unwrap();
        signal.send(()).unwrap();
        clock_moves(Duration::from_millis(400)).await;
        signal.send(()).unwrap();
        clock_moves(Duration::from_secs(10)).await;
    })
    .await;
    assert_eq!(looks[3..8], [10_000, 10_250, 10_400, 10_650, 11_650]);
}

/// `gvfsd` leaves with the bus, every share with it, and there's no bus left to say so.
#[tokio::test(start_paused = true)]
async fn a_bus_that_closes_gets_a_last_round() {
    let looks = looks_during(|signal| async move {
        clock_moves(Duration::from_secs(10)).await;
        drop(signal);
    })
    .await;
    assert_eq!(looks[3..], [10_000, 10_250, 11_250]);
}

/// Runs the watch over subscriptions that answer in the order `made`, `true` for one whose
/// bus closes right away, and answers when it subscribed and how it ended.
async fn subscribed_during(made: Vec<bool>) -> (Vec<u128>, Result<(), &'static str>) {
    let started = Instant::now();
    let tries = RefCell::new(Vec::new());
    let mut made = made.into_iter();
    let ended = keep_watching(
        || {
            tries.borrow_mut().push(started.elapsed().as_millis());
            let answers = made.next().unwrap_or(false);
            std::future::ready(if answers {
                Ok(futures_util::stream::empty())
            } else {
                Err("no bus")
            })
        },
        || std::future::ready(()),
    )
    .await;
    (tries.into_inner(), ended)
}

#[tokio::test(start_paused = true)]
async fn no_bus_to_begin_with_is_asked_once() {
    assert_eq!(subscribed_during(vec![false]).await, (vec![0], Err("no bus")));
}

#[tokio::test(start_paused = true)]
async fn a_bus_that_restarts_is_subscribed_to_again() {
    let (tries, ended) = subscribed_during(vec![true, false, true]).await;
    assert_eq!(ended, Ok(()));
    // Each closed bus gets its last round (1,250 ms) before the first try.
    assert_eq!(tries[..3], [0, 6_250, 11_250]);
    // The second time it stays closed, and the tries run out.
    assert_eq!(tries.len(), 3 + BUS_RETRIES as usize);
}

/// A real bus, with a stand-in for `gvfsd` on it. Kills the bus when dropped.
struct PrivateBus {
    daemon: std::process::Child,
    address: String,
}

impl PrivateBus {
    fn start() -> Self {
        use std::io::BufRead;
        let mut daemon = std::process::Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("dbus-daemon is installed");
        let mut address = String::new();
        io::BufReader::new(daemon.stdout.take().expect("stdout is piped"))
            .read_line(&mut address)
            .unwrap();
        Self {
            daemon,
            address: address.trim().to_string(),
        }
    }

    fn connect(&self) -> zbus::connection::Builder<'_> {
        zbus::connection::Builder::address(self.address.as_str()).unwrap()
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}

#[tokio::test]
#[ignore = "needs `dbus-daemon`, which the Rust test containers don't carry: run it with --run-ignored=ignored-only where it's installed"]
async fn the_mount_tracker_and_its_daemon_are_heard_on_a_real_bus() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let bus = PrivateBus::start();
    // Subscribed before any `gvfsd` runs, the way an app started at login is.
    let ours = bus.connect().build().await.unwrap();
    let mut signals = mount_signals(&ours).await.unwrap();
    let heard = Arc::new(AtomicUsize::new(0));
    let counting = tokio::spawn({
        let heard = Arc::clone(&heard);
        async move {
            while signals.next().await.is_some() {
                heard.fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    let heard_so_far = |count| {
        let heard = Arc::clone(&heard);
        wait_until_async(Duration::from_secs(5), "the signal to arrive", move || {
            heard.load(Ordering::SeqCst) == count
        })
    };

    let gvfsd = bus.connect().name(TRACKER_NAME).unwrap().build().await.unwrap();
    heard_so_far(1).await;
    for (sent, signal) in ["Mounted", "Unmounted"].into_iter().enumerate() {
        gvfsd
            .emit_signal(None::<&str>, TRACKER_PATH, TRACKER_IFACE, signal, &())
            .await
            .unwrap();
        heard_so_far(sent + 2).await;
    }
    // A crash: the name goes, and no `Unmounted` comes.
    gvfsd.close().await.unwrap();
    heard_so_far(4).await;

    // The bus itself closing ends the signals, which is what asks for a new subscription.
    drop(bus);
    tokio::time::timeout(Duration::from_secs(5), counting)
        .await
        .expect("the signals end with the bus")
        .unwrap();
}
