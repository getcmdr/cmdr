//! ❗ Random small batches on every route, held to a plain model: rows that share a new name,
//! chains, swaps, names that stay, folders, and items saved over since the review. Whatever the
//! rows, the batch ends, every item is there once with what it held, the count says how many
//! stayed, and undo puts every name back. The plan by itself, over EVERY small batch:
//! `bulk/tests.rs`.

use std::collections::BTreeMap;
use std::future::Future;

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use super::*;
use crate::types::SourceItemOutcome;

/// One item the folder starts with, and what its row asks for.
#[derive(Debug, Clone)]
struct Item {
    name: &'static str,
    folder: bool,
    /// Saved over since the review, so its row mustn't run. Files only: a folder has nothing to tell.
    edited: bool,
    /// `None` for an item no row names.
    new_name: Option<&'static str>,
}

/// A folder's items, in the order their rows come.
#[derive(Debug, Clone)]
struct RandomBatch {
    items: Vec<Item>,
}

/// Up to `sources.len()` items, each wanting one of `targets`, few enough that they collide often.
fn batches(sources: &'static [&'static str], targets: &'static [&'static str]) -> impl Strategy<Value = RandomBatch> {
    let item = move |name: &'static str| {
        (
            any::<bool>(),
            prop::bool::weighted(0.15),
            prop::option::weighted(0.9, prop::sample::select(targets)),
        )
            .prop_map(move |(folder, edited, new_name)| Item {
                name,
                folder,
                edited: edited && !folder,
                new_name,
            })
    };
    prop::sample::subsequence(sources, 2..=sources.len())
        .prop_flat_map(move |names| names.into_iter().map(item).collect::<Vec<_>>())
        .prop_shuffle()
        .prop_filter("a batch has a row", |items| {
            items.iter().any(|item| item.new_name.is_some())
        })
        .prop_map(|items| RandomBatch { items })
}

impl RandomBatch {
    /// The names to seed, as [`seeded`] takes them.
    fn before(&self) -> Vec<String> {
        let ending = |item: &Item| if item.folder { "/" } else { "" };
        self.items
            .iter()
            .map(|item| format!("{}{}", item.name, ending(item)))
            .collect()
    }

    fn renames(&self) -> Vec<(&'static str, &'static str)> {
        self.items
            .iter()
            .filter_map(|item| Some((item.name, item.new_name?)))
            .collect()
    }

    fn edited(&self) -> impl Iterator<Item = &'static str> {
        self.items.iter().filter(|item| item.edited).map(|item| item.name)
    }

    /// What the folder holds before the batch, as [`holds`] says it.
    fn untouched(&self) -> Vec<String> {
        let mut held: Vec<String> = self.items.iter().map(|item| format!("{0}={0}", item.name)).collect();
        held.sort_unstable();
        held
    }

    /// The rows that can run and change a name, in row order.
    fn live(&self) -> Vec<(&'static str, &'static str)> {
        let mut rows = self.renames();
        rows.retain(|(from, to)| from != to && !self.edited().any(|name| name == *from));
        rows
    }
}

/// The rows of `rows` that hand each other their names: following the names from one leads back.
fn in_a_swap<'a>(rows: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let next = |name: &str| rows.iter().find(|(from, _)| *from == name).map(|(_, to)| *to);
    rows.iter()
        .copied()
        .filter(|(from, to)| {
            let mut at = Some(*to);
            for _ in rows {
                if at == Some(*from) {
                    return true;
                }
                at = at.and_then(next);
            }
            false
        })
        .collect()
}

/// What the folder holds after `batch`, by a rule a person can check: again and again, the first
/// row whose new name nothing holds gets it; then, where names can swap, the swaps swap. The rest
/// keep their names.
fn expected(batch: &RandomBatch, names_swap: bool) -> Vec<String> {
    let mut held: BTreeMap<&str, &str> = batch.items.iter().map(|item| (item.name, item.name)).collect();
    let mut waiting = batch.live();
    while let Some(at) = waiting.iter().position(|(_, to)| !held.contains_key(to)) {
        let (from, to) = waiting.remove(at);
        held.remove(from);
        held.insert(to, from);
    }
    if names_swap {
        for (from, to) in in_a_swap(&waiting) {
            held.insert(to, from);
        }
    }
    held.iter().map(|(name, was)| format!("{name}={was}")).collect()
}

/// The items under their old name though their row changes it, sorted.
fn stayed(batch: &RandomBatch, held: &[String]) -> Vec<String> {
    let mut names: Vec<String> = batch
        .renames()
        .iter()
        .filter(|(from, to)| from != to && held.contains(&format!("{from}={from}")))
        .map(|(from, _)| from.to_string())
        .collect();
    names.sort_unstable();
    names
}

/// Runs `check` over `cases` random batches, on a runtime and a journal they share.
fn over_random_batches<F: Future<Output = ()>>(
    cases: u32,
    batches: impl Strategy<Value = RandomBatch>,
    check: impl Fn(Desk, RandomBatch) -> F,
) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("a runtime");
    let desk = runtime.block_on(async { Desk::new() });
    let config = Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    };
    TestRunner::new(config)
        .run(&batches, |batch| {
            runtime.block_on(check(desk.clone(), batch));
            Ok(())
        })
        .unwrap_or_else(|failure| panic!("{failure}"));
}

const PLAIN: &[&str] = &["a", "b", "c", "d", "e"];
const PLAIN_TARGETS: &[&str] = &["a", "b", "c", "d", "e", "x", "y"];

/// Runs `batch` over a fresh volume of the kind, its edited items saved over after their rows
/// were read. Answers what the volume holds then, and the volume and the run.
async fn run_on_volume(desk: &Desk, how: Renames, batch: &RandomBatch) -> (Arc<InMemoryVolume>, Ran) {
    let before = batch.before();
    let volume = seeded(how, &before.iter().map(String::as_str).collect::<Vec<_>>()).await;
    let save = async |name: &str, bytes: &[u8]| {
        let path = at(&format!("/d/{name}"));
        volume.delete(&path).await.expect("the old one goes");
        volume.create_file(&path, bytes).await.expect("the new one lands");
    };
    for name in batch.edited() {
        save(name, b"as the review saw it").await;
    }
    let rows = rows(volume.as_ref(), &batch.renames()).await;
    for name in batch.edited() {
        save(name, name.as_bytes()).await;
    }
    desk.engine
        .volumes()
        .register(DRIVE, Arc::clone(&volume) as Arc<dyn Volume>);
    let ran = desk.run_rows(DRIVE, rows).await;
    (volume, ran)
}

/// The same on the disk, as the volume `volume_id`.
async fn run_on_the_disk(desk: &Desk, volume_id: &str, batch: &RandomBatch) -> (TestDir, Ran) {
    let before = batch.before();
    let dir = seeded_on_disk(&before.iter().map(String::as_str).collect::<Vec<_>>());
    for name in batch.edited() {
        std::fs::write(dir.join(name), "as the review saw it").expect("an earlier version");
    }
    let rows = rows_on_disk(&dir, &batch.renames());
    for name in batch.edited() {
        std::fs::write(dir.join(name), name).expect("an edit");
    }
    (dir, desk.run_rows_on_disk(volume_id, rows).await)
}

/// The items the batch said it left where they were, by the last word it gave on each.
fn said_skipped(ran: &Ran) -> Vec<String> {
    let mut last: BTreeMap<String, SourceItemOutcome> = BTreeMap::new();
    for event in ran.events.source_items_done.lock_ignore_poison().iter() {
        let name = event.source_path.rsplit(['/', '\\']).next().expect("a name");
        last.insert(name.to_string(), event.outcome);
    }
    last.retain(|_, outcome| *outcome == SourceItemOutcome::Skipped);
    last.into_keys().collect()
}

/// The items a batch that runs name by name leaves alone: each that stayed though its row
/// changes its name, and each edited one, even where the row keeps the name.
fn left_alone(batch: &RandomBatch, held: &[String]) -> Vec<String> {
    let kept_and_edited = |item: &&Item| item.edited && item.new_name == Some(item.name);
    let mut names = stayed(batch, held);
    names.extend(
        batch
            .items
            .iter()
            .filter(kept_and_edited)
            .map(|item| item.name.to_string()),
    );
    names.sort_unstable();
    names
}

/// Undoes `ran`, unless it left everything as it was: then there's nothing to undo. A folder
/// whose row kept its name may count as left: it's home already.
async fn undo_if_moved(ran: &Ran, batch: &RandomBatch, held: &[String]) {
    if held != batch.untouched() {
        let kept_its_name = |item: &&Item| item.folder && item.new_name == Some(item.name);
        let home_already = batch.items.iter().filter(kept_its_name).count();
        assert!(ran.undo().await <= home_already, "undo left something");
    }
}

#[test]
fn any_batch_keeps_every_item_and_undoes() {
    over_random_batches(96, batches(PLAIN, PLAIN_TARGETS), async |desk, batch| {
        let (volume, ran) = run_on_volume(&desk, Renames::InOneCall, &batch).await;
        let after = holds(&volume).await;

        assert_eq!(after, expected(&batch, true));
        assert_eq!(said_skipped(&ran), left_alone(&batch, &after));
        assert_eq!(
            (skipped(&ran), ran.swaps_left_out),
            (left_alone(&batch, &after).len(), 0)
        );

        undo_if_moved(&ran, &batch, &after).await;
        assert_eq!(holds(&volume).await, batch.untouched());
    });
}

#[test]
fn any_batch_as_a_move_keeps_every_item_and_undoes() {
    over_random_batches(96, batches(PLAIN, PLAIN_TARGETS), async |desk, batch| {
        let (volume, ran) = run_on_volume(&desk, Renames::ByCopying, &batch).await;
        let after = holds(&volume).await;

        assert_eq!(after, expected(&batch, false));
        // An edited item is still part of the swap its row asks for.
        let mut changing = batch.renames();
        changing.retain(|(from, to)| from != to);
        let swapping = in_a_swap(&changing);
        assert_eq!(ran.swaps_left_out, swapping.len());
        let mut left = stayed(&batch, &after);
        left.retain(|name| !swapping.iter().any(|(from, _)| from == name));
        assert_eq!(said_skipped(&ran), left);

        undo_if_moved(&ran, &batch, &after).await;
        assert_eq!(holds(&volume).await, batch.untouched());
    });
}

#[test]
fn any_batch_on_the_disk_keeps_every_item_and_undoes() {
    for volume_id in ["root", "mounted-drive"] {
        over_random_batches(24, batches(PLAIN, PLAIN_TARGETS), async |desk, batch| {
            let (dir, ran) = run_on_the_disk(&desk, volume_id, &batch).await;
            let after = held_on_disk(&dir);

            assert_eq!(after, expected(&batch, true), "{volume_id}");
            assert_eq!(said_skipped(&ran), left_alone(&batch, &after), "{volume_id}");
            assert_eq!(skipped(&ran), left_alone(&batch, &after).len(), "{volume_id}");

            undo_if_moved(&ran, &batch, &after).await;
            assert_eq!(held_on_disk(&dir), batch.untouched(), "{volume_id}");
        });
    }
}

/// Names that every folder holds side by side, and new names that differ from them, or from each
/// other, only in case or Unicode form. Whether two of those are one name is the volume's to say.
const ALIKE: &[&str] = &["a", "B", "cafe\u{301}", "x"];
const ALIKE_COMPOSED: &[&str] = &["a", "B", "caf\u{e9}", "x"];
const ALIKE_TARGETS: &[&str] = &[
    "a",
    "A",
    "b",
    "B",
    "caf\u{e9}",
    "cafe\u{301}",
    "Caf\u{e9}",
    "x",
    "y",
    "Y",
];

/// Every item is there once, whole, under its old name or the one its row asked for, in the
/// Unicode form its volume gives a new name.
fn assert_none_is_lost(batch: &RandomBatch, held: &[String]) {
    assert_eq!(held.len(), batch.items.len(), "{held:?}");
    for item in &batch.items {
        let under = |name: &str| {
            let (composed, was) = (cmdr_fs::name_fold::composed(name), item.name);
            held.contains(&format!("{name}={was}")) || held.contains(&format!("{composed}={was}"))
        };
        assert!(under(item.name) || item.new_name.is_some_and(under), "{held:?}");
    }
}

#[test]
fn any_batch_of_names_that_look_alike_keeps_every_item_and_undoes() {
    // A volume that copies takes new names composed, as S3 does, and its own name comes composed here.
    for (how, sources) in [(Renames::InOneCall, ALIKE), (Renames::ByCopying, ALIKE_COMPOSED)] {
        over_random_batches(48, batches(sources, ALIKE_TARGETS), async |desk, batch| {
            let (volume, ran) = run_on_volume(&desk, how, &batch).await;
            let after = holds(&volume).await;
            assert_none_is_lost(&batch, &after);

            undo_if_moved(&ran, &batch, &after).await;
            assert_eq!(holds(&volume).await, batch.untouched());
        });
    }
}

#[test]
fn any_batch_of_names_that_look_alike_keeps_every_item_on_the_disk_and_undoes() {
    over_random_batches(24, batches(ALIKE, ALIKE_TARGETS), async |desk, batch| {
        let (dir, ran) = run_on_the_disk(&desk, "root", &batch).await;
        let after = held_on_disk(&dir);
        assert_none_is_lost(&batch, &after);

        undo_if_moved(&ran, &batch, &after).await;
        assert_eq!(held_on_disk(&dir), batch.untouched());
    });
}
