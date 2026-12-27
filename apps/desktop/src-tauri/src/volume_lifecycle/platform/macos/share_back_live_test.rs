//! Opening a dropped share again, on real macOS mounts of the Docker SMB fixtures (#2413): the
//! app's own engine and registry, DiskArbitration's asks, and a proxy of the test's own for the
//! network that goes away. The rules without a mount: `crates/cmdr-network/src/smb_share_back_test.rs`.
//!
//! `NSWorkspace` posts to a main run loop a test doesn't have, so each test hands the unmount to
//! the handler itself.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::{
    CollectorEventSink, app_path_of, copy_between_volumes, pause_write_operation, resume_write_operation,
};
use cmdr_operations::{ConflictResolution, OperationEventSink, Operations, VolumeCopyConfig};
use cmdr_smb::volume::SmbVolume;
use tokio_util::sync::CancellationToken;

use super::super::lifecycle::handle_volume_unmounted;
use crate::test_support::{TestDir, wait_until_async};
use crate::volume_broadcast::departures;
use crate::volume_registry::get_volume_manager;
use cmdr_network::os_mount::mount_share;
use cmdr_network::os_mount_notice::FallbackNotice;
use cmdr_network::smb_upgrade::MountToUpgrade;
use cmdr_network::testing::{NetfsFixtureLock, learn_top_folder};
use cmdr_network::{smb_share_back, smb_upgrade};

#[path = "../../../../../../../crates/cmdr-operations/tests/backend_suites/outage_proxy_test_support.rs"]
#[expect(dead_code, reason = "shared with the engine's suite, which reads more of it")]
mod outage_proxy;
use outage_proxy::OutageProxy;

/// ❗ Not `localhost`: see `NetfsFixtureLock`.
const HOST: &str = "127.0.0.1";
const WAIT: Duration = Duration::from_secs(45);
const FILES: usize = 4;
const FILE_BYTES: usize = 16 * 1024 * 1024;

fn fixture_port(variable: &str, default: u16) -> u16 {
    std::env::var(variable)
        .ok()
        .and_then(|port| port.parse().ok())
        .unwrap_or(default)
}

/// A fixture share, mounted by macOS through a proxy, with Cmdr's direct session on it.
struct MountedShare {
    proxy: OutageProxy,
    path: String,
    volume_id: VolumeId,
    volume: Arc<dyn Volume>,
}

impl MountedShare {
    async fn new(fixture: u16, share: &str, account: Option<(&str, &str)>) -> Self {
        let proxy = OutageProxy::start(fixture).await;
        let (user, password) = account.unzip();
        let mounted = mount_share(
            HOST.to_string(),
            share.to_string(),
            user.map(str::to_string),
            password.map(str::to_string),
            proxy.port(),
            None,
            &CancellationToken::new(),
        )
        .await
        .expect("the fixture mounts");
        let path = mounted.mount_path;
        let mount = MountToUpgrade {
            server: HOST,
            share,
            mount_path: &path,
            port: proxy.port(),
            username: user,
            password,
        };
        smb_upgrade::register_smb_volume(crate::network_host::network(), mount, FallbackNotice::StayQuiet).await;
        let (volume_id, volume) = get_volume_manager()
            .find_by_root(crate::volumes::os_mount_path(&path))
            .expect("the direct session is registered");
        // The registration does this on a task of its own.
        learn_top_folder(get_volume_manager(), volume_id.clone()).await;
        Self {
            proxy,
            path,
            volume_id,
            volume,
        }
    }

    fn direct(&self) -> &SmbVolume {
        self.volume.as_any().downcast_ref().expect("a direct session")
    }

    /// The network goes, and the mount with it, `when` macOS gets to it: often within milliseconds of
    /// the server hanging up. Where macOS takes its time, the test does what it does later.
    async fn drops(&self, when: MountGoes) {
        self.proxy.cut();
        wait_until_async(WAIT, "the connection to be lost", || {
            self.direct().lost_sign_in(Duration::ZERO).is_some()
        })
        .await;
        if when == MountGoes::OnceTheServerIsBack {
            self.proxy.restore();
            self.volume.attempt_reconnect().await.expect("the server is back");
            assert!(self.direct().lost_sign_in(Duration::ZERO).is_none());
        }
        force_unmount(&self.path);
        assert_eq!(self.mounts(), Vec::<String>::new());
        assert!(!self.somebody_asked(), "a drop is nobody's ask");
        self.hears_of_the_unmount().await;
    }

    fn somebody_asked(&self) -> bool {
        departures::somebody_asked(&[self.volume_id.as_str(), &self.path])
    }

    /// Cmdr's own connection was away for a moment, and the mount never noticed.
    async fn loses_its_connection_and_gets_it_back(&self) {
        self.direct().lose_session_for_test().await;
        self.volume.attempt_reconnect().await.expect("the server is there");
        assert!(self.direct().lost_sign_in(Duration::from_secs(60)).is_some());
    }

    async fn hears_of_the_unmount(&self) {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || handle_volume_unmounted(&path))
            .await
            .expect("the handler runs");
    }

    /// How often this share is mounted.
    fn mounts(&self) -> Vec<String> {
        crate::volumes::smb_mounts()
            .expect("the mount table")
            .into_iter()
            .filter(|(_, info)| info.port == self.proxy.port())
            .map(|(path, _)| path)
            .collect()
    }
}

impl Drop for MountedShare {
    fn drop(&mut self) {
        for path in self.mounts() {
            force_unmount(&path);
        }
        get_volume_manager().unregister(&self.volume_id);
    }
}

/// What a drop does to a mount: it goes with nobody asked.
fn force_unmount(path: &str) {
    let path = std::ffi::CString::new(path).expect("a mount path");
    // SAFETY: `path` is a live NUL-terminated string, a mount this test made.
    unsafe { libc::unmount(path.as_ptr(), libc::MNT_FORCE) };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MountGoes {
    WithTheServer,
    /// Cmdr's own connection is back by then.
    OnceTheServerIsBack,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Copy,
    /// A move over files that are there already: it deletes its originals, and theirs go too.
    MoveOver,
}

fn bytes(file: usize) -> Vec<u8> {
    (0..FILE_BYTES).map(|at| (at / 7 + at / 4096 + file) as u8).collect()
}

/// A transfer of one folder onto the share.
struct Running {
    engine: Operations,
    events: Arc<CollectorEventSink>,
    id: OperationId,
    source: TestDir,
    folder: String,
    /// Where the folder lands, through the mount.
    mounted: std::path::PathBuf,
}

impl Running {
    fn is_over(&self) -> bool {
        !self.events.settled.lock_ignore_poison().is_empty()
    }

    /// Waits until its line says it waits for the share, and whether the person has to open it.
    async fn waits(&self, by_hand: bool) {
        wait_until_async(WAIT, "the transfer to say it waits", || {
            self.engine
                .get_operation_status(&self.id)
                .and_then(|status| status.activity)
                .is_some_and(|activity| activity.reconnecting_volume.is_some() && activity.reopen_by_hand == by_hand)
        })
        .await;
    }
}

/// Starts `work`, and answers once it's under way.
async fn start(work: Work, share: &MountedShare) -> Running {
    let source = TestDir::new("share_back_source");
    let folder = format!("cmdr-share-back-{}", share.proxy.port());
    std::fs::create_dir(source.join(&folder)).expect("a source folder");
    for file in 0..FILES {
        std::fs::write(source.join(&folder).join(format!("{file}.bin")), bytes(file)).expect("a source file");
    }
    let local: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
        "share-back-source",
        &*source,
        crate::volume_host::host(),
    ));
    let engine = crate::operations_host::test_engine();
    let events = Arc::new(CollectorEventSink::new());
    let sink = Arc::clone(&events) as Arc<dyn OperationEventSink>;
    let source_id = test_volume_id("share-back-source");
    let picked = vec![app_path_of(&source.join(&folder))];
    let mounted = crate::volumes::os_mount_path(&share.path).join(&folder);
    let started = match work {
        Work::Copy => {
            copy_between_volumes(
                &engine,
                sink,
                source_id,
                local,
                picked,
                share.volume_id.clone(),
                Arc::clone(&share.volume),
                share.volume.root().to_owned(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await
        }
        Work::MoveOver => {
            std::fs::create_dir(&mounted).expect("the folder on the share");
            for file in 0..FILES {
                std::fs::write(mounted.join(format!("{file}.bin")), b"the old one").expect("an old file");
            }
            get_volume_manager().register(&source_id, local);
            let config = VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Overwrite,
                ..VolumeCopyConfig::default()
            };
            let destination = share.volume.root().wire().into_owned();
            let to = share.volume_id.clone();
            engine
                .start_volume_move(sink, source_id, picked, to, destination, config, Initiator::User, None)
                .await
        }
    }
    .expect("it starts");

    wait_until_async(WAIT, "the copy to be under way", || {
        share.proxy.bytes_to_server() > FILE_BYTES as u64 / 2
    })
    .await;
    Running {
        engine,
        events,
        id: OperationId::from_wire(started.operation_id),
        source,
        folder,
        mounted,
    }
}

/// The whole promise: a transfer onto a share whose server goes away, and whose mount macOS drops
/// for it, finishes by itself once the server answers again, on the same path and whole.
async fn it_carries_on(
    work: Work,
    mount_goes: MountGoes,
    fixture: u16,
    share_name: &str,
    account: Option<(&str, &str)>,
) {
    super::unmount_approver::install_for_app();
    let share = MountedShare::new(fixture, share_name, account).await;
    let running = start(work, &share).await;
    let Running {
        events,
        source,
        folder,
        mounted,
        ..
    } = &running;
    share.drops(mount_goes).await;
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "the drop has to fall into the copy"
    );
    assert!(
        get_volume_manager().get(&share.volume_id).is_none(),
        "nothing serves it"
    );
    if mount_goes == MountGoes::WithTheServer {
        running.waits(false).await;
    }
    if work == Work::MoveOver {
        // Whatever hasn't landed whole is still where it came from.
        let last = source.join(folder).join(format!("{}.bin", FILES - 1));
        assert!(std::fs::read(last).expect("an original") == bytes(FILES - 1));
    }

    share.proxy.restore();
    wait_until_async(WAIT, "the copy to end", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;

    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        events.errors.lock_ignore_poison()
    );
    assert_eq!(
        share.mounts(),
        std::slice::from_ref(&share.path),
        "once, and where it was"
    );
    let landed = mounted;
    for file in 0..FILES {
        let there = std::fs::read(landed.join(format!("{file}.bin"))).expect("the copied file");
        assert!(there == bytes(file), "{file}.bin differs");
    }
    // Nothing half-written stays, under its own name or a staging one.
    // (`._` files are the Mac's own, from the old files this test wrote through the mount.)
    let names: Vec<_> = cmdr_fs::dir_read::read_dir(landed)
        .expect("the folder on the share")
        .map(|row| row.expect("a row").file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with("._"))
        .collect();
    assert_eq!(names.len(), FILES, "{names:?}");
    assert_eq!(
        source.join(folder).exists(),
        work == Work::Copy,
        "a move's originals go, a copy's stay"
    );
    cmdr_fs::dir_read::remove_dir_all(landed).expect("the test's own folder goes");

    // Cmdr opened it once, for that outage. Whoever takes it away now, with the server fine, meant it.
    force_unmount(&share.path);
    share.hears_of_the_unmount().await;
    assert!(
        smb_share_back::reopen(crate::network_host::network(), &share.volume).await,
        "the person's to open"
    );
    assert_eq!(share.mounts(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_copy_as_a_guest_carries_on() {
    let _netfs = NetfsFixtureLock::acquire();
    let fixture = fixture_port("SMB_CONSUMER_GUEST_PORT", 10480);
    it_carries_on(Work::Copy, MountGoes::WithTheServer, fixture, "public", None).await;
}

/// macOS keeps a dead mount until the server answers, and drops it once Cmdr's connection is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_move_carries_on_after_a_late_drop() {
    let _netfs = NetfsFixtureLock::acquire();
    let fixture = fixture_port("SMB_CONSUMER_GUEST_PORT", 10480);
    let late = MountGoes::OnceTheServerIsBack;
    it_carries_on(Work::MoveOver, late, fixture, "public", None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_move_over_older_files_carries_on() {
    let _netfs = NetfsFixtureLock::acquire();
    let fixture = fixture_port("SMB_CONSUMER_GUEST_PORT", 10480);
    it_carries_on(Work::MoveOver, MountGoes::WithTheServer, fixture, "public", None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_copy_as_an_account_carries_on() {
    let _netfs = NetfsFixtureLock::acquire();
    it_carries_on(
        Work::Copy,
        MountGoes::WithTheServer,
        fixture_port("SMB_CONSUMER_AUTH_PORT", 10481),
        "private",
        Some(("testuser", "testpass")),
    )
    .await;
}

/// Finder's eject, `diskutil`, and any other app go through DiskArbitration, which asks first. The
/// server is back, and the share stays away all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_an_ejected_share_stays_away() {
    let _netfs = NetfsFixtureLock::acquire();
    super::unmount_approver::install_for_app();
    let share = MountedShare::new(fixture_port("SMB_CONSUMER_GUEST_PORT", 10480), "public", None).await;
    let ejected = tokio::process::Command::new("diskutil")
        .args(["unmount", &share.path])
        .output()
        .await
        .expect("diskutil runs");
    assert!(ejected.status.success(), "{ejected:?}");
    assert!(share.somebody_asked(), "DiskArbitration asked before it unmounted");
    // Even where the server went away too, which alone would read as a drop.
    share.proxy.cut();
    share.hears_of_the_unmount().await;
    share.proxy.restore();

    assert!(
        smb_share_back::reopen(crate::network_host::network(), &share.volume).await,
        "the person's to open"
    );
    assert_eq!(share.mounts(), Vec::<String>::new());
}

/// Somebody ejects the share while a file on it is open, so macOS refuses, and the server goes
/// away after that: they wanted it gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_share_whose_eject_was_refused_stays_away() {
    let _netfs = NetfsFixtureLock::acquire();
    super::unmount_approver::install_for_app();
    let share = MountedShare::new(fixture_port("SMB_CONSUMER_GUEST_PORT", 10480), "public", None).await;
    let held = crate::volumes::os_mount_path(&share.path).join(format!("cmdr-share-back-{}.held", share.proxy.port()));
    let open = std::fs::File::create(&held).expect("a file on the share");
    let ejected = tokio::process::Command::new("diskutil")
        .args(["unmount", &share.path])
        .output()
        .await
        .expect("diskutil runs");
    drop(open);
    std::fs::remove_file(&held).expect("the test's own file goes");
    assert!(!ejected.status.success(), "a file was open: {ejected:?}");
    wait_until_async(WAIT, "the refused ask to be called off", || !share.somebody_asked()).await;
    share.drops(MountGoes::WithTheServer).await;
    share.proxy.restore();

    assert!(
        smb_share_back::reopen(crate::network_host::network(), &share.volume).await,
        "the person's to open"
    );
    assert_eq!(share.mounts(), Vec::<String>::new());
}

/// The ways a person's eject reaches macOS: `diskutil`, its force, and what an app asks for.
const EJECTS: [&[&str]; 3] = [
    &["diskutil", "unmount"],
    &["diskutil", "unmount", "force"],
    &["osascript", "-l", "JavaScript", "-e", EJECT_AS_AN_APP],
];
/// `NSWorkspace`'s eject, which any app can ask for without a permission.
const EJECT_AS_AN_APP: &str = "function run(argv) { ObjC.import('AppKit'); \
    const at = $.NSURL.fileURLWithPath(argv[0]); \
    if (!$.NSWorkspace.sharedWorkspace.unmountAndEjectDeviceAtURLError(at, null)) throw new Error('refused'); }";

async fn ejected(how: &[&str], share: &MountedShare) {
    let ejected = tokio::process::Command::new(how[0])
        .args(&how[1..])
        .arg(&share.path)
        .output()
        .await
        .expect("the tool runs");
    assert!(ejected.status.success(), "{how:?}: {ejected:?}");
    assert!(
        share.somebody_asked(),
        "{how:?}: DiskArbitration asked before it unmounted"
    );
    share.hears_of_the_unmount().await;
}

/// In the minute after an outage a mount that goes reads as macOS's own drop, ❗ save for one
/// somebody asked for, whichever way they did.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_share_ejected_right_after_an_outage_stays_away() {
    let _netfs = NetfsFixtureLock::acquire();
    super::unmount_approver::install_for_app();
    for how in EJECTS {
        let share = MountedShare::new(fixture_port("SMB_CONSUMER_GUEST_PORT", 10480), "public", None).await;
        share.loses_its_connection_and_gets_it_back().await;
        ejected(how, &share).await;
        assert!(
            smb_share_back::reopen(crate::network_host::network(), &share.volume).await,
            "{how:?}: the person's to open"
        );
        assert_eq!(share.mounts(), Vec::<String>::new(), "{how:?}");
    }
}

/// The same with a copy on it, which asks for the share on every tick.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_an_eject_right_after_an_outage_stands_against_a_waiting_copy() {
    let _netfs = NetfsFixtureLock::acquire();
    super::unmount_approver::install_for_app();
    for how in EJECTS {
        let share = MountedShare::new(fixture_port("SMB_CONSUMER_GUEST_PORT", 10480), "public", None).await;
        let running = start(Work::Copy, &share).await;
        // Held where it is, or it's over before the eject.
        assert!(pause_write_operation(&running.engine, &running.id), "{how:?}: it runs");
        share.loses_its_connection_and_gets_it_back().await;
        ejected(how, &share).await;
        assert!(!running.is_over(), "{how:?}: the eject has to fall into the copy");
        assert!(resume_write_operation(&running.engine, &running.id));
        running.waits(true).await;
        assert_eq!(share.mounts(), Vec::<String>::new(), "{how:?}");

        running.engine.cancel_write_operation(&running.id, false);
        wait_until_async(WAIT, "the canceled copy to end", || running.is_over()).await;
        assert_eq!(share.mounts(), Vec::<String>::new(), "{how:?}: after the cancel");
        for file in 0..FILES {
            let original = running.source.join(&running.folder).join(format!("{file}.bin"));
            assert!(
                std::fs::read(original).expect("an original") == bytes(file),
                "{file}.bin"
            );
        }
    }
}
