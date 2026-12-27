//! A same-share Overwrite by one forced rename: what's at the name whatever the server answers,
//! or doesn't, and which files still take two steps.

use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::metadata::DosAttributes;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{EntryKind, InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::types::OperationId;

use super::super::faulty_volume::{FaultyOp, FaultyVolume};
use super::super::move_same::move_within_same_volume_with_progress;
use crate::event_sinks::CollectorEventSink;
use crate::operation_intent::StopRequest;
use crate::outage_slot::OutagePolicy;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::transfer::outage_volume_test_support::{OutageVolume, RenameDrop};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};

const WAIT: Duration = Duration::from_secs(10);
const CADENCE: &[Duration] = &[Duration::from_millis(10), Duration::from_millis(20)];
const OLD: &[u8] = b"the old file";
const NEW: &[u8] = b"the moved file's bytes";
/// Where a file is moved from, and what it replaces: by itself, and as a child of a folder that
/// merges.
const TOP: (&str, &str, &str) = ("/doc.txt", "/inbox/doc.txt", "/doc.txt");
const CHILD: (&str, &str, &str) = ("/album/doc.txt", "/inbox/album/doc.txt", "/album");

/// A server that replaces in one step and names its nodes, holding both shapes.
async fn server(knobs: impl FnOnce(InMemoryVolume) -> InMemoryVolume) -> Arc<InMemoryVolume> {
    let store = InMemoryVolume::new("Testnas").with_space_info(10_000_000, 10_000_000);
    let store = Arc::new(knobs(store));
    for folder in ["/inbox", "/inbox/album", "/album"] {
        store.create_directory(at(folder)).await.unwrap();
    }
    for (source, dest, _) in [TOP, CHILD] {
        store.create_file(at(source), NEW).await.unwrap();
        store.create_file(at(dest), OLD).await.unwrap();
    }
    store
}

fn one_step(store: InMemoryVolume) -> InMemoryVolume {
    store.with_atomic_replace_rename().with_named_nodes()
}

fn at(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

async fn bytes_at(volume: &InMemoryVolume, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(at(path)).await.ok()?;
    let mut out = Vec::new();
    while let Some(Ok(chunk)) = stream.next_chunk().await {
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// No scratch name anywhere a move of either shape could leave one.
async fn assert_nothing_set_aside(store: &InMemoryVolume) {
    for folder in ["/", "/inbox", "/inbox/album"] {
        for entry in store.list_directory(at(folder), None).await.unwrap() {
            assert!(!cmdr_fs::staging::is_staging_temp_name(&entry.name.wire()), "{entry:?}");
        }
    }
}

async fn assert_moved(store: &InMemoryVolume, (source, dest, _): (&str, &str, &str)) {
    assert_eq!(
        bytes_at(store, dest).await.as_deref(),
        Some(NEW),
        "{dest} is the moved file"
    );
    assert!(!store.exists(at(source)).await, "{source} moved away");
    assert_nothing_set_aside(store).await;
}

async fn assert_untouched(store: &InMemoryVolume, (source, dest, _): (&str, &str, &str)) {
    assert_eq!(
        bytes_at(store, dest).await.as_deref(),
        Some(OLD),
        "the old file stays at {dest}"
    );
    assert_eq!(
        bytes_at(store, source).await.as_deref(),
        Some(NEW),
        "{source} never moved"
    );
    assert_nothing_set_aside(store).await;
}

/// Moves `picked` into `/inbox` with Overwrite.
async fn overwrite(
    engine: &TestOperations,
    state: &Arc<WriteOperationState>,
    volume: Arc<dyn Volume>,
    picked: &str,
) -> Result<(), WriteOperationError> {
    let _op = engine.register_state("one-step-replace", Arc::clone(state));
    move_within_same_volume_with_progress(
        Arc::new(CollectorEventSink::new()),
        &OperationId::from_wire("one-step-replace"),
        state,
        volume,
        &[at(picked).to_owned()],
        app_path!("/inbox"),
        &VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
    )
    .await
}

fn plain_state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(50)))
}

/// Where each rename went, in order.
fn renames(volume: &FaultyVolume<InMemoryVolume>) -> Vec<String> {
    let journal = volume.journal().into_iter();
    journal
        .filter(|(op, _)| *op == FaultyOp::Rename)
        .map(|(_, to)| to.wire().into_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_overwrite_is_one_rename_onto_the_name() {
    for shape in [TOP, CHILD] {
        let engine = TestOperations::new();
        let store = server(one_step).await;
        let volume = FaultyVolume::wrapping(Arc::clone(&store)).arc();
        let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, shape.2).await;
        moved.expect("moves");
        assert_eq!(renames(&volume), [shape.1], "one rename, nothing set aside");
        let deleted: Vec<_> = volume
            .journal()
            .into_iter()
            .filter(|(op, _)| *op == FaultyOp::Delete)
            .collect();
        // The merge takes its emptied source folder away, and that's all.
        let emptied: &[&str] = if shape == CHILD { &["/album"] } else { &[] };
        assert_eq!(deleted.iter().map(|(_, path)| path.wire()).collect::<Vec<_>>(), emptied);
        assert_moved(&store, shape).await;
    }
}

/// The server refuses to replace (another program has the file open, no such rename): two steps
/// land it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_replace_goes_through_the_aside() {
    for refusal in [
        VolumeError::NotSupported,
        VolumeError::AlreadyExists("the name".into()),
        VolumeError::IoError {
            message: "an answer nobody knows".into(),
            raw_os_error: None,
        },
    ] {
        for shape in [TOP, CHILD] {
            let engine = TestOperations::new();
            let store = server(one_step).await;
            let volume = FaultyVolume::wrapping(Arc::clone(&store))
                .failing_call_at(FaultyOp::Rename, shape.1, 1, refusal.clone())
                .arc();
            let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, shape.2).await;
            moved.unwrap_or_else(|e| panic!("{refusal:?}: the two steps land it: {e:?}"));
            assert!(volume.fault_fired(FaultyOp::Rename));
            assert_eq!(renames(&volume).len(), 3, "the refused one, the aside, and the landing");
            assert_moved(&store, shape).await;
        }
    }
}

/// Every rename onto the name is refused: both files end where they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_takes_no_rename_keeps_both_files() {
    for shape in [TOP, CHILD] {
        let engine = TestOperations::new();
        let store = server(one_step).await;
        let volume = FaultyVolume::wrapping(Arc::clone(&store))
            // The forced one and the landing; the third puts the old file back.
            .failing_call(FaultyOp::RenameFrom, 3, VolumeError::NotSupported)
            .failing_call_at(FaultyOp::Rename, shape.1, 1, VolumeError::NotSupported)
            .arc();
        let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, shape.2).await;
        moved.expect_err("refused");
        assert!(volume.fault_fired(FaultyOp::RenameFrom) && volume.fault_fired(FaultyOp::Rename));
        assert_untouched(&store, shape).await;
    }
}

/// A full disk: nothing else is tried, so the old file never leaves its name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_disk_sets_nothing_aside() {
    for shape in [TOP, CHILD] {
        let engine = TestOperations::new();
        let store = server(one_step).await;
        let volume = FaultyVolume::wrapping(Arc::clone(&store))
            .failing_call_at(
                FaultyOp::Rename,
                shape.1,
                1,
                VolumeError::StorageFull {
                    message: "no room".into(),
                },
            )
            .arc();
        let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, shape.2).await;
        moved.expect_err("no room");
        assert_eq!(renames(&volume), [shape.1]);
        assert_untouched(&store, shape).await;
    }
}

/// ❗ Two names of one file: a forced rename does nothing on a POSIX server and says it worked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_names_of_one_file_are_never_forced() {
    let engine = TestOperations::new();
    let store = server(one_step).await;
    store.delete(at(TOP.1)).await.unwrap();
    store.hard_link(at(TOP.0), at(TOP.1));
    let volume = FaultyVolume::wrapping(Arc::clone(&store)).arc();
    let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, TOP.2).await;
    moved.expect("moves");
    assert_eq!(renames(&volume).len(), 2, "the aside, then the landing");
    assert_moved(&store, TOP).await;
}

/// A server that names no nodes, or replaces in more than one step, a link at the name, and a
/// Read-only file: two steps, as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatever_isnt_proven_safe_takes_two_steps() {
    async fn link_at_the_name(store: &InMemoryVolume) {
        store.delete(at(TOP.1)).await.unwrap();
        store
            .create_symlink(at(TOP.1), Path::new("/album/doc.txt"))
            .await
            .unwrap();
    }
    for (what, knobs, link) in [
        (
            "no nodes",
            InMemoryVolume::with_atomic_replace_rename as fn(_) -> _,
            false,
        ),
        ("no such rename", InMemoryVolume::with_named_nodes, false),
        ("a link", |store| one_step(store).with_links(), true),
    ] {
        let engine = TestOperations::new();
        let store = server(knobs).await;
        if link {
            link_at_the_name(&store).await;
        }
        let volume = FaultyVolume::wrapping(Arc::clone(&store)).arc();
        let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, TOP.2).await;
        moved.unwrap_or_else(|e| panic!("{what}: {e:?}"));
        assert_eq!(renames(&volume).len(), 2, "{what}: the aside, then the landing");
        assert_moved(&store, TOP).await;
        assert_eq!(
            bytes_at(&store, CHILD.0).await.as_deref(),
            Some(NEW),
            "{what}: the target stays"
        );
    }
}

/// A Read-only file: the server would let the rename through, so nobody asks it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_only_file_is_never_forced() {
    let engine = TestOperations::new();
    let store = server(one_step).await;
    let mut locked = store.read_attributes(at(TOP.1)).await.expect("readable");
    locked.dos = DosAttributes::READ_ONLY;
    store.write_attributes(at(TOP.1), &locked).await.expect("locked");
    let volume = FaultyVolume::wrapping(Arc::clone(&store)).arc();
    let _ = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, TOP.2).await;
    assert_ne!(renames(&volume)[0], TOP.1, "the first rename is the aside");
}

/// Performs its first forced rename and answers it with an error, as a server whose reply got
/// lost and whose late second look finds the source gone.
struct PerformsAndRefuses {
    inner: Arc<InMemoryVolume>,
    done: AtomicBool,
}

crate::forward_volume_methods!(impl Volume for PerformsAndRefuses, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.inner.rename(from, to, force).await?;
            match force && !self.done.swap(true, Ordering::SeqCst) {
                true => Err(VolumeError::NotFound("the source".into())),
                false => Ok(()),
            }
        })
    }
});

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replace_that_went_through_and_answered_an_error_counts_as_moved() {
    for shape in [TOP, CHILD] {
        let engine = TestOperations::new();
        let store = server(one_step).await;
        let volume = Arc::new(PerformsAndRefuses {
            inner: Arc::clone(&store),
            done: AtomicBool::new(false),
        });
        let moved = overwrite(&engine, &plain_state(&engine), Arc::clone(&volume) as _, shape.2).await;
        moved.expect("it's there");
        assert!(volume.done.load(Ordering::SeqCst), "the replace was forced");
        assert_moved(&store, shape).await;
    }
}

// ── A share that drops under the rename ──────────────────────────────

struct Outage {
    engine: TestOperations,
    store: Arc<InMemoryVolume>,
    share: Arc<OutageVolume>,
    state: Arc<WriteOperationState>,
}

impl Outage {
    /// The session drops around the rename of `shape`'s file.
    async fn at_the_rename(shape: (&str, &str, &str), side: RenameDrop, budget: Duration) -> Self {
        let engine = TestOperations::new();
        let store = server(one_step).await;
        let share = OutageVolume::wrap(Arc::clone(&store), &format!("one-step-{side:?}-{}", shape.0));
        share.replace_atomically();
        share.drop_at_rename_of(Path::new(shape.0), side);
        let state = Arc::new(
            engine
                .new_operation_state(Duration::from_millis(50))
                .with_outage_policy(OutagePolicy {
                    budget,
                    cadence: CADENCE,
                    poll_every: Duration::from_millis(5),
                    attempt_timeout: Duration::from_secs(1),
                }),
        );
        Self {
            engine,
            store,
            share,
            state,
        }
    }

    /// Runs the move, and `meanwhile` once it waits for the share.
    async fn moved_while(&self, picked: &str, meanwhile: impl Future<Output = ()>) -> Result<(), WriteOperationError> {
        let moving = overwrite(&self.engine, &self.state, Arc::clone(&self.share) as _, picked);
        let waited = async {
            wait_until_async(WAIT, "the move to wait for the share", || {
                self.state.outage.waiting_for().is_some()
            })
            .await;
            meanwhile.await;
        };
        let (moved, ()) = tokio::join!(moving, waited);
        assert!(
            self.share.reconnect_attempts() >= 1,
            "the session really died under the rename"
        );
        moved
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replace_the_drop_cut_off_is_settled_by_which_file_is_there() {
    for side in [RenameDrop::BeforeTheServerSeesIt, RenameDrop::AfterTheServerPerformsIt] {
        for shape in [TOP, CHILD] {
            let outage = Outage::at_the_rename(shape, side, Duration::from_secs(30)).await;
            let back = async { outage.share.become_reachable() };
            let moved = outage.moved_while(shape.2, back).await;
            moved.unwrap_or_else(|e| panic!("{side:?}: it lands once the share is back: {e:?}"));
            assert_moved(&outage.store, shape).await;
        }
    }
}

/// Nothing was set aside, so whatever the server did, one whole file is at the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_stays_gone_leaves_a_whole_file_at_the_name() {
    for side in [RenameDrop::BeforeTheServerSeesIt, RenameDrop::AfterTheServerPerformsIt] {
        for shape in [TOP, CHILD] {
            let outage = Outage::at_the_rename(shape, side, Duration::from_millis(300)).await;
            let lost = outage.moved_while(shape.2, async {}).await.expect_err("nobody can say");
            assert!(
                matches!(lost, WriteOperationError::ServerConnectionLost { .. }),
                "{lost:?}"
            );
            match side {
                RenameDrop::BeforeTheServerSeesIt => assert_untouched(&outage.store, shape).await,
                RenameDrop::AfterTheServerPerformsIt => assert_moved(&outage.store, shape).await,
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_the_share_is_gone_leaves_a_whole_file_at_the_name() {
    let outage = Outage::at_the_rename(TOP, RenameDrop::BeforeTheServerSeesIt, Duration::from_secs(30)).await;
    let cancel = async {
        outage.state.request_stop(StopRequest::KeepPartials).expect("running");
    };
    let stopped = outage.moved_while(TOP.2, cancel).await;
    assert!(
        matches!(stopped, Err(WriteOperationError::Cancelled { .. })),
        "{stopped:?}"
    );
    assert_untouched(&outage.store, TOP).await;
}

/// ❗ The source gone and a file at the name isn't a landing: the old file was there all along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_somebody_deleted_meanwhile_never_counts_as_moved() {
    let outage = Outage::at_the_rename(TOP, RenameDrop::BeforeTheServerSeesIt, Duration::from_secs(30)).await;
    let gone = async {
        outage.store.delete(at(TOP.0)).await.unwrap();
        outage.share.become_reachable();
    };
    let failed = outage.moved_while(TOP.2, gone).await.expect_err("nothing to move");
    assert!(
        matches!(failed, WriteOperationError::SourceNotFound { .. }),
        "{failed:?}"
    );
    assert_eq!(bytes_at(&outage.store, TOP.1).await.as_deref(), Some(OLD));
    assert_nothing_set_aside(&outage.store).await;
}

/// Nobody agreed to replace a file somebody saved at the name during the outage.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_at_the_name_after_the_outage_stays() {
    let outage = Outage::at_the_rename(TOP, RenameDrop::BeforeTheServerSeesIt, Duration::from_secs(30)).await;
    let saved = async {
        outage.store.delete(at(TOP.1)).await.unwrap();
        outage.store.create_file(at(TOP.1), b"theirs").await.unwrap();
        outage.share.become_reachable();
    };
    let failed = outage.moved_while(TOP.2, saved).await.expect_err("the name is taken");
    assert!(
        matches!(failed, WriteOperationError::DestinationExists { .. }),
        "{failed:?}"
    );
    assert_eq!(bytes_at(&outage.store, TOP.1).await.as_deref(), Some(&b"theirs"[..]));
    assert_eq!(bytes_at(&outage.store, TOP.0).await.as_deref(), Some(NEW));
}

/// ❗ A server hands a deleted file's node number out again, ext4 at once, and a save can write into
/// the old file: the old file's number alone doesn't say that nothing new is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_file_under_the_old_ones_node_number_stays() {
    for shape in [TOP, CHILD] {
        let outage = Outage::at_the_rename(shape, RenameDrop::BeforeTheServerSeesIt, Duration::from_secs(30)).await;
        let node = outage.store.reached_node(at(shape.1)).await;
        let saved = async {
            outage
                .store
                .replace_file_from_outside(at(shape.1), b"theirs".to_vec(), 1_700_000_000);
            outage.share.become_reachable();
        };
        let failed = outage.moved_while(shape.2, saved).await.expect_err("the name is taken");
        assert_eq!(
            outage.store.reached_node(at(shape.1)).await,
            node,
            "one number, two files"
        );
        assert!(
            matches!(failed, WriteOperationError::DestinationExists { .. }),
            "{failed:?}"
        );
        assert_eq!(bytes_at(&outage.store, shape.1).await.as_deref(), Some(&b"theirs"[..]));
        assert_eq!(bytes_at(&outage.store, shape.0).await.as_deref(), Some(NEW));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_that_came_free_during_the_outage_takes_the_file() {
    let outage = Outage::at_the_rename(TOP, RenameDrop::BeforeTheServerSeesIt, Duration::from_secs(30)).await;
    let freed = async {
        outage.store.delete(at(TOP.1)).await.unwrap();
        outage.share.become_reachable();
    };
    outage.moved_while(TOP.2, freed).await.expect("lands");
    assert_moved(&outage.store, TOP).await;
}

/// Every link names the node of the file it leads to, as Samba and an NFS client following it do.
struct NamesWhereLinksLead {
    inner: Arc<InMemoryVolume>,
    leads_to: &'static str,
}

crate::forward_volume_methods!(impl Volume for NamesWhereLinksLead, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn reached_node<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<cmdr_fs::file_identity::FileId>> + Send + 'a>> {
        Box::pin(async move {
            match self.inner.entry_kind(path).await.ok()? {
                EntryKind::Symlink => self.inner.reached_node(at(self.leads_to)).await,
                _ => self.inner.reached_node(path).await,
            }
        })
    }
});

/// ❗ Somebody put a link to the source at the name: the node says "the source", and it never moved.
#[tokio::test]
async fn a_link_to_the_source_after_the_drop_is_no_landing() {
    let store = server(|store| one_step(store).with_links()).await;
    let volume = NamesWhereLinksLead {
        inner: Arc::clone(&store),
        leads_to: TOP.0,
    };
    let ends = super::Ends::proven(&volume, at(TOP.0), at(TOP.1))
        .await
        .expect("two files");
    store.delete(at(TOP.1)).await.unwrap();
    store.create_symlink(at(TOP.1), Path::new(TOP.0)).await.unwrap();
    assert_eq!(volume.reached_node(at(TOP.1)).await, Some(ends.source));

    let (found, settled) = super::look_after_a_drop(&volume, at(TOP.1), ends).await;
    assert!(found == super::Look::HandsOff);
    assert!(matches!(settled, Err(VolumeError::AlreadyExists(_))), "{settled:?}");
}
