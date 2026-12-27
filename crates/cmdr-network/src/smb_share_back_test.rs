//! The rules for opening a dropped share again, on an in-memory SMB server and with the OS half
//! scripted. The real mounts are `apps/desktop/src-tauri/src/drive_cells/share_back_live_test.rs`.

use super::*;
use std::sync::atomic::AtomicUsize;

use cmdr_smb::volume::testing::memory_server::MemorySmbServer;
use cmdr_smb::volume::{MountAnchor, connect_smb_volume};

use crate::manual_servers;
use crate::smb_direct_off::AskedBy;
use crate::smb_upgrade::register_session_unless_switched_off;
use crate::testing::OwnNetwork;

const HOST: &str = "127.0.0.1";
const DOCS: &str = "docs";
const PATH: &str = "/Volumes/docs";
const SERVER: u32 = 0x2413;

/// A share with a direct session, on a server that names itself.
struct Fixture {
    own: OwnNetwork,
    server: MemorySmbServer,
    volume_id: VolumeId,
    volume: Arc<dyn Volume>,
}

impl Fixture {
    async fn start() -> Self {
        let own = OwnNetwork::new();
        let server = MemorySmbServer::start(&[DOCS]).await;
        server.identify_as(SERVER);
        server.put_folder(DOCS, "reports");
        let volume_id = cmdr_fs::volume::smb_volume_id(HOST, server.port(), DOCS);
        let volume = connect_smb_volume(
            DOCS,
            MountAnchor::at_share_root(PATH),
            &volume_id,
            SmbConnectionParams::new(HOST, DOCS, server.port(), None, None),
            own.host.clone(),
        )
        .await
        .expect("a guest gets in");
        crate::smb_server_guid::record_session_guid(&volume, &volume_id, DOCS, None).await;
        register_session_unless_switched_off(&own.live, &volume_id, volume, AskedBy::Cmdr, &[HOST], DOCS)
            .await
            .expect("both switches are on");
        let volume = own.live.registry.get(&volume_id).expect("it's registered");
        file_mount(&volume_id, PATH, info(server.port()));
        learn_top_folder(own.live.registry, volume_id.clone()).await;
        Self {
            own,
            server,
            volume_id,
            volume,
        }
    }

    async fn learn(&self) {
        learn_top_folder(self.own.live.registry, self.volume_id.clone()).await;
    }

    /// The session drops, then the mount goes, as the unmount handler reports it.
    async fn drops(&self) {
        self.end_the_session().await;
        note_left(&self.volume_id, self.volume.as_ref(), PATH, false);
    }

    async fn end_the_session(&self) {
        let volume = Arc::clone(&self.volume);
        tokio::task::spawn_blocking(move || volume.on_unmount())
            .await
            .expect("it ends");
    }

    async fn loses_the_connection_and_gets_it_back(&self) {
        let smb = self.volume.as_any().downcast_ref::<SmbVolume>().expect("an SMB share");
        smb.lose_session_for_test().await;
        assert!(smb.lost_sign_in(Duration::ZERO).is_some(), "it's lost");
        self.volume.attempt_reconnect().await.expect("the server is there");
        assert!(smb.lost_sign_in(Duration::ZERO).is_none(), "it's back");
    }

    async fn open_as(
        &self,
        account: SmbConnectionParams,
        mounts: &AtomicUsize,
        answer: ShareReopening,
    ) -> ShareReopening {
        if let Some(share) = DROPPED.lock_ignore_poison().get_mut(&self.volume_id) {
            share.account = account;
        }
        open(self.volume_id.clone(), CancellationToken::new(), |_| async {
            mounts.fetch_add(1, Ordering::SeqCst);
            answer
        })
        .await
    }

    fn guest(&self) -> SmbConnectionParams {
        SmbConnectionParams::new(HOST, DOCS, self.server.port(), None, None)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.own.live.registry.unregister(&self.volume_id);
    }
}

fn info(port: u16) -> SmbMountInfo {
    SmbMountInfo {
        server: HOST.to_string(),
        share: DOCS.to_string(),
        subpath: None,
        username: Some("GUEST".to_string()),
        port,
    }
}

#[tokio::test]
async fn a_dropped_share_is_mounted_once_its_server_lets_the_session_in() {
    let share = Fixture::start().await;
    share.drops().await;
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::Opened
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 1);
}

/// macOS keeps a dead mount until the server answers, and drops it then: often after Cmdr's own
/// connection is back, so the connection reads as fine when the mount goes.
#[tokio::test]
async fn a_mount_that_goes_right_after_the_connection_came_back_is_a_drop() {
    let share = Fixture::start().await;
    share.loses_the_connection_and_gets_it_back().await;
    note_left(&share.volume_id, share.volume.as_ref(), PATH, false);
    share.end_the_session().await;
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::Opened
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 1);
}

/// Cmdr looks at the top folder again now and then, and a look the drop cuts off says nothing. It
/// must not cost what an earlier one learned, or the share never proves to be itself again.
#[tokio::test]
async fn a_look_the_drop_cut_off_keeps_what_was_known() {
    let share = Fixture::start().await;
    share.end_the_session().await;
    share.learn().await;
    assert!(
        MOUNTED
            .lock_ignore_poison()
            .get(&share.volume_id)
            .is_some_and(|(_, marks)| marks.top.is_some())
    );
}

/// The person's ask stands there too.
#[tokio::test]
async fn an_eject_right_after_the_connection_came_back_is_no_drop() {
    let share = Fixture::start().await;
    share.loses_the_connection_and_gets_it_back().await;
    note_left(&share.volume_id, share.volume.as_ref(), PATH, true);
    assert!(dropped(&share.volume_id).is_none());
}

/// Each one leaves the share to the person, with nothing sent to the server.
#[tokio::test]
async fn a_share_that_was_taken_away_or_might_have_been_stays_away() {
    let share = Fixture::start().await;
    // A raw `umount` of a share that was fine: nobody can say who did it.
    note_left(&share.volume_id, share.volume.as_ref(), PATH, false);
    assert!(dropped(&share.volume_id).is_none(), "the session was still up");
    share.end_the_session().await;
    note_left(&share.volume_id, share.volume.as_ref(), PATH, true);
    assert!(dropped(&share.volume_id).is_none(), "somebody asked for it");
    note_left(&share.volume_id, share.volume.as_ref(), "/Volumes/docs-1", false);
    assert!(
        dropped(&share.volume_id).is_none(),
        "another mount than the one we know"
    );

    let dials = share.server.connections_opened();
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::UpToPerson
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
    assert_eq!(share.server.connections_opened(), dials);
}

#[tokio::test]
async fn a_disconnect_or_a_forgotten_password_after_the_drop_keeps_it_away() {
    let share = Fixture::start().await;
    share.drops().await;
    let_go(&[SmbServer::new("testnas.local", share.server.port())]);
    assert!(dropped(&share.volume_id).is_some(), "another server's");
    let_go(&[SmbServer::new(HOST, share.server.port())]);
    assert!(dropped(&share.volume_id).is_none());
    share.drops().await;
    let_go_of(share.volume_id.as_str());
    assert!(dropped(&share.volume_id).is_none());
}

/// The person let it go while it was still there, and then it dropped: their word stands. The lost
/// session still knows the password they had Cmdr forget.
#[tokio::test]
async fn a_disconnect_or_a_forgotten_password_before_the_drop_keeps_it_away() {
    let share = Fixture::start().await;
    let_go(&[SmbServer::new(HOST, share.server.port())]);
    share.drops().await;
    assert!(dropped(&share.volume_id).is_none(), "the server");

    let share = Fixture::start().await;
    let_go_of(share.volume_id.as_str());
    share.drops().await;
    assert!(dropped(&share.volume_id).is_none(), "the share");
}

/// The one step that a person's "Forget server" and an agent's `remove_manual_server` share.
#[tokio::test]
async fn forgetting_the_saved_server_keeps_its_dropped_share_away() {
    let share = Fixture::start().await;
    let data_dir = share.own.data_dir.as_deref();
    let saved = manual_servers::save_manual_server_without_contact(
        &format!("{HOST}:{}", share.server.port()),
        &Default::default(),
        data_dir,
        &*share.own.live.news,
    )
    .expect("saves");
    share.drops().await;
    manual_servers::remove_manual_server(&saved.host.id, data_dir, &*share.own.events).expect("saved a moment ago");
    assert!(dropped(&share.volume_id).is_none());
}

/// Opened by hand after the drop, without a direct connection, and then ejected.
#[tokio::test]
async fn a_dropped_share_that_was_opened_by_hand_and_ejected_stays_away() {
    let share = Fixture::start().await;
    share.drops().await;
    let on_the_mount = cmdr_local::LocalVolume::local_folder(DOCS, PATH, share.own.host.clone());
    note_left(&share.volume_id, &on_the_mount, PATH, true);
    assert!(dropped(&share.volume_id).is_none());
}

/// A NAS with its disks not up yet, or another one under the same name: a Samba server's GUID says
/// no more than that name.
#[tokio::test]
async fn a_share_with_other_contents_is_left_alone() {
    let share = Fixture::start().await;
    share.drops().await;
    // The same names under new numbers, as another disk has them.
    share.server.put_folder(DOCS, "reports");
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::UpToPerson
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
    assert!(
        dropped(&share.volume_id).is_some(),
        "the disks may come up yet, so the next tick looks again"
    );
}

/// The mount and the session can name the server differently, and the names can part.
#[tokio::test]
async fn the_name_the_os_mounts_by_has_to_lead_to_the_server_too() {
    let share = Fixture::start().await;
    let mut mount = info(share.server.port());
    // Nobody listens on this loopback address.
    mount.server = "::1".to_string();
    file_mount(&share.volume_id, PATH, mount);
    share.learn().await;
    share.drops().await;
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::StillOut
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
}

/// A server that blocks an address after a few refusals counts those of every share.
#[tokio::test]
async fn a_refused_sign_in_is_the_last_for_every_dropped_share_of_the_server() {
    let share = Fixture::start().await;
    share.drops().await;
    let account = SmbConnectionParams::new(
        HOST,
        DOCS,
        share.server.port(),
        Some("test_user_1"),
        Some("not-the-password"),
    );
    let mut other = dropped(&share.volume_id).expect("it dropped");
    other.mount.info.username = Some("test_user_1".to_string());
    other.account = account.clone();
    let other_id = cmdr_fs::volume::smb_volume_id(HOST, share.server.port(), "photos");
    for id in [&share.volume_id, &other_id] {
        DROPPED.lock_ignore_poison().insert(id.clone(), other.clone());
    }
    let mounts = AtomicUsize::new(0);
    share.open_as(account, &mounts, ShareReopening::Opened).await;
    assert!(dropped(&other_id).is_none());
}

/// ❗ Every further try is one step closer to a locked account.
#[tokio::test]
async fn a_sign_in_the_server_turns_down_is_never_tried_twice_and_never_reaches_the_os() {
    let share = Fixture::start().await;
    let mut mount = info(share.server.port());
    mount.username = Some("test_user_1".to_string());
    file_mount(&share.volume_id, PATH, mount);
    share.learn().await;
    share.drops().await;
    // The in-memory server lets in guests only, so it turns every account down.
    let account = || {
        SmbConnectionParams::new(
            HOST,
            DOCS,
            share.server.port(),
            Some("test_user_1"),
            Some("not-the-password"),
        )
    };
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(account(), &mounts, ShareReopening::Opened).await,
        ShareReopening::UpToPerson
    );
    let dials = share.server.connections_opened();
    assert_eq!(
        share.open_as(account(), &mounts, ShareReopening::Opened).await,
        ShareReopening::UpToPerson
    );
    assert_eq!(share.server.connections_opened(), dials, "it wasn't asked again");
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn another_server_at_the_address_gets_no_sign_in() {
    let share = Fixture::start().await;
    share.drops().await;
    let mounts = AtomicUsize::new(0);
    for guid in [SERVER + 1, 0] {
        share.server.identify_as(guid);
        let dials = share.server.connections_opened();
        assert_eq!(
            share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
            ShareReopening::UpToPerson
        );
        assert_eq!(
            share.server.connections_opened(),
            dials + 1,
            "asked who it is, and nothing more"
        );
    }
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_server_that_is_still_away_is_asked_again_later() {
    let share = Fixture::start().await;
    share.drops().await;
    let mounts = AtomicUsize::new(0);
    // Nothing listens on port 1.
    let away = SmbConnectionParams::new(HOST, DOCS, 1, None, None);
    assert_eq!(
        share.open_as(away, &mounts, ShareReopening::Opened).await,
        ShareReopening::StillOut
    );
    assert!(dropped(&share.volume_id).is_some(), "the next tick asks again");
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn a_mount_the_os_refused_is_left_to_the_person() {
    let share = Fixture::start().await;
    share.drops().await;
    let mounts = AtomicUsize::new(0);
    share.open_as(share.guest(), &mounts, ShareReopening::UpToPerson).await;
    share.open_as(share.guest(), &mounts, ShareReopening::Opened).await;
    assert_eq!(mounts.load(Ordering::SeqCst), 1);
}

/// The old mount's own folder, still there for a moment, or one somebody made: the OS would mount
/// beside it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_share_with_something_at_its_path_waits_for_it_to_go() {
    let share = Fixture::start().await;
    // Every Mac has it: a link to the system disk.
    let taken = "/Volumes/Macintosh HD";
    let mut mount = info(share.server.port());
    mount.share = "Macintosh HD".to_string();
    file_mount(&share.volume_id, taken, mount);
    share.learn().await;
    share.end_the_session().await;
    note_left(&share.volume_id, share.volume.as_ref(), taken, false);
    let mounts = AtomicUsize::new(0);
    assert_eq!(
        share.open_as(share.guest(), &mounts, ShareReopening::Opened).await,
        ShareReopening::UpToPerson
    );
    assert_eq!(mounts.load(Ordering::SeqCst), 0);
    assert!(dropped(&share.volume_id).is_some(), "the next tick looks again");
}

#[tokio::test]
async fn an_attempt_nobody_waits_for_mounts_nothing() {
    let share = Fixture::start().await;
    share.drops().await;
    let call_off = CancellationToken::new();
    call_off.cancel();
    let answer = open(share.volume_id.clone(), call_off, |_| async {
        panic!("nothing may be mounted")
    })
    .await;
    assert_eq!(answer, ShareReopening::StillOut);
}

/// ❗ Each test has its process to itself (nextest), so the settings it flips are its own.
#[tokio::test]
async fn what_the_person_switched_off_stays_off() {
    let share = Fixture::start().await;
    share.drops().await;
    let mount = dropped(&share.volume_id).expect("it dropped").mount;
    assert!(may_open(&mount, &share.guest()));

    crate::set_network_enabled_flag(false);
    assert!(!may_open(&mount, &share.guest()), "networking");
    crate::set_network_enabled_flag(true);

    crate::smb_switches::set_smb_in_app_only(true);
    assert!(!may_open(&mount, &share.guest()), "no system mounts");
    crate::smb_switches::set_smb_in_app_only(false);

    crate::smb_switches::set_direct_smb_enabled(false);
    assert!(!may_open(&mount, &share.guest()), "direct connections");
    crate::smb_switches::set_direct_smb_enabled(true);
    assert!(may_open(&mount, &share.guest()));
}

#[test]
fn the_session_and_the_mount_have_to_be_one_account() {
    assert!(same_account(None, "Guest"));
    assert!(same_account(Some("GUEST"), "Guest"));
    assert!(same_account(Some("test_user_1"), "test_user_1"));
    assert!(!same_account(Some("test_user_1"), "Guest"));
    assert!(!same_account(None, "test_user_1"));
    assert!(!same_account(Some("test_user_2"), "test_user_1"));
}

#[test]
fn only_a_path_the_os_picks_by_itself_is_tried() {
    let at = |path: &str| SystemMount {
        path: path.to_string(),
        info: info(445),
    };
    for path in ["/Volumes/docs", "/Volumes/Docs", "/Volumes/docs-1", "/Volumes/docs-12"] {
        assert!(os_would_mount_there(&at(path)), "{path}");
    }
    for path in [
        "/Users/test_user_1/docs",
        "/Volumes/docs-old",
        "/Volumes/docs-",
        "/Volumes/other",
    ] {
        assert!(!os_would_mount_there(&at(path)), "{path}");
    }
    let mut inside = at("/Volumes/docs");
    inside.info.subpath = Some("reports".to_string());
    assert!(!os_would_mount_there(&inside), "a folder inside the share");
}

/// A real mount of the guest fixture, made by the OS half alone.
#[cfg(target_os = "macos")]
struct RealMount {
    own: OwnNetwork,
    order: MountOrder,
    _netfs: crate::testing::NetfsFixtureLock,
}

#[cfg(target_os = "macos")]
impl RealMount {
    fn at(path: &str) -> Self {
        let _netfs = crate::testing::NetfsFixtureLock::acquire();
        let port: u16 = std::env::var("SMB_CONSUMER_BOTH_PORT")
            .ok()
            .and_then(|port| port.parse().ok())
            .unwrap_or(10482);
        let mount = SystemMount {
            path: path.to_string(),
            info: SmbMountInfo {
                share: "public".to_string(),
                ..info(port)
            },
        };
        let volume_id = cmdr_fs::volume::smb_volume_id(HOST, port, "public");
        let account = SmbConnectionParams::new(HOST, "public", port, None, None);
        let share = DroppedShare {
            mount: mount.clone(),
            marks: Marks::default(),
            account: account.clone(),
        };
        DROPPED.lock_ignore_poison().insert(volume_id.clone(), share);
        let order = MountOrder {
            volume_id,
            mount,
            account,
            call_off: CancellationToken::new(),
        };
        Self {
            own: OwnNetwork::new(),
            order,
            _netfs,
        }
    }

    async fn made(&self) -> ShareReopening {
        mount_and_serve(
            &self.own,
            MountOrder {
                volume_id: self.order.volume_id.clone(),
                mount: self.order.mount.clone(),
                account: self.order.account.clone(),
                call_off: self.order.call_off.clone(),
            },
        )
        .await
    }

    /// Where the share is mounted now.
    fn there(&self) -> Vec<String> {
        cmdr_volumes::discovery::smb_mounts()
            .expect("the mount table")
            .into_iter()
            .filter(|(_, info)| info.port == self.order.mount.info.port && info.server == HOST)
            .map(|(path, _)| path)
            .collect()
    }
}

#[cfg(target_os = "macos")]
impl Drop for RealMount {
    fn drop(&mut self) {
        for path in self.there() {
            os_mount::platform::take_back_mount(&path);
        }
        self.own.live.registry.unregister(&self.order.volume_id);
    }
}

/// macOS picks the mount path, so what lands beside the old one goes away again.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_mount_that_lands_elsewhere_goes_away_again() {
    let mount = RealMount::at("/Volumes/public-77");
    let mut answer = ShareReopening::StillOut;
    // A NetFS call right after another test's dead mount can find the kernel still busy with it.
    // The next tick asks again, and so does this.
    for _ in 0..5 {
        answer = mount.made().await;
        if answer != ShareReopening::StillOut {
            break;
        }
    }
    assert_eq!(answer, ShareReopening::UpToPerson);
    assert_eq!(mount.there(), Vec::<String>::new());
}

/// A mount takes a second or more, and what the person switches off meanwhile counts.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_mount_that_lands_after_the_switch_goes_away_again() {
    let mount = RealMount::at("/Volumes/public");
    crate::set_network_enabled_flag(false);
    assert_ne!(mount.made().await, ShareReopening::Opened);
    assert_eq!(mount.there(), Vec::<String>::new());
}

/// The mount is there and Cmdr's own connection isn't: the next tick finishes it.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_share_back_a_mount_without_its_direct_connection_is_finished_on_the_next_tick() {
    let mount = RealMount::at("/Volumes/public");
    // The fixture can't encrypt a guest's session, so the dial is refused.
    cmdr_smb::SmbEncryption::set_required(true);
    assert_eq!(mount.made().await, ShareReopening::StillOut);
    assert_eq!(mount.there(), ["/Volumes/public"]);
    cmdr_smb::SmbEncryption::set_required(false);
    assert_eq!(mount.made().await, ShareReopening::Opened);
    assert_eq!(mount.there(), ["/Volumes/public"], "once");
}
