//! ⌘V again after a stopped or canceled paste of a cut (#2681): it goes on from what the first try brought,
//! as "Move the rest" does. ❗ Every cell but the first two is a doubt, where the person is asked instead and
//! both files stay.

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, OperationId};

use super::{Ends, REMEMBERED, Served, StoppedMove, StoppedMoves};
use crate::carry_on_retry_tests::{put, stands};
use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::host::SinkDecorator;
use crate::manager::StartAgain;
use crate::stayed::WhatStayed;
use crate::testing::{app_path_buf, app_path_of};
use crate::transfer::volume::{FaultyOp, FaultyVolume};
use crate::types::{
    ConflictResolution, LandedBefore, VolumeCopyConfig, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent,
    WriteOperationError, WriteOperationStartResult,
};
use crate::undo_test_support::Journaled;

/// What [`StartAgain::start_again`] answers.
type Starting<'a> = Pin<Box<dyn Future<Output = Result<WriteOperationStartResult, WriteOperationError>> + Send + 'a>>;

const BUDGET: Duration = Duration::from_secs(5);
const BEFORE: u64 = 1_735_689_600;

/// Tells the engine of a stop where the app's sink does: at the terminal event.
struct TellsOfStops {
    inner: Arc<CollectorEventSink>,
    engine: crate::Operations,
    /// What to say stopped it, in place of a Cancel.
    stopped_by: Option<WriteOperationError>,
    /// A write that nobody confirmed came before the Cancel, which hides it.
    in_doubt: bool,
}

impl SinkDecorator for TellsOfStops {
    fn inner(&self) -> &dyn OperationEventSink {
        &*self.inner
    }
    fn emit_cancelled(&self, event: WriteCancelledEvent) {
        if !event.rollback.took_nothing_back() {
            return self.inner.emit_cancelled(event);
        }
        let id = OperationId::from_wire(event.operation_id.as_str());
        if self.in_doubt {
            let state = self.engine.registry().get(&id).expect("it's still known");
            state.note_landing_in_doubt(&app_path_buf("/to/b.txt"));
        }
        let error = self.stopped_by.as_ref();
        self.engine.retain_unfinished(&id, event.operation_type, error, None);
        self.inner.emit_cancelled(event);
    }
    fn emit_error(&self, event: WriteErrorEvent) {
        let id = OperationId::from_wire(event.operation_id.as_str());
        self.engine
            .retain_unfinished(&id, event.operation_type, Some(&event.error), None);
        self.inner.emit_error(event);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Between {
    Disks,
    /// From one server to another.
    Servers,
}

const BOTH: [Between; 2] = [Between::Disks, Between::Servers];

/// `cut/a.txt`, `cut/b.txt`, and `cut/c.txt`, on their way into `to`, which has a `b.txt` of its own, and
/// beside it `other`, as empty as `to` was.
struct Rig {
    journaled: Journaled,
    between: Between,
    dir: TestDir,
    src: Arc<InMemoryVolume>,
    dst: Arc<InMemoryVolume>,
    /// `cut` itself was cut, ❌ not the files in it.
    whole_folder: bool,
    is_move: bool,
    initiator: Initiator,
}

/// What the person does when a paste asks. ❗ After the start returned, as a person's press is.
enum OnAsk {
    Cancels,
    /// And that stopped it because of this, as far as the record hears.
    StopsBecauseOf(WriteOperationError),
    /// Right after a write that nobody confirmed.
    CancelsInDoubt,
    Skips,
    RollsBack,
}

/// How one paste ended.
struct Pasted {
    /// The names it asked about, in order.
    asked: Vec<String>,
    /// `None` when it was canceled at its first question.
    done: Option<WriteCompleteEvent>,
    id: OperationId,
    /// What it told, which its rest tells too.
    events: Arc<CollectorEventSink>,
}

/// The names it asked about, in order.
fn asked_about(events: &CollectorEventSink) -> Vec<String> {
    let name = |path: &str| path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
    let conflicts = events.conflicts.lock_ignore_poison();
    conflicts.iter().map(|clash| name(&clash.destination_path)).collect()
}

/// A way to start again that nobody takes.
struct NoStart;

impl StartAgain for NoStart {
    fn start_again<'a>(&'a self, _engine: &'a crate::Operations) -> Starting<'a> {
        unreachable!("nobody starts it")
    }
    fn of_what_stayed(&self, _stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>> {
        None
    }
    fn sparing_what_landed(&self, _stayed: &WhatStayed) -> Option<Arc<dyn StartAgain>> {
        None
    }
}

impl Rig {
    async fn new(between: Between) -> Self {
        let journaled = match between {
            Between::Disks => Journaled::between_disks(),
            Between::Servers => Journaled::with(|engine| engine),
        };
        Self::on(journaled, between).await
    }

    async fn on(journaled: Journaled, between: Between) -> Self {
        let make = |name: &str| Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000));
        let rig = Self {
            journaled,
            between,
            dir: TestDir::new("paste-again"),
            src: make("src"),
            dst: make("dst"),
            whole_folder: false,
            is_move: true,
            initiator: Initiator::User,
        };
        for name in ["a", "b", "c"] {
            rig.write(&format!("cut/{name}.txt"), "mine", BEFORE).await;
        }
        rig.write("to/b.txt", "theirs", BEFORE).await;
        rig.write("other/b.txt", "theirs", BEFORE).await;
        rig.serve();
        rig
    }

    /// Registers the two servers, as they connect. ❗ Again: another volume under the same id.
    fn serve(&self) {
        let volumes = self.journaled.engine.volumes();
        // One at a time, so `a` is there before `b` asks.
        let one_by_one = FaultyVolume::wrapping(Arc::clone(&self.src)).with_max_concurrent_ops(1);
        volumes.register(&test_volume_id("src"), one_by_one.arc() as Arc<dyn Volume>);
        self.serve_the_destination();
    }

    fn serve_the_destination(&self) {
        let one_by_one = FaultyVolume::wrapping(Arc::clone(&self.dst)).with_max_concurrent_ops(1);
        let volumes = self.journaled.engine.volumes();
        volumes.register(&test_volume_id("dst"), one_by_one.arc() as Arc<dyn Volume>);
    }

    fn server_of(&self, path: &str) -> &Arc<InMemoryVolume> {
        match path.starts_with("cut") {
            true => &self.src,
            false => &self.dst,
        }
    }

    fn native(&self, path: &str) -> PathBuf {
        self.dir.join(path)
    }

    fn app(&self, path: &str) -> AppPathBuf {
        match self.between {
            Between::Disks => app_path_of(&self.native(path)),
            Between::Servers => app_path_buf(&format!("/{path}")),
        }
    }

    async fn write(&self, path: &str, text: &str, date: u64) {
        match self.between {
            Between::Disks => {
                let native = self.native(path);
                std::fs::create_dir_all(native.parent().expect("a folder")).expect("mkdir");
                std::fs::write(&native, text).expect("write");
                let file = std::fs::File::options().write(true).open(&native).expect("it opens");
                let date = SystemTime::UNIX_EPOCH + Duration::from_secs(date);
                file.set_modified(date).expect("a date");
            }
            Between::Servers => {
                let (server, at) = (self.server_of(path), format!("/{path}"));
                if !stands(server, &at).await {
                    put(server, &at).await;
                }
                server.replace_file_from_outside(&app_path_buf(&at), text.as_bytes().to_vec(), date);
            }
        }
    }

    async fn read(&self, path: &str) -> Option<String> {
        if self.between == Between::Disks {
            return std::fs::read_to_string(self.native(path)).ok();
        }
        let mut stream = self.server_of(path).open_read_stream(&self.app(path)).await.ok()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk.expect("bytes"));
        }
        Some(String::from_utf8(bytes).expect("text"))
    }

    async fn remove(&self, path: &str) {
        match self.between {
            Between::Disks => std::fs::remove_file(self.native(path)).expect("it goes"),
            Between::Servers => self.server_of(path).delete(&self.app(path)).await.expect("it goes"),
        }
    }

    /// The first paste, canceled when it asks about `b`: `a` is in both places by then.
    async fn canceled(&self) -> Option<OperationId> {
        self.stopped_by(OnAsk::Cancels).await
    }

    async fn stopped_by(&self, on_ask: OnAsk) -> Option<OperationId> {
        let pasted = self.paste_with("to", None, on_ask).await;
        assert_eq!(pasted.asked, ["b.txt"], "{:?}", self.between);
        assert!(self.a_is_in_both().await, "{:?}", self.between);
        // Nothing is in the way of the next one but what the first one brought.
        self.remove("to/b.txt").await;
        Some(pasted.id)
    }

    async fn a_is_in_both(&self) -> bool {
        self.read("cut/a.txt").await.is_some() && self.read("to/a.txt").await.is_some()
    }

    /// ⌘V of what's still in `cut`, into `folder`. It's canceled at its first question.
    async fn paste(&self, folder: &str, first: Option<OperationId>) -> Pasted {
        self.paste_with(folder, first, OnAsk::Cancels).await
    }

    async fn paste_with(&self, folder: &str, first: Option<OperationId>, on_ask: OnAsk) -> Pasted {
        let mut sources = Vec::new();
        for path in ["cut/a.txt", "cut/b.txt", "cut/c.txt"] {
            if self.read(path).await.is_some() {
                sources.push(self.app(path));
            }
        }
        if self.whole_folder {
            sources = vec![self.app("cut")];
        }
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::new(TellsOfStops {
            inner: Arc::clone(&events),
            engine: self.journaled.engine.clone(),
            stopped_by: match &on_ask {
                OnAsk::StopsBecauseOf(why) => Some(why.clone()),
                OnAsk::Cancels | OnAsk::CancelsInDoubt | OnAsk::Skips | OnAsk::RollsBack => None,
            },
            in_doubt: matches!(on_ask, OnAsk::CancelsInDoubt),
        });
        let (from, to) = match self.between {
            Between::Disks => ("root", "root"),
            Between::Servers => ("src", "dst"),
        };
        let mut config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Stop,
            ..VolumeCopyConfig::default()
        };
        config.landed_before.go_on_from(first);
        let (engine, sink) = (&self.journaled.engine, Arc::clone(&sink) as Arc<dyn OperationEventSink>);
        let (from, to, by) = (test_volume_id(from), test_volume_id(to), self.initiator);
        let into = self.app(folder).wire().into_owned();
        let started = match self.is_move {
            true => {
                engine
                    .start_volume_move(sink, from, sources, to, into, config, by, None)
                    .await
            }
            false => {
                engine
                    .start_volume_copy(sink, from, sources, to, into, config, by, None)
                    .await
            }
        };
        let started = started.expect("the paste starts");
        let is_over = || !events.settled.lock_ignore_poison().is_empty();
        wait_until_async(BUDGET, "the paste asks or ends", || {
            is_over() || !events.conflicts.lock_ignore_poison().is_empty()
        })
        .await;
        let id = OperationId::from_wire(started.operation_id.as_str());
        if !is_over() {
            let engine = &self.journaled.engine;
            if matches!(on_ask, OnAsk::Skips) {
                let conflict_id = events.conflicts.lock_ignore_poison()[0].conflict_id;
                let _ = engine.resolve_write_conflict(&id, conflict_id, ConflictResolution::Skip, false);
            } else {
                engine.cancel_write_operation(&id, matches!(on_ask, OnAsk::RollsBack));
            }
            wait_until_async(BUDGET, "the paste settles", is_over).await;
        }
        let done = events.complete.lock_ignore_poison().first().cloned();
        Pasted {
            asked: asked_about(&events),
            done,
            id,
            events,
        }
    }

    /// The next paste asks about `a`, and leaves both files as they were.
    async fn assert_asks(&self, folder: &str, first: Option<OperationId>, cell: &str) {
        let before = (
            self.read("cut/a.txt").await,
            self.read(&format!("{folder}/a.txt")).await,
        );
        let pasted = self.paste(folder, first).await;
        assert_eq!(pasted.asked, ["a.txt"], "❗ {cell}, {:?}", self.between);
        let after = (
            self.read("cut/a.txt").await,
            self.read(&format!("{folder}/a.txt")).await,
        );
        assert!(before == after && before.0.is_some(), "❗ {cell}: {after:?}");
    }
}

/// The issue's first box.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_paste_asks_nothing_and_every_file_ends_up_in_one_place() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await;

        let pasted = rig.paste("to", first).await;

        assert!(
            pasted.asked.is_empty(),
            "❗ {between:?}: asked about {:?}",
            pasted.asked
        );
        let done = pasted.done.expect("it goes through");
        assert_eq!((done.files_skipped, done.files_brought_before), (0, 0), "{done:?}");
        for name in ["a.txt", "b.txt", "c.txt"] {
            assert_eq!(rig.read(&format!("cut/{name}")).await, None, "❗ {between:?}: {name}");
            let landed = rig.read(&format!("to/{name}")).await;
            assert_eq!(landed.as_deref(), Some("mine"), "❗ {between:?}: {name}");
        }
    }
}

/// A file in a folder that can't be read stopped it, so nobody pressed Cancel.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_whose_paste_an_error_stopped_goes_on_the_same_way() {
    let mut rig = Rig::new(Between::Servers).await;
    rig.whole_folder = true;
    rig.write("to/cut/b.txt", "theirs", BEFORE).await;
    let gone_bad = VolumeError::PermissionDenied {
        path: "/cut/c.txt".to_owned(),
        raw_os_error: None,
    };
    let src = FaultyVolume::wrapping(Arc::clone(&rig.src)).with_max_concurrent_ops(1);
    let src = src.failing_call_at(FaultyOp::OpenReadStream, "/cut/c.txt", 1, gone_bad);
    let volumes = rig.journaled.engine.volumes();
    volumes.register(&test_volume_id("src"), src.arc() as Arc<dyn Volume>);
    let stopped = rig.paste_with("to", None, OnAsk::Skips).await;
    assert!(stopped.done.is_none(), "it stopped at c: {:?}", stopped.done);
    let (cut, landed) = (rig.read("cut/a.txt").await, rig.read("to/cut/a.txt").await);
    assert!(cut.is_some() && landed.is_some(), "a is in both: {cut:?}, {landed:?}");
    rig.remove("to/cut/b.txt").await;

    let pasted = rig.paste("to", Some(stopped.id)).await;

    assert!(pasted.asked.is_empty(), "❗ asked about {:?}", pasted.asked);
    for name in ["a.txt", "b.txt", "c.txt"] {
        assert_eq!(rig.read(&format!("cut/{name}")).await, None, "❗ {name}");
        let landed = rig.read(&format!("to/cut/{name}")).await;
        assert_eq!(landed.as_deref(), Some("mine"), "❗ {name}");
    }
}

/// A try that goes on from another hands on what both brought.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_third_paste_knows_what_the_first_one_brought() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await;
        rig.write("to/c.txt", "theirs", BEFORE).await;
        let second = rig.paste("to", first).await;
        assert_eq!(second.asked, ["c.txt"], "{between:?}");
        rig.remove("to/c.txt").await;

        let third = rig.paste("to", Some(second.id)).await;

        assert!(third.asked.is_empty(), "❗ {between:?}: {:?}", third.asked);
        assert_eq!(rig.read("cut/a.txt").await, None, "❗ {between:?}");
    }
}

/// The issue's second box, on either side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changed_on_either_side_is_asked_about() {
    for between in BOTH {
        for path in ["cut/a.txt", "to/a.txt"] {
            // Another size, and the same one with another date.
            for (text, date) in [("longer", BEFORE), ("mine", BEFORE + 500)] {
                let rig = Rig::new(between).await;
                let first = rig.canceled().await;
                rig.write(path, text, date).await;
                rig.assert_asks("to", first, &format!("{path} is {text} of {date}"))
                    .await;
            }
        }
    }
}

/// Nothing but the bytes tells, so nobody asks, and ❗ the comparison keeps both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_bytes_of_the_same_size_and_date_keep_both_files() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await;
        rig.write("to/a.txt", "else", BEFORE).await;

        let pasted = rig.paste("to", first).await;

        assert_eq!(rig.read("cut/a.txt").await.as_deref(), Some("mine"), "❗ {between:?}");
        assert_eq!(rig.read("to/a.txt").await.as_deref(), Some("else"), "❗ {between:?}");
        assert_eq!(pasted.done.expect("it goes through").files_brought_before, 1);
    }
}

/// ❗ One the first try never brought is somebody else's, however much it looks like the original.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_alike_the_first_try_did_not_bring_is_asked_about() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await;
        rig.write("to/c.txt", "mine", BEFORE).await;

        let pasted = rig.paste("to", first).await;

        assert_eq!(pasted.asked, ["c.txt"], "❗ {between:?}");
        assert!(rig.read("cut/c.txt").await.is_some(), "❗ {between:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paste_into_another_folder_is_a_new_job() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await;
        rig.write("other/a.txt", "mine", BEFORE).await;
        rig.assert_asks("other", first, "another folder").await;
    }
}

/// A file that landed as `a (1).txt` is known by where it came from alone, so the places have to be the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_record_is_for_a_job_between_the_very_same_places() {
    let rig = Rig::new(Between::Servers).await;
    let first = rig.canceled().await;
    let ends = |source: &str, destination: &str, folder: &str| Ends {
        source: test_volume_id(source),
        destination: test_volume_id(destination),
        folder: folder.to_owned(),
    };
    let is_known = |ends: Ends| {
        let mut config = VolumeCopyConfig::default();
        config.landed_before.go_on_from(first.clone());
        let (config, _) = rig.journaled.engine.going_on(config, &ends);
        config.landed_before.all.is_some()
    };

    assert!(is_known(ends("src", "dst", "/to")));
    for other in [
        ends("src", "dst", "/other"),
        ends("src", "dst", "/TO"),
        ends("dst", "dst", "/to"),
        ends("src", "src", "/to"),
    ] {
        assert!(!is_known(other.clone()), "❗ {other:?}");
    }
}

/// Only the last few are kept.
#[test]
fn the_oldest_stopped_move_is_forgotten() {
    let mut moves = StoppedMoves::default();
    let id = |n: usize| OperationId::from_wire(format!("op-{n}"));
    for n in 0..=REMEMBERED {
        let stopped = StoppedMove {
            ends: Ends {
                source: test_volume_id("src"),
                destination: test_volume_id("dst"),
                folder: "/to".to_owned(),
            },
            served: Served::default(),
            landed: LandedBefore::default(),
            rest: Arc::new(NoStart),
        };
        moves.remember(&id(n), stopped, None);
    }
    assert!(moves.of(&id(0)).is_none() && moves.of(&id(1)).is_some() && moves.of(&id(REMEMBERED)).is_some());
}

/// A pulled drive can have lost bytes under a name, a size, and a date that look right.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pulled_drive_or_an_unconfirmed_write_leaves_no_record() {
    for between in BOTH {
        let path = || "x".to_owned();
        let pulled = WriteOperationError::DeviceDisconnected {
            path: path(),
            side: None,
        };
        for (cell, on_ask) in [
            ("pulled", OnAsk::StopsBecauseOf(pulled)),
            (
                "unconfirmed",
                OnAsk::StopsBecauseOf(WriteOperationError::WriteNotConfirmed { path: path() }),
            ),
            ("unconfirmed, then a Cancel", OnAsk::CancelsInDoubt),
        ] {
            let rig = Rig::new(between).await;
            let first = rig.stopped_by(on_ask).await;
            rig.assert_asks("to", first, cell).await;
        }
    }
}

/// Unplugged after the Cancel, and back: the same id, served by another volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_went_and_came_back_since_is_asked_about() {
    let rig = Rig::new(Between::Servers).await;
    let first = rig.canceled().await;
    rig.serve_the_destination();
    rig.assert_asks("to", first, "it came back").await;

    let rig = Rig::new(Between::Disks).await;
    let first = rig.canceled().await;
    rig.journaled.engine.register_local_root();
    rig.assert_asks("to", first, "it came back").await;
}

/// What a restart leaves: nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_record_it_asks_as_ever() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        rig.canceled().await;
        rig.assert_asks("to", None, "no record").await;
    }
}

/// The history offers both pastes, in either order, and one alone. ❗ Each file is always in one place at least,
/// and all are home once both are undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_either_paste_or_both_loses_nothing() {
    for between in BOTH {
        for order in [&[1, 0][..], &[0, 1], &[0], &[1]] {
            let cell = format!("{between:?}, undoing {order:?}");
            let rig = Rig::new(between).await;
            let first = rig.canceled().await.expect("its id");
            let second = rig.paste("to", Some(first.clone())).await;
            assert!(second.done.is_some(), "{cell}");
            rig.journaled.log.writer().flush_blocking().expect("the journal drains");
            let ids = [first, second.id];

            for undone in order {
                rig.journaled.undo(&ids[*undone]).await;
            }

            for name in ["a.txt", "b.txt", "c.txt"] {
                let home = rig.read(&format!("cut/{name}")).await;
                let landed = rig.read(&format!("to/{name}")).await;
                assert!(home.is_some() || landed.is_some(), "❗ {cell}: {name}");
                if order.contains(&1) {
                    assert_eq!(home.as_deref(), Some("mine"), "❗ {cell}: {name}");
                }
            }
        }
    }
}

/// An undo of the first paste in between takes its copy back, so the next one brings it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paste_after_the_first_one_was_undone_brings_everything() {
    for between in BOTH {
        let rig = Rig::new(between).await;
        let first = rig.canceled().await.expect("its id");
        rig.journaled.log.writer().flush_blocking().expect("the journal drains");
        rig.journaled.undo(&first).await;
        assert!(rig.read("cut/a.txt").await.is_some(), "❗ {between:?}");

        let pasted = rig.paste("to", Some(first)).await;

        assert!(pasted.done.is_some(), "{between:?}: {:?}", pasted.asked);
        for name in ["a.txt", "b.txt", "c.txt"] {
            let landed = rig.read(&format!("to/{name}")).await;
            assert_eq!(landed.as_deref(), Some("mine"), "❗ {between:?}: {name}");
        }
    }
}

/// ❗ The destination folder is gone, and a link to the folder of the originals has its name.
#[cfg(unix)] // Making a symlink takes a privilege on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_that_became_a_link_to_the_originals_takes_none() {
    let rig = Rig::new(Between::Disks).await;
    let first = rig.canceled().await;
    std::fs::remove_dir_all(rig.native("to")).expect("it goes");
    std::os::unix::fs::symlink(rig.native("cut"), rig.native("to")).expect("a link");

    rig.paste("to", first).await;

    for name in ["a.txt", "b.txt", "c.txt"] {
        assert_eq!(
            rig.read(&format!("cut/{name}")).await.as_deref(),
            Some("mine"),
            "❗ {name}"
        );
    }
}

/// The button that starts the rest (#261), over the same rig.
#[path = "rest_button_tests.rs"]
mod rest_button;

/// The same button, pressed before the right it lacked is back (#261).
#[path = "still_refused_tests.rs"]
mod still_refused;

/// A rest that's canceled while it waits for its drives (#261).
#[path = "still_waiting_tests.rs"]
mod still_waiting;
