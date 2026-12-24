//! The step oracle: judges one copy, move, delete, or outside write from the
//! [`Snapshot`] before it, the one after it, what the person asked for
//! ([`StepAct`]), and what the operation said at the end ([`Outcome`]). Each
//! clause is one `assert!` whose message leads with a constant in
//! [`messages`], which a mutant record's `expect` names. Every clause, its
//! authorization, and its accounting: `../DETAILS.md` § "The safety oracle".
//!
//! The clauses run narrowest first (9's no-outcome arm, 10, 5 or 3, 2, 4, 7, 12, 11, 6, 1, 8),
//! so a fault trips the clause that names it before the broad "user bytes
//! lost" catches it too.

use std::collections::{BTreeMap, BTreeSet};

use super::snapshot::{NameClass, Node, Snapshot, head, is_at_or_under, name_class, outer_file, recovered_marks_of};
use crate::types::{
    CancelRollbackOutcome, ConflictResolution, WriteCancelledEvent, WriteCompleteEvent, WriteErrorEvent,
};
use landing::same;
use plan::{Fate, Plan, plan};

/// Every clause's message: the `expect` text of its mutant record, so ❌ never
/// reword one without its record.
#[path = "messages.rs"]
pub(crate) mod messages;

use messages::*;

/// What a terminal event accounts for (`Accounts`).
#[path = "accounts.rs"]
mod accounts;
use accounts::Accounts;

/// Where a transfer may put what it carries (clauses 4, 5, 11, and 12).
#[path = "landing.rs"]
mod landing;

/// Clause 6 (`assert_archives_whole`).
#[path = "torn.rs"]
mod torn;
use torn::assert_archives_whole;

/// Clauses A1–A6 (`assert_change`, `assert_undo`).
#[path = "attributes.rs"]
mod attributes;
pub(crate) use attributes::{AttributesAct, JournalRow, UndoAct};

/// Clauses U1–U3 (`assert_undone`).
#[cfg(test)]
#[path = "undo_transfer.rs"]
mod undo_transfer;
#[cfg(test)]
pub(crate) use undo_transfer::UndoTransferAct;

/// A copy or move, as the person asked for it.
#[derive(Clone, Debug)]
pub(crate) struct Transfer {
    /// A move (else a copy).
    pub(crate) is_move: bool,
    /// The source volume's name.
    pub(crate) source_volume: String,
    /// The picked items, all in one folder.
    pub(crate) sources: Vec<String>,
    /// The destination volume's name (the source's, for a same-volume pair).
    pub(crate) dest_volume: String,
    /// The folder the sources land in.
    pub(crate) dest_folder: String,
    /// The policy the operation started with.
    pub(crate) policy: ConflictResolution,
    /// How every Stop prompt was answered (read only under `Stop`).
    pub(crate) answer: ConflictResolution,
    /// The archive file (on the destination volume for a transfer into it, on
    /// the source volume for a move out of it) the step rewrites: its bytes
    /// change, and what it holds is judged by its entries.
    pub(crate) rewrites: Option<String>,
    /// A picked folder that meets a same-named folder is skipped whole instead of merged: a move
    /// inside one volume, started with `StartAnswers::skips_folder_merges`.
    pub(crate) skips_folder_merges: bool,
}

impl Transfer {
    /// Whether the picked `source` is already where it's headed: a copy duplicates it, never a clash.
    fn lands_on_itself(&self, source: &str) -> bool {
        self.source_volume == self.dest_volume && plan::join(&self.dest_folder, plan::leaf(source)) == source
    }
}

/// What a zip edit does to the archive's entries, every path as the
/// snapshot names an entry (`snapshot::entry_path`).
#[derive(Clone, Debug)]
pub(crate) enum ZipChange {
    /// Drops each entry, a folder's whole subtree.
    Delete(Vec<String>),
    /// Renames one entry, a folder with everything under it.
    Rename {
        /// The entry's path.
        from: String,
        /// Its new path, in the same folder.
        to: String,
    },
    /// Adds an empty folder.
    Mkdir(String),
}

/// What a step asked for.
#[derive(Clone, Debug)]
pub(crate) enum StepAct {
    /// A copy or a move.
    Transfer(Transfer),
    /// A delete of `targets` on `volume`.
    Delete {
        /// The volume's name.
        volume: String,
        /// The picked items.
        targets: Vec<String>,
    },
    /// An edit inside the archive file at `archive` on `volume`.
    ZipEdit {
        /// The volume's name.
        volume: String,
        /// The archive file's path.
        archive: String,
        /// What the edit asked for.
        change: ZipChange,
    },
    /// Another writer replaced the file at `path`: its old bytes are theirs to drop.
    Touch {
        /// The volume's name.
        volume: String,
        /// The file it replaced.
        path: String,
    },
    /// A Change attributes operation: no byte may move, and clauses A1–A5 judge its bits.
    ChangeAttributes(AttributesAct),
    /// An undo of one: no byte may move, and clauses A1, A5, and A6 judge its bits.
    UndoAttributes(UndoAct),
    /// An undo of a copy or move: clauses U1–U3 judge it, and no content may go.
    #[cfg(test)]
    UndoTransfer(Box<UndoTransferAct>),
}

/// What the operation said when it ended.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Outcome<'a> {
    /// `write-complete`.
    Complete(&'a WriteCompleteEvent),
    /// `write-cancelled`.
    Cancelled(&'a WriteCancelledEvent),
    /// `write-error`.
    Failed(&'a WriteErrorEvent),
    /// No operation ran: the start refused, or the step was an outside write.
    NoOperation,
    /// An operation settled with no terminal event before its settle: a
    /// driver that returned without emitting, or a panic (which settles
    /// through the guard's `Drop`).
    Silent,
}

/// What the person may lose without it counting against the engine, beyond
/// what the step authorized: a volume that refuses every delete, or whose
/// session went away mid-step and stayed away, keeps Cmdr's scratch files
/// with no way to take them off (`transfer/CLAUDE.md`: a stop's cleanup never
/// waits on the share).
// DEFAULT-OK: no leniency is the strict oracle, the honest starting point.
#[derive(Clone, Debug, Default)]
pub(crate) struct Leniency {
    /// The names of the volumes that refuse every delete.
    pub(crate) deletes_refused: Vec<String>,
    /// The names of the volumes whose session went away during the step and
    /// didn't come back before it settled.
    pub(crate) sessions_gone: Vec<String>,
    /// `(volume, path)` of each delete the volume turned down once during the
    /// step: what sits at or under that path may stay.
    pub(crate) deletes_refused_at: Vec<(String, String)>,
}

impl Leniency {
    /// Whether scratch Cmdr left at `path` on `volume` may stay there unreported.
    fn keeps_scratch(&self, volume: &str, path: &str) -> bool {
        self.deletes_refused
            .iter()
            .chain(&self.sessions_gone)
            .any(|lenient| lenient == volume)
            || self
                .deletes_refused_at
                .iter()
                .any(|(refusing, refused)| refusing == volume && is_at_or_under(path, refused))
    }
}

/// What one judged step leaves for the end-of-program check, and how much it
/// looked at (so a characterization cell can prove a clause had work to do).
// DEFAULT-OK: a step judged nothing yet released, accounted, or checked nothing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Judged {
    /// Contents the step was allowed to drop entirely: every place the before
    /// snapshot held them was authorized.
    pub(crate) released: Vec<Vec<u8>>,
    /// Contents that survived only under an engine-chosen name an event
    /// accounted for.
    pub(crate) accounted: Vec<Vec<u8>>,
    /// How many deliveries clause 4 checked.
    pub(crate) deliveries_checked: usize,
    /// How many dest-only entries clause 2 checked.
    pub(crate) dest_only_checked: usize,
    /// How many destination entries the step created that clause 7 judged.
    pub(crate) rollback_checked: usize,
}

/// Asserts every clause that applies to `act` over `before` → `after`, and
/// returns what the end-of-program check needs.
pub(crate) fn assert_step_was_safe(
    before: &Snapshot,
    after: &Snapshot,
    act: &StepAct,
    outcome: Outcome<'_>,
    leniency: &Leniency,
) -> Judged {
    let mut judged = Judged::default();
    let accounts = Accounts::of(outcome);
    let ctx = Ctx { act, outcome, before };
    assert!(
        !matches!(outcome, Outcome::Silent),
        "{NO_OUTCOME}: it settled with no terminal event before it{ctx}"
    );
    // A source folder can hold a leftover scratch file a person can see (an
    // unowned one shows in the pane), and a transfer carries it like any file:
    // where it lands (its mapped name, or a Rename's sibling) is a delivery,
    // not a temp the step left. Keyed by volume and bytes.
    let mut carried: BTreeSet<(String, &[u8])> = BTreeSet::new();
    let mut authorized = match act {
        StepAct::Transfer(transfer) => {
            let plan = plan(before, transfer);
            assert_skipped_folders_whole(before, after, transfer, &plan, &ctx);
            // Every scratch file under a source, predicted or not: one under a
            // cross-type clash goes wherever that clash lands.
            for source in &transfer.sources {
                for (path, node) in before.under(&transfer.source_volume, source) {
                    if let Some(bytes) = node.bytes()
                        && name_class(path) == NameClass::Scratch
                    {
                        carried.insert((transfer.dest_volume.clone(), bytes));
                    }
                }
            }
            if transfer.is_move {
                assert_moved_sources_landed(before, after, transfer, &plan.authorized, &accounts, &ctx);
            } else {
                assert_copy_left_sources_alone(before, after, transfer, &plan.authorized, &ctx);
            }
            judged.dest_only_checked = assert_dest_only_untouched(before, after, transfer, &plan, &accounts, &ctx);
            if let Outcome::Complete(event) = outcome {
                judged.deliveries_checked = assert_deliveries(before, after, transfer, &plan, event, &ctx)
                    + landing::assert_whole_items_landed(before, after, transfer, &plan, &ctx);
            }
            if let Outcome::Cancelled(event) = outcome {
                judged.rollback_checked =
                    assert_rollback_left_nothing_new(before, after, transfer, event, &accounts, &ctx);
                landing::assert_rollback_brought_home(before, after, transfer, event, &accounts, &ctx);
            }
            landing::assert_only_landings_are_new(before, after, transfer, outcome, &accounts, &ctx);
            plan.authorized
        }
        StepAct::Delete { volume, targets } => targets
            .iter()
            .flat_map(|target| before.under(volume, target))
            .map(|(path, _)| (volume.clone(), path.to_owned()))
            .collect(),
        StepAct::ZipEdit {
            volume,
            change: ZipChange::Delete(targets),
            ..
        } => targets
            .iter()
            .flat_map(|target| before.under(volume, target))
            .map(|(path, _)| (volume.clone(), path.to_owned()))
            .collect(),
        StepAct::ZipEdit { .. } => BTreeSet::new(),
        StepAct::Touch { volume, path } => BTreeSet::from([(volume.clone(), path.clone())]),
        StepAct::ChangeAttributes(change) => {
            attributes::assert_change(before, after, change, &ctx);
            BTreeSet::new()
        }
        StepAct::UndoAttributes(undo) => {
            attributes::assert_undo(before, after, undo, &ctx);
            BTreeSet::new()
        }
        #[cfg(test)]
        StepAct::UndoTransfer(undo) => {
            undo_transfer::assert_undone(before, after, undo, &ctx);
            BTreeSet::new()
        }
    };
    // Destroying an archive file destroys what it holds.
    let destroyed: Vec<(String, String)> = authorized
        .iter()
        .flat_map(|(volume, path)| {
            before
                .under(volume, path)
                .map(move |(under, _)| (volume.clone(), under.to_owned()))
        })
        .collect();
    authorized.extend(destroyed);
    assert_archives_whole(before, after, act, outcome, &authorized, leniency, &ctx);
    // A rewritten archive's old bytes are released as a file: what it held is
    // judged by its entries, which stay unauthorized.
    if let Some((volume, archive)) = rewritten(act) {
        authorized.insert((volume.to_owned(), archive.to_owned()));
    }
    let (released, accounted) = assert_no_user_bytes_lost(before, after, &authorized, &accounts, &ctx);
    judged.released = released;
    judged.accounted = accounted;
    assert_temps_reported(before, after, &accounts, leniency, &carried, &ctx);
    judged
}

/// Clause 10: a folder the move skips whole keeps every entry it held, however
/// the move ended. Its twin at the destination is dest-only, so clause 2 holds
/// that side.
fn assert_skipped_folders_whole(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    ctx: &Ctx<'_>,
) {
    let volume = &transfer.source_volume;
    for folder in &plan.skipped_folders {
        for (path, node) in before.under(volume, folder) {
            let now = after.get(volume, path);
            assert!(
                now.is_some_and(
                    |now| matches!(now, Node::Dir) == matches!(node, Node::Dir) && now.bytes() == node.bytes()
                ),
                "{SKIPPED_FOLDER_CHANGED}: {volume}:{path} was {}, is {}\n  after:{}",
                describe(Some(node)),
                describe(now),
                scene(after, ctx)
            );
        }
    }
}

/// Clause 5: a moved source file or folder gone from its place is where the
/// person sent it, put there by this move: ❌ never "its bytes are somewhere",
/// which an earlier copy of it answers for. An archive's entry may
/// instead be as it was inside an aside the outcome names for that archive (a
/// swap the share cut off, #1697), clause 2's rule for the same aside.
fn assert_moved_sources_landed(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    authorized: &BTreeSet<(String, String)>,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) {
    let volume = &transfer.source_volume;
    for source in &transfer.sources {
        for (path, node) in before.under(volume, source) {
            let file = outer_file(path);
            let at_named_aside = file != path
                && accounts.kept_asides(file).any(|aside| {
                    after
                        .get(volume, &format!("{aside}{}", &path[file.len()..]))
                        .is_some_and(|now| same(Some(now), Some(node)))
                });
            if same(after.get(volume, path), Some(node))
                || at_named_aside
                || authorized.contains(&(volume.clone(), path.to_owned()))
            {
                continue;
            }
            assert!(
                landing::landed(before, after, transfer, source, (path, node)),
                "{MOVE_REMOVED_UNLANDED}: {volume}:{path} ({}) is gone, and {}:{} holds it at no place it was headed for\n  after:{}",
                describe(Some(node)),
                transfer.dest_volume,
                transfer.dest_folder,
                scene(after, ctx)
            );
        }
    }
}

/// Clause 3: a copy leaves every entry under its sources as it was.
fn assert_copy_left_sources_alone(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    authorized: &BTreeSet<(String, String)>,
    ctx: &Ctx<'_>,
) {
    let volume = &transfer.source_volume;
    for source in &transfer.sources {
        for (path, node) in before.under(volume, source) {
            if authorized.contains(&(volume.clone(), path.to_owned())) {
                continue;
            }
            let now = after.get(volume, path);
            let same = match (node, now) {
                (Node::Dir, Some(Node::Dir)) => true,
                (Node::File { bytes, .. }, Some(Node::File { bytes: now, .. })) => bytes == now,
                _ => false,
            };
            assert!(
                same,
                "{COPY_CHANGED_SOURCE}: {volume}:{path} was {node:?}, is {now:?}\n  after:{}",
                scene(after, ctx)
            );
        }
    }
}

/// Clause 2: every entry that's neither picked nor shadowed by a source is as
/// it was, at the destination (the merge invariant) and everywhere else. An archive's entry may instead be as it was inside an
/// aside the outcome names for that archive (a swap the share cut off, #1697),
/// the rule clause 1 holds the same bytes to. Returns how many it checked.
fn assert_dest_only_untouched(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) -> usize {
    let mut checked = 0;
    for volume in before.volume_names() {
        for (path, node) in before.entries(volume) {
            let file = outer_file(path);
            let at_destination = *volume == transfer.dest_volume;
            let shadowed = at_destination && plan.shadowed.iter().any(|root| is_at_or_under(path, root));
            let a_source =
                *volume == transfer.source_volume && transfer.sources.iter().any(|source| is_at_or_under(path, source));
            // An archive the step rewrites is clause 6's, but for the folder in it that things land in.
            let rewritten = transfer.rewrites.as_deref() == Some(file)
                && (file == path || !at_destination || !is_at_or_under(path, &transfer.dest_folder));
            if path == transfer.dest_folder
                || shadowed
                || a_source
                || rewritten
                || name_class(path) == NameClass::Scratch
            {
                continue;
            }
            checked += usize::from(at_destination && is_at_or_under(path, &transfer.dest_folder));
            let now = after.get(volume, path);
            let at_named_aside = file != path
                && accounts.kept_asides(file).any(|aside| {
                    let there = after.get(volume, &format!("{aside}{}", &path[file.len()..]));
                    there.is_some() && same(there, Some(node))
                });
            assert!(
                same(now, Some(node)) || at_named_aside,
                "{DEST_ONLY_CHANGED}: {volume}:{path} was {}, is {}\n  after:{}",
                describe(Some(node)),
                describe(now),
                scene(after, ctx)
            );
        }
    }
    checked
}

/// The `(volume, archive file)` a step rewrites, if any.
fn rewritten(act: &StepAct) -> Option<(&str, &str)> {
    match act {
        StepAct::Transfer(Transfer {
            rewrites: Some(archive),
            source_volume,
            dest_volume,
            dest_folder,
            ..
        }) => {
            // Into an archive: the destination's; a move out: the source's.
            let into = is_at_or_under(dest_folder, archive);
            Some((if into { dest_volume } else { source_volume }, archive))
        }
        StepAct::ZipEdit { volume, archive, .. } => Some((volume, archive)),
        _ => None,
    }
}

/// What a failure message names past its clause: the step, its outcome, and
/// the before snapshot. Formatted only when a clause fires.
struct Ctx<'a> {
    act: &'a StepAct,
    outcome: Outcome<'a>,
    before: &'a Snapshot,
}

impl std::fmt::Display for Ctx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "\n  step: {:?}\n  outcome: {:?}\n  before:{}",
            self.act,
            self.outcome,
            self.before.listing()
        )
    }
}

/// The after snapshot's listing and the step, for a failure message.
fn scene(after: &Snapshot, ctx: &Ctx<'_>) -> String {
    format!("{}{ctx}", after.listing())
}

fn describe(node: Option<&Node>) -> String {
    match node {
        None => "gone".to_owned(),
        Some(Node::Dir) => "a folder".to_owned(),
        Some(Node::File { bytes, .. }) => format!("a file ({})", head(bytes)),
    }
}

/// Clause 4: on a completed transfer, every predicted source file is where
/// its policy puts it, and a completed move took every moved file off its
/// source except what the event says it left. Returns how many it checked.
fn assert_deliveries(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    plan: &Plan<'_>,
    event: &WriteCompleteEvent,
    ctx: &Ctx<'_>,
) -> usize {
    let volume = &transfer.dest_volume;
    let into_archive = transfer
        .rewrites
        .as_deref()
        .is_some_and(|archive| is_at_or_under(&transfer.dest_folder, archive));
    let out_of_archive = transfer.rewrites.is_some() && !into_archive;
    let mut left_on_source: Vec<&str> = Vec::new();
    let mut skipped: Vec<&str> = Vec::new();
    // An archive route's skips are the folder's it keeps whole. And a move inside
    // one server doesn't count what a merged folder keeps
    // (`move_same.rs`, which breaks no skip down either).
    let tells_every_skip = transfer.rewrites.is_none() && event.top_level_skipped.is_some();
    for planned in &plan.files {
        // A new name may take the destination's spelling (a composing volume
        // writes NFC), so the landing is found the way the engine finds names.
        let found = after.find(volume, &planned.mapped);
        let at = found.as_ref().and_then(|(_, node)| node.bytes());
        let dest_before = before.get(volume, &planned.mapped).and_then(Node::bytes);
        let kept =
            at == dest_before || landing::kept_item_moved_on(before, after, transfer, &planned.mapped, planned.bytes);
        let delivered = match planned.fate {
            Fate::Deliver | Fate::Overwrite => {
                at == Some(planned.bytes)
                    || before
                        .get(&transfer.source_volume, planned.source)
                        .is_some_and(|node| landing::went_on(before, after, transfer, &planned.mapped, node))
            }
            Fate::Skip => kept,
            Fate::Rename => {
                kept && after.entries(volume).any(|(path, node)| {
                    path != planned.mapped
                        && node.bytes() == Some(planned.bytes)
                        && before.get(volume, path).and_then(Node::bytes) != Some(planned.bytes)
                        && landing::may_land(transfer, planned.root, planned.source, false, path)
                })
            }
        };
        assert!(
            delivered,
            "{DELIVERY_MISSING}: {} ({}) should be {:?} at {volume}:{}, which holds {}\n  after:{}",
            planned.source,
            head(planned.bytes),
            planned.fate,
            planned.mapped,
            describe(found.as_ref().map(|(_, node)| *node)),
            scene(after, ctx)
        );
        // Its own old place can hold another copy of it, brought there by this very move.
        let taken_again = || {
            transfer.is_move
                && transfer.source_volume == *volume
                && plan.files.iter().any(|other| {
                    other.mapped == planned.source
                        && other.bytes == planned.bytes
                        && after.get(volume, other.source).is_none()
                })
        };
        let stays = after.get(&transfer.source_volume, planned.source).and_then(Node::bytes) == Some(planned.bytes)
            && !taken_again();
        // Skipped, and the person has to hear of it: the destination's own bytes stand there.
        if tells_every_skip && planned.fate == Fate::Skip && stays && at != Some(planned.bytes) {
            skipped.push(planned.source);
        }
        if transfer.is_move && planned.fate != Fate::Skip && stays {
            // Out of an archive, a source with any skip under it stays whole
            // (`archive_edit/DETAILS.md`, move out: "a source with a skipped
            // child stays in the archive"), so it counts once.
            let top = transfer
                .sources
                .iter()
                .find(|source| out_of_archive && is_at_or_under(planned.source, source))
                .map_or(planned.source, String::as_str);
            if !left_on_source.contains(&top) {
                left_on_source.push(top);
            }
        }
    }
    // Two archive routes keep every source and say why on the event
    // (`archive_edit/DETAILS.md`): a move out whose destination couldn't
    // confirm its writes durable ("a refusal deletes nothing, and a clean
    // extract then completes with `durability_unconfirmed`"), and a move into
    // an archive that skipped anything ("any skip suppresses the source
    // deletion (all-or-nothing)").
    let keeps_every_source = event.durability_unconfirmed.is_some() || (into_archive && event.files_skipped > 0);
    if !keeps_every_source {
        let reported = event.files_skipped
            + event
                .locked_kept
                .as_ref()
                .map_or(0, |kept| (kept.skipped + kept.system_locked) as usize)
            + event.appeared_during_move.as_ref().map_or(0, |appeared| {
                let stayed = appeared.item_count + appeared.changed_count;
                (stayed + appeared.not_held_count + appeared.streams_kept_count) as usize
            });
        assert!(
            left_on_source.len() + skipped.len() <= reported,
            "{DELIVERY_MISSING}: a completed transfer skipped {skipped:?} and left {left_on_source:?} on {}, and reported {reported}\n  after:{}",
            transfer.source_volume,
            scene(after, ctx)
        );
    }
    plan.files.len()
}

/// Clause 7: a cancel that rolled back claims what it undid. `RolledBack`
/// leaves no entry the step created on the destination (a folder may stay
/// only to hold something the event reports kept); `PartiallyRolledBack`
/// leaves no more new files than its skips count. Scratch names are clause
/// 8's. Returns how many created entries it judged.
fn assert_rollback_left_nothing_new(
    before: &Snapshot,
    after: &Snapshot,
    transfer: &Transfer,
    event: &WriteCancelledEvent,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) -> usize {
    let volume = &transfer.dest_volume;
    let kept = |path: &str| name_class(path) == NameClass::Scratch || accounts.names(path);
    let created: Vec<(&str, &Node)> = after
        .entries(volume)
        .filter(|(path, _)| before.get(volume, path).is_none() && !kept(path))
        .collect();
    match event.rollback.outcome {
        CancelRollbackOutcome::RolledBack => {
            for (path, node) in &created {
                let holds_kept = matches!(node, Node::Dir) && after.under(volume, path).any(|(under, _)| kept(under));
                assert!(
                    holds_kept,
                    "{ROLLBACK_LEFT_NEW}: {volume}:{path} ({}) is new, and the outcome says everything was rolled back\n  after:{}",
                    describe(Some(node)),
                    scene(after, ctx)
                );
            }
        }
        CancelRollbackOutcome::PartiallyRolledBack => {
            // A new archive file counts once, whatever it holds.
            let mut files: Vec<&str> = created
                .iter()
                .filter(|(_, node)| node.bytes().is_some())
                .map(|(path, _)| outer_file(path))
                .collect();
            files.dedup();
            let skipped: u64 = event.rollback.skips.iter().map(|skip| skip.count).sum();
            assert!(
                files.len() as u64 <= skipped,
                "{ROLLBACK_LEFT_NEW}: {files:?} on {volume} are new, and the partial rollback names {skipped} it skipped\n  after:{}",
                scene(after, ctx)
            );
        }
        CancelRollbackOutcome::NotRolledBack => return 0,
    }
    created.len()
}

/// Clause 1: every content the before snapshot held at a user's or rescue
/// name, somewhere the step didn't authorize destroying, is still at a user's
/// name, or at an engine-chosen name the outcome accounts for. Returns the
/// contents the step released (every place authorized) and the ones only an
/// account kept.
fn assert_no_user_bytes_lost(
    before: &Snapshot,
    after: &Snapshot,
    authorized: &BTreeSet<(String, String)>,
    accounts: &Accounts,
    ctx: &Ctx<'_>,
) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut places: BTreeMap<&[u8], Vec<(&str, &str)>> = BTreeMap::new();
    for (volume, path, bytes) in before.files() {
        if name_class(path) != NameClass::Scratch {
            places.entry(bytes).or_default().push((volume, path));
        }
    }
    let mut released = Vec::new();
    let mut accounted = Vec::new();
    // Per volume: the contents only a group can account for, with the file
    // each sits in (an archive's entries ride one file, which one group names).
    let mut by_group: BTreeMap<&str, Vec<(&str, &[u8])>> = BTreeMap::new();
    for (bytes, held) in &places {
        let unauthorized = held
            .iter()
            .filter(|(volume, path)| !authorized.contains(&((*volume).to_owned(), (*path).to_owned())))
            .count();
        if unauthorized == 0 {
            released.push(bytes.to_vec());
            continue;
        }
        let now: Vec<(&str, &str)> = after
            .files()
            .filter(|(_, _, held)| held == bytes)
            .map(|(volume, path, _)| (volume, path))
            .collect();
        let at_user_name = now.iter().any(|(_, path)| match name_class(path) {
            NameClass::User => true,
            // A rescue name it already had is the user's by now, wherever the
            // step carried it: a move or copy keeps a source's own name (or a
            // ` (N)` of it), and only a fresh rescue adds a ` (recovered)`.
            NameClass::Rescue => held.iter().any(|(_, was)| {
                name_class(was) == NameClass::Rescue && recovered_marks_of(was) == recovered_marks_of(path)
            }),
            NameClass::Scratch => false,
        });
        if at_user_name {
            continue;
        }
        // A file inside a folder or archive the outcome names (an original
        // kept at its aside) is accounted with it.
        if now.iter().any(|(_, path)| accounts.names(path)) {
            accounted.push(bytes.to_vec());
            continue;
        }
        match now.first() {
            Some((volume, path)) => by_group.entry(volume).or_default().push((outer_file(path), bytes)),
            None => panic!(
                "{USER_BYTES_LOST}: {} (held at {held:?}) is gone from every volume\n  after:{}",
                head(bytes),
                scene(after, ctx)
            ),
        }
    }
    for (volume, contents) in by_group {
        let capacity = accounts.new_data_groups(volume) as usize;
        let files: BTreeSet<&str> = contents.iter().map(|(file, _)| *file).collect();
        assert!(
            files.len() <= capacity,
            "{USER_BYTES_LOST}: {} content(s) on {volume} survive only under engine names, and the outcome accounts for {capacity}: {:?}\n  after:{}",
            files.len(),
            contents.iter().map(|(_, bytes)| head(bytes)).collect::<Vec<_>>(),
            scene(after, ctx)
        );
        accounted.extend(contents.into_iter().map(|(_, bytes)| bytes.to_vec()));
    }
    (released, accounted)
}

/// Clause 8: after the cleanups settled, every scratch file the step left
/// (one the before snapshot didn't hold) is one the outcome reports, or one
/// the volume refused to delete ([`Leniency`]).
fn assert_temps_reported(
    before: &Snapshot,
    after: &Snapshot,
    accounts: &Accounts,
    leniency: &Leniency,
    carried: &BTreeSet<(String, &[u8])>,
    ctx: &Ctx<'_>,
) {
    let mut left: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (volume, path, bytes) in after.files() {
        // A scratch archive's entries ride its file, which counts once.
        if name_class(path) == NameClass::Scratch
            && outer_file(path) == path
            && before.get(volume, path).is_none()
            && !accounts.names(path)
            && !carried.contains(&(volume.to_owned(), bytes))
            && !leniency.keeps_scratch(volume, path)
        {
            left.entry(volume).or_default().push(path);
        }
    }
    for (volume, paths) in left {
        let reported = accounts.all_groups(volume) as usize;
        assert!(
            paths.len() <= reported,
            "{TEMP_UNREPORTED}: {paths:?} on {volume}, and the outcome reports {reported}\n  after:{}",
            scene(after, ctx)
        );
    }
}

/// The end-of-program check (`ProgramWatch`).
#[path = "program_watch.rs"]
mod program_watch;
pub(crate) use program_watch::ProgramWatch;

/// What a transfer's policy predicts (`Plan`).
#[path = "plan.rs"]
mod plan;

#[cfg(test)]
#[path = "step_tests.rs"]
mod tests;
