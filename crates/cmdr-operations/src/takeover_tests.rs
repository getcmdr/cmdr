//! A share gets a newer connection while an operation runs on the one before it.
//!
//! The order is the app's (`connect_wiring::register_retiring_displaced`): the newcomer serves
//! the id first, and the displaced one is retired a moment later, so for that moment both work.
//! Every cell tries the takeover after each call the operation makes on the old connection.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::event_sinks::{CollectorEventSink, OperationEventSink};
use crate::testing::{TestOperationLog, TestOperations, app_paths_of};
use crate::transfer::volume::Firing;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationConfig, WriteOperationStartResult};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{ConnectionState, InMemoryVolume, Retirement, Volume};
use cmdr_operation_log::types::{Initiator, OperationId};

const WAIT: Duration = Duration::from_secs(10);
const SHARE: &str = "smb-raced";
const OTHER_SHARE: &str = "smb-other";
const LAPTOP: &str = "laptop";

type Act = Box<dyn FnOnce() + Send>;

/// One connection to the share: the files are the server's, the retirement its own.
struct Connection {
    files: Arc<InMemoryVolume>,
    retirement: Retirement,
    calls: AtomicUsize,
    /// What happens once the numbered call is through.
    acts: Mutex<Vec<(usize, Act)>>,
}

impl Connection {
    fn to(files: &Arc<InMemoryVolume>) -> Arc<Self> {
        Arc::new(Self {
            files: Arc::clone(files),
            retirement: Retirement::new(),
            calls: AtomicUsize::new(0),
            acts: Mutex::new(Vec::new()),
        })
    }

    fn count(&self, _method: &'static str, _paths: Vec<AppPathBuf>, _fallible: bool) -> Firing {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let due: Vec<Act> = {
            let mut acts = self.acts.lock_ignore_poison();
            let (due, later) = acts.drain(..).partition(|(at, _)| *at == call);
            *acts = later;
            due.into_iter().map(|(_, act)| act).collect()
        };
        if due.is_empty() {
            return Firing::default();
        }
        Firing {
            fail: None,
            after: Some(Box::pin(async move { due.into_iter().for_each(|act| act()) })),
        }
    }
}

crate::forward_volume_methods!(impl Volume for Connection, files => every_other_method; traced by count {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn retirement(&self) -> Option<&Retirement> {
        Some(&self.retirement)
    }

    fn on_superseded(&self) {
        self.retirement.retire();
    }
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Work {
    CopyToTheShare,
    MoveOffTheShare,
    MoveWithinTheShare,
    /// Onto itself, with "Overwrite": taken for two items, the file would replace itself and go.
    MoveOntoItself,
    Delete,
    Undo,
}

struct World {
    engine: TestOperations,
    log: TestOperationLog,
    files: Arc<InMemoryVolume>,
    laptop: Arc<InMemoryVolume>,
    /// Another share, with the same paths on it.
    other: Arc<InMemoryVolume>,
    sink: Arc<CollectorEventSink>,
    old: Arc<Connection>,
}

async fn holding(files: &[(&str, &str)]) -> Arc<InMemoryVolume> {
    let volume = Arc::new(
        InMemoryVolume::new("files")
            .with_space_info(10_000_000, 10_000_000)
            .with_connection_state(ConnectionState::Direct),
    );
    for folder in ["/dir", "/dir/sub", "/elsewhere"] {
        volume.create_directory(app_path(folder)).await.expect("a new folder");
    }
    for (path, text) in files {
        volume
            .create_file(app_path(path), text.as_bytes())
            .await
            .expect("a new file");
    }
    volume
}

fn app_path(text: &str) -> &AppPath {
    AppPath::from_normalized(text).expect("a canonical test path")
}

/// What's on the share, and on the laptop.
const SEEDED: [(&str, &str); 2] = [("/dir/a.txt", "share a"), ("/dir/sub/b.txt", "share b")];
const LAPTOPS: [(&str, &str); 2] = [("/dir/new.txt", "laptop new"), ("/dir/newer.txt", "laptop newer")];

/// Every file under `/`, with its text.
async fn all_files(volume: &InMemoryVolume) -> Vec<(String, String)> {
    let (mut found, mut folders) = (Vec::new(), vec!["/".to_string()]);
    while let Some(folder) = folders.pop() {
        for entry in volume.list_directory(app_path(&folder), None).await.expect("listed") {
            let path = entry.path.wire().into_owned();
            if entry.is_directory {
                folders.push(path);
            } else {
                let mut stream = volume.open_read_stream(app_path(&path)).await.expect("opened");
                let mut bytes = Vec::new();
                while let Some(chunk) = stream.next_chunk().await {
                    bytes.extend(chunk.expect("read"));
                }
                found.push((path, String::from_utf8(bytes).expect("test text")));
            }
        }
    }
    found.sort();
    found
}

fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut files: Vec<_> = files.iter().map(|(p, t)| (p.to_string(), t.to_string())).collect();
    files.sort();
    files
}

impl World {
    async fn new(label: &str) -> Self {
        let log = TestOperationLog::opened(label);
        let engine = TestOperations::journaling_into(&log);
        let files = holding(&SEEDED).await;
        let laptop = holding(&LAPTOPS).await;
        let other = holding(&[("/dir/a.txt", "other a"), ("/dir/sub/b.txt", "other b")]).await;
        let old = Connection::to(&files);
        let volumes = engine.volumes();
        volumes.register(&test_volume_id(SHARE), Arc::clone(&old) as Arc<dyn Volume>);
        volumes.register(&test_volume_id(OTHER_SHARE), Arc::clone(&other) as Arc<dyn Volume>);
        volumes.register(&test_volume_id(LAPTOP), Arc::clone(&laptop) as Arc<dyn Volume>);
        Self {
            engine,
            log,
            files,
            laptop,
            other,
            sink: Arc::new(CollectorEventSink::new()),
            old,
        }
    }

    fn events(&self) -> Arc<dyn OperationEventSink> {
        Arc::clone(&self.sink) as Arc<dyn OperationEventSink>
    }

    /// Once the old connection's `call`th call from now is through, a new one serves the share;
    /// the old one is retired after its next call.
    fn take_over_after(&self, call: usize) {
        let from = self.old.calls.load(Ordering::SeqCst);
        let (volumes, successor) = (Arc::clone(self.engine.volumes()), Connection::to(&self.files));
        let old = Arc::downgrade(&self.old);
        *self.old.acts.lock_ignore_poison() = vec![
            (
                from + call,
                Box::new(move || {
                    volumes.register(&test_volume_id(SHARE), successor as Arc<dyn Volume>);
                }),
            ),
            (
                from + call + 1,
                Box::new(move || old.upgrade().expect("the test holds it").on_superseded()),
            ),
        ];
    }

    /// Answers whether the takeover came before the work was done.
    fn taken_over(&self) -> bool {
        self.old.acts.lock_ignore_poison().len() < 2
    }

    async fn settled(&self, how_many: usize) {
        let sink = Arc::clone(&self.sink);
        wait_until_async(WAIT, "the operation to settle", move || {
            sink.settled.lock_ignore_poison().len() >= how_many
        })
        .await;
        let errors = self.sink.errors.lock_ignore_poison();
        assert!(errors.is_empty(), "{errors:?}");
    }

    async fn transfer(&self, moves: bool, from: &str, sources: &[&str], to: &str, folder: &str) -> OperationId {
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        };
        let sources = app_paths_of(sources);
        let (from, to, folder) = (test_volume_id(from), test_volume_id(to), folder.to_string());
        let started: WriteOperationStartResult = if moves {
            self.engine
                .start_volume_move(self.events(), from, sources, to, folder, config, Initiator::User, None)
                .await
        } else {
            self.engine
                .start_volume_copy(self.events(), from, sources, to, folder, config, Initiator::User, None)
                .await
        }
        .expect("it starts");
        self.settled(1).await;
        OperationId::from_wire(started.operation_id)
    }

    /// Runs `work` with the takeover armed at `call`, and answers whether it came in time.
    async fn run(work: Work, call: usize) -> bool {
        let world = Self::new(&format!("takeover-{work:?}-{call}")).await;
        let case = format!("{work:?}, taken over after call {call}");
        let copied = match work {
            Work::Undo => Some(
                world
                    .transfer(false, LAPTOP, &["/dir/new.txt", "/dir/newer.txt"], SHARE, "/dir")
                    .await,
            ),
            _ => None,
        };
        world.log.writer().flush_blocking().expect("the journal flushes");
        world.take_over_after(call);

        let (mut share, mut laptop) = (owned(&SEEDED), owned(&LAPTOPS));
        match work {
            Work::CopyToTheShare => {
                world
                    .transfer(false, LAPTOP, &["/dir/new.txt", "/dir/newer.txt"], SHARE, "/dir")
                    .await;
                share.extend(laptop.clone());
            }
            Work::MoveOffTheShare => {
                world
                    .transfer(true, SHARE, &["/dir/a.txt", "/dir/sub"], LAPTOP, "/elsewhere")
                    .await;
                share.clear();
                laptop.push(("/elsewhere/a.txt".into(), "share a".into()));
                laptop.push(("/elsewhere/sub/b.txt".into(), "share b".into()));
            }
            Work::MoveWithinTheShare => {
                world
                    .transfer(true, SHARE, &["/dir/a.txt", "/dir/sub"], SHARE, "/elsewhere")
                    .await;
                share = owned(&[("/elsewhere/a.txt", "share a"), ("/elsewhere/sub/b.txt", "share b")]);
            }
            Work::MoveOntoItself => {
                world.transfer(true, SHARE, &["/dir/a.txt"], SHARE, "/dir").await;
            }
            Work::Delete => {
                let (config, id) = (WriteOperationConfig::default(), Some(test_volume_id(SHARE)));
                let sources = app_paths_of(["/dir/a.txt", "/dir/sub"]);
                world
                    .engine
                    .delete_files_start(world.events(), sources, config, id, Initiator::User, None)
                    .await
                    .expect("it starts");
                world.settled(1).await;
                share.clear();
            }
            Work::Undo => {
                let ops = [copied.expect("copied above")];
                let report = world
                    .engine
                    .undo_operations(&ops, Initiator::User, world.events())
                    .await;
                assert_eq!(report.restored, 2, "{case}: {report:?}");
            }
        }

        share.sort();
        laptop.sort();
        assert_eq!(all_files(&world.files).await, share, "{case}: the share");
        assert_eq!(all_files(&world.laptop).await, laptop, "{case}: the laptop");
        let other = owned(&[("/dir/a.txt", "other a"), ("/dir/sub/b.txt", "other b")]);
        assert_eq!(all_files(&world.other).await, other, "{case}: the other share");
        world.taken_over()
    }
}

/// Runs `work` with the takeover after its first call, its second, and so on, until it makes none.
async fn at_every_call(work: Work) {
    let mut call = 1;
    while World::run(work, call).await {
        call += 1;
        assert!(call < 200, "{work:?} never runs out of calls");
    }
    assert!(
        call > 2,
        "{work:?} asked the old connection {call} times, so nothing was tried"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_lands_whole_whenever_the_share_gets_a_newer_connection() {
    at_every_call(Work::CopyToTheShare).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_off_the_share_keeps_every_file_whenever_it_gets_a_newer_connection() {
    at_every_call(Work::MoveOffTheShare).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_within_the_share_keeps_every_file_whenever_it_gets_a_newer_connection() {
    at_every_call(Work::MoveWithinTheShare).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_onto_itself_keeps_the_file_whenever_the_share_gets_a_newer_connection() {
    at_every_call(Work::MoveOntoItself).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_takes_only_its_own_files_whenever_the_share_gets_a_newer_connection() {
    at_every_call(Work::Delete).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_takes_back_only_its_own_copy_whenever_the_share_gets_a_newer_connection() {
    at_every_call(Work::Undo).await;
}
