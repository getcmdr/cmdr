//! Items nobody can tell about (`not_sure.rs`): the server went away while the step that names the file
//! was on its way, so the job stops and says which file that was, apart from what failed.
//!
//! ❗ Every cell about a move names what must STILL be at the source. The file may never have landed.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::{ConnectionState, InMemoryVolume, Volume};
use cmdr_operation_log::types::OperationId;

use crate::event_sinks::CollectorEventSink;
use crate::host::OwnWrites;
use crate::outage_slot::OutagePolicy;
use crate::state::{StopRequest, WriteOperationState};
use crate::testing::{TestOperations, app_path_buf, app_path_bufs, app_path_of};
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::types::{ConflictResolution, NotTransferred, VolumeCopyConfig, WriteOperationError};
use crate::undo_test_support::{Journaled, Route};

const FILES: [&str; 6] = ["/0.txt", "/1.txt", "/2.txt", "/3.txt", "/4.txt", "/5.txt"];
const SIDES: [RenameDrop; 2] = [RenameDrop::BeforeTheServerSeesIt, RenameDrop::AfterTheServerPerformsIt];

/// A server that never comes back costs a cell this budget, however busy the machine is.
const POLICY: OutagePolicy = OutagePolicy {
    budget: Duration::from_millis(200),
    cadence: &[Duration::from_millis(10)],
    poll_every: Duration::from_millis(5),
    attempt_timeout: Duration::from_secs(1),
};
/// For a cell whose server does come back, or whose person stops it first.
const PATIENT: OutagePolicy = OutagePolicy {
    budget: Duration::from_secs(3600),
    ..POLICY
};

struct Nas {
    source: Arc<InMemoryVolume>,
    inner: Arc<InMemoryVolume>,
    nas: Arc<OutageVolume>,
    state: Arc<WriteOperationState>,
    _engine: TestOperations,
}

fn memory(name: &str, at_once: usize) -> InMemoryVolume {
    let volume = InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000);
    volume.with_remote_window(at_once)
}

async fn put(volume: &dyn Volume, path: &str) {
    if let Some(folder) = cmdr_fs::app_path::PathArithmetic::parent(&*app_path_buf(path)) {
        volume.create_directory_all(folder).await.expect("a folder");
    }
    let made = volume.create_file(&app_path_buf(path), path.as_bytes()).await;
    made.expect("a file");
}

/// Whether `volume` has all of the file that was seeded at `path` there.
async fn has(volume: &dyn Volume, path: &str) -> bool {
    let size = volume
        .get_metadata(&app_path_buf(path))
        .await
        .ok()
        .and_then(|it| it.size);
    size == Some(path.len() as u64)
}

fn paths(list: &NotTransferred) -> Vec<&str> {
    list.not_sure.iter().map(|item| &*item.path).collect()
}

/// Waits for `nas` to lose its session.
async fn until_gone(nas: &OutageVolume) {
    let is_gone = || nas.connection_state() != Some(ConnectionState::Direct);
    cmdr_fs::testing::wait_until_async(Duration::from_secs(60), "the server to go", is_gone).await;
}

impl Nas {
    /// `at_once`: how many files go at once.
    async fn new(carries_on: bool, at_once: usize) -> Self {
        Self::waiting(carries_on, at_once, POLICY).await
    }

    async fn waiting(carries_on: bool, at_once: usize, policy: OutagePolicy) -> Self {
        let engine = TestOperations::new();
        let source = Arc::new(memory("From", at_once));
        for path in FILES {
            put(&*source, path).await;
        }
        let inner = Arc::new(memory("Testnas", at_once));
        let nas = OutageVolume::wrap(Arc::clone(&inner), "carry-on-unsure");
        let state = engine.new_operation_state(Duration::ZERO).with_outage_policy(policy);
        let state = Arc::new(if carries_on { state.carrying_on() } else { state });
        Self {
            source,
            inner,
            nas,
            state,
            _engine: engine,
        }
    }

    async fn run(&self, is_move: bool) -> Result<(), WriteOperationError> {
        let from = Arc::clone(&self.source) as Arc<dyn Volume>;
        self.run_from(from, is_move, "/", &FILES).await
    }

    async fn run_from(
        &self,
        from: Arc<dyn Volume>,
        is_move: bool,
        into: &str,
        picked: &[&str],
    ) -> Result<(), WriteOperationError> {
        let (id, events) = (OperationId::from_wire("unsure"), Arc::new(CollectorEventSink::new()));
        let to = Arc::clone(&self.nas) as Arc<dyn Volume>;
        let (picked, into, config) = (app_path_bufs(picked), app_path_buf(into), VolumeCopyConfig::default());
        let state = &self.state;
        let ended = match is_move {
            true => crate::move_volumes_with_progress(events, &id, state, from, &picked, to, &into, &config).await,
            false => crate::copy_volumes_with_progress(events, &id, state, from, &picked, to, &into, &config).await,
        };
        ended.map(drop).map_err(|failure| failure.error)
    }

    fn list(&self) -> Option<NotTransferred> {
        self.state.carry_on.not_transferred()
    }

    /// ❗ No original is gone unless its file is whole at the destination and the list is sure of it.
    async fn assert_originals(&self, is_move: bool, list: Option<&NotTransferred>) {
        for path in FILES {
            let is_unsure = list.is_some_and(|list| paths(list).contains(&path));
            let (here, there) = (has(&*self.source, path).await, has(&*self.inner, path).await);
            let may_be_gone = is_move && there && !is_unsure;
            assert!(here || may_be_gone, "❗ {path}: there {there}, {list:?}");
        }
    }

    /// None of them failed, and one is where the list says or nowhere, by whether the server did it. Of
    /// several at once, each that was asking for its name as the server went is another.
    async fn assert_unsure(&self, is_move: bool, landed: bool, at_once: usize, cell: &str) {
        let list = self.list().unwrap_or_else(|| panic!("{cell}: it has a list"));
        assert_eq!((list.files, list.items.len()), (0, 0), "{cell}: none failed: {list:?}");
        assert!((1..=at_once).contains(&list.not_sure.len()), "{cell}: {list:?}");
        let mut are_there = 0;
        for item in &list.not_sure {
            assert!(!item.is_folder && item.place == item.path, "{cell}: {list:?}");
            are_there += usize::from(has(&*self.inner, &item.place).await);
        }
        assert_eq!(are_there, usize::from(landed), "{cell}: {list:?}");
        self.assert_originals(is_move, Some(&list)).await;
    }
}

/// ❗ The rename that names the file went out, and the server went away for good. Whether it did it or
/// not, the job says the same, since it can't know, and a move keeps the original either way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_landing_the_server_never_answered_is_listed_as_not_sure() {
    for (side, landed) in SIDES.into_iter().zip([false, true]) {
        for (is_move, at_once) in [(false, 1), (true, 1), (false, 4), (true, 4)] {
            let cell = format!("landed: {landed}, move: {is_move}, at once: {at_once}");
            let rig = Nas::new(true, at_once).await;
            rig.nas.drop_at_rename(1, side);
            let error = rig.run(is_move).await.expect_err("it stops");
            assert!(
                matches!(error, WriteOperationError::ServerConnectionLost { .. }),
                "{cell}: {error:?}"
            );
            rig.assert_unsure(is_move, landed, at_once, &cell).await;
        }
    }
}

/// The same where a write goes straight to its final name, as an object store's does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_at_its_final_name_that_got_no_answer_is_listed_as_not_sure() {
    for (is_move, at_once) in [(false, 1), (true, 1), (true, 4)] {
        let cell = format!("move: {is_move}, at once: {at_once}");
        let rig = Nas::new(true, at_once).await;
        rig.nas.publish_writes_whole();
        rig.nas.drop_after_write(1);
        rig.run(is_move).await.expect_err("it stops");
        rig.assert_unsure(is_move, true, at_once, &cell).await;
    }
}

/// A server lost while the bytes were still going to their scratch file: the file provably didn't land,
/// and it's the job's own failure, as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_provably_didnt_land_isnt_listed_as_not_sure() {
    let rig = Nas::new(true, 1).await;
    rig.nas.drop_at_write(1);
    rig.run(true).await.expect_err("it stops");
    assert!(rig.list().is_none(), "{:?}", rig.list());
    rig.assert_originals(true, None).await;
}

/// The server came back, and it was asked. The job is sure of every file again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_landing_that_rode_out_the_drop_is_no_ones_doubt() {
    for (side, whole) in [(SIDES[0], false), (SIDES[1], false), (SIDES[1], true)] {
        let rig = Nas::waiting(true, 1, PATIENT).await;
        match whole {
            true => {
                rig.nas.publish_writes_whole();
                rig.nas.drop_after_write(1);
            }
            false => rig.nas.drop_at_rename(1, side),
        }
        let nas = Arc::clone(&rig.nas);
        let comes_back = async move {
            until_gone(&nas).await;
            nas.become_reachable();
        };
        let (ended, ()) = tokio::join!(rig.run(true), comes_back);
        ended.expect("it goes through");
        assert!(rig.list().is_none(), "{:?}", rig.list());
        for path in FILES {
            assert!(has(&*rig.inner, path).await && !has(&*rig.source, path).await, "{path}");
        }
    }
}

/// ❗ A Cancel during that wait ends it, and the file is no surer for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_a_landing_is_in_doubt_lists_it() {
    for at_once in [1, 4] {
        let rig = Nas::waiting(true, at_once, PATIENT).await;
        rig.nas.drop_at_rename(1, SIDES[1]);
        let (nas, state) = (Arc::clone(&rig.nas), Arc::clone(&rig.state));
        let cancels = async move {
            until_gone(&nas).await;
            state.request_stop(StopRequest::KeepPartials).expect("it runs");
        };
        let (ended, ()) = tokio::join!(rig.run(true), cancels);
        let error = ended.expect_err("it's canceled");
        assert!(matches!(error, WriteOperationError::Cancelled { .. }), "{error:?}");
        rig.assert_unsure(true, true, at_once, &format!("at once: {at_once}"))
            .await;
    }
}

/// A move inside one volume renames the original itself, so it's at one end or the other, and the list
/// says which two. A folder is one item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_inside_one_volume_lists_the_item_nobody_heard_about() {
    for (side, landed) in SIDES.into_iter().zip([false, true]) {
        for merges in [false, true] {
            let rig = Nas::new(true, 1).await;
            for path in ["/photos/a.txt", "/photos/deep/b.txt"] {
                put(&*rig.inner, path).await;
            }
            if merges {
                put(&*rig.inner, "/into/photos/old.txt").await;
            } else {
                put(&*rig.inner, "/into/old.txt").await;
            }
            let (item, place, is_folder) = match merges {
                true => ("/photos/a.txt", "/into/photos/a.txt", false),
                false => ("/photos", "/into/photos", true),
            };
            rig.nas.drop_at_rename_of(Path::new(item), side);
            let volume = Arc::clone(&rig.nas) as Arc<dyn Volume>;
            let (id, events) = (OperationId::from_wire("unsure"), Arc::new(CollectorEventSink::new()));
            let ended = crate::transfer::volume::move_within_same_volume_with_progress(
                events,
                &id,
                &rig.state,
                volume,
                &app_path_bufs(["/photos"]),
                &app_path_buf("/into"),
                &VolumeCopyConfig::default(),
            )
            .await;
            ended.expect_err("it stops");
            let list = rig.list().expect("a list");
            assert_eq!(
                (list.files, list.items.len(), list.not_sure.len()),
                (0, 0, 1),
                "{list:?}"
            );
            let unsure = &list.not_sure[0];
            assert_eq!(
                (&*unsure.path, &*unsure.place, unsure.is_folder),
                (item, place, is_folder)
            );
            let at = |path: &'static str| {
                let inner = Arc::clone(&rig.inner);
                async move { inner.exists(&app_path_buf(path)).await }
            };
            assert_eq!((at(item).await, at(place).await), (!landed, landed));
        }
    }
}

/// ❗ An engine that stops at its first failure says what it always said, and lists nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_the_switch_an_unanswered_landing_stops_the_job_as_it_always_did() {
    for side in SIDES {
        for is_move in [false, true] {
            let rig = Nas::new(false, 1).await;
            rig.nas.drop_at_rename(1, side);
            let error = rig.run(is_move).await.expect_err("it stops");
            assert!(
                matches!(error, WriteOperationError::ServerConnectionLost { .. }),
                "{error:?}"
            );
            assert!(rig.list().is_none());
            rig.assert_originals(is_move, None).await;
        }
    }
}

/// A one-pass archive's members land one by one, and one of them can go unanswered too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_of_an_archive_whose_landing_got_no_answer_is_listed_as_not_sure() {
    let dir = TestDir::new("carry-on-unsure-tar");
    let path = dir.join("box.tar.gz");
    let mut tar = ::tar::Builder::new(flate2::write::GzEncoder::new(
        std::fs::File::create(&path).expect("create"),
        flate2::Compression::none(),
    ));
    for name in ["d/a.txt", "d/b.txt", "d/c.txt"] {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(name.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, name.as_bytes()).expect("append");
    }
    tar.into_inner().and_then(|gz| gz.finish()).expect("finish");
    let archive: Arc<dyn Volume> = Arc::new(cmdr_archive::ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        app_path_of(&path),
        cmdr_archive::ArchiveFormat::Tar(cmdr_archive::TarCodec::Gzip),
        cmdr_fs::volume::host::VolumeHost::detached(),
    ));
    let rig = Nas::new(true, 1).await;
    rig.nas.drop_at_rename(1, SIDES[1]);
    let picked = path.join("d");
    let ended = rig
        .run_from(archive, false, "/", &[picked.to_str().expect("text")])
        .await;
    ended.expect_err("it stops");
    let list = rig.list().expect("a list");
    assert_eq!((list.files, list.not_sure.len()), (0, 1), "{list:?}");
    assert!(list.not_sure[0].path.ends_with("box.tar.gz/d/b.txt"), "{list:?}");
    assert_eq!(list.not_sure[0].place, "/d/b.txt");
}

/// A share the OS mounted, that loses the answer to the rename onto a file of this name.
struct LosesTheAnswer {
    onto: &'static str,
    did_it: bool,
}

impl OwnWrites for LosesTheAnswer {
    fn announce(&self, _path: &Path) {}

    fn loses_the_answer(&self, to: &Path) -> Option<bool> {
        to.ends_with(self.onto).then_some(self.did_it)
    }
}

/// The local engines meet it on a share the OS mounted: a copy and both kinds of move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_landing_that_got_no_answer_is_listed_as_not_sure() {
    for carries_on in [true, false] {
        for did_it in [true, false] {
            for (is_move, staged) in [(false, false), (true, false), (true, true)] {
                local_cell(carries_on, did_it, is_move, staged).await;
            }
        }
    }
}

async fn local_cell(carries_on: bool, did_it: bool, is_move: bool, staged: bool) {
    let cell = format!("carries on: {carries_on}, did it: {did_it}, move: {is_move}, staged: {staged}");
    let dir = TestDir::new("carry-on-unsure");
    let (from, to) = (dir.join("from"), dir.join("to"));
    for folder in [&from, &to] {
        std::fs::create_dir(folder).expect("mkdir");
    }
    let names = ["a.txt", "b.txt", "c.txt"];
    for name in names {
        std::fs::write(from.join(name), name).expect("write");
    }
    let share = Arc::new(LosesTheAnswer {
        onto: "to/b.txt",
        did_it,
    });
    let journaled = Journaled::with(|engine| {
        let engine = engine.own_writes(share);
        let engine = if carries_on {
            engine.carrying_on_past_failures()
        } else {
            engine
        };
        if staged {
            engine.items_on_another_disk(|_| true)
        } else {
            engine
        }
    });
    let sources = names.map(|name| app_path_of(&from.join(name))).to_vec();
    let (route, skip) = (Route::on_the_disk(is_move), ConflictResolution::Skip);
    let events = journaled.events.clone();
    journaled
        .transfer(route, sources, &app_path_of(&to), skip, events)
        .await;

    if !carries_on && did_it && is_move && !staged {
        // An engine that stops takes the item at the name for a clash, and leaves it out.
        assert!(to.join("b.txt").exists(), "❗ {cell}");
        return;
    }
    assert!(journaled.events.complete.lock_ignore_poison().is_empty(), "{cell}");
    let failed = journaled.events.errors.lock_ignore_poison();
    let list = failed.first().expect("it stops").not_transferred.clone();
    // ❗ A rename took the original itself, where it did it.
    let is_renamed = is_move && !staged;
    assert_eq!(from.join("b.txt").exists(), !(is_renamed && did_it), "❗ {cell}");
    assert!(from.join("c.txt").exists(), "❗ {cell}");
    assert!(is_renamed || from.join("a.txt").exists(), "❗ {cell}");
    if !carries_on {
        assert!(list.is_none(), "{cell}: {list:?}");
        return;
    }
    let list = list.unwrap_or_else(|| panic!("{cell}: it has a list"));
    assert_eq!((list.files, list.not_sure.len()), (0, 1), "{cell}: {list:?}");
    let unsure = &list.not_sure[0];
    assert_eq!(unsure.path, app_path_of(&from.join("b.txt")).wire(), "{cell}");
    assert_eq!(unsure.place, app_path_of(&to.join("b.txt")).wire(), "{cell}");
}
