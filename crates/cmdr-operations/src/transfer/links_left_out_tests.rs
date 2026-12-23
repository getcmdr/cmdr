//! A folder with links, copied or moved by the local engines to a drive that can't hold
//! links (FAT, exFAT): everything else arrives, each link is one counted skip, and a move
//! leaves the links, and the folders that hold them, at the source (#1843).
//!
//! Real folders throughout. The drive is one of two:
//! - an ordinary folder whose links refuse as such a drive's do (the scope's `refuse_links`
//!   seam), on every OS;
//! - a really mounted stick, for the `#[ignore]`d `real_stick` cells: `CMDR_STICK_MOUNT` names
//!   it (`docs/notes/links-on-fat-2026-12-23.md` says how to get one on Linux).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};
use cmdr_operation_log::rollback::{RollbackReport, execute_rollback, rollback_operation};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, OpKind, OperationId, SkipReason};

use super::copy::copy_files_with_progress_inner;
use super::move_op::test_support::run_cross_fs_move_with;
use crate::event_sinks::CollectorEventSink;
use crate::host::testing::FakeVolumes;
use crate::journal;
use crate::rollback::Reversal;
use crate::state::WriteOperationState;
use crate::testing::{TestOperationLog, TestOperations};
use crate::types::{
    ConflictResolution, SkipCause, SourceItemOutcome, WriteCompleteEvent, WriteOperationConfig, WriteOperationError,
};

/// A source folder, and a folder on a drive that can't hold links.
struct Rig {
    engine: TestOperations,
    log: TestOperationLog,
    src: TestDir,
    drive: TestDir,
    /// The drive only plays the part, so its refusals are armed.
    pretend: bool,
}

/// Everything below a folder: a folder as `None`, a file as its bytes, a link as `-> target`.
type Tree = BTreeMap<String, Option<String>>;

fn tree(root: &Path) -> Tree {
    try_tree(root).expect("a readable folder")
}

/// [`tree`], for a folder something may still be clearing.
fn try_tree(root: &Path) -> std::io::Result<Tree> {
    let (mut found, mut open) = (Tree::new(), vec![root.to_path_buf()]);
    while let Some(folder) = open.pop() {
        for entry in cmdr_fs::dir_read::read_dir(&folder)? {
            let path = entry?.path();
            let name = path
                .strip_prefix(root)
                .expect("below")
                .to_string_lossy()
                .replace('\\', "/");
            let meta = std::fs::symlink_metadata(&path)?;
            let holds = if meta.is_symlink() {
                Some(format!("-> {}", std::fs::read_link(&path)?.display()))
            } else if meta.is_dir() {
                open.push(path);
                None
            } else {
                Some(std::fs::read_to_string(&path)?)
            };
            found.insert(name, holds);
        }
    }
    Ok(found)
}

/// The rows of `tree` that aren't links.
fn without_links(tree: &Tree) -> Tree {
    tree.iter()
        .filter(|(_, holds)| !is_link(holds))
        .map(|(name, holds)| (name.clone(), holds.clone()))
        .collect()
}

fn is_link(holds: &Option<String>) -> bool {
    holds.as_ref().is_some_and(|text| text.starts_with("-> "))
}

/// Links in [`Rig::plant`]'s tree: the picked one, and the ones in `proj`.
const PICKED_LINKS: usize = 1;
const NESTED_LINKS: usize = 4;

impl Rig {
    fn new(label: &str) -> Self {
        Self::on(label, TestDir::new(&format!("{label}-drive")), true)
    }

    fn on_a_real_stick(label: &str) -> Self {
        let mount = std::env::var_os("CMDR_STICK_MOUNT").expect("CMDR_STICK_MOUNT names a mounted stick");
        Self::on(label, TestDir::new_in(label, Path::new(&mount)), false)
    }

    fn on(label: &str, drive: TestDir, pretend: bool) -> Self {
        let log = TestOperationLog::new(label);
        Self {
            engine: TestOperations::journaling_into(&log),
            log,
            src: TestDir::new(&format!("{label}-src")),
            drive,
            pretend,
        }
    }

    fn file(&self, rel: &str, bytes: &str) {
        let path = self.src.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mk parents");
        std::fs::write(path, bytes).expect("a file");
    }

    /// `proj/` with files and links at three depths (one link first in every order, a broken
    /// one, one to a folder, and a folder holding nothing but a link), a picked link and a
    /// picked file beside it, and `outside/`, which the links lead to and nobody picked.
    fn plant(&self) -> Vec<PathBuf> {
        self.file("outside/keep.txt", "outside the selection");
        self.file("proj/notes.txt", "notes");
        self.file("proj/sub/deep.txt", "deep");
        self.file("zz.txt", "last");
        std::fs::create_dir_all(self.src.join("proj/only")).expect("a folder");
        std::fs::create_dir_all(self.src.join("proj/empty")).expect("a folder");
        symlink("notes.txt", self.src.join("proj/a-link")).expect("a link");
        symlink("../../outside", self.src.join("proj/sub/folder-link")).expect("a folder link");
        symlink("no/such/target", self.src.join("proj/sub/gone")).expect("a broken link");
        symlink("../notes.txt", self.src.join("proj/only/link")).expect("a link");
        symlink("zz.txt", self.src.join("picked")).expect("a picked link");
        ["proj", "picked", "zz.txt"].map(|name| self.src.join(name)).to_vec()
    }

    fn state(&self) -> Arc<WriteOperationState> {
        let state = Arc::new(self.engine.new_operation_state(Duration::ZERO));
        if self.pretend {
            state
                .scope()
                .refuse_links(|| std::io::Error::from(std::io::ErrorKind::Unsupported));
        }
        state
    }

    fn copy(
        &self,
        state: &Arc<WriteOperationState>,
        sources: &[PathBuf],
        policy: ConflictResolution,
    ) -> Result<Arc<CollectorEventSink>, WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        copy_files_with_progress_inner(&*events, "op", state, sources, &self.drive, &config(policy)).map(|()| events)
    }

    /// The staging engine, which a move between two drives takes.
    fn mv(
        &self,
        state: &Arc<WriteOperationState>,
        sources: &[PathBuf],
        policy: ConflictResolution,
    ) -> Result<Arc<CollectorEventSink>, WriteOperationError> {
        run_cross_fs_move_with(
            state,
            Arc::new(CollectorEventSink::new()),
            sources,
            &self.drive,
            policy,
            "op",
        )
    }

    /// Journals `run` as `kind`, then undoes it from the history.
    async fn and_undo(&self, kind: OpKind, run: impl FnOnce(&Arc<WriteOperationState>)) -> RollbackReport {
        let volumes = FakeVolumes::default();
        volumes.register("root", crate::host::testing::scratch_disk_root());
        let state = self.state();
        let id = OperationId::from_wire("op");
        journal::open_local_op(state.scope(), &id, kind, Initiator::User, 1, Some("root"));
        run(&state);
        journal::finalize_op(state.scope(), kind, ExecutionStatus::Done);
        let writer = self.log.writer();
        let plan = rollback_operation(&volumes, writer, &id, |_plan| Ok(())).expect("it can be undone");
        let reversal = Reversal::on(&self.engine, "links-left-out");
        execute_rollback(
            &volumes,
            writer,
            &plan.original,
            &plan.inverse_op_id,
            Initiator::User,
            reversal.runner(),
        )
        .await
    }
}

fn config(conflict_resolution: ConflictResolution) -> WriteOperationConfig {
    WriteOperationConfig {
        conflict_resolution,
        ..WriteOperationConfig::default()
    }
}

fn completed(events: &CollectorEventSink) -> WriteCompleteEvent {
    assert!(events.conflicts.lock_ignore_poison().is_empty(), "nobody is asked");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(complete.len(), 1, "one ending");
    complete[0].clone()
}

/// How many links the ending says it left out, which has to be every skip it counts.
fn links_left_out(events: &CollectorEventSink) -> usize {
    let complete = completed(events);
    let counted: Vec<_> = complete.skip_reasons.iter().map(|c| (c.reason, c.count)).collect();
    assert_eq!(counted, [(SkipReason::LinkNotHeld, complete.files_skipped)]);
    complete.files_skipped
}

/// The last word each source got.
fn verdict(events: &CollectorEventSink, source: &Path) -> (SourceItemOutcome, bool, Option<SkipReason>) {
    let source = crate::wire_paths::engine_text(source);
    let done = events.source_items_done.lock_ignore_poison();
    let last = done
        .iter()
        .rfind(|event| event.source_path == source)
        .expect("a verdict");
    (last.outcome, last.source_removed, last.skip_reason)
}

async fn a_copy_brings_everything_but_the_links(rig: &Rig) {
    let sources = rig.plant();
    let before = tree(&rig.src);
    let state = rig.state();

    let events = rig
        .copy(&state, &sources, ConflictResolution::Stop)
        .expect("it finishes");

    let mut arrives = without_links(&before);
    arrives.retain(|name, _| !name.starts_with("outside"));
    assert_eq!(tree(&rig.drive), arrives, "everything else, and no temp or stand-in");
    assert_eq!(tree(&rig.src), before, "a copy changes nothing at the source");
    assert_eq!(links_left_out(&events), PICKED_LINKS + NESTED_LINKS);
    let top = completed(&events).top_level_skipped.expect("a tally");
    assert_eq!((top.files, top.folders), (PICKED_LINKS, 0));
    assert_eq!(
        verdict(&events, &sources[1]),
        (SourceItemOutcome::Skipped, false, Some(SkipReason::LinkNotHeld))
    );
    let named = state.skips.snapshot();
    assert_eq!(named.total as usize, PICKED_LINKS + NESTED_LINKS);
    assert!(
        named.items.iter().all(|item| item.reason == SkipCause::Link),
        "{named:?}"
    );
}

async fn a_move_leaves_the_links_and_their_folders_and_loses_nothing(rig: &Rig) {
    let sources = rig.plant();
    let before = tree(&rig.src);

    let events = rig
        .mv(&rig.state(), &sources, ConflictResolution::Stop)
        .expect("it finishes");

    let (stayed, arrived) = (tree(&rig.src), tree(&rig.drive));
    // ❗ The one that matters: whatever a move took from the source is on the drive, bytes and all.
    for (name, holds) in &before {
        assert!(
            stayed.get(name) == Some(holds) || arrived.get(name) == Some(holds),
            "{name} is in neither place"
        );
    }
    let mut arrives = without_links(&before);
    arrives.retain(|name, _| !name.starts_with("outside"));
    assert_eq!(arrived, arrives);
    let left: Vec<&str> = stayed.keys().map(String::as_str).collect();
    assert_eq!(
        left,
        [
            "outside",
            "outside/keep.txt",
            "picked",
            "proj",
            "proj/a-link",
            "proj/only",
            "proj/only/link",
            "proj/sub",
            "proj/sub/folder-link",
            "proj/sub/gone",
        ],
        "the links, the folders that hold them, and what nobody picked"
    );
    assert_eq!(links_left_out(&events), PICKED_LINKS + NESTED_LINKS);
    assert!(
        completed(&events).appeared_during_move.is_none(),
        "nothing reads as new"
    );
    let kept = (SourceItemOutcome::Skipped, false, Some(SkipReason::LinkNotHeld));
    assert_eq!(verdict(&events, &sources[0]), kept);
    assert_eq!(verdict(&events, &sources[1]), kept);
    assert_eq!(verdict(&events, &sources[2]), (SourceItemOutcome::Done, true, None));
}

/// What stands on the drive under a link's name is no clash: nobody is asked, nothing there
/// goes, and no `(1)` is reserved for a link that never lands.
async fn a_taken_name_stays_as_it_was_and_asks_nobody(rig: &Rig) {
    let sources = rig.plant();
    let (file, folder) = (rig.drive.join("proj/a-link"), rig.drive.join("proj/sub/folder-link"));
    std::fs::create_dir_all(&folder).expect("a folder in the way");
    std::fs::write(folder.join("inside.txt"), "theirs").expect("a file");
    std::fs::write(&file, "theirs").expect("a file in the way");
    let names = |tree: Tree| {
        tree.into_keys()
            .filter(|name| name.contains("link"))
            .collect::<Vec<_>>()
    };
    let before = names(tree(&rig.drive));

    for policy in [
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
        ConflictResolution::Stop,
    ] {
        // The files that did land clash on the second round, so each round has a fresh answer for them.
        for landed in ["proj/notes.txt", "proj/sub/deep.txt", "zz.txt"] {
            let _ = std::fs::remove_file(rig.drive.join(landed));
        }
        let events = rig.copy(&rig.state(), &sources, policy).expect("it finishes");
        assert_eq!(links_left_out(&events), PICKED_LINKS + NESTED_LINKS, "{policy:?}");
        assert_eq!(names(tree(&rig.drive)), before, "{policy:?}");
        assert_eq!(
            std::fs::read_to_string(&file).expect("still there"),
            "theirs",
            "{policy:?}"
        );
        let inside = std::fs::read_to_string(folder.join("inside.txt"));
        assert_eq!(inside.expect("still there"), "theirs", "{policy:?}");
    }
}

/// One link and nothing else has nothing to carry on for: refused, and the drive is as it was,
/// whatever stood at the name.
async fn a_link_picked_alone_is_refused_and_leaves_nothing(rig: &Rig) {
    rig.plant();
    let link = [rig.src.join("picked")];
    for taken in [false, true] {
        if taken {
            std::fs::write(rig.drive.join("picked"), "theirs").expect("a file in the way");
        }
        let before = tree(&rig.drive);
        for policy in [
            ConflictResolution::Stop,
            ConflictResolution::Rename,
            ConflictResolution::Overwrite,
        ] {
            for moving in [false, true] {
                let state = rig.state();
                let ended = if moving {
                    rig.mv(&state, &link, policy)
                } else {
                    rig.copy(&state, &link, policy)
                };
                let refused = matches!(ended, Err(WriteOperationError::LinksNotSupported { .. }));
                assert!(refused, "taken {taken}, {policy:?}, moving {moving}");
                // A failed move clears its staging folder on a thread of its own.
                cmdr_fs::testing::wait_until(Duration::from_secs(5), "the drive as it was", || {
                    try_tree(&rig.drive).is_ok_and(|now| now == before)
                });
                assert!(rig.src.join("picked").is_symlink());
            }
        }
    }
}

async fn an_undone_copy_takes_back_all_of_it(rig: &Rig) {
    let sources = rig.plant();
    let before = tree(&rig.src);
    let report = rig
        .and_undo(OpKind::Copy, |state| {
            rig.copy(state, &sources, ConflictResolution::Stop)
                .expect("it finishes");
        })
        .await;
    assert_eq!(report.skipped, 0, "{report:?}");
    assert_eq!(tree(&rig.drive), Tree::new(), "the drive as it was");
    assert_eq!(tree(&rig.src), before);
}

async fn an_undone_move_brings_all_of_it_home(rig: &Rig) {
    let sources = rig.plant();
    let before = tree(&rig.src);
    let report = rig
        .and_undo(OpKind::Move, |state| {
            rig.mv(state, &sources, ConflictResolution::Stop).expect("it finishes");
        })
        .await;
    assert_eq!(report.skipped, 0, "{report:?}");
    assert_eq!(tree(&rig.drive), Tree::new(), "the drive as it was");
    let mut home = tree(&rig.src);
    // An undo puts files back, and an empty folder isn't one.
    home.insert("proj/empty".into(), None);
    assert_eq!(home, before);
}

/// Each cell once per drive.
macro_rules! cells {
    ($($cell:ident),+ $(,)?) => {
        mod pretend_drive {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            async fn $cell() {
                if !super::skip_without_symlinks() {
                    super::$cell(&super::Rig::new(stringify!($cell))).await;
                }
            })+
        }
        mod real_stick {
            $(#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
            #[ignore = "needs a mounted stick, named in CMDR_STICK_MOUNT"]
            async fn $cell() {
                super::$cell(&super::Rig::on_a_real_stick(stringify!($cell))).await;
            })+
        }
    };
}

cells!(
    a_copy_brings_everything_but_the_links,
    a_move_leaves_the_links_and_their_folders_and_loses_nothing,
    a_taken_name_stays_as_it_was_and_asks_nobody,
    a_link_picked_alone_is_refused_and_leaves_nothing,
    an_undone_copy_takes_back_all_of_it,
    an_undone_move_brings_all_of_it_home,
);
