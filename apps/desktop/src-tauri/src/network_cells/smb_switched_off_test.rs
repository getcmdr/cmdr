//! Switching direct connections off while something runs on one, end to end: the real
//! switches, the app's own engine and registry, and an in-memory SMB server
//! (`cmdr_smb::volume::testing::memory_server`) that stops at the request a test picks.
//!
//! A plain folder stands in for the system mount. The server's files aren't in it, so
//! anything that carried on over the "mount" would show as a file turning up there. What
//! the switch does inside a session is `cmdr-smb`'s own `switched_off_test.rs`.
//!
//! ❗ Each test has its process to itself (nextest), so the settings it flips are its own.

use super::beside_the_app;
use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{BackendKind, ConnectionState, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::{CollectorEventSink, TestOperationLog, app_path_of, copy_between_volumes, under_root};
use cmdr_operations::{OperationEventSink, Operations, VolumeCopyConfig, WriteOperationConfig, WriteOperationError};
use cmdr_smb::volume::testing::memory_server::{HeldRequest, Hold, HoldAt, MemorySmbServer};
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};

use crate::network::known_shares;
use crate::network::server_connect_outcome::ServerConnectOutcome;
use crate::network::smb_direct_off::{AskedBy, DirectOffScope};
use crate::network::smb_direct_switch::{
    DirectConnectionSwitch, allow_direct_connection, direct_connection_enabled_for, direct_connection_enabled_within,
    set_direct_connection_within, set_direct_connections_enabled,
};
use crate::network::smb_in_app_only::{WayIn, way_in};
use crate::network::smb_upgrade::{lock_volume_upgrade, register_session_unless_switched_off};
use crate::network::testing::OwnNetwork;
use crate::test_support::{TestDir, wait_until_async};
use crate::volumes::SmbMountInfo;

const HOST: &str = "127.0.0.1";
const DOCS: &str = "docs";
const SMALL: &[u8] = b"small and whole";
/// Several chunks, so there's a middle to stop in.
const BIG_BYTES: usize = 5 * 1024 * 1024;
const WAIT: Duration = Duration::from_secs(30);

fn big() -> Vec<u8> {
    (0..BIG_BYTES).map(|at| (at / 7) as u8).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    EveryShare,
    ThisShare,
}

const BOTH: [Switch; 2] = [Switch::EveryShare, Switch::ThisShare];

/// A share with its direct session up, and what serves it without one.
struct Share {
    /// Beside the app: its write engine and viewer read the app's registry.
    own: OwnNetwork,
    server: MemorySmbServer,
    /// Stands in for the system mount.
    mount: TestDir,
    id: String,
    direct: Arc<dyn Volume>,
}

impl Share {
    /// Mounted by the system, with the direct session beside it.
    async fn mounted(label: &str) -> Self {
        let own = beside_the_app();
        let server = MemorySmbServer::start(&[DOCS]).await;
        let mount = TestDir::new(label);
        let id = format!("smb-switched-off-{}", server.port());
        let volume_id = test_volume_id(&id);
        let session = connect_smb_volume(
            DOCS,
            // As the app spells a mount, with `/` on Windows too.
            MountAnchor::at_share_root(app_path_of(&mount).wire().into_owned()),
            &volume_id,
            SmbConnectionParams::new(HOST, DOCS, server.port(), None, None),
            crate::network_host::network().host.clone(),
        )
        .await
        .expect("a guest gets in");
        register_session_unless_switched_off(&own.live, &volume_id, session, AskedBy::Cmdr, &[HOST], DOCS)
            .await
            .expect("both switches are on");
        let direct = crate::network_host::network()
            .live
            .registry
            .get(&id)
            .expect("it's registered");
        drop(lock_volume_upgrade(&id).await);
        Self {
            own,
            server,
            mount,
            id,
            direct,
        }
        .once_watched()
        .await
    }

    /// Waits for the watcher's own connection, which is dialed in the background, so a later
    /// count of the connections opened holds still.
    async fn once_watched(self) -> Self {
        wait_until_async(WAIT, "the watcher to connect", || self.server.open_connections() >= 2).await;
        self
    }

    /// Kept inside Cmdr only: the direct session is all there is, and the share is saved.
    async fn kept_in_app(label: &str) -> Self {
        let own = beside_the_app();
        crate::network::smb_switches::set_smb_in_app_only(true);
        let server = MemorySmbServer::start(&[DOCS]).await;
        let (id, root) = crate::network::smb_in_app_only::register_smb_volume_in_app_only(
            &own,
            HOST,
            DOCS,
            None,
            None,
            server.port(),
        )
        .await
        .expect("a guest gets in");
        crate::network::smb_saved_shares::remember_mount(
            &own,
            crate::network::smb_saved_shares::MountedShare {
                host_name: HOST,
                address: HOST,
                port: server.port(),
                share: DOCS,
                username: None,
                mount_path: &root,
            },
        )
        .await;
        let id = id.to_string();
        let direct = crate::network_host::network()
            .live
            .registry
            .get(&id)
            .expect("it's registered");
        Self {
            own,
            server,
            mount: TestDir::new(label),
            id,
            direct,
        }
        .once_watched()
        .await
    }

    /// Opens the saved share the way its row does.
    async fn opened_again(&self, attempt: &str) -> ServerConnectOutcome {
        let row = known_shares::share_by_volume_id(&self.id).expect("it's saved");
        let set_out = crate::network::connect_wiring::DialTicket::now();
        crate::network::smb_saved_shares::connect_saved_share(&self.own, row, set_out, attempt, None, None).await
    }

    fn at(&self, path: &str) -> AppPathBuf {
        under_root(&*self.direct, path)
    }

    /// Flips `switch` off the way its own control does.
    async fn switch_off(&self, switch: Switch) {
        match switch {
            Switch::EveryShare => {
                set_direct_connections_enabled(&self.own, false);
                self.nothing_direct_serves_it().await;
            }
            Switch::ThisShare => {
                let answer = set_direct_connection_within(&self.own, &self.id, false, WAIT, on_docs).await;
                assert!(
                    matches!(
                        answer,
                        DirectConnectionSwitch::ReturnedToOsMount | DirectConnectionSwitch::Disconnected
                    ),
                    "{answer:?}"
                );
            }
        }
        // What a test reads off the server from here on holds still: the server notices each
        // hang-up on its own time, and finishes a frame it already has.
        self.server.all_connections_closed().await;
    }

    fn switch_on(&self, switch: Switch) {
        match switch {
            Switch::EveryShare => set_direct_connections_enabled(&self.own, true),
            Switch::ThisShare => allow_direct_connection(HOST, DOCS),
        }
    }

    async fn nothing_direct_serves_it(&self) {
        wait_until_async(WAIT, "the direct session to be replaced", || {
            self.own
                .live
                .registry
                .get(&self.id)
                .is_none_or(|volume| volume.backend_kind() != BackendKind::Smb)
        })
        .await;
    }

    /// Every connection is closed, nothing opened another, and nothing carried on over the
    /// mount.
    async fn assert_over(&self, opened_before: usize) {
        self.server.all_connections_closed().await;
        assert_eq!(
            self.server.connections_opened(),
            opened_before,
            "something dialed again"
        );
        assert_eq!(self.direct.connection_state(), Some(ConnectionState::SwitchedOff));
        assert_eq!(names_in(&self.mount), Vec::<String>::new(), "over the mount");
    }

    /// The share's files by name, without a transfer's own staging names.
    fn named(&self) -> Vec<String> {
        self.server
            .paths(DOCS)
            .into_iter()
            .filter(|path| !path.is_empty() && !path.contains(".cmdr-"))
            .collect()
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        crate::network_host::network().live.registry.unregister(&self.id);
        // ❗ Two saved rows for one share name make Cmdr ask both servers who they are
        // (`smb_server_guid::rows_to_probe`), which the next case would count as a dial.
        if let Some(row) = known_shares::share_by_volume_id(&self.id) {
            // allowed-discarded-outcome: a test's own row, gone or already gone
            known_shares::forget_rows(&[row]);
        }
    }
}

fn on_docs(_mount: &str) -> Option<SmbMountInfo> {
    Some(SmbMountInfo {
        server: HOST.to_string(),
        share: DOCS.to_string(),
        subpath: None,
        username: None,
        port: 445,
    })
}

fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(dir)
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A folder on this computer, as a volume.
struct Local {
    dir: TestDir,
    volume: Arc<dyn Volume>,
    id: String,
}

impl Local {
    fn with(label: &str, files: &[(&str, &[u8])]) -> Self {
        let dir = TestDir::new(label);
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).expect("a test file");
        }
        let volume: Arc<dyn Volume> = Arc::new(cmdr_local::LocalVolume::local_folder(
            label,
            &*dir,
            crate::network_host::network().host.clone(),
        ));
        let id = format!("test-local-{label}");
        crate::network_host::network()
            .live
            .registry
            .register(&test_volume_id(&id), Arc::clone(&volume));
        Self { dir, volume, id }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }

    /// Everything here but a transfer's staging names.
    fn named(&self) -> Vec<String> {
        names_in(&self.dir)
            .into_iter()
            .filter(|name| !name.contains(".cmdr-"))
            .collect()
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        crate::network_host::network().live.registry.unregister(&self.id);
    }
}

fn collector() -> Arc<CollectorEventSink> {
    Arc::new(CollectorEventSink::new())
}

/// Copies `names` from this computer into the share's top folder.
async fn copy_onto(
    share: &Share,
    local: &Local,
    names: &[&str],
    events: &Arc<CollectorEventSink>,
    engine: &Operations,
) -> String {
    copy_between_volumes(
        engine,
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        test_volume_id(&local.id),
        Arc::clone(&local.volume),
        names.iter().map(|name| app_path_of(&local.dir.join(name))).collect(),
        test_volume_id(&share.id),
        Arc::clone(&share.direct),
        share.direct.root().to_owned(),
        VolumeCopyConfig::default(),
        Initiator::User,
        None,
    )
    .await
    .expect("it starts")
    .operation_id
}

/// Copies or moves `names` off the share into the folder on this computer.
async fn bring(
    share: &Share,
    local: &Local,
    names: &[&str],
    moves: bool,
    events: &Arc<CollectorEventSink>,
    engine: &Operations,
) {
    let events = Arc::clone(events) as Arc<dyn OperationEventSink>;
    let sources = names.iter().map(|name| share.at(name)).collect();
    let dest = app_path_of(&local.dir);
    if moves {
        engine
            .start_volume_move(
                events,
                test_volume_id(&share.id),
                sources,
                test_volume_id(&local.id),
                dest.wire().into_owned(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await
            .expect("it starts");
    } else {
        copy_between_volumes(
            engine,
            events,
            test_volume_id(&share.id),
            Arc::clone(&share.direct),
            sources,
            test_volume_id(&local.id),
            Arc::clone(&local.volume),
            dest,
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    }
}

/// Waits for the server to stop at the request `hold` picked. An operation that ends without
/// ever making that request, or gets stuck on its way, says so, ❌ never a bare timeout.
async fn stopped_at(hold: &Hold, events: &Arc<CollectorEventSink>) {
    let ended = async {
        while events.settled.lock_ignore_poison().is_empty() {
            // allowed-test-sleep: a poll beside the hold it races, which `wait_until_async` can't lose to
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let why = tokio::select! {
        biased;
        () = hold.reached() => return,
        () = ended => "it ended before the server was asked",
        // allowed-test-sleep: the cap that turns a hang into the operation's own words
        () = tokio::time::sleep(Duration::from_secs(5)) => "it neither ended nor asked the server",
    };
    panic!(
        "{why}: errors {:?}, conflicts {:?}, last progress {:?}",
        events.errors.lock_ignore_poison(),
        events.conflicts.lock_ignore_poison(),
        events.progress.lock_ignore_poison().last(),
    );
}

async fn settled(events: &Arc<CollectorEventSink>) {
    wait_until_async(WAIT, "the operation to end", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
}

/// Whether the switch is why the operation ended, said once, with nothing read as done.
fn stopped_by_the_switch(events: &CollectorEventSink) -> bool {
    fn is_the_switch(error: &WriteOperationError) -> bool {
        match error {
            WriteOperationError::DirectConnectionOff { volume_name, .. } => volume_name == DOCS,
            // Every file arrived, and an original couldn't go: the switch is why.
            WriteOperationError::SourceNotRemoved { cause, .. } | WriteOperationError::NewFilesKept { cause, .. } => {
                is_the_switch(cause)
            }
            _ => false,
        }
    }
    let errors = events.errors.lock_ignore_poison();
    assert!(
        events.complete.lock_ignore_poison().is_empty(),
        "nothing says it finished"
    );
    assert_eq!(errors.len(), 1, "one ending: {errors:?}");
    assert!(is_the_switch(&errors[0].error), "{:?}", errors[0].error);
    true
}

async fn landed(share: &Share, name: &str, bytes: &[u8]) {
    wait_until_async(WAIT, "the first file to land", || {
        share.server.file(DOCS, name).as_deref() == Some(bytes)
    })
    .await;
}

// ── A running copy, each way ─────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_onto_the_share_keeps_what_it_copied_and_leaves_no_half_file() {
    for switch in BOTH {
        let share = Share::mounted("off-copy-onto").await;
        let local = Local::with("off-copy-onto-src", &[("first.txt", SMALL), ("second.bin", &big())]);
        let events = collector();
        let hold = share
            .server
            .hold(HeldRequest::Write, "second.bin", 2, HoldAt::BeforeItHappens);
        let engine = crate::operations_host::test_engine();
        copy_onto(&share, &local, &["first.txt", "second.bin"], &events, &engine).await;
        stopped_at(&hold, &events).await;
        landed(&share, "first.txt", SMALL).await;

        let opened = share.server.connections_opened();
        share.switch_off(switch).await;
        settled(&events).await;

        assert!(stopped_by_the_switch(&events), "{switch:?}");
        assert_eq!(
            share.named(),
            ["first.txt"],
            "{switch:?}: no half file under its real name"
        );
        assert_eq!(share.server.file(DOCS, "first.txt").as_deref(), Some(SMALL));
        assert_eq!(local.named(), ["first.txt", "second.bin"]);
        share.assert_over(opened).await;
        share.switch_on(switch);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_off_the_share_keeps_what_it_copied_and_leaves_no_half_file() {
    for switch in BOTH {
        let share = Share::mounted("off-copy-off").await;
        share.server.put_file(DOCS, "first.txt", SMALL);
        share.server.put_file(DOCS, "second.bin", &big());
        let local = Local::with("off-copy-off-dest", &[]);
        let events = collector();
        let hold = share
            .server
            .hold(HeldRequest::Read, "second.bin", 2, HoldAt::BeforeItHappens);
        let engine = crate::operations_host::test_engine();
        bring(&share, &local, &["first.txt", "second.bin"], false, &events, &engine).await;
        stopped_at(&hold, &events).await;
        wait_until_async(WAIT, "the first file to land", || {
            local.read("first.txt").as_deref() == Some(SMALL)
        })
        .await;

        let opened = share.server.connections_opened();
        share.switch_off(switch).await;
        settled(&events).await;

        assert!(stopped_by_the_switch(&events), "{switch:?}");
        assert_eq!(names_in(&local.dir), ["first.txt"], "{switch:?}");
        share.assert_over(opened).await;
        share.switch_on(switch);
    }
}

/// The system mount beside the session can hang while the session is fine, and then nothing
/// answers which share it is. The switch still does what it says.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mount_that_hangs_keeps_no_direct_connection_open() {
    let share = Share::mounted("off-hung-mount").await;
    let opened = share.server.connections_opened();
    let (answers, never_answers) = std::sync::mpsc::channel::<()>();
    let never_answers = Arc::new(std::sync::Mutex::new(never_answers));
    let hung = || {
        let never_answers = Arc::clone(&never_answers);
        move |_: &str| {
            let _ = never_answers.lock_ignore_poison().recv();
            None
        }
    };
    let limit = Duration::from_millis(50);
    assert_eq!(
        direct_connection_enabled_within(share.own.live.registry, &share.id, limit, hung()).await,
        Some(true),
        "there's a switch to flip"
    );
    let answer = set_direct_connection_within(&share.own, &share.id, false, limit, hung()).await;
    assert_eq!(answer, DirectConnectionSwitch::ReturnedToOsMount);
    assert!(!known_shares::direct_connection_enabled(&[HOST], DOCS), "saved");
    share.assert_over(opened).await;
    drop(answers);
    share.switch_on(Switch::ThisShare);
}

// ── A running move ───────────────────────────────────────────────────────────

/// Wherever the switch cuts a move off, every file is whole on at least one side, and an
/// original only goes once its copy is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_off_the_share_never_loses_an_original_whose_copy_did_not_arrive() {
    let whole = big();
    let files: [(&str, &[u8]); 3] = [("a.txt", SMALL), ("b.bin", &whole), ("c.txt", b"third")];
    for switch in BOTH {
        for (request, part, skip, at) in [
            (HeldRequest::Read, "b.bin", 2, HoldAt::BeforeItHappens),
            (HeldRequest::Delete, "", 0, HoldAt::BeforeItHappens),
            (HeldRequest::Delete, "", 0, HoldAt::BeforeTheAnswer),
            (HeldRequest::Delete, "", 1, HoldAt::BeforeItHappens),
        ] {
            let case = format!("{switch:?}, {request:?} {skip} {at:?}");
            let share = Share::mounted("off-move-off").await;
            for (name, bytes) in files {
                share.server.put_file(DOCS, name, bytes);
            }
            let local = Local::with("off-move-off-dest", &[]);
            let events = collector();
            let hold = share.server.hold(request, part, skip, at);
            let engine = crate::operations_host::test_engine();
            bring(&share, &local, &["a.txt", "b.bin", "c.txt"], true, &events, &engine).await;
            stopped_at(&hold, &events).await;

            let opened = share.server.connections_opened();
            share.switch_off(switch).await;
            settled(&events).await;

            assert!(stopped_by_the_switch(&events), "{case}");
            for (name, bytes) in files {
                let (kept, arrived) = (share.server.file(DOCS, name), local.read(name));
                assert!(kept.is_some() || arrived.is_some(), "{case}: {name} is gone");
                assert!(
                    kept.is_none_or(|kept| kept == bytes),
                    "{case}: {name}'s original changed"
                );
                assert!(
                    arrived.is_none_or(|arrived| arrived == bytes),
                    "{case}: half of {name} under its real name"
                );
            }
            if request == HeldRequest::Read {
                assert_eq!(share.named(), ["a.txt", "b.bin", "c.txt"], "{case}: nothing went yet");
            }
            share.assert_over(opened).await;
            share.switch_on(switch);
        }
    }
}

// ── A write just being finished ──────────────────────────────────────────────

/// The rename into place and the closing of a file are each one request, and the switch can
/// fall on either side of the server doing it. The file is whole under its name or not there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_just_being_finished_is_whole_or_absent() {
    let whole = big();
    let files: [(&str, &[u8]); 2] = [("staged.bin", &whole), ("small.txt", SMALL)];
    for (name, bytes) in files {
        for request in [HeldRequest::Rename, HeldRequest::Close, HeldRequest::Write] {
            for at in [HoldAt::BeforeItHappens, HoldAt::BeforeTheAnswer] {
                if (name, request) == ("small.txt", HeldRequest::Rename) {
                    // One frame creates, writes, and closes it, so there's no rename.
                    continue;
                }
                let case = format!("{name}, {request:?} {at:?}");
                let share = Share::mounted("off-finishing").await;
                let local = Local::with("off-finishing-src", &[(name, bytes)]);
                let events = collector();
                let hold = share.server.hold(request, name, 0, at);
                let engine = crate::operations_host::test_engine();
                copy_onto(&share, &local, &[name], &events, &engine).await;
                stopped_at(&hold, &events).await;

                let opened = share.server.connections_opened();
                share.switch_off(Switch::EveryShare).await;
                settled(&events).await;

                assert!(stopped_by_the_switch(&events), "{case}");
                let there = share.server.file(DOCS, name);
                assert!(there.is_none_or(|there| there == bytes), "{case}: half a file");
                assert_eq!(local.read(name).as_deref(), Some(bytes), "{case}: the source stays");
                share.assert_over(opened).await;
                share.switch_on(Switch::EveryShare);
            }
        }
    }
}

// ── A waiting operation ──────────────────────────────────────────────────────

/// What waits behind the copy is stopped with it, for the same reason: its turn comes while
/// the system mount already serves the share, and it touches nothing there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_operation_ends_the_same_way_when_its_turn_comes() {
    for switch in BOTH {
        let share = Share::mounted("off-waiting").await;
        share.server.put_file(DOCS, "keep.txt", SMALL);
        let local = Local::with("off-waiting-src", &[("big.bin", &big()), ("next.txt", SMALL)]);
        let hold = share
            .server
            .hold(HeldRequest::Write, "big.bin", 1, HoldAt::BeforeItHappens);
        let engine = crate::operations_host::test_engine();
        let (running, deletes, copies) = (collector(), collector(), collector());
        copy_onto(&share, &local, &["big.bin"], &running, &engine).await;
        stopped_at(&hold, &running).await;
        engine
            .delete_files_start(
                Arc::clone(&deletes) as Arc<dyn OperationEventSink>,
                vec![share.at("keep.txt")],
                WriteOperationConfig::default(),
                Some(test_volume_id(&share.id)),
                Initiator::User,
                None,
            )
            .await
            .expect("it queues");
        copy_onto(&share, &local, &["next.txt"], &copies, &engine).await;

        let opened = share.server.connections_opened();
        share.switch_off(switch).await;
        // The very file, as the mount would show it.
        std::fs::write(share.mount.join("keep.txt"), SMALL).expect("a test file");
        for events in [&running, &deletes, &copies] {
            settled(events).await;
            assert!(stopped_by_the_switch(events), "{switch:?}");
        }

        assert_eq!(share.named(), ["keep.txt"], "{switch:?}");
        assert_eq!(names_in(&share.mount), ["keep.txt"], "{switch:?}");
        std::fs::remove_file(share.mount.join("keep.txt")).expect("still there");
        share.assert_over(opened).await;
        share.switch_on(switch);
    }
}

// ── Undoing what a transfer did before the switch ────────────────────────────

/// Undo is a new thing the person asks for, so it runs, over whatever serves the share by
/// then. It takes back the file that arrived and nothing else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_copy_can_be_undone_afterwards() {
    let log = TestOperationLog::opened("off-undo");
    let engine = crate::operations_host::test_engine_journaling_into(&log);
    let share = Share::mounted("off-undo").await;
    let local = Local::with("off-undo-src", &[("first.txt", SMALL), ("second.bin", &big())]);
    let events = collector();
    let hold = share
        .server
        .hold(HeldRequest::Write, "second.bin", 2, HoldAt::BeforeItHappens);
    let id = copy_onto(&share, &local, &["first.txt", "second.bin"], &events, &engine).await;
    stopped_at(&hold, &events).await;
    landed(&share, "first.txt", SMALL).await;
    share.switch_off(Switch::EveryShare).await;
    settled(&events).await;
    assert!(stopped_by_the_switch(&events));
    // The mount shows what's on the server, plus a file that was there all along.
    std::fs::write(share.mount.join("first.txt"), SMALL).expect("a test file");
    std::fs::write(share.mount.join("theirs.txt"), SMALL).expect("a test file");
    let arrived = std::fs::metadata(local.dir.join("first.txt"))
        .expect("the source")
        .modified()
        .expect("a date");
    std::fs::File::options()
        .write(true)
        .open(share.mount.join("first.txt"))
        .and_then(|file| file.set_modified(arrived))
        .expect("the date the copy kept");

    log.writer().flush_blocking().expect("the journal flushes");
    let opened = share.server.connections_opened();
    let report = engine
        .undo_operations(&[OperationId::from_wire(id)], Initiator::User, collector())
        .await;
    assert_eq!((report.restored, report.skipped), (1, 0), "{report:?}");
    assert_eq!(names_in(&share.mount), ["theirs.txt"]);
    assert_eq!(share.server.connections_opened(), opened, "the undo dialed nothing");
}

// ── A share kept inside Cmdr only ────────────────────────────────────────────

/// Disconnected, still saved, and not to be opened until the switch is back on: the refusal
/// says which switch, before anything is dialed or a password is asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_share_kept_in_app_is_disconnected_and_says_why_it_will_not_open() {
    for (switch, scope) in [
        (Switch::EveryShare, DirectOffScope::EveryShare),
        (Switch::ThisShare, DirectOffScope::ThisShare),
    ] {
        let share = Share::kept_in_app("off-in-app").await;
        let local = Local::with("off-in-app-src", &[("first.txt", SMALL), ("second.bin", &big())]);
        let events = collector();
        let hold = share
            .server
            .hold(HeldRequest::Write, "second.bin", 2, HoldAt::BeforeItHappens);
        let engine = crate::operations_host::test_engine();
        copy_onto(&share, &local, &["first.txt", "second.bin"], &events, &engine).await;
        stopped_at(&hold, &events).await;
        landed(&share, "first.txt", SMALL).await;

        let opened = share.server.connections_opened();
        share.switch_off(switch).await;
        settled(&events).await;
        assert!(stopped_by_the_switch(&events), "{switch:?}");
        assert_eq!(share.named(), ["first.txt"], "{switch:?}");
        assert!(
            crate::network_host::network().live.registry.get(&share.id).is_none(),
            "{switch:?}: disconnected"
        );
        let row = known_shares::share_by_volume_id(&share.id).expect("still in the Servers list");
        assert_eq!(
            direct_connection_enabled_for(share.own.live.registry, &share.id).await,
            Some(switch == Switch::EveryShare)
        );

        assert_eq!(way_in(&[HOST], DOCS, share.server.port()), WayIn::SwitchedOff(scope));
        let answer = share.opened_again("off-open").await;
        assert!(
            matches!(
                &answer,
                ServerConnectOutcome::DirectConnectionOff { server, share, scope: which }
                    if server == HOST && share == DOCS && *which == scope
            ),
            "{switch:?}: {answer:?}"
        );
        let again = crate::network::smb_in_app_only::register_smb_volume_in_app_only(
            &share.own,
            HOST,
            DOCS,
            None,
            None,
            share.server.port(),
        )
        .await;
        assert!(
            matches!(
                again,
                Err(crate::network::os_mount::MountError::DirectConnectionOff { .. })
            ),
            "{again:?}"
        );
        share.assert_over(opened).await;

        // What the offer does: the switch back on, and the same open works.
        share.switch_on(switch);
        let answer = share.opened_again("on-open").await;
        assert!(
            matches!(answer, ServerConnectOutcome::Connected { .. }),
            "{switch:?}: {answer:?}"
        );
        assert_eq!(row.share_name, DOCS);
    }
}

// ── Nothing brings it back ───────────────────────────────────────────────────

/// Everything that connects without a person's click, each after both switches: a wake or a
/// dropped connection's retry, a mount seen again (app start, the mount watcher, a pane),
/// the indexer and an agent, and the settings pushed once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_reconnects_afterwards() {
    for switch in BOTH {
        let share = Share::mounted("off-comes-back").await;
        share.server.put_file(DOCS, "a.txt", SMALL);
        let opened = share.server.connections_opened();
        share.switch_off(switch).await;

        let woken = share.direct.attempt_reconnect().await;
        assert!(
            matches!(woken, Err(VolumeError::DirectConnectionOff(_))),
            "{switch:?}: {woken:?}"
        );
        let read = share.direct.open_read_stream(&share.at("a.txt")).await.map(|_| ());
        assert!(
            matches!(read, Err(VolumeError::DirectConnectionOff(_))),
            "{switch:?}: {read:?}"
        );

        let mount = share.mount.to_string_lossy().into_owned();
        crate::network::smb_upgrade::register_smb_volume(
            &share.own,
            crate::network::smb_upgrade::MountToUpgrade {
                server: HOST,
                share: DOCS,
                mount_path: &mount,
                port: share.server.port(),
                username: None,
                password: None,
            },
            crate::network::os_mount_notice::FallbackNotice::Announce,
        )
        .await;
        crate::network::smb_pane_upgrade::upgrade_on_pane_open(&share.own, &share.id, |_| {});
        if switch == Switch::EveryShare {
            set_direct_connections_enabled(&share.own, false);
        }
        share.assert_over(opened).await;
        share.switch_on(switch);
    }
}

/// A dial that was already out when the switch flipped lands on nothing: its session is
/// closed instead of registered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dial_in_flight_at_the_flip_registers_nothing() {
    for switch in BOTH {
        crate::network::smb_switches::set_smb_in_app_only(true);
        let server = MemorySmbServer::start(&[DOCS]).await;
        let port = server.port();
        let hold: Hold = server.hold(HeldRequest::Open, "", 0, HoldAt::BeforeItHappens);
        let dial = tokio::spawn(crate::network::smb_in_app_only::register_smb_volume_in_app_only(
            crate::network_host::network(),
            HOST,
            DOCS,
            None,
            None,
            port,
        ));
        hold.reached().await;
        match switch {
            Switch::EveryShare => set_direct_connections_enabled(crate::network_host::network(), false),
            Switch::ThisShare => known_shares::set_direct_connection_enabled(HOST, DOCS, false),
        }
        hold.release();
        let answer = dial.await.expect("no panic");
        assert!(
            matches!(
                answer,
                Err(crate::network::os_mount::MountError::DirectConnectionOff { .. })
            ),
            "{switch:?}: {answer:?}"
        );
        server.all_connections_closed().await;
        match switch {
            Switch::EveryShare => set_direct_connections_enabled(crate::network_host::network(), true),
            Switch::ThisShare => allow_direct_connection(HOST, DOCS),
        }
    }
}

/// A person's "Connect directly" goes past a switch that's off already, but not past one they
/// flip after clicking: the click can wait seconds for a name, a password, or the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_click_still_on_its_way_at_the_flip_connects_nothing_and_one_after_it_does() {
    use crate::network::smb_connect_failure::UpgradeError;
    use crate::network::smb_upgrade::try_smb_upgrade;

    for switch in BOTH {
        for dialing in [false, true] {
            let case = format!("{switch:?}, already dialing: {dialing}");
            let server = MemorySmbServer::start(&[DOCS]).await;
            let mount = TestDir::new("off-click");
            let info = SmbMountInfo {
                port: server.port(),
                ..on_docs("").expect("a share")
            };
            let id = test_volume_id(&format!("smb-off-click-{}", server.port()));
            let click = |asked_by| {
                let (info, id, mount) = (info.clone(), id.clone(), mount.to_string_lossy().into_owned());
                async move {
                    try_smb_upgrade(crate::network_host::network(), &info, asked_by, &mount, None, None, &id).await
                }
            };

            let clicked = AskedBy::person();
            let hold = server.hold(HeldRequest::Open, "", 0, HoldAt::BeforeItHappens);
            let flip = || match switch {
                Switch::EveryShare => set_direct_connections_enabled(crate::network_host::network(), false),
                Switch::ThisShare => known_shares::set_direct_connection_enabled(HOST, DOCS, false),
            };
            let answer = if dialing {
                let dial = tokio::spawn(click(clicked));
                hold.reached().await;
                flip();
                hold.release();
                dial.await.expect("no panic")
            } else {
                flip();
                hold.release();
                click(clicked).await
            };
            assert!(matches!(answer, Err(UpgradeError::SwitchedOff)), "{case}: {answer:?}");
            server.all_connections_closed().await;
            assert!(
                crate::network_host::network().live.registry.get(id.as_str()).is_none(),
                "{case}: nothing registered"
            );

            // Clicking now is the newer choice (the click itself turns the share's own switch on).
            allow_direct_connection(HOST, DOCS);
            let answer = click(AskedBy::person()).await;
            assert!(answer.is_ok(), "{case}: {answer:?}");
            let direct = crate::network_host::network()
                .live
                .registry
                .get(id.as_str())
                .expect("it's registered");
            assert_eq!(direct.connection_state(), Some(ConnectionState::Direct), "{case}");
            crate::network_host::network().live.registry.unregister(id.as_str());
            set_direct_connections_enabled(crate::network_host::network(), true);
        }
    }
}

// ── An open file in the viewer ───────────────────────────────────────────────

/// The viewer's next read fails with the reason, and closing it works as ever.
#[test]
fn a_file_open_in_the_viewer_stops_reading_and_says_why() {
    let share = crate::network_host::network().host.runtime().block_on(async {
        let share = Share::mounted("off-viewer").await;
        // Past the size the viewer reads whole.
        share
            .server
            .put_file(DOCS, "big.log", &b"a line of text\n".repeat(400_000));
        share
    });
    let viewer = crate::file_viewer::app_viewer();
    let opened = viewer
        .open_session(&share.at("big.log"), &test_volume_id(&share.id))
        .expect("opens over the direct session");
    let read = |fraction| {
        viewer.get_lines(
            &opened.session_id,
            crate::file_viewer::SeekTarget::Fraction(fraction),
            200,
            &std::sync::atomic::AtomicBool::new(false),
        )
    };
    assert!(!read(0.2).expect("reads").rows.is_empty());
    crate::network_host::network()
        .host
        .clone()
        .runtime()
        .block_on(share.switch_off(Switch::EveryShare));
    let answer = read(0.9);
    assert!(
        matches!(answer, Err(crate::file_viewer::ViewerError::DirectConnectionOff)),
        "{:?}",
        answer.map(|chunk| chunk.rows.len())
    );
    viewer.close_session(&opened.session_id).expect("closes");
    share.switch_on(Switch::EveryShare);
}

// ── Every step of an operation that changes what's there ─────────────────────

#[path = "smb_switched_off_edits_test.rs"]
mod edits;
