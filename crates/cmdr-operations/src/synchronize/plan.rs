//! A run's plan: its steps resolved under their roots, in the order the run takes them, with
//! each type replacement set apart as one step ([`Replacement`]).

use std::collections::HashSet;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;

use super::super::source_binding::SourceFingerprint;
use super::super::target_binding::TargetExpectation;
use super::SyncSide;
use super::parts::PartKind;

/// A run's steps, resolved under their roots and put in run order.
pub(super) struct Plan {
    /// Every delete outside [`Self::replacements`]: files in plan order, then folders deepest
    /// first.
    pub(super) deletes: Vec<DeleteItem>,
    /// Every copy outside [`Self::replacements`].
    pub(super) batches: Vec<CopyBatch>,
    /// The type replacements that run as one step each, after everything else.
    pub(super) replacements: Vec<Replacement>,
}

/// A type replacement (`run_replacement.rs`). Its turn comes after the plain copies, so what a link
/// it lands leads to is there by then.
pub(super) struct Replacement {
    pub(super) side: SyncSide,
    /// The removal is permanent, so the run keeps the old entry until the new one is complete. One
    /// that goes to the trash or into the dated folder goes first, since either can be undone.
    pub(super) for_good: bool,
    /// The name both entries take.
    pub(super) place: AppPathBuf,
    /// The old entry's reviewed items, files first, then folders deepest first.
    pub(super) deletes: Vec<DeleteItem>,
    /// The copies into its place, all from the other side.
    pub(super) batches: Vec<CopyBatch>,
}

/// One item a run takes away.
pub(super) struct DeleteItem {
    pub(super) side: SyncSide,
    pub(super) path: AppPathBuf,
    pub(super) via: DeleteVia,
    pub(super) target: TargetExpectation,
    pub(super) size: u64,
    /// The replaced entry this delete makes room for, if it's part of a type
    /// replacement.
    pub(super) replacement: Option<AppPathBuf>,
    /// How many names below its root: folders go deepest first.
    pub(super) depth: usize,
    /// Its folder lists two files under its name (`twin_names.rs`), so its path may open the one
    /// the comparison paired: it stays.
    pub(super) shares_its_name: bool,
}

impl DeleteItem {
    /// A folder: removed only once it's empty, never recursively.
    pub(super) fn is_folder(&self) -> bool {
        self.target == TargetExpectation::Directory
    }

    pub(super) fn part_kind(&self) -> PartKind {
        match self.via {
            DeleteVia::Trash => PartKind::Trash(self.side),
            DeleteVia::Permanent => PartKind::Delete(self.side),
            DeleteVia::Aside { .. } => PartKind::Aside(self.side),
        }
    }
}

/// How a delete takes its item away.
pub(super) enum DeleteVia {
    Trash,
    Permanent,
    /// Into this folder, on the same volume.
    Aside {
        into: AppPathBuf,
    },
}

/// Copies from one side into one destination folder, under one policy.
pub(super) struct CopyBatch {
    pub(super) from: SyncSide,
    pub(super) overwrite: bool,
    pub(super) dest_parent: AppPathBuf,
    pub(super) items: Vec<CopyItem>,
}

impl CopyBatch {
    /// Whether any of its copies lands in the place of the entry at `place` on `side`.
    fn lands_in(&self, side: SyncSide, place: &AppPathBuf) -> bool {
        self.from.other() == side && self.items.iter().any(|item| item.replacement.as_ref() == Some(place))
    }
}

/// One item a run copies.
pub(super) struct CopyItem {
    pub(super) source: AppPathBuf,
    pub(super) landing: AppPathBuf,
    pub(super) fingerprint: SourceFingerprint,
    pub(super) target: TargetExpectation,
    pub(super) size: u64,
    /// The replaced entry's place this copy lands in, if it's part of a type
    /// replacement: it runs only once that place is empty.
    pub(super) replacement: Option<AppPathBuf>,
    /// Its folder lists two files under its name (`twin_names.rs`): the one its path opens is
    /// copied, and the completion names the other.
    pub(super) shares_its_name: bool,
}

impl CopyItem {
    /// Whether its source is still what the plan saw (its fingerprint, in the
    /// namespace the fingerprint names).
    pub(super) async fn source_holds(&self, volume: &dyn Volume) -> bool {
        self.fingerprint.still_holds_on(volume, &self.source).await
    }
}

impl Plan {
    /// The plan of `deletes` and `batches`, each type replacement set apart as one step, in the
    /// plan's order. One with no removal of the entry itself, or with no copy, stays as it came:
    /// the run then finds its place taken and holds its copies back.
    pub(super) fn new(mut deletes: Vec<DeleteItem>, batches: Vec<CopyBatch>) -> Self {
        let mut replacements: Vec<Replacement> = Vec::new();
        for item in deletes.iter().filter(|d| d.replacement.as_ref() == Some(&d.path)) {
            let of_this = |d: &&DeleteItem| d.side == item.side && d.replacement.as_ref() == Some(&item.path);
            let for_good = deletes
                .iter()
                .filter(of_this)
                .all(|d| matches!(d.via, DeleteVia::Permanent));
            let lands = batches.iter().any(|b| b.lands_in(item.side, &item.path));
            if lands {
                replacements.push(Replacement {
                    side: item.side,
                    for_good,
                    place: item.path.clone(),
                    deletes: Vec::new(),
                    batches: Vec::new(),
                });
            }
        }
        // Every file first, in plan order; then the folders, deepest first, each
        // only once it's empty (`run.rs`). A stable sort keeps the plan's order within.
        deletes.sort_by_key(|d| match d.target {
            TargetExpectation::Directory => (1, std::cmp::Reverse(d.depth)),
            _ => (0, std::cmp::Reverse(0)),
        });
        let mut plain_deletes = Vec::new();
        for item in deletes {
            let unit = replacements
                .iter_mut()
                .find(|r| r.side == item.side && Some(&r.place) == item.replacement.as_ref());
            match unit {
                Some(unit) => unit.deletes.push(item),
                None => plain_deletes.push(item),
            }
        }
        let mut plain_batches = Vec::new();
        for batch in batches {
            let mut rest = Vec::new();
            for item in batch.items {
                let unit = replacements
                    .iter_mut()
                    .find(|r| r.side == batch.from.other() && Some(&r.place) == item.replacement.as_ref());
                let Some(unit) = unit else {
                    rest.push(item);
                    continue;
                };
                let same = |b: &&mut CopyBatch| b.overwrite == batch.overwrite && b.dest_parent == batch.dest_parent;
                match unit.batches.iter_mut().find(same) {
                    Some(own) => own.items.push(item),
                    None => unit.batches.push(CopyBatch {
                        from: batch.from,
                        overwrite: batch.overwrite,
                        dest_parent: batch.dest_parent.clone(),
                        items: vec![item],
                    }),
                }
            }
            if !rest.is_empty() {
                plain_batches.push(CopyBatch { items: rest, ..batch });
            }
        }
        Self {
            deletes: plain_deletes,
            batches: plain_batches,
            replacements,
        }
    }

    /// Every delete of the run, a replacement's included.
    pub(super) fn all_deletes(&self) -> impl Iterator<Item = &DeleteItem> {
        self.deletes
            .iter()
            .chain(self.replacements.iter().flat_map(|r| &r.deletes))
    }

    /// Every copy batch of the run, a replacement's included.
    pub(super) fn all_batches(&self) -> impl Iterator<Item = &CopyBatch> {
        self.batches
            .iter()
            .chain(self.replacements.iter().flat_map(|r| &r.batches))
    }

    pub(super) fn items(&self) -> usize {
        self.all_deletes().count() + self.all_batches().map(|b| b.items.len()).sum::<usize>()
    }

    pub(super) fn bytes(&self) -> u64 {
        self.all_deletes().map(|d| d.size).sum::<u64>()
            + self.all_batches().flat_map(|b| &b.items).map(|i| i.size).sum::<u64>()
    }

    /// Each part kind in the order the run first reaches it, with how many
    /// items it plans.
    pub(super) fn part_order(&self) -> Vec<(PartKind, u64)> {
        let mut order: Vec<(PartKind, u64)> = Vec::new();
        let kinds = self
            .all_deletes()
            .map(|d| (d.part_kind(), 1))
            .chain(self.all_batches().map(|b| {
                let kind = PartKind::Copy {
                    from: b.from,
                    overwrite: b.overwrite,
                };
                (kind, b.items.len() as u64)
            }));
        for (kind, items) in kinds {
            match order.iter_mut().find(|(k, _)| *k == kind) {
                Some((_, planned)) => *planned += items,
                None => order.push((kind, items)),
            }
        }
        order
    }

    /// Every copy's landing and what it held at review time: the run's target
    /// binding (`target_binding.rs`).
    pub(super) fn copy_landings(&self) -> Vec<(AppPathBuf, TargetExpectation)> {
        self.all_batches()
            .flat_map(|b| &b.items)
            .map(|item| (item.landing.clone(), item.target.clone()))
            .collect()
    }

    /// Whether the run writes anything on `side`.
    pub(super) fn writes_on(&self, side: SyncSide) -> bool {
        self.all_deletes().any(|d| d.side == side) || self.all_batches().any(|b| b.from.other() == side)
    }

    /// Whether the run trashes anything on `side`.
    pub(super) fn trashes_on(&self, side: SyncSide) -> bool {
        self.all_deletes()
            .any(|d| d.side == side && matches!(d.via, DeleteVia::Trash))
    }

    /// Marks the steps on `side` whose path is one of `shared`, the names two files share. Two
    /// steps for one such path are one: a path reaches one file.
    pub(super) fn mark_shared_names(&mut self, side: SyncSide, shared: &HashSet<AppPathBuf>) {
        if shared.is_empty() {
            return;
        }
        let mut met = HashSet::new();
        for deletes in std::iter::once(&mut self.deletes).chain(self.replacements.iter_mut().map(|r| &mut r.deletes)) {
            deletes.retain_mut(|item| {
                item.shares_its_name |= item.side == side && shared.contains(&item.path);
                item.side != side || !item.shares_its_name || met.insert(item.path.clone())
            });
        }
        let mut met = HashSet::new();
        let replacing = self.replacements.iter_mut().flat_map(|r| &mut r.batches);
        for batch in self
            .batches
            .iter_mut()
            .chain(replacing)
            .filter(|batch| batch.from == side)
        {
            batch.items.retain_mut(|item| {
                item.shares_its_name = shared.contains(&item.source);
                !item.shares_its_name || met.insert(item.source.clone())
            });
        }
    }

    /// The paths the run copies off `side`.
    pub(super) fn copied_from(&self, side: SyncSide) -> impl Iterator<Item = &AppPathBuf> {
        (self.all_batches().filter(move |b| b.from == side)).flat_map(|b| b.items.iter().map(|item| &item.source))
    }

    /// The paths the run removes from `side`.
    pub(super) fn removed_on(&self, side: SyncSide) -> impl Iterator<Item = &AppPathBuf> {
        self.all_deletes().filter(move |d| d.side == side).map(|d| &d.path)
    }
}
