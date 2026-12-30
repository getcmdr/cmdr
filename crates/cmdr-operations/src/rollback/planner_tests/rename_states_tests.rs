//! ❗ Every state a batch rename's undo can meet, for the batches whose names depend on each
//! other: each item still there, gone, edited, replaced, or refusing to move; the undo cut off
//! by a quit or a stop at each of its renames; an item deleted before the next one; then "Roll
//! back the rest" once nothing is in the way. After every run no item is lost, mixed into
//! another, hidden, or reported where it isn't.
//!
//! `rename/batch_order_tests/` runs a few of these through the whole engine. Here the rows are
//! seeded as the engine journals them and the acts go straight to the volume, so thousands of
//! cells take seconds.

use cmdr_fs::testing::test_volume_id;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::query::SelectionToggle;
use cmdr_operation_log::rollback::{
    ActRefusal, InverseAct, RollbackProgress, RollbackReport, RollbackRunner, execute_rollback_with_selection,
    reconcile_rolling_back_on_open,
};
use cmdr_operation_log::store::{OperationRow, open_read_connection, read_operation, read_operation_items};
use cmdr_operation_log::types::{Initiator, ItemOutcome, OpKind, OperationId, RollbackState, SkipReason};
use cmdr_operation_log::writer::JournalItem;
use rusqlite::Connection;

use super::test_support::*;

/// How many threads share a shape's cells. More only wait for each other (SQLite's own locks).
const PLAYERS: usize = 2;
/// Adds a deleted item to every state, not only to the simple ones, for a change to the undo
/// itself. That's about 8,000 cells and half a minute, with `cargo test` (nextest's 8 s limit
/// would cut the longest off).
const THOROUGH: bool = false;

/// A rotation's private name.
const AWAY: &str = ".cmdr-bulk-rename-0-x";

/// A batch: its items, each named by its old name, and the hops it journaled, in order, as
/// `(item, from, to)`.
struct Shape {
    label: &'static str,
    folders: bool,
    items: &'static [&'static str],
    hops: &'static [(&'static str, &'static str, &'static str)],
}

const SWAP: &[(&str, &str, &str)] = &[("a", "a", AWAY), ("b", "b", "a"), ("a", AWAY, "b")];
const CYCLE: &[(&str, &str, &str)] = &[("a", "a", AWAY), ("c", "c", "a"), ("b", "b", "c"), ("a", AWAY, "b")];
const CHAIN: &[(&str, &str, &str)] = &[("c", "c", "d"), ("b", "b", "c"), ("a", "a", "b")];
const CASE: &[(&str, &str, &str)] = &[("a", "a", AWAY), ("a", AWAY, "A")];

impl Shape {
    const fn new(
        label: &'static str,
        folders: bool,
        items: &'static [&'static str],
        hops: &'static [(&'static str, &'static str, &'static str)],
    ) -> Self {
        Self {
            label,
            folders,
            items,
            hops,
        }
    }

    /// The name the batch gave `item`.
    fn new_name(&self, item: &str) -> &'static str {
        let last = self.hops.iter().rfind(|(of, _, _)| *of == item);
        last.expect("every item moved").2
    }

    fn rows(&self) -> Vec<JournalItem> {
        self.hops
            .iter()
            .enumerate()
            .map(|(seq, (item, from, to))| {
                let (from, to) = (format!("/d/{from}"), format!("/d/{to}"));
                match self.folders {
                    true => folder_unit(seq as i64, "v", &from, &to),
                    false => file_unit(seq as i64, "v", &from, "v", &to, bytes_of(item).len() as i64),
                }
            })
            .collect()
    }
}

/// A file's bytes, of its own size, starting with the item's name.
fn bytes_of(item: &str) -> Vec<u8> {
    item.repeat(1 + usize::from(item.as_bytes()[0] % 8)).into_bytes()
}

/// What happened to an item since the batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Since {
    Nothing,
    Deleted,
    /// It can't be moved off its new name.
    Stuck,
    /// It can't be moved off the private name.
    StuckAway,
    /// Saved over. Files only: a folder's row holds nothing to tell by.
    Edited,
    /// Deleted, and another file is at its new name.
    Replaced,
}

/// What cuts an undo short, and at which of its renames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    Never,
    QuitBefore(usize),
    QuitAfter(usize),
    StopAfter(usize),
}

#[derive(Debug, Clone)]
struct Cell {
    since: Vec<Since>,
    /// A stranger sits at the first item's old name, where the batch left that free.
    old_name_taken: bool,
    cuts: [Cut; 2],
    /// The item someone deletes between the first undo and the second.
    deleted_later: Option<usize>,
    /// The rows the second undo is asked for, a bit each. `None`: all of them.
    second_takes: Option<u32>,
    /// An undo of version 0.65 went over it first ([`Play::undo_like_0_65`]).
    after_0_65: bool,
}

/// The executor: renames on the volume, refuses what's stuck, and cuts the run short.
struct Hands<'a> {
    volume: &'a InMemoryVolume,
    stuck: &'a [String],
    cut: Cut,
    renames: AtomicUsize,
    quit: tokio::sync::Notify,
}

impl RollbackRunner for Hands<'_> {
    fn perform<'a>(&'a self, act: InverseAct<'a>) -> Pin<Box<dyn Future<Output = Result<(), ActRefusal>> + Send + 'a>> {
        Box::pin(async move {
            let InverseAct::Restore {
                from_path,
                to_path,
                force,
                ..
            } = act
            else {
                panic!("a rename's undo only renames");
            };
            if self.stuck.iter().any(|path| *path == from_path.wire()) {
                return Err(ActRefusal::Volume(VolumeError::PermissionDenied {
                    path: from_path.wire().into_owned(),
                    raw_os_error: None,
                }));
            }
            let nth = self.renames.fetch_add(1, Ordering::SeqCst) + 1;
            if self.cut != Cut::QuitBefore(nth) {
                self.volume.rename(from_path, to_path, force).await?;
            }
            if matches!(self.cut, Cut::QuitBefore(at) | Cut::QuitAfter(at) if at == nth) {
                self.quit.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    }

    fn should_stop(&self) -> bool {
        matches!(self.cut, Cut::StopAfter(at) if self.renames.load(Ordering::SeqCst) >= at)
    }

    fn wait_while_paused(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(std::future::ready(()))
    }

    fn report_progress(&self, _: RollbackProgress<'_>) {}
}

fn at(name: &str) -> AppPathBuf {
    AppPath::from_normalized(&format!("/d/{name}"))
        .expect("canonical")
        .to_owned()
}

/// One cell being played.
struct Play<'a> {
    rig: &'a Rig,
    /// One read connection for every cell: opening one costs more than playing a cell.
    journal: &'a Connection,
    shape: &'static Shape,
    cell: &'a Cell,
    op: String,
    volume: Arc<InMemoryVolume>,
    strangers: Vec<String>,
    stuck: Vec<String>,
    gone: Vec<&'static str>,
    /// Deleted once they were home, so an undo had nothing more to say of them.
    done_with: Vec<&'static str>,
    undos: usize,
    wrong: Vec<String>,
}

impl Play<'_> {
    async fn put(&self, name: &str, item: &str) {
        if self.shape.folders {
            self.volume.create_directory(&at(name)).await.expect("seed");
            let inner = at(&format!("{name}/{item}"));
            self.volume.create_file(&inner, b"x").await.expect("seed");
        } else {
            self.volume.create_file(&at(name), &bytes_of(item)).await.expect("seed");
            self.volume.set_modified_at(&at(name), Some(MT));
        }
    }

    async fn remove(&self, name: &str) {
        for inner in self.volume.list_directory(&at(name), None).await.unwrap_or_default() {
            let inner = at(&format!("{name}/{}", inner.name.wire()));
            self.volume.delete(&inner).await.expect("delete");
        }
        self.volume.delete(&at(name)).await.expect("delete");
    }

    /// Who sits at each name in `/d`. Panics on an item that's there twice or mixed.
    async fn seats(&self) -> BTreeMap<String, String> {
        let dir = AppPath::from_normalized("/d").expect("canonical");
        let mut seats = BTreeMap::new();
        for entry in self.volume.list_directory(dir, None).await.expect("a listing") {
            let name = entry.name.wire().into_owned();
            let who = if entry.is_directory {
                let inner = self.volume.list_directory(&at(&name), None).await.expect("inner");
                inner
                    .iter()
                    .map(|entry| entry.name.wire())
                    .collect::<Vec<_>>()
                    .join("+")
            } else {
                let bytes = read(&self.volume, &format!("/d/{name}")).await;
                String::from_utf8_lossy(&bytes[..1]).into_owned()
            };
            seats.insert(name, who);
        }
        seats
    }

    async fn seat_of(&self, item: &str) -> Option<String> {
        let seats = self.seats().await;
        seats.into_iter().find(|(_, who)| who == item).map(|(name, _)| name)
    }

    fn operation(&self) -> OperationRow {
        read_operation(self.journal, &OperationId::from_wire(&self.op))
            .expect("read")
            .expect("a row")
    }

    /// Undoes what's left, up to `cut`, and checks what that left. `false` when `cut` never came.
    async fn undo(&mut self, cut: Cut) -> bool {
        self.undo_rows(cut, None).await
    }

    /// [`Self::undo`] of only the rows `taken` has a bit for.
    async fn undo_rows(&mut self, cut: Cut, taken: Option<u32>) -> bool {
        let original = self.operation();
        if original.rollback_state == RollbackState::RolledBack {
            return cut == Cut::Never;
        }
        self.undos += 1;
        let when = format!("undo {} ({cut:?})", self.undos);
        let id = OperationId::from_wire(&self.op);
        let writer = &self.rig.writer;
        writer
            .set_rollback_state(&id, RollbackState::RollingBack)
            .expect("rolling back");
        let hands = Hands {
            volume: &self.volume,
            stuck: &self.stuck,
            cut,
            renames: AtomicUsize::new(0),
            quit: tokio::sync::Notify::new(),
        };
        let inverse = OperationId::from_wire(format!("{}-inverse-{}", self.op, self.undos));
        let selection = taken.map(|taken| {
            let rows = (0..self.shape.hops.len()).filter(|seq| taken & (1 << seq) != 0);
            only(
                rows.map(|seq| SelectionToggle::Item {
                    seq: seq as i64,
                    on: true,
                })
                .collect(),
            )
        });
        let report = tokio::select! {
            report = execute_rollback_with_selection(
                &self.rig.vm, writer, &original, &inverse, Initiator::User, selection.as_ref(), &hands,
            ) => Some(report),
            () = hands.quit.notified() => None,
        };
        let came = match cut {
            Cut::Never => true,
            Cut::QuitBefore(_) | Cut::QuitAfter(_) => report.is_none(),
            Cut::StopAfter(at) => hands.renames.load(Ordering::SeqCst) >= at,
        };
        if report.is_none() {
            // The next launch.
            writer.flush_blocking().expect("flush");
            reconcile_rolling_back_on_open(writer);
        }
        self.check(&when, report, taken.is_some()).await;
        came
    }

    /// What version 0.65 did, which undid a rotation hop by hop and booked each on its own. It
    /// left an item on the private name, or called a last hop done that found another item at
    /// its old name. Files only: it never moved a folder back.
    async fn undo_like_0_65(&mut self) {
        let writes = cmdr_fs::sqlite_util::open(self.rig.writer.db_path()).expect("the journal");
        for (seq, (item, from, to)) in self.shape.hops.iter().enumerate().rev() {
            let seats = self.seats().await;
            let edited = self
                .shape
                .items
                .iter()
                .zip(&self.cell.since)
                .any(|(of, since)| of == item && *since == Since::Edited);
            let left = match seats.get(*to) {
                None if seats.contains_key(*from) => None,
                None => Some(SkipReason::Vanished),
                Some(who) if who != item || edited => Some(SkipReason::Drift),
                Some(_) if seats.contains_key(*from) => Some(SkipReason::RestoreTargetOccupied),
                Some(_) if self.stuck.contains(&format!("/d/{to}")) => Some(SkipReason::Failed),
                Some(_) => {
                    self.volume
                        .rename(&at(to), &at(from), false)
                        .await
                        .expect("it goes back");
                    None
                }
            };
            let outcome = left.map_or(ItemOutcome::RolledBack, |_| ItemOutcome::Skipped);
            writes
                .execute(
                    "UPDATE operation_items SET outcome = ?3, rollback_skip_reason = ?4 WHERE op_id = ?1 AND seq = ?2",
                    rusqlite::params![
                        self.op,
                        seq as i64,
                        outcome.as_token(),
                        left.map(|left| left.as_token())
                    ],
                )
                .expect("booked");
        }
        let rows = read_operation_items(self.journal, &OperationId::from_wire(&self.op), 10).expect("the rows");
        let state = match rows.iter().all(|row| row.outcome == ItemOutcome::RolledBack) {
            true => RollbackState::RolledBack,
            false => RollbackState::PartiallyRolledBack,
        };
        let id = OperationId::from_wire(&self.op);
        self.rig.writer.set_rollback_state(&id, state).expect("a state");
    }

    async fn check(&mut self, when: &str, report: Option<RollbackReport>, only_some: bool) {
        let seats = self.seats().await;
        let rows = read_operation_items(self.journal, &OperationId::from_wire(&self.op), 10).expect("the rows");
        let mut wrong = Vec::new();
        for stranger in &self.strangers {
            if seats.get(stranger).map(String::as_str) != Some("?") {
                wrong.push(format!("the stranger at {stranger} moved"));
            }
        }
        let mut all_claimed = true;
        for item in self.shape.items {
            let sat: Vec<_> = seats
                .iter()
                .filter(|(_, who)| who == item)
                .map(|(name, _)| name.as_str())
                .collect();
            let own: Vec<_> = self
                .shape
                .hops
                .iter()
                .zip(&rows)
                .filter(|((of, _, _), _)| of == item)
                .map(|(_, row)| row)
                .collect();
            let claimed = own.iter().all(|row| row.outcome == ItemOutcome::RolledBack);
            let called_gone = own
                .iter()
                // Version 0.65 could say so on the row leading to the private name.
                .filter(|row| !(self.cell.after_0_65 && row.dest_name.as_deref() == Some(AWAY)))
                .any(|row| row.rollback_skip_reason == Some(SkipReason::Vanished));
            all_claimed &= claimed;
            if self.gone.contains(item) {
                if !sat.is_empty() {
                    wrong.push(format!("{item} came back from the dead"));
                }
                // A stranger at its old name passes for the item someone brought home.
                // Version 0.65 called one home if another was at its old name.
                let excused =
                    self.done_with.contains(item) || (self.cell.old_name_taken && *item == "a") || self.cell.after_0_65;
                if claimed && !excused {
                    wrong.push(format!("{item} is gone, but called home"));
                }
                continue;
            }
            let [name] = sat[..] else {
                wrong.push(format!("{item} is at {sat:?}"));
                continue;
            };
            if name == AWAY {
                // Only a run that takes the whole rotation owes it to a quit's hidden item to move it.
                let excused =
                    only_some || self.cell.after_0_65 || self.stuck.iter().any(|path| *path == format!("/d/{AWAY}"));
                if let Some(report) = &report {
                    if !excused {
                        wrong.push(format!("{item} is left hidden"));
                    }
                    if !report.canceled && !only_some && !report.skips.iter().any(|skip| skip.example_name == AWAY) {
                        wrong.push(format!("{item} is hidden, and no line names it: {:?}", report.skips));
                    }
                }
            } else if name != *item && name != self.shape.new_name(item) {
                wrong.push(format!("{item} is at {name}, another's name"));
            }
            if report.is_none() {
                continue;
            }
            if claimed && name != *item {
                wrong.push(format!("{item} is at {name}, but called home"));
            }
            if called_gone {
                wrong.push(format!("{item} is at {name}, but called gone"));
            }
            if !claimed && !only_some && name == *item && !report.as_ref().is_some_and(|report| report.canceled) {
                wrong.push(format!("{item} is home, but not called so"));
            }
        }
        if let Some(report) = &report {
            if (report.final_state == RollbackState::RolledBack) != all_claimed {
                wrong.push(format!("{:?} with all home: {all_claimed}", report.final_state));
            }
            let lines = report.reversed + report.skipped;
            if lines > self.shape.items.len() as u64 {
                wrong.push(format!("too many lines: {lines}, items: {}", self.shape.items.len()));
            }
            if report.left_out > 0 && !only_some {
                wrong.push(format!("{} left out by nobody", report.left_out));
            }
        }
        let rows: Vec<_> = rows.iter().map(|row| (row.outcome, row.rollback_skip_reason)).collect();
        self.wrong.extend(
            wrong
                .into_iter()
                .map(|what| format!("{what}. After {when}: {seats:?}, rows {rows:?}")),
        );
    }
}

/// Plays `cell`. What went wrong, and whether both its cuts came.
async fn play(
    rig: &Rig,
    journal: &Connection,
    shape: &'static Shape,
    cell: &Cell,
    number: usize,
) -> (Vec<String>, [bool; 2]) {
    let volume = Arc::new(InMemoryVolume::new("v"));
    volume
        .create_directory(AppPath::from_normalized("/d").expect("canonical"))
        .await
        .expect("seed");
    let op = format!("op-{number}");
    rig.vm
        .register(&test_volume_id("v"), Arc::clone(&volume) as Arc<dyn Volume>);
    rig.seed(
        &op,
        OpKind::Rename,
        "v",
        Some("v"),
        RollbackState::Rollbackable,
        shape.rows(),
    );
    let play = Play {
        rig,
        journal,
        shape,
        cell,
        op,
        volume,
        strangers: Vec::new(),
        stuck: Vec::new(),
        gone: Vec::new(),
        done_with: Vec::new(),
        undos: 0,
        wrong: Vec::new(),
    };
    play.run().await
}

impl Play<'_> {
    async fn run(mut self) -> (Vec<String>, [bool; 2]) {
        let shape = self.shape;
        for (item, since) in shape.items.iter().zip(&self.cell.since) {
            let name = shape.new_name(item);
            if !matches!(since, Since::Deleted | Since::Replaced) {
                self.put(name, item).await;
            }
            match since {
                Since::Nothing => {}
                Since::Deleted => self.gone.push(item),
                Since::Stuck => self.stuck.push(format!("/d/{name}")),
                Since::StuckAway => self.stuck.push(format!("/d/{AWAY}")),
                Since::Edited => self.volume.set_modified_at(&at(name), Some(MT + 9)),
                Since::Replaced => {
                    self.gone.push(item);
                    self.volume.create_file(&at(name), b"?stranger").await.expect("seed");
                    self.strangers.push(name.to_string());
                }
            }
        }
        if self.cell.old_name_taken {
            self.put("a", "?").await;
            self.strangers.push("a".to_string());
        }
        if self.cell.after_0_65 {
            self.undo_like_0_65().await;
        }
        let [first, second] = self.cell.cuts;
        let mut came = [self.undo(first).await, true];
        if let Some(index) = self.cell.deleted_later {
            let item = shape.items[index];
            if let Some(name) = self.seat_of(item).await {
                self.remove(&name).await;
                self.gone.push(item);
                if name == *item {
                    self.done_with.push(item);
                }
            }
        }
        if self.cell.second_takes.is_some() {
            self.undo_rows(Cut::Never, self.cell.second_takes).await;
        }
        if second != Cut::Never {
            came[1] = self.undo(second).await;
        }
        if came == [true, true] {
            self.undo(Cut::Never).await;
            // Nothing is in the way any more.
            self.stuck.clear();
            for stranger in std::mem::take(&mut self.strangers) {
                self.remove(&stranger).await;
            }
            for (item, since) in shape.items.iter().zip(&self.cell.since) {
                if *since == Since::Edited
                    && let Some(name) = self.seat_of(item).await
                {
                    self.volume.set_modified_at(&at(&name), Some(MT));
                }
            }
            self.undo(Cut::Never).await;
            let home: BTreeMap<_, _> = shape
                .items
                .iter()
                .filter(|item| !self.gone.contains(item))
                .map(|item| (item.to_string(), item.to_string()))
                .collect();
            let seats = self.seats().await;
            if seats != home {
                self.wrong.push(format!("not finished: {seats:?}"));
            }
            self.undo(Cut::Never).await;
        }
        (self.wrong, came)
    }
}

/// Every way of giving `count` items one of `choices`.
fn combinations(count: usize, choices: &[Since]) -> Vec<Vec<Since>> {
    (0..count).fold(vec![Vec::new()], |partial, _| {
        partial
            .iter()
            .flat_map(|before| choices.iter().map(move |since| [&before[..], &[*since]].concat()))
            .collect()
    })
}

/// Every state `shape`'s items can be in when the first undo starts.
fn worlds_of(shape: &Shape, after_0_65: bool) -> Vec<Cell> {
    use Since::*;
    let rotates = shape.hops.iter().any(|(_, _, to)| *to == AWAY);
    let choices: &[Since] = match (shape.folders, rotates) {
        (true, true) => &[Nothing, Deleted, Stuck, StuckAway],
        (true, false) => &[Nothing, Deleted, Stuck],
        // Edited stands for stuck here: either stays where it is.
        (false, true) => &[Nothing, Deleted, StuckAway, Edited, Replaced],
        (false, false) => &[Nothing, Deleted, Edited, Replaced],
    };
    let frees_a = !shape.hops.iter().any(|(_, _, to)| *to == "a");
    let mut worlds = Vec::new();
    for since in combinations(shape.items.len(), choices) {
        // Only the first item ever goes onto the private name.
        if since[1..].contains(&StuckAway) {
            continue;
        }
        for old_name_taken in [false, true] {
            if old_name_taken && !frees_a {
                continue;
            }
            let world = Cell {
                since: since.clone(),
                old_name_taken,
                cuts: [Cut::Never; 2],
                deleted_later: None,
                second_takes: None,
                after_0_65,
            };
            // One more thing going wrong only where little else did, and only to folders: a
            // file's row tells by itself that another one is there.
            let went_wrong = since.iter().filter(|since| **since != Nothing).count();
            if THOROUGH || (shape.folders && went_wrong < 2) {
                worlds.extend((0..shape.items.len()).map(|item| Cell {
                    deleted_later: Some(item),
                    ..world.clone()
                }));
            }
            worlds.push(world);
        }
    }
    worlds
}

/// One thread's share of the cells.
struct Player {
    rig: Rig,
    journal: Connection,
    shape: &'static Shape,
    played: usize,
    wrong: Vec<String>,
}

impl Player {
    async fn play(&mut self, cell: &Cell) -> [bool; 2] {
        self.played += 1;
        let (found, came) = play(&self.rig, &self.journal, self.shape, cell, self.played).await;
        let found = found.into_iter().map(|what| format!("{what}\n    in {cell:?}"));
        self.wrong.extend(found);
        came
    }

    /// Plays `world` with its first undo cut short in each of the ways in `firsts` at its every
    /// rename, and the one after it in those of `seconds`. None means nothing cuts it short.
    async fn play_every_cut(&mut self, world: &Cell, firsts: &[KindOfCut], seconds: &[KindOfCut]) {
        if firsts.is_empty() {
            self.play(world).await;
            return;
        }
        for first in firsts {
            for at_first in 1.. {
                let mut cell = Cell {
                    cuts: [first(at_first), Cut::Never],
                    ..world.clone()
                };
                if !self.play(&cell).await[0] {
                    break;
                }
                if world.deleted_later.is_some() && !THOROUGH {
                    continue;
                }
                for second in seconds {
                    for at_second in 1.. {
                        cell.cuts[1] = second(at_second);
                        if !self.play(&cell).await[1] {
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// A way to cut an undo short, at the rename of that number.
type KindOfCut = fn(usize) -> Cut;

const KINDS_OF_CUT: &[KindOfCut] = &[Cut::QuitBefore, Cut::QuitAfter, Cut::StopAfter];

/// Cuts a first undo short, then asks for each choice of `shape`'s rows, then for the rest.
fn play_every_choice(shape: &'static Shape, first: KindOfCut) {
    let worlds: Vec<Cell> = (0..1 << shape.hops.len())
        .map(|taken| Cell {
            since: vec![Since::Nothing; shape.items.len()],
            old_name_taken: false,
            cuts: [Cut::Never; 2],
            deleted_later: None,
            second_takes: Some(taken),
            after_0_65: false,
        })
        .collect();
    play_worlds(shape, &[first], &[], &worlds);
}

fn play_worlds(shape: &'static Shape, firsts: &[KindOfCut], seconds: &[KindOfCut], worlds: &[Cell]) {
    let next = AtomicUsize::new(0);
    let share = || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
        runtime.expect("a runtime").block_on(async {
            let rig = Rig::new();
            let mut player = Player {
                journal: open_read_connection(rig.writer.db_path()).expect("a read connection"),
                rig,
                shape,
                played: 0,
                wrong: Vec::new(),
            };
            while let Some(world) = worlds.get(next.fetch_add(1, Ordering::SeqCst)) {
                player.play_every_cut(world, firsts, seconds).await;
            }
            (player.played, player.wrong)
        })
    };
    let shares: Vec<(usize, Vec<String>)> = std::thread::scope(|scope| {
        let players: Vec<_> = (0..PLAYERS).map(|_| scope.spawn(share)).collect();
        players
            .into_iter()
            .map(|player| player.join().expect("a player"))
            .collect()
    });
    let played: usize = shares.iter().map(|(played, _)| played).sum();
    let mut wrong: Vec<String> = shares.into_iter().flat_map(|(_, wrong)| wrong).collect();
    wrong.sort_by_key(String::len);
    assert!(played >= worlds.len(), "too few cells: {played}");
    let shown = wrong.iter().take(12).map(String::as_str).collect::<Vec<_>>().join("\n");
    assert!(
        wrong.is_empty(),
        "{}: {} wrong (cells played: {played}), such as:\n{shown}",
        shape.label,
        wrong.len()
    );
}

/// One module per shape, with a test per way to cut its first undo short, each in halves. A cell
/// is hundreds of hand-overs to the journal's thread, which a busy machine makes slow: in one
/// test, a bigger shape would pass the time a test may take.
macro_rules! every_state_of {
    ($($name:ident: $label:literal, $folders:literal, $items:expr, $hops:expr, $seconds:expr;)*) => {$(
        mod $name {
            use super::*;

            static SHAPE: Shape = Shape::new($label, $folders, $items, $hops);

            fn play_half(half: usize, first: KindOfCut) {
                let worlds: Vec<Cell> = worlds_of(&SHAPE, false).into_iter().skip(half).step_by(2).collect();
                play_worlds(&SHAPE, &[first], $seconds, &worlds);
            }

            #[test]
            fn quit_before_a_rename() {
                play_half(0, Cut::QuitBefore);
            }

            #[test]
            fn quit_before_a_rename_other_half() {
                play_half(1, Cut::QuitBefore);
            }

            #[test]
            fn quit_after_a_rename() {
                play_half(0, Cut::QuitAfter);
            }

            #[test]
            fn quit_after_a_rename_other_half() {
                play_half(1, Cut::QuitAfter);
            }

            #[test]
            fn stopped_after_a_rename() {
                play_half(0, Cut::StopAfter);
            }

            #[test]
            fn stopped_after_a_rename_other_half() {
                play_half(1, Cut::StopAfter);
            }
        }
    )*};
}

every_state_of! {
    a_swap_of_two_folders: "two folders swapped", true, &["a", "b"], SWAP, KINDS_OF_CUT;
    a_swap_of_two_files: "two files swapped", false, &["a", "b"], SWAP, &[];
    a_cycle_of_three_folders: "three folders in a cycle", true, &["a", "b", "c"], CYCLE, &[];
    a_cycle_of_three_files: "three files in a cycle", false, &["a", "b", "c"], CYCLE, &[];
    a_chain_of_three_folders: "three folders in a chain", true, &["a", "b", "c"], CHAIN, &[];
    a_chain_of_three_files: "three files in a chain", false, &["a", "b", "c"], CHAIN, &[];
    a_change_of_case: "a change of case", true, &["a"], CASE, KINDS_OF_CUT;
}

#[test]
fn a_swap_0_65_began_to_undo() {
    static SHAPE: Shape = Shape::new("two files swapped, after 0.65", false, &["a", "b"], SWAP);
    play_worlds(&SHAPE, &[], &[], &worlds_of(&SHAPE, true));
}

#[test]
fn a_cycle_0_65_began_to_undo() {
    static SHAPE: Shape = Shape::new("three files in a cycle, after 0.65", false, &["a", "b", "c"], CYCLE);
    play_worlds(&SHAPE, &[], &[], &worlds_of(&SHAPE, true));
}

#[test]
fn a_change_of_case_0_65_began_to_undo() {
    static SHAPE: Shape = Shape::new("a change of case, after 0.65", false, &["a"], CASE);
    play_worlds(&SHAPE, &[], &[], &worlds_of(&SHAPE, true));
}

static SOME_OF_A_SWAP: Shape = Shape::new("two folders swapped, some rows", true, &["a", "b"], SWAP);
static SOME_OF_A_CYCLE: Shape = Shape::new("three folders in a cycle, some rows", true, &["a", "b", "c"], CYCLE);

#[test]
fn any_rows_after_a_quit_before_a_rename() {
    play_every_choice(&SOME_OF_A_SWAP, Cut::QuitBefore);
    play_every_choice(&SOME_OF_A_CYCLE, Cut::QuitBefore);
}

#[test]
fn any_rows_after_a_quit_after_a_rename() {
    play_every_choice(&SOME_OF_A_SWAP, Cut::QuitAfter);
    play_every_choice(&SOME_OF_A_CYCLE, Cut::QuitAfter);
}

#[test]
fn any_rows_after_a_stop() {
    play_every_choice(&SOME_OF_A_SWAP, Cut::StopAfter);
    play_every_choice(&SOME_OF_A_CYCLE, Cut::StopAfter);
}
