//! What the local copy's progress-reporting reversal removes, leaves, and shows
//! on the bar while it does it.

use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::ledger::WrittenFile;
use crate::reversal_test_support::WaitWatcher;
use crate::testing::TestOperations;
use crate::types::{CancelRollback, CancelRollbackOutcome};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::RemovalRefusal;
use cmdr_operation_log::types::SkipReason;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

/// Drive a reversal over an already-recorded ledger, plus the one directory the
/// copy created. Returns the frames it emitted and what it reported.
fn reverse(
    engine: &TestOperations,
    created_dir: &Path,
    recorded: Vec<WrittenFile>,
) -> (Vec<WriteProgressEvent>, CancelRollback) {
    let _guard = engine.register("reversal");
    let events = Arc::new(CollectorEventSink::new());
    // A zero interval so every item emits a frame; the throttle isn't what these
    // tests are about.
    let state = Arc::new(engine.new_operation_state(Duration::from_millis(0)));

    let files = recorded.len();
    let mut transaction = CopyTransaction::new();
    for file in recorded {
        transaction.record_file(file);
    }
    transaction.record_dir(created_dir.to_path_buf());

    let tally = rollback_with_progress(
        &mut transaction,
        &*events,
        _guard.id().as_str(),
        &WindDown::of(&state),
        WriteOperationType::Copy,
        files,
        1_000,
        files,
        1_000,
    );
    transaction.commit();

    let frames = events.progress.lock_ignore_poison().clone();
    (frames, tally.into_cancel_rollback())
}

/// The bar reaches its end whether an item was removed or left behind. A bar
/// stranded partway reads as a crash, and a user who thinks the app crashed never
/// reads the summary that would have explained what stayed.
#[test]
fn the_bar_reaches_zero_even_when_the_reversal_leaves_files_behind() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();
    let ours = dir.join("ours.txt");
    let theirs = dir.join("theirs.txt");
    fs::write(&ours, b"what the copy wrote").unwrap();
    fs::write(&theirs, b"what the copy wrote").unwrap();
    let recorded = vec![WrittenFile::local(ours.clone()), WrittenFile::local(theirs.clone())];

    // Somebody else edits one of them after the copy wrote it.
    fs::write(&theirs, b"a different length entirely").unwrap();

    let (frames, report) = reverse(&engine, &dir, recorded);

    let last = frames.last().expect("a reversal emits at least one frame");
    assert_eq!(last.files_done, 0, "the file axis lands on zero");
    assert_eq!(last.bytes_done, 0, "and so does the byte axis");
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
    assert!(theirs.exists(), "the changed file stays");
    assert!(!ours.exists(), "its unchanged neighbour goes");

    let reasons: Vec<SkipReason> = report.skips.iter().map(|s| s.reason).collect();
    assert!(reasons.contains(&SkipReason::Drift), "the file it left, and why");
    assert!(
        reasons.contains(&SkipReason::DirNotEmpty),
        "and the directory that file kept alive"
    );
    let drift = report.skips.iter().find(|s| s.reason == SkipReason::Drift).unwrap();
    assert_eq!(drift.example_name, "theirs.txt", "a report can name the file");
}

/// Nothing drifted, so everything the copy wrote comes off — including the
/// directory it created, now that it's empty.
#[test]
fn an_untouched_copy_reverses_completely() {
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();
    let one = dir.join("one.txt");
    let two = dir.join("two.txt");
    fs::write(&one, b"first").unwrap();
    fs::write(&two, b"second").unwrap();
    let recorded = vec![WrittenFile::local(one), WrittenFile::local(two)];

    let (frames, report) = reverse(&engine, &dir, recorded);

    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack);
    assert!(report.skips.is_empty());
    assert_eq!(report.reversed, 3, "two files and the directory that held them");
    assert!(!dir.exists(), "the created directory goes with its contents");
    assert_eq!(frames.last().unwrap().files_done, 0);
}

/// A link the copy made to a folder goes as the link, also a broken one, and so does the folder that
/// held them. Windows removes such a link only as a folder.
#[test]
fn a_reversed_copy_takes_its_links_to_folders_along() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let engine = TestOperations::new();
    let tmp = tempfile::tempdir().unwrap();
    let (dir, target, gone) = (
        tmp.path().join("album"),
        tmp.path().join("target"),
        tmp.path().join("gone"),
    );
    for folder in [&dir, &target, &gone] {
        fs::create_dir(folder).unwrap();
    }
    fs::write(target.join("keep.txt"), b"keep").unwrap();
    let (link, broken) = (dir.join("link"), dir.join("broken"));
    cmdr_fs::testing::symlink(&target, &link).unwrap();
    cmdr_fs::testing::symlink(&gone, &broken).unwrap();
    fs::remove_dir(&gone).unwrap();

    let (_, report) = reverse(
        &engine,
        &dir,
        vec![WrittenFile::local(link), WrittenFile::local(broken)],
    );

    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack, "{:?}", report.skips);
    assert!(!dir.exists(), "the folder goes with its links");
    assert_eq!(fs::read(target.join("keep.txt")).unwrap(), b"keep");
}

/// The host's rollback pace reaches a cancelled copy's own reversal, one pause per
/// item, so an E2E run (and the marketing clip of a Rollback) can watch the bar
/// drain instead of seeing it snap to zero.
#[test]
fn the_rollback_pace_holds_each_item_of_the_reversal() {
    let pacing = Arc::new(crate::host::testing::SettablePacing::default());
    let engine_pacing = Arc::clone(&pacing);
    let engine = TestOperations::with(|builder| builder.pacing(engine_pacing));
    pacing.set_rollback_pace(Some(Duration::from_millis(40)));

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("album");
    fs::create_dir(&dir).unwrap();
    let recorded: Vec<WrittenFile> = (0..3)
        .map(|i| {
            let file = dir.join(format!("{i}.txt"));
            fs::write(&file, b"bytes").unwrap();
            WrittenFile::local(file)
        })
        .collect();

    let started = Instant::now();
    let (_frames, report) = reverse(&engine, &dir, recorded);

    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack);
    assert!(
        started.elapsed() >= Duration::from_millis(120),
        "three items at 40 ms each, took {:?}",
        started.elapsed()
    );
}

// ── Something else holds an item ─────────────────────────────────────────────

/// The real removals, but the item named `name` is busy for its first `tries` tries.
/// `on_refusal` runs after each refusal, with how many there were.
struct HeldBriefly<'a> {
    name: &'static str,
    tries: usize,
    refused: std::cell::Cell<usize>,
    on_refusal: &'a dyn Fn(&Path, usize),
}

impl<'a> HeldBriefly<'a> {
    fn new(name: &'static str, tries: usize, on_refusal: &'a dyn Fn(&Path, usize)) -> Self {
        Self {
            name,
            tries,
            refused: std::cell::Cell::new(0),
            on_refusal,
        }
    }

    fn refusal(&self, path: &Path) -> Result<(), RemovalRefusal> {
        if path.file_name().is_none_or(|name| name != self.name) || self.refused.get() >= self.tries {
            return Ok(());
        }
        self.refused.set(self.refused.get() + 1);
        (self.on_refusal)(path, self.refused.get());
        let code = cmdr_fs::os_error::OsErrorClass::Busy
            .host_code()
            .expect("every OS has one");
        Err(RemovalRefusal::Io(std::io::Error::from_raw_os_error(code)))
    }
}

impl Removals for HeldBriefly<'_> {
    fn file(&self, path: &Path) -> Result<(), RemovalRefusal> {
        self.refusal(path)?;
        OnDisk.file(path)
    }

    fn dir(&self, path: &Path) -> Result<(), RemovalRefusal> {
        self.refusal(path)?;
        OnDisk.dir(path)
    }
}

/// A copied `album` holding `held.txt` and `free.txt`, reversed through `removals`.
struct HeldAlbum {
    engine: TestOperations,
    tmp: tempfile::TempDir,
}

impl HeldAlbum {
    fn new() -> Self {
        let album = Self {
            engine: TestOperations::new(),
            tmp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(album.dir()).unwrap();
        for name in ["free.txt", "held.txt"] {
            fs::write(album.dir().join(name), b"copied").unwrap();
        }
        album
    }

    fn dir(&self) -> std::path::PathBuf {
        self.tmp.path().join("album")
    }

    fn reverse(&self, removals: &dyn Removals) -> CancelRollback {
        self.reverse_telling(removals, &CollectorEventSink::new())
    }

    fn reverse_telling(&self, removals: &dyn Removals, events: &dyn OperationEventSink) -> CancelRollback {
        let guard = self.engine.register("held");
        self.engine.cancel_write_operation(guard.id(), true);
        let mut transaction = CopyTransaction::new();
        // `held.txt` is newest, so it's tried first.
        for name in ["free.txt", "held.txt"] {
            transaction.record_file(WrittenFile::local(self.dir().join(name)));
        }
        transaction.record_dir(self.dir());
        let tally = rollback_through(
            removals,
            &mut transaction,
            events,
            guard.id().as_str(),
            &WindDown::of(guard.state()),
            WriteOperationType::Copy,
            2,
            12,
            2,
            12,
        );
        transaction.commit();
        tally.into_cancel_rollback()
    }
}

/// Held for a moment, whether the next try frees it or only the last one, after every
/// other file: it goes, and so does the folder that held it.
#[test]
fn a_file_in_use_for_a_moment_still_goes_and_its_folder_with_it() {
    for tries in [1, 4] {
        let album = HeldAlbum::new();
        let removals = HeldBriefly::new("held.txt", tries, &|_, _| {});

        let report = album.reverse(&removals);

        assert_eq!(removals.refused.get(), tries);
        assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack, "{:?}", report.skips);
        assert!(!album.dir().exists());
    }
}

#[test]
fn a_file_in_use_throughout_is_named_as_in_use() {
    let album = HeldAlbum::new();
    let removals = HeldBriefly::new("held.txt", usize::MAX, &|_, _| {});

    let report = album.reverse(&removals);

    assert_eq!(removals.refused.get(), 5, "four on the spot, one at the end");
    assert_eq!(report.reversed, 1, "its neighbour goes");
    let held = report.skips.iter().find(|s| s.reason == SkipReason::InUse).unwrap();
    assert_eq!((held.count, held.example_name.as_str()), (1, "held.txt"));
    assert!(report.skips.iter().all(|s| s.reason != SkipReason::Failed));
    assert!(album.dir().join("held.txt").exists());
}

#[test]
fn a_folder_in_use_is_tried_again_then_named() {
    let album = HeldAlbum::new();
    let report = album.reverse(&HeldBriefly::new("album", 1, &|_, _| {}));
    assert_eq!(report.outcome, CancelRollbackOutcome::RolledBack);
    assert!(!album.dir().exists());

    let album = HeldAlbum::new();
    let report = album.reverse(&HeldBriefly::new("album", usize::MAX, &|_, _| {}));
    assert_eq!(report.skips.len(), 1);
    assert_eq!(report.skips[0].reason, SkipReason::InUse);
    assert_eq!(report.skips[0].example_name, "album");
}

/// Whoever held the file saved over it before letting go, at the same size. It's checked
/// again before every try, the last one included, so theirs stays.
#[test]
fn a_file_replaced_between_tries_stays() {
    for replaced_at in [1, 4] {
        let album = HeldAlbum::new();
        let replace = |path: &Path, refused: usize| {
            if refused == replaced_at {
                let incoming = path.with_extension("incoming");
                fs::write(&incoming, b"theirs").unwrap();
                fs::rename(&incoming, path).unwrap();
            }
        };

        let report = album.reverse(&HeldBriefly::new("held.txt", replaced_at, &replace));

        assert!(
            report.skips.iter().any(|s| s.reason == SkipReason::Drift),
            "{:?}",
            report.skips
        );
        assert_eq!(fs::read(album.dir().join("held.txt")).unwrap(), b"theirs");
    }
}

/// Edited in place, at the same size: the same node, so only its date tells.
#[test]
fn a_file_edited_in_place_between_tries_stays() {
    for edited_at in [1, 4] {
        let album = HeldAlbum::new();
        let held = fs::File::options()
            .write(true)
            .open(album.dir().join("held.txt"))
            .unwrap();
        held.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000))
            .unwrap();
        let edit = |path: &Path, refused: usize| {
            if refused == edited_at {
                fs::write(path, b"theirs").unwrap();
            }
        };

        let report = album.reverse(&HeldBriefly::new("held.txt", edited_at, &edit));

        let drifted = report.skips.iter().any(|s| s.reason == SkipReason::Drift);
        assert!(drifted, "{edited_at}: {:?}", report.skips);
        assert_eq!(fs::read(album.dir().join("held.txt")).unwrap(), b"theirs");
    }
}

/// The person stops the reversal while it waits: nothing more is tried, and the file is
/// still reported as in use.
#[test]
fn a_stop_ends_the_tries() {
    let album = HeldAlbum::new();
    let stop = |_: &Path, _: usize| {
        album
            .engine
            .cancel_write_operation(&cmdr_operation_log::types::OperationId::from_wire("held"), false);
    };
    let removals = HeldBriefly::new("held.txt", usize::MAX, &stop);

    let report = album.reverse(&removals);

    assert_eq!(removals.refused.get(), 1);
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
    assert_eq!(report.skips.len(), 1);
    assert_eq!(report.skips[0].reason, SkipReason::InUse);
    assert!(album.dir().join("free.txt").exists(), "the stop keeps the rest");
}

/// Held past the half second, so a person reads its name until the wait is over. A shorter
/// hold says nothing, on a machine as slow as it likes: only the waits count.
#[test]
fn a_file_in_use_for_longer_is_named_until_the_wait_is_over() {
    for (tries, lines) in [(1, vec![]), (3, vec![]), (4, vec!["held.txt", "-"])] {
        let album = HeldAlbum::new();
        let events = WaitWatcher::new(|| {});

        album.reverse_telling(&HeldBriefly::new("held.txt", tries, &|_, _| {}), &events);

        assert_eq!(events.lines(), lines, "tries it was held for: {tries}");
    }
}

/// Cancel, pressed the moment the line shows: the last try never comes.
#[test]
fn cancel_works_while_the_line_is_up() {
    let album = HeldAlbum::new();
    let removals = HeldBriefly::new("held.txt", usize::MAX, &|_, _| {});
    let events = WaitWatcher::new(|| {
        let id = cmdr_operation_log::types::OperationId::from_wire("held");
        album.engine.cancel_write_operation(&id, false);
    });

    let report = album.reverse_telling(&removals, &events);

    assert_eq!(events.lines(), ["held.txt", "-"]);
    assert_eq!(removals.refused.get(), 4, "no last try after the stop");
    assert_eq!(report.outcome, CancelRollbackOutcome::PartiallyRolledBack);
    assert!(album.dir().join("held.txt").exists());
}
