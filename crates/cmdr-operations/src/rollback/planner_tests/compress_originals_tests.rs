//! Undoing a compress deletes the archive permanently, so it first proves every original
//! it packed is still in place, unchanged (`crates/cmdr-operation-log/DETAILS.md` § "A
//! compress's originals must still be there"). These are the planner's own edges: what the
//! journal holds, what a volume can't answer, and what happens during the check. The
//! ordinary cells (all there, gone, changed, on an unplugged drive) run a real compress in
//! `archive_edit/compress_undo_tests.rs`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::test_support::*;
use crate::WriteOperationPhase::{self, CheckingOriginals, RollingBack};
use crate::rollback::Reversal;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, ListingProgress, Volume, VolumeError};
use cmdr_operation_log::rollback::{
    ActRefusal, InverseAct, RollbackProgress, RollbackReport, RollbackRunner, execute_rollback,
};
use cmdr_operation_log::types::{Initiator, OpKind, OperationId, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;

const ARCHIVE: &str = "/backup/photos.zip";

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

/// `path` on the card as a compress records it: 5 bytes, dated [`MT`].
fn original(seq: i64, path: &str) -> JournalItem {
    JournalItem {
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        ..file_unit(seq, "card", path, "disk", path, 5)
    }
}

/// A finished compress that left [`ARCHIVE`] on the disk, still as it wrote it. The journal
/// says nothing of what it packed until a cell records it, and no card is connected.
async fn compressed() -> (Rig, Arc<InMemoryVolume>) {
    let rig = Rig::new();
    let disk = Arc::new(InMemoryVolume::new("Disk"));
    put(&disk, ARCHIVE, b"ZIPBYTES").await;
    rig.register("disk", disk.clone());
    rig.seed(
        "op",
        OpKind::ArchiveEdit,
        "card",
        Some("disk"),
        RollbackState::Rollbackable,
        vec![file_unit(0, "disk", ARCHIVE, "disk", ARCHIVE, 8)],
    );
    (rig, disk)
}

/// A card holding `/DCIM/a.jpg` and `/DCIM/b.jpg` as they were packed.
async fn card() -> Arc<InMemoryVolume> {
    let card = Arc::new(InMemoryVolume::new("Card"));
    put(&card, "/DCIM/a.jpg", b"photo").await;
    put(&card, "/DCIM/b.jpg", b"photo").await;
    card
}

fn both() -> Vec<JournalItem> {
    vec![original(0, "/DCIM/a.jpg"), original(1, "/DCIM/b.jpg")]
}

async fn assert_kept(disk: &InMemoryVolume, report: &RollbackReport, reason: SkipReason) {
    assert_eq!(read(disk, ARCHIVE).await, b"ZIPBYTES", "the archive stays whole");
    assert_eq!((report.reversed, report.skipped), (0, 1), "{report:?}");
    assert_eq!(report.skips.len(), 1, "{report:?}");
    assert_eq!(report.skips[0].reason, reason, "{report:?}");
}

/// A compress journaled before Cmdr recorded what it packed: nothing says which files to
/// look for, so the archive may be the only copy.
#[tokio::test]
async fn an_older_compress_that_never_listed_its_originals_keeps_its_archive() {
    let (rig, disk) = compressed().await;
    rig.register("card", card().await);

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

/// A row the journal lost names an original nobody checked.
#[tokio::test]
async fn a_journal_that_lost_an_original_keeps_the_archive() {
    let (rig, disk) = compressed().await;
    rig.register("card", card().await);
    rig.record_some_packed("op", 2, vec![original(0, "/DCIM/a.jpg")]);

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

/// The gate refuses a drive that isn't connected before any item runs; this is the planner's
/// own floor, for one that leaves right after.
#[tokio::test]
async fn a_drive_that_leaves_after_the_gate_keeps_the_archive() {
    let (rig, disk) = compressed().await;
    rig.record_packed("op", both());

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

#[tokio::test]
async fn an_original_that_cant_be_read_keeps_the_archive() {
    let (rig, disk) = compressed().await;
    let card = card().await;
    card.set_stat_failing(app("/DCIM/b.jpg"));
    rig.register("card", card);
    rig.record_packed("op", both());

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

/// A size alone can't prove an original wasn't saved again, so a missing date, recorded or
/// live, proves nothing.
#[tokio::test]
async fn an_original_with_no_date_to_compare_keeps_the_archive() {
    let undated = JournalItem {
        mtime: None,
        ..original(1, "/DCIM/b.jpg")
    };
    let (rig, disk) = compressed().await;
    rig.register("card", card().await);
    rig.record_packed("op", vec![original(0, "/DCIM/a.jpg"), undated]);
    let report = rig.rollback("op").await;
    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;

    let (rig, disk) = compressed().await;
    let card = card().await;
    card.set_modified_at(app("/DCIM/b.jpg"), None);
    rig.register("card", card);
    rig.record_packed("op", both());
    let report = rig.rollback("op").await;
    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

/// A remote place whose root was narrowed answers `NotFound` for a path above it, which
/// isn't proof the original is gone, or that it's there.
#[tokio::test]
async fn an_original_out_of_the_roots_reach_keeps_the_archive() {
    let (rig, disk) = compressed().await;
    rig.vm.register("card", RootFenced::over(&card().await, "/elsewhere"));
    rig.record_packed("op", both());

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
}

/// S3 lists a file at its upload time and stats it at its own date. A compress records a
/// file inside a selected folder off the listing and a selected file off a stat, so either
/// date proves an original there, and a new upload matches neither.
#[tokio::test]
async fn an_original_on_a_store_that_lists_upload_times_is_checked_against_either_date() {
    const UPLOADED: u64 = MT + 86_400;
    for (listed_at, removed) in [(UPLOADED, true), (UPLOADED + 60, false)] {
        let (rig, disk) = compressed().await;
        let bucket = Arc::new(
            InMemoryVolume::new("Bucket")
                .with_backend_kind(BackendKind::S3)
                .with_listing_upload_time(listed_at),
        );
        put(&bucket, "/DCIM/a.jpg", b"photo").await;
        put(&bucket, "/DCIM/b.jpg", b"photo").await;
        rig.register("card", bucket);
        let from_the_listing = JournalItem {
            mtime: Some(UPLOADED as i64),
            ..original(1, "/DCIM/b.jpg")
        };
        rig.record_packed("op", vec![original(0, "/DCIM/a.jpg"), from_the_listing]);

        let report = rig.rollback("op").await;

        if removed {
            assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
            assert!(!exists(&disk, ARCHIVE).await);
        } else {
            assert_kept(&disk, &report, SkipReason::OriginalGone).await;
        }
    }
}

/// Anywhere else a listing never overrules a stat: a server can list a changed file at its
/// old date, and believing it would delete the only copy of the old bytes.
#[tokio::test]
async fn a_stale_listing_never_proves_an_original_unchanged() {
    let (rig, disk) = compressed().await;
    let share = Arc::new(InMemoryVolume::new("Share").with_listing_upload_time(MT));
    put(&share, "/DCIM/a.jpg", b"PHOTO").await;
    share.set_modified_at(app("/DCIM/a.jpg"), Some(MT + 60));
    rig.register("card", share);
    rig.record_packed("op", vec![original(0, "/DCIM/a.jpg")]);

    let report = rig.rollback("op").await;

    assert_kept(&disk, &report, SkipReason::OriginalGone).await;
}

/// A git or restic view answers a stat from the repo it holds open, so it can still list a
/// file whose repo is gone from the disk. Its answer proves nothing.
#[tokio::test]
async fn an_original_in_a_view_that_answers_from_memory_keeps_the_archive() {
    for kind in [BackendKind::GitPortal, BackendKind::Restic] {
        let (rig, disk) = compressed().await;
        let view = Arc::new(InMemoryVolume::new("View").with_backend_kind(kind));
        put(&view, "/DCIM/a.jpg", b"photo").await;
        put(&view, "/DCIM/b.jpg", b"photo").await;
        rig.register("card", view);
        rig.record_packed("op", both());

        let report = rig.rollback("op").await;

        assert_kept(&disk, &report, SkipReason::UnverifiablePrecondition).await;
    }
}

/// A phone has no stat of its own: asking about one file lists its whole folder. So the
/// check lists each folder once, ❌ never once per file, and still sees one that's gone.
#[tokio::test]
async fn a_volume_whose_stat_lists_the_folder_is_listed_once() {
    const COUNT: usize = 40;
    let path = |i: usize| format!("/DCIM/{i}.jpg");
    for last_is_gone in [false, true] {
        let (rig, disk) = compressed().await;
        let phone = Arc::new(InMemoryVolume::new("Phone"));
        for i in 0..COUNT - usize::from(last_is_gone) {
            put(&phone, &path(i), b"photo").await;
        }
        let asked = Arc::new(AtomicUsize::new(0));
        let (listed, statted) = (Arc::clone(&asked), Arc::clone(&asked));
        rig.vm.register(
            "card",
            Arc::new(OnStat {
                on_list: Box::new(move || {
                    listed.fetch_add(1, Ordering::SeqCst);
                }),
                stat_lists_the_parent: true,
                ..OnStat::over(phone, move || {
                    statted.fetch_add(1, Ordering::SeqCst);
                })
            }),
        );
        rig.record_packed("op", (0..COUNT).map(|i| original(i as i64, &path(i))).collect());

        let report = rig.rollback("op").await;

        if last_is_gone {
            assert_kept(&disk, &report, SkipReason::OriginalGone).await;
        } else {
            assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
            assert!(!exists(&disk, ARCHIVE).await);
        }
        assert!(
            asked.load(Ordering::SeqCst) <= 2,
            "one listing, plus a stat to confirm a miss"
        );
    }
}

/// The check pages through a long list, and the last original counts like the first.
#[tokio::test]
async fn every_original_of_a_long_list_is_checked() {
    const COUNT: usize = 1_100;
    let path = |i: usize| format!("/DCIM/{i}.jpg");
    for last_is_gone in [true, false] {
        let (rig, disk) = compressed().await;
        let card = Arc::new(InMemoryVolume::new("Card"));
        for i in 0..COUNT - usize::from(last_is_gone) {
            put(&card, &path(i), b"photo").await;
        }
        rig.register("card", card);
        let mut originals: Vec<_> = (0..COUNT).map(|i| original(i as i64, &path(i))).collect();
        let tail = originals.split_off(COUNT / 2);
        rig.record_some_packed("op", COUNT as u64, originals);
        rig.record_some_packed("op", COUNT as u64, tail);

        let report = rig.rollback("op").await;

        if last_is_gone {
            assert_kept(&disk, &report, SkipReason::OriginalGone).await;
        } else {
            assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
            assert!(!exists(&disk, ARCHIVE).await);
        }
    }
}

/// Recording zero originals says "packed nothing", unlike recording none: an archive of
/// nothing is nobody's only copy.
#[tokio::test]
async fn an_archive_of_nothing_is_removed() {
    let (rig, disk) = compressed().await;
    rig.record_packed("op", Vec::new());

    let report = rig.rollback("op").await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!exists(&disk, ARCHIVE).await);
}

/// The archive is checked first, so one the person already deleted stays an idempotent
/// no-op whatever happened to its originals.
#[tokio::test]
async fn an_archive_already_gone_is_undone_whatever_happened_to_its_originals() {
    let (rig, disk) = compressed().await;
    rig.register("card", Arc::new(InMemoryVolume::new("Card")));
    rig.record_packed("op", both());
    disk.delete(app(ARCHIVE)).await.expect("the person deletes it");

    let report = rig.rollback("op").await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert_eq!(report.skipped, 0);
}

/// A volume that runs `on_stat` before each stat (and `on_list` before each listing), for
/// what happens DURING the check.
struct OnStat {
    inner: Arc<InMemoryVolume>,
    on_stat: Box<dyn Fn() + Send + Sync>,
    on_list: Box<dyn Fn() + Send + Sync>,
    stat_lists_the_parent: bool,
}

impl OnStat {
    fn over(inner: Arc<InMemoryVolume>, on_stat: impl Fn() + Send + Sync + 'static) -> Self {
        OnStat {
            inner,
            on_stat: Box::new(on_stat),
            on_list: Box::new(|| ()),
            stat_lists_the_parent: false,
        }
    }
}

impl Volume for OnStat {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        (self.on_list)();
        self.inner.list_directory(path, on_progress)
    }

    fn stat_lists_the_parent(&self) -> bool {
        self.stat_lists_the_parent
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        (self.on_stat)();
        self.inner.get_metadata(path)
    }
}

/// Checking a big compress's originals takes a while. An archive someone added to in the
/// meantime is theirs now, so the check on it runs again right before the delete.
#[tokio::test]
async fn an_archive_changed_while_its_originals_were_checked_stays() {
    let (rig, disk) = compressed().await;
    let archive_disk = Arc::clone(&disk);
    rig.vm.register(
        "card",
        Arc::new(OnStat::over(card().await, move || {
            archive_disk.replace_file_from_outside(app(ARCHIVE), b"ZIPBYTES and one more".to_vec(), MT + 60);
        })),
    );
    rig.record_packed("op", both());

    let report = rig.rollback("op").await;

    assert_eq!(read(&disk, ARCHIVE).await, b"ZIPBYTES and one more");
    assert_eq!(report.skips.len(), 1, "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
}

/// A stop pressed during the check ends the undo there: the archive stays, and nothing is
/// recorded as held back, so the operation is a clean retry.
#[tokio::test]
async fn a_stop_during_the_check_keeps_the_archive_and_records_nothing() {
    let (rig, disk) = compressed().await;
    let reversal = Arc::new(rig.reversal("stop-mid-check"));
    let stopped = Arc::clone(&reversal);
    let stats = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&stats);
    rig.vm.register(
        "card",
        Arc::new(OnStat::over(card().await, move || {
            counted.fetch_add(1, Ordering::SeqCst);
            stopped.stop();
        })),
    );
    rig.record_packed("op", both());

    let report = rig.rollback_driven_by("op", "inv-1", &reversal).await;

    assert!(report.canceled, "{report:?}");
    assert_eq!((report.reversed, report.skipped), (0, 0), "{report:?}");
    assert_eq!(report.final_state, RollbackState::Rollbackable);
    assert_eq!(stats.load(Ordering::SeqCst), 1, "the stop lands between two originals");
    assert_eq!(read(&disk, ARCHIVE).await, b"ZIPBYTES");
    assert_eq!(rig.read_items("op")[0].rollback_skip_reason, None);
    assert_eq!(
        counts(&reversal),
        [(RollingBack, 0, 1), (CheckingOriginals, 0, 2)],
        "the last word is the check: no delete ever started"
    );
}

/// A runner paused exactly once, right after the check's stat number `paused_at`. Parking runs the
/// clock forward: the archive is still there, and the person deletes `deletes`.
struct PausedMidCheck<'a> {
    inner: &'a dyn RollbackRunner,
    asked: AtomicUsize,
    /// Which ask of `is_paused`, one after each stat, is told yes.
    paused_at: usize,
    parks: AtomicUsize,
    disk: Arc<InMemoryVolume>,
    card: Arc<InMemoryVolume>,
    deletes: Option<&'static str>,
}

impl RollbackRunner for PausedMidCheck<'_> {
    fn perform<'a>(&'a self, act: InverseAct<'a>) -> Pin<Box<dyn Future<Output = Result<(), ActRefusal>> + Send + 'a>> {
        self.inner.perform(act)
    }

    fn should_stop(&self) -> bool {
        false
    }

    fn is_paused(&self) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst) == self.paused_at
    }

    fn wait_while_paused(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            // The item loop asks before the item too, where nothing is paused yet.
            if self.asked.load(Ordering::SeqCst) == 0 {
                return;
            }
            self.parks.fetch_add(1, Ordering::SeqCst);
            assert!(exists(&self.disk, ARCHIVE).await, "a paused undo deletes nothing");
            if let Some(path) = self.deletes {
                self.card.delete(app(path)).await.expect("the person deletes it");
            }
        })
    }

    fn report_progress(&self, progress: RollbackProgress<'_>) {
        self.inner.report_progress(progress);
    }
}

/// A pause pressed during the check parks there, and the resumed check starts over: an
/// original seen before the pause and deleted during it isn't there anymore.
#[tokio::test]
async fn a_pause_during_the_check_starts_it_over() {
    for deletes in [Some("/DCIM/a.jpg"), None] {
        let (rig, disk) = compressed().await;
        let card = card().await;
        rig.register("card", Arc::clone(&card));
        rig.record_packed("op", both());
        let reversal = rig.reversal("pause-mid-check");
        let runner = PausedMidCheck {
            inner: reversal.runner(),
            asked: AtomicUsize::new(0),
            paused_at: 0,
            parks: AtomicUsize::new(0),
            disk: Arc::clone(&disk),
            card,
            deletes,
        };

        let report = execute_rollback(
            &rig.vm,
            &rig.writer,
            &rig.read_op("op"),
            &OperationId::from_wire("inv-1"),
            Initiator::User,
            &runner,
        )
        .await;

        assert_eq!(runner.parks.load(Ordering::SeqCst), 1, "parked inside the check");
        if deletes.is_some() {
            assert_kept(&disk, &report, SkipReason::OriginalGone).await;
        } else {
            assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
            assert!(!exists(&disk, ARCHIVE).await);
        }
    }
}

/// Every frame `reversal` sent, as (phase, done, total).
fn counts(reversal: &Reversal) -> Vec<(WriteOperationPhase, usize, usize)> {
    let frames = reversal.frames();
    assert!(
        frames
            .iter()
            .filter(|frame| frame.phase == CheckingOriginals)
            .all(|frame| (frame.bytes_done, frame.bytes_total) == (0, 0)),
        "a check moves no bytes"
    );
    frames
        .iter()
        .map(|frame| (frame.phase, frame.files_done, frame.files_total))
        .collect()
}

/// On a slow server the check is most of the undo, so it's a step of its own that counts the
/// originals. The delete then shows as ever, one archive, ❌ never the originals added to it:
/// the dialog would title that "Deleting the 3 files it created".
#[tokio::test]
async fn the_check_counts_the_originals_as_a_step_of_its_own() {
    let (rig, disk) = compressed().await;
    rig.register("card", card().await);
    rig.record_packed("op", both());
    let reversal = rig.reversal("counts-the-check");

    let report = rig.rollback_driven_by("op", "inv-1", &reversal).await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(!exists(&disk, ARCHIVE).await);
    assert_eq!(
        counts(&reversal),
        [
            (RollingBack, 0, 1),
            (CheckingOriginals, 0, 2),
            (CheckingOriginals, 1, 2),
            (CheckingOriginals, 2, 2),
            (RollingBack, 0, 1),
            (RollingBack, 1, 1),
        ]
    );
    let names: Vec<_> = reversal
        .frames()
        .iter()
        .map(|frame| frame.current_file.clone())
        .collect();
    assert_eq!(
        names[1..4],
        [Some("a.jpg".to_string()), Some("b.jpg".to_string()), None],
        "each frame names the original it's looking at"
    );
}

/// The count stops where the check did, and the undo ends as any other that kept its item.
#[tokio::test]
async fn a_check_that_refuses_partway_stops_counting_there() {
    let (rig, disk) = compressed().await;
    let card = card().await;
    card.delete(app("/DCIM/b.jpg")).await.expect("the person deletes it");
    rig.register("card", card);
    rig.record_packed("op", both());
    let reversal = rig.reversal("refuses-partway");

    let report = rig.rollback_driven_by("op", "inv-1", &reversal).await;

    assert_kept(&disk, &report, SkipReason::OriginalGone).await;
    assert_eq!(
        counts(&reversal),
        [
            (RollingBack, 0, 1),
            (CheckingOriginals, 0, 2),
            (CheckingOriginals, 1, 2),
            (RollingBack, 1, 1),
        ]
    );
}

/// A resumed check starts over, and so does its count.
#[tokio::test]
async fn a_paused_check_counts_from_zero_again() {
    let (rig, disk) = compressed().await;
    let card = card().await;
    rig.register("card", Arc::clone(&card));
    rig.record_packed("op", both());
    let reversal = rig.reversal("counts-again");
    let runner = PausedMidCheck {
        inner: reversal.runner(),
        asked: AtomicUsize::new(0),
        paused_at: 1,
        parks: AtomicUsize::new(0),
        disk: Arc::clone(&disk),
        card,
        deletes: None,
    };

    let report = execute_rollback(
        &rig.vm,
        &rig.writer,
        &rig.read_op("op"),
        &OperationId::from_wire("inv-1"),
        Initiator::User,
        &runner,
    )
    .await;

    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    let checked: Vec<_> = counts(&reversal)
        .into_iter()
        .filter(|(phase, ..)| *phase == CheckingOriginals)
        .map(|(_, done, _)| done)
        .collect();
    assert_eq!(checked, [0, 1, 0, 1, 2]);
}

/// The check asks the operation's own pause gate, the one the Pause button closes.
#[tokio::test]
async fn a_reversal_says_when_its_paused() {
    let rig = Rig::new();
    let reversal = rig.reversal("says-paused");
    assert!(!reversal.runner().is_paused());
    reversal.pause();
    assert!(reversal.runner().is_paused());
    reversal.resume();
    assert!(!reversal.runner().is_paused());
}
