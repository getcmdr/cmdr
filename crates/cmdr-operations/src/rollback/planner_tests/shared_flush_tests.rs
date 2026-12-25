//! ❗ An undo of a move between two drives lets many files share one flush
//! (`crates/cmdr-operation-log/DETAILS.md` § "Many files share one flush"). Whatever goes wrong in
//! between, a moved copy goes only once a flush that covers its file at home succeeded and the
//! file is there to see. `came_home_tests.rs` has the same rules for one file.

use std::collections::BTreeSet;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use super::test_support::*;
use crate::transfer::volume::held_volume::busy_error;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume, VolumeError, VolumeReadStream};
use cmdr_operation_log::rollback::{RollbackReport, SkipBreakdown};
use cmdr_operation_log::types::{OpKind, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;
use futures_util::FutureExt;
use tokio::sync::Semaphore;

mod home_side_tests;

/// The most files one flush may cover (`home_group.rs`).
const MOST_FILES: usize = 200;

type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T, VolumeError>> + Send + 'a>>;

fn at(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("canonical").to_owned()
}

/// What a call does before it runs. `Hangs` is where a cell lets the app die.
enum Then {
    Runs,
    Refuses(VolumeError),
    /// Until the gate opens.
    Waits(Arc<Semaphore>),
    Hangs,
}

/// Called with the path and how many such calls there were, this one included.
type Hook = Box<dyn Fn(&str, usize) -> Then + Send + Sync>;

/// One end of the move: tells its hooks what is asked of it.
struct Watched {
    disk: Arc<InMemoryVolume>,
    seen: Arc<Seen>,
    /// By the call: "flush", "delete", "rename", or "read".
    hooks: Mutex<Vec<(&'static str, Hook)>>,
    /// Every call with a hook's name, with its path.
    calls: Mutex<Vec<(&'static str, String)>>,
    /// A path here that leads to one on another disk, as long as something is there.
    leads_to: Mutex<Option<(AppPathBuf, Arc<InMemoryVolume>, AppPathBuf)>>,
}

/// What the two ends together have seen.
#[derive(Default)]
struct Seen {
    /// What stood at home when a flush that succeeded began: all that it covers.
    covered: Mutex<BTreeSet<String>>,
    /// How many files each flush was the first to cover.
    newly_covered: Mutex<Vec<usize>>,
    /// ❗ The moved copies that went before a flush covered their file at home.
    gone_too_early: Mutex<Vec<String>>,
}

impl Watched {
    fn on(disk: &Arc<InMemoryVolume>, seen: &Arc<Seen>) -> Arc<Self> {
        Arc::new(Self {
            disk: Arc::clone(disk),
            seen: Arc::clone(seen),
            hooks: Mutex::default(),
            calls: Mutex::default(),
            leads_to: Mutex::default(),
        })
    }

    fn hook(&self, call: &'static str, act: impl Fn(&str, usize) -> Then + Send + Sync + 'static) {
        self.hooks.lock_ignore_poison().push((call, Box::new(act)));
    }

    fn unhook(&self) {
        self.hooks.lock_ignore_poison().clear();
    }

    fn count(&self, call: &'static str) -> usize {
        self.calls
            .lock_ignore_poison()
            .iter()
            .filter(|(of, _)| *of == call)
            .count()
    }

    async fn asked(&self, call: &'static str, path: &str) -> Result<(), VolumeError> {
        self.calls.lock_ignore_poison().push((call, path.to_owned()));
        let nth = self.count(call);
        let then = {
            let hooks = self.hooks.lock_ignore_poison();
            let hook = hooks.iter().find(|(of, _)| *of == call);
            hook.map_or(Then::Runs, |(_, act)| act(path, nth))
        };
        match then {
            Then::Runs => Ok(()),
            Then::Refuses(e) => Err(e),
            Then::Waits(gate) => {
                gate.acquire().await.expect("an open gate").forget();
                Ok(())
            }
            Then::Hangs => std::future::pending().await,
        }
    }
}

crate::forward_volume_methods!(impl Volume for Watched, disk => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn flush_writes(&self) -> Reply<'_, ()> {
        Box::pin(async move {
            let standing = names_under(&self.disk, "/home");
            self.asked("flush", "").await?;
            let mut covered = self.seen.covered.lock_ignore_poison();
            let new = standing.difference(&covered).count();
            covered.extend(standing);
            self.seen.newly_covered.lock_ignore_poison().push(new);
            Ok(())
        })
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Reply<'a, FileEntry> {
        Box::pin(async move {
            let leads_to = self.leads_to.lock_ignore_poison().clone();
            if let Some((_, disk, there)) = leads_to.filter(|(from, ..)| **from == *path)
                && let Ok(entry) = disk.get_metadata(&there).await
            {
                return Ok(entry);
            }
            self.disk.get_metadata(path).await
        })
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Reply<'a, ()> {
        Box::pin(async move {
            let text = path.wire().into_owned();
            if let Some(name) = text.strip_prefix("/moved/")
                && !self.seen.covered.lock_ignore_poison().contains(name)
            {
                self.seen.gone_too_early.lock_ignore_poison().push(name.to_owned());
            }
            self.asked("delete", &text).await?;
            self.disk.delete(path).await
        })
    }

    fn rename<'a>(&'a self, from: &'a AppPath, to: &'a AppPath, force: bool) -> Reply<'a, ()> {
        Box::pin(async move {
            self.asked("rename", &to.wire()).await?;
            self.disk.rename(from, to, force).await
        })
    }

    fn open_read_stream<'a>(&'a self, path: &'a AppPath) -> Reply<'a, Box<dyn VolumeReadStream>> {
        Box::pin(async move {
            self.asked("read", &path.wire()).await?;
            self.disk.open_read_stream(path).await
        })
    }

    fn open_read_stream_with_hint<'a>(
        &'a self,
        path: &'a AppPath,
        _hint: Option<u64>,
    ) -> Reply<'a, Box<dyn VolumeReadStream>> {
        self.open_read_stream(path)
    }

    fn open_read_stream_for_copy<'a>(
        &'a self,
        path: &'a AppPath,
        _hint: Option<u64>,
        _ask: cmdr_fs::metadata::MetadataAsk,
    ) -> Reply<'a, Box<dyn VolumeReadStream>> {
        self.open_read_stream(path)
    }
});

/// The names in `folder`, off a disk in memory, which never waits.
fn names_under(disk: &InMemoryVolume, folder: &str) -> BTreeSet<String> {
    let folder = at(folder);
    let listed = disk.list_directory(&folder, None).now_or_never().expect("no wait");
    listed
        .expect("a folder")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect()
}

fn remove_from(disk: &InMemoryVolume, path: &str) {
    let path = at(path);
    disk.delete(&path).now_or_never().expect("no wait").expect("removed");
}

/// `a.jpg` and so on, moved from `/home` on one drive to `/moved` on another.
struct Moved {
    rig: Rig,
    home: Arc<Watched>,
    there: Arc<Watched>,
    seen: Arc<Seen>,
    names: BTreeSet<String>,
}

/// The name of the `i`th file. The undo takes the last one first.
fn name(i: usize) -> String {
    format!("f{i:04}.jpg")
}

/// What the file `name` holds: each its own, all of one length.
fn text_of(name: &str) -> Vec<u8> {
    format!("photo {name}").into_bytes()
}

const LINK: &str = "link";

impl Moved {
    async fn files(count: usize) -> Self {
        Self::new((0..count).map(name).collect(), false, |disk| disk).await
    }

    /// With a link that the undo takes before the files, since it landed last.
    async fn files_and_a_link(count: usize) -> Self {
        Self::new((0..count).map(name).collect(), true, |disk| disk).await
    }

    async fn new(files: Vec<String>, with_link: bool, shape: impl FnOnce(InMemoryVolume) -> InMemoryVolume) -> Self {
        let rig = Rig::on_this_runtime();
        let room = |name: &str| {
            InMemoryVolume::new(name)
                .with_links()
                .with_space_info(1_000_000_000, 1_000_000_000)
        };
        let home = Arc::new(room("Home"));
        let there = Arc::new(shape(room("There")));
        mkdir(&home, "/home").await;
        mkdir(&there, "/moved").await;
        let mut rows: Vec<JournalItem> = Vec::new();
        for (seq, file) in files.iter().enumerate() {
            let bytes = text_of(file);
            let (home, moved) = (format!("/home/{file}"), format!("/moved/{file}"));
            put(&there, &moved, &bytes).await;
            rows.push(file_unit(
                seq as i64,
                "home",
                &home,
                "there",
                &moved,
                bytes.len() as i64,
            ));
        }
        let mut names: BTreeSet<String> = files.into_iter().collect();
        if with_link {
            there.plant_symlink(Path::new("/moved/link"), Path::new("/somewhere/else"));
            there.set_modified_at(&at("/moved/link"), Some(MT));
            let look = there.get_metadata(&at("/moved/link")).await.expect("the link");
            let row = file_unit(rows.len() as i64, "home", "/home/link", "there", "/moved/link", 0);
            rows.push(JournalItem {
                size: look.size.map(|size| size as i64),
                ..row
            });
            names.insert(LINK.to_owned());
        }
        let seen = Arc::new(Seen::default());
        let (home, there) = (Watched::on(&home, &seen), Watched::on(&there, &seen));
        rig.vm.register("home", Arc::clone(&home) as Arc<dyn Volume>);
        rig.vm.register("there", Arc::clone(&there) as Arc<dyn Volume>);
        rig.seed(
            "op",
            OpKind::Move,
            "home",
            Some("there"),
            RollbackState::Rollbackable,
            rows,
        );
        Self {
            rig,
            home,
            there,
            seen,
            names,
        }
    }

    fn at_home(&self) -> BTreeSet<String> {
        names_under(&self.home.disk, "/home")
    }

    fn moved(&self) -> BTreeSet<String> {
        names_under(&self.there.disk, "/moved")
    }

    /// Every file is home with its own bytes, a link as the link, and nothing is left over there.
    async fn assert_all_home(&self) {
        assert_eq!(self.at_home(), self.names);
        assert_eq!(self.moved(), BTreeSet::new());
        self.assert_whole(&self.home, "/home").await;
    }

    async fn assert_all_at_both(&self) {
        assert_eq!(self.at_home(), self.names);
        assert_eq!(self.moved(), self.names);
        self.assert_whole(&self.home, "/home").await;
        self.assert_whole(&self.there, "/moved").await;
    }

    async fn assert_whole(&self, end: &Watched, folder: &str) {
        for name in names_under(&end.disk, folder) {
            let path = format!("{folder}/{name}");
            if name == LINK {
                let leads = end.disk.read_link_target(&at(&path)).await.expect("a link");
                assert_eq!(leads.as_deref(), Some(Path::new("/somewhere/else")));
            } else {
                assert_eq!(read(&end.disk, &path).await, text_of(&name), "{path}");
            }
        }
    }

    fn assert_none_went_early(&self) {
        assert_eq!(*self.seen.gone_too_early.lock_ignore_poison(), Vec::<String>::new());
    }

    /// The next launch, with nothing in anyone's way.
    fn relaunched(self) -> Self {
        self.home.unhook();
        self.there.unhook();
        Self {
            rig: self.rig.relaunched(),
            ..self
        }
    }
}

fn io_error() -> VolumeError {
    VolumeError::IoError {
        message: "Input/output error".into(),
        raw_os_error: None,
    }
}

/// Every reason the undo gave, with how many items it gave it for.
fn reasons(report: &RollbackReport) -> Vec<(SkipReason, usize)> {
    let counted = |skip: &SkipBreakdown| (skip.reason, skip.count as usize);
    report.skips.iter().map(counted).collect()
}

/// The point of it all: one flush for many files, and still none goes before its own.
#[tokio::test(start_paused = true)]
async fn many_files_share_one_flush_and_none_goes_before_it() {
    let moved = Moved::files_and_a_link(40).await;
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_all_home().await;
    moved.assert_none_went_early();
    assert_eq!(moved.home.count("flush"), 1);
}

/// The bar moves with every file that comes home, not with every flush.
#[tokio::test(start_paused = true)]
async fn the_bar_moves_while_files_wait_for_their_flush() {
    let moved = Moved::files(40).await;
    let reversal = Arc::new(moved.rig.reversal("watched"));
    let at_the_flush = Arc::new(Mutex::new(Vec::new()));
    let (watched, noted) = (Arc::clone(&reversal), Arc::clone(&at_the_flush));
    moved.home.hook("flush", move |_, _| {
        *noted.lock_ignore_poison() = watched.frames().iter().map(|frame| frame.files_done).collect();
        Then::Runs
    });
    moved.rig.rollback_driven_by("op", "inv-1", &reversal).await;
    let frames = at_the_flush.lock_ignore_poison().clone();
    for done in 0..40 {
        assert!(frames.contains(&done), "{done}: {frames:?}");
    }
    let done: Vec<_> = reversal.frames().iter().map(|frame| frame.files_done).collect();
    assert!(done.is_sorted() && done.last() == Some(&40), "{done:?}");
}

/// A flush never waits for more than so many files: they'd all be at both places if the app
/// stopped before it.
#[tokio::test(start_paused = true)]
async fn a_long_undo_flushes_every_so_many_files() {
    let count = MOST_FILES * 2 + 50;
    let moved = Moved::files(count).await;
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_all_home().await;
    moved.assert_none_went_early();
    let flushes = moved.seen.newly_covered.lock_ignore_poison().clone();
    assert_eq!(flushes, [MOST_FILES, MOST_FILES, 50]);
}

/// Slow files don't make the first of them wait long.
#[tokio::test(start_paused = true)]
async fn slow_files_flush_about_once_a_second() {
    let slow = |disk: InMemoryVolume| disk.with_read_chunk_delay(Duration::from_millis(300));
    let moved = Moved::new((0..20).map(name).collect(), false, slow).await;
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_none_went_early();
    let flushes = moved.seen.newly_covered.lock_ignore_poison().clone();
    assert!(flushes.iter().all(|files| (1..=5).contains(files)), "{flushes:?}");
}

/// ❗ A refused flush keeps both copies of every file it was for, and no later undo removes them,
/// though the flush works then. The files after them, which another flush covers, finish.
#[tokio::test(start_paused = true)]
async fn a_refused_flush_keeps_every_file_it_covered_for_good() {
    let moved = Moved::files_and_a_link(MOST_FILES + 30).await;
    moved.home.hook("flush", |_, nth| match nth {
        1 => Then::Refuses(io_error()),
        _ => Then::Runs,
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, MOST_FILES)], "{report:?}");
    assert_eq!(moved.at_home(), moved.names);
    let kept = moved.moved();
    assert_eq!(kept.len(), MOST_FILES);
    assert!(kept.contains(LINK), "it landed last, so it went home first");
    assert_eq!(moved.there.count("delete"), 31, "the ones after them");

    let moved = moved.relaunched();
    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, MOST_FILES)], "{report:?}");
    assert_eq!(moved.moved(), kept);
    assert_eq!(moved.there.count("delete"), 31, "no removal tried");
}

/// ❗ The drive at home was pulled right after it said the bytes are on it: nothing that came home
/// is there to see, so every moved copy stays.
#[tokio::test(start_paused = true)]
async fn a_home_drive_that_leaves_right_after_the_flush_keeps_them_all() {
    let moved = Moved::files_and_a_link(5).await;
    let disk = Arc::clone(&moved.home.disk);
    moved.home.hook("flush", move |_, _| {
        for name in names_under(&disk, "/home") {
            remove_from(&disk, &format!("/home/{name}"));
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(moved.there.count("delete"), 0, "no removal tried: {report:?}");
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 6)], "{report:?}");
    assert_eq!(moved.moved(), moved.names);
}

/// ❗ The home drive was connected again while files waited. The new connection's flush says nothing
/// of what landed through the old one, whose own is refused: those stay.
#[tokio::test(start_paused = true)]
async fn a_drive_connected_again_vouches_only_for_its_own_files() {
    let moved = Moved::files(6).await;
    let (reached, gate) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
    let (at_the_third, opens) = (Arc::clone(&reached), Arc::clone(&gate));
    moved.there.hook("read", move |_, nth| {
        if nth != 3 {
            return Then::Runs;
        }
        at_the_third.add_permits(1);
        Then::Waits(Arc::clone(&opens))
    });
    moved.home.hook("flush", |_, _| Then::Refuses(io_error()));
    let connects_again = async {
        let _reached = reached.acquire().await.expect("reached");
        let again = Watched::on(&moved.home.disk, &moved.seen);
        moved.rig.vm.register("home", again as Arc<dyn Volume>);
        gate.add_permits(1);
    };
    let (report, ()) = tokio::join!(moved.rig.rollback("op"), connects_again);
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 3)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(3), name(4), name(5)]));
}

/// ❗ The home drive is pulled while the moved copies go one by one: each needs its own look.
#[tokio::test(start_paused = true)]
async fn a_home_drive_that_leaves_between_two_removals_keeps_the_rest() {
    let moved = Moved::files_and_a_link(5).await;
    let disk = Arc::clone(&moved.home.disk);
    moved.there.hook("delete", move |_, nth| {
        if nth == 2 {
            for name in names_under(&disk, "/home") {
                remove_from(&disk, &format!("/home/{name}"));
            }
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(moved.there.count("delete"), 2, "{report:?}");
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 4)], "{report:?}");
}

/// ❗ Someone saved over a moved copy, or put another file or link there, after it came home and
/// before its flush: that one stays. The others go.
#[tokio::test(start_paused = true)]
async fn a_moved_copy_saved_over_while_it_waits_stays() {
    let moved = Moved::files_and_a_link(5).await;
    let disk = Arc::clone(&moved.there.disk);
    moved.home.hook("flush", move |_, _| {
        disk.replace_file_from_outside(&at("/moved/f0002.jpg"), b"mine!".to_vec(), MT + 60);
        remove_from(&disk, "/moved/link");
        disk.plant_symlink(Path::new("/moved/link"), Path::new("/mine"));
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 2)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(2), LINK.to_owned()]));
    assert_eq!(read(&moved.there.disk, "/moved/f0002.jpg").await, b"mine!");
    assert_eq!(moved.at_home(), moved.names);
}

/// The app stops at `call`, the `nth` one, and starts again.
async fn cut_off(moved: Moved, end: impl Fn(&Moved) -> &Watched, call: &'static str, nth: usize) -> Moved {
    let reached = Arc::new(Semaphore::new(0));
    let there = Arc::clone(&reached);
    end(&moved).hook(call, move |_, now| {
        if now < nth {
            return Then::Runs;
        }
        there.add_permits(1);
        Then::Hangs
    });
    tokio::select! {
        report = moved.rig.rollback("op") => panic!("it dies before its end: {report:?}"),
        _ = reached.acquire() => {}
    }
    moved.relaunched()
}

/// ❗ Cmdr stops between the flush and the removals, or halfway through them. Every row knows its
/// file at home, so the next undo removes the rest of the moved copies, a link's included.
#[tokio::test(start_paused = true)]
async fn an_app_that_stops_after_the_flush_leaves_the_rest_to_the_next_undo() {
    for removed in [0, 1, 4] {
        let moved = Moved::files_and_a_link(6).await;
        let moved = cut_off(moved, |moved| &moved.there, "delete", removed + 1).await;
        assert_eq!(moved.at_home(), moved.names);
        assert_eq!(moved.moved().len(), 7 - removed);

        let report = moved.rig.rollback_as("op", "inv-2").await;
        assert_eq!(report.final_state, RollbackState::RolledBack, "{removed}: {report:?}");
        moved.assert_all_home().await;
    }
}

/// ❗ Cmdr stops before the flush said anything: nothing proves that what's at home is on its
/// drive, so the next undo removes nothing.
#[tokio::test(start_paused = true)]
async fn an_app_that_stops_before_the_flush_removes_nothing_later() {
    let moved = Moved::files_and_a_link(6).await;
    let moved = cut_off(moved, |moved| &moved.home, "flush", 1).await;
    moved.assert_all_at_both().await;

    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(reasons(&report), [(SkipReason::RestoreTargetOccupied, 7)], "{report:?}");
    moved.assert_all_at_both().await;
}

/// ❗ After such a stop the record speaks for exactly those two files: one that changed since stays.
#[tokio::test(start_paused = true)]
async fn after_a_stop_a_file_or_link_that_changed_since_keeps_both() {
    let moved = Moved::files_and_a_link(6).await;
    let moved = cut_off(moved, |moved| &moved.there, "delete", 1).await;
    let home = &moved.home.disk;
    home.replace_file_from_outside(&at("/home/f0001.jpg"), b"mine!".to_vec(), MT + 60);
    remove_from(home, "/home/link");
    home.plant_symlink(Path::new("/home/link"), Path::new("/mine"));
    let there = &moved.there.disk;
    there.replace_file_from_outside(&at("/moved/f0003.jpg"), b"mine!".to_vec(), MT + 60);

    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(report.skipped, 3, "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(1), name(3), LINK.to_owned()]));
}

/// A server's write is kept once it's answered, so its files gain nothing by waiting: at most one
/// is ever at both places.
#[tokio::test(start_paused = true)]
async fn files_that_go_home_to_a_server_are_finished_one_by_one() {
    let moved = Moved::files(5).await;
    let server = InMemoryVolume::new("Server").with_backend_kind(BackendKind::Sftp);
    let server = Watched::on(&Arc::new(server.with_space_info(1_000_000, 1_000_000)), &moved.seen);
    mkdir(&server.disk, "/home").await;
    moved.rig.vm.register("home", Arc::clone(&server) as Arc<dyn Volume>);
    let (at_home, there) = (Arc::clone(&server.disk), Arc::clone(&moved.there.disk));
    moved.there.hook("read", move |_, _| {
        assert!(names_under(&at_home, "/home").is_disjoint(&names_under(&there, "/moved")));
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert_eq!(names_under(&server.disk, "/home"), moved.names);
}

/// An item's old name leads to a moved copy that still waits, under a spelling or through a link
/// nobody can see from the two paths: the name is free once that copy went.
#[tokio::test(start_paused = true)]
async fn a_name_only_a_waiting_copy_holds_is_free_after_its_flush() {
    let moved = Moved::files(3).await;
    let leads_to = (
        at("/home/f0001.jpg"),
        Arc::clone(&moved.there.disk),
        at("/moved/f0002.jpg"),
    );
    *moved.home.leads_to.lock_ignore_poison() = Some(leads_to);
    let report = moved.rig.rollback("op").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_all_home().await;
    assert_eq!(moved.home.count("flush"), 2);
}

/// Cancel ends the undo between two groups, and what came home already is finished: no file is
/// at both places, and none is at neither.
#[tokio::test(start_paused = true)]
async fn a_cancel_finishes_what_came_home_and_starts_no_more() {
    // While the fourth file is read, and while a full group is flushed.
    for (end, call, nth, most) in [("there", "read", 4, 4), ("home", "flush", 1, MOST_FILES)] {
        let moved = Moved::files(MOST_FILES + 50).await;
        let reversal = Arc::new(moved.rig.reversal("cancelled"));
        let stopper = Arc::clone(&reversal);
        let watched = if end == "home" { &moved.home } else { &moved.there };
        watched.hook(call, move |_, now| {
            if now == nth {
                stopper.stop();
            }
            Then::Runs
        });
        let report = moved.rig.rollback_driven_by("op", "inv-1", &reversal).await;
        assert!(report.canceled, "{call}: {report:?}");
        assert!(
            report.reversed > 0 && report.reversed as usize <= most,
            "{call}: {report:?}"
        );
        assert_eq!(report.skipped, 0, "{call}: {report:?}");
        assert!(moved.at_home().is_disjoint(&moved.moved()), "{call}: none at both");
        let everywhere: BTreeSet<_> = moved.at_home().union(&moved.moved()).cloned().collect();
        assert_eq!(everywhere, moved.names, "{call}");
        moved.assert_none_went_early();

        let moved = moved.relaunched();
        let report = moved.rig.rollback_as("op", "inv-2").await;
        assert_eq!(report.final_state, RollbackState::RolledBack, "{call}: {report:?}");
        moved.assert_all_home().await;
    }
}

/// A pause can last for days, so what came home is finished before it.
#[tokio::test(start_paused = true)]
async fn a_pause_finishes_what_came_home_first() {
    let moved = Moved::files(10).await;
    let reversal = Arc::new(moved.rig.reversal("paused"));
    let pauser = Arc::clone(&reversal);
    // While the third file gets its name: it's home whole, and the next one has to wait.
    moved.home.hook("rename", move |_, nth| {
        if nth == 3 {
            pauser.pause();
        }
        Then::Runs
    });
    let last_removed = Arc::new(Semaphore::new(0));
    let third = Arc::clone(&last_removed);
    moved.there.hook("delete", move |_, nth| {
        if nth == 3 {
            third.add_permits(1);
        }
        Then::Runs
    });
    let watching = async {
        let removed = tokio::time::timeout(Duration::from_secs(60), last_removed.acquire()).await;
        let read = moved.there.count("read");
        reversal.resume();
        (removed.is_ok(), read)
    };
    let (report, (removed, read)) = tokio::join!(moved.rig.rollback_driven_by("op", "inv-1", &reversal), watching);
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    assert!(removed, "nothing waits through a pause");
    assert_eq!(read, 3, "it was paused");
    moved.assert_all_home().await;
}

/// A big file can take minutes, so the ones before it are finished first.
#[tokio::test(start_paused = true)]
async fn a_big_file_makes_nobody_wait() {
    let big = 33 * 1024 * 1024;
    let moved = Moved::files(4).await;
    // The undo takes the last row first.
    put(&moved.there.disk, "/moved/big.mov", &vec![b'x'; big]).await;
    let file = |seq, file: &str, size| {
        file_unit(
            seq,
            "home",
            &format!("/home/{file}"),
            "there",
            &format!("/moved/{file}"),
            size,
        )
    };
    let size = text_of(&name(0)).len() as i64;
    moved.rig.seed(
        "with-a-big-one",
        OpKind::Move,
        "home",
        Some("there"),
        RollbackState::Rollbackable,
        vec![
            file(0, &name(0), size),
            file(1, "big.mov", big as i64),
            file(2, &name(1), size),
            file(3, &name(2), size),
        ],
    );
    let left = Arc::new(Mutex::new(None));
    let (disk, noted) = (Arc::clone(&moved.there.disk), Arc::clone(&left));
    moved.there.hook("read", move |path, _| {
        if path == "/moved/big.mov" {
            *noted.lock_ignore_poison() = Some(names_under(&disk, "/moved"));
        }
        Then::Runs
    });
    let report = moved.rig.rollback("with-a-big-one").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    let expected = BTreeSet::from([name(0), name(3), "big.mov".to_owned()]);
    assert_eq!(left.lock_ignore_poison().take(), Some(expected));
}

/// One moved copy that another app holds waits for its own tries. The others go.
#[tokio::test(start_paused = true)]
async fn a_held_moved_copy_keeps_only_itself() {
    let moved = Moved::files(5).await;
    moved.there.hook("delete", |path, _| match path {
        "/moved/f0002.jpg" => Then::Refuses(busy_error()),
        _ => Then::Runs,
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [(SkipReason::MovedCopyInUse, 1)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(2)]));
    assert_eq!(moved.home.count("flush"), 1);

    let moved = moved.relaunched();
    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(report.final_state, RollbackState::RolledBack, "{report:?}");
    moved.assert_all_home().await;
}
