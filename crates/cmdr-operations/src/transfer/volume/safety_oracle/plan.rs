//! What a transfer's policy does to each source file, predicted from the
//! before snapshot as the engine decides it, for the step oracle's clauses to
//! judge against (`../DETAILS.md` § "The step oracle").

use std::collections::BTreeSet;

use cmdr_fs::name_fold::differ_only_in_form;

use super::super::snapshot::{Node, Snapshot, archive_of, is_at_or_under};
use super::Transfer;
use crate::types::ConflictResolution;
use rename_pick::may_be_a_rename_pick;

/// Where a source file goes under the person's policy, decided from the
/// BEFORE snapshot as the engine decides it (`conflict.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fate {
    /// No clash: the source's bytes at the mapped path.
    Deliver,
    /// A file→file clash the policy overwrites.
    Overwrite,
    /// A file→file clash the policy skips: the dest keeps its bytes.
    Skip,
    /// A file→file clash the policy renames: the source's bytes at a sibling.
    Rename,
}

/// One source file and where its policy sends it.
pub(super) struct Planned<'a> {
    /// The picked item it's at or under.
    pub(super) root: &'a str,
    pub(super) source: &'a str,
    pub(super) bytes: &'a [u8],
    pub(super) mapped: String,
    pub(super) fate: Fate,
}

/// A picked file or folder that meets the other kind, which takes its whole subtree along.
pub(super) struct Clash<'a> {
    pub(super) source: &'a str,
    pub(super) mapped: String,
}

/// What a transfer's policy does to each source file, worked out once.
// DEFAULT-OK: an empty plan before any source is walked.
#[derive(Default)]
pub(super) struct Plan<'a> {
    /// The source files whose landing the oracle can predict.
    pub(super) files: Vec<Planned<'a>>,
    /// The source folders that land under their own name, each with where.
    pub(super) folders: Vec<(&'a str, String)>,
    /// Every clash between a file and a folder.
    pub(super) clashes: Vec<Clash<'a>>,
    /// Dest paths a source shadows (a clash, or a cross-type item and all
    /// under it): never dest-only.
    pub(super) shadowed: Vec<String>,
    /// `(volume, path)` the person approved destroying.
    pub(super) authorized: BTreeSet<(String, String)>,
    /// Picked folders the move leaves whole, each meeting a same-named folder
    /// (`Transfer::skips_folder_merges`).
    pub(super) skipped_folders: Vec<&'a str>,
}

/// `name`'s leaf.
pub(super) fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `name` inside `folder`.
pub(super) fn join(folder: &str, name: &str) -> String {
    if folder == "/" {
        format!("/{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// `path`'s parent folder.
pub(super) fn parent(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(at) => &path[..at],
    }
}

/// The resolution a file→file clash under `transfer` reduces to, from the
/// before snapshot's sizes and dates: strict, with dates within two seconds
/// equal, and an unknown date skips
/// (`transfer/volume/conflict.rs::reduce_volume_conditional_resolution`).
fn decide(transfer: &Transfer, (src, src_t): (&[u8], Option<u64>), (dst, dst_t): (&[u8], Option<u64>)) -> Fate {
    let overwrites = match effective_policy(transfer) {
        ConflictResolution::Overwrite => true,
        ConflictResolution::OverwriteSmaller => dst.len() < src.len(),
        ConflictResolution::OverwriteOlder => matches!((src_t, dst_t), (Some(s), Some(d)) if s.saturating_sub(d) > 2),
        ConflictResolution::Rename => return Fate::Rename,
        ConflictResolution::Skip | ConflictResolution::Stop => false,
    };
    if overwrites { Fate::Overwrite } else { Fate::Skip }
}

/// Whether the person answered a cross-type prompt with a plain Overwrite, the
/// one answer that names the act (`CLAUDE.md`'s "per SHAPE" rule): a blanket
/// policy never crosses types, and neither does "all smaller" or "all older",
/// answered or not, since a folder has no size of its own to compare
/// (`conflict.rs::resolution_for_clash`). Those skip, so what's there stays.
pub(super) fn crosses_types_with_consent(transfer: &Transfer) -> bool {
    transfer.policy == ConflictResolution::Stop && transfer.answer == ConflictResolution::Overwrite
}

/// Whether an item picked for the same transfer stands where `source` is headed, so the engine
/// spares it whatever the policy (`../../../picked_items.rs`, #2454): `mapped` is one, lies in
/// one, or is a folder with another than `source` in it. Inside one volume alone, and an archive
/// is a volume of its own.
pub(super) fn meets_a_picked_item(transfer: &Transfer, source: &str, mapped: &str) -> bool {
    transfer.source_volume == transfer.dest_volume
        && transfer.rewrites.is_none()
        && transfer
            .sources
            .iter()
            .any(|picked| is_at_or_under(mapped, picked) || (picked != source && is_at_or_under(picked, mapped)))
}

/// Works out where every source file of `transfer` goes, from `before`.
pub(super) fn plan<'a>(before: &'a Snapshot, transfer: &'a Transfer) -> Plan<'a> {
    let mut plan = Plan::default();
    let dest_volume = transfer.dest_volume.as_str();
    // Every clash Rename sends to a ` (N)` sibling, and whether it numbers as a folder.
    let mut renamed: Vec<(String, bool)> = Vec::new();
    for source in &transfer.sources {
        let mapped_root = join(&transfer.dest_folder, leaf(source));
        // A source landing on itself is a duplicate, never a clash (`transfer/CLAUDE.md`).
        if transfer.lands_on_itself(source) {
            continue;
        }
        let is_dir = |node: Option<&Node>| matches!(node, Some(Node::Dir));
        if transfer.skips_folder_merges
            && is_dir(before.get(&transfer.source_volume, source))
            && is_dir(before.find(dest_volume, &mapped_root).map(|(_, node)| node))
        {
            plan.skipped_folders.push(source);
            continue;
        }
        // Mapped paths under a clash that isn't a dir→dir merge belong to that clash.
        let mut blocked: Vec<String> = Vec::new();
        for (path, node) in before.under(&transfer.source_volume, source) {
            // An archive file's entries travel inside it (an archive nested in a
            // source archive's too): its landing is the file's.
            if archive_of(path) != archive_of(source) {
                continue;
            }
            let wanted = format!("{mapped_root}{}", &path[source.len()..]);
            // The entry the name lands on, look-alikes included, else the name itself.
            let (mapped, dest) = match before.find(dest_volume, &wanted) {
                Some((stored, dest)) => (stored, Some(dest)),
                None => (wanted, None),
            };
            if blocked.iter().any(|root| is_at_or_under(&mapped, root)) {
                continue;
            }
            match (node, dest) {
                (Node::File { bytes, .. }, None) => plan.files.push(Planned {
                    root: source,
                    source: path,
                    bytes,
                    mapped,
                    fate: Fate::Deliver,
                }),
                (Node::Dir, None | Some(Node::Dir)) => plan.folders.push((path, mapped)),
                (
                    Node::File { bytes, modified },
                    Some(Node::File {
                        bytes: dest,
                        modified: dest_modified,
                    }),
                ) => {
                    let fate = decide(transfer, (bytes, *modified), (dest, *dest_modified));
                    if fate == Fate::Rename {
                        renamed.push((mapped.clone(), false));
                    }
                    if fate == Fate::Overwrite && !meets_a_picked_item(transfer, path, &mapped) {
                        plan.authorized.insert((dest_volume.to_owned(), mapped.clone()));
                    }
                    plan.shadowed.push(mapped.clone());
                    plan.files.push(Planned {
                        root: source,
                        source: path,
                        bytes,
                        mapped,
                        fate,
                    });
                }
                // Cross-type: unpredicted (a blanket policy skips it, an
                // answered one sets the dest aside), and everything under it
                // is that clash's.
                (_, Some(_)) => {
                    // The incoming item's kind picks how its new name numbers.
                    if effective_policy(transfer) == ConflictResolution::Rename {
                        renamed.push((mapped.clone(), matches!(node, Node::Dir)));
                    }
                    if crosses_types_with_consent(transfer) && !meets_a_picked_item(transfer, path, &mapped) {
                        for (dest_path, _) in before.under(dest_volume, &mapped) {
                            plan.authorized.insert((dest_volume.to_owned(), dest_path.to_owned()));
                        }
                    }
                    plan.shadowed.push(mapped.clone());
                    plan.clashes.push(Clash {
                        source: path,
                        mapped: mapped.clone(),
                    });
                    blocked.push(mapped);
                }
            }
        }
    }
    // Two sources whose names differ only in form land on one name: whichever
    // lands second meets the first as a clash, in an order the oracle can't
    // predict, so neither landing is judged (clauses 1, 3, and 5 still are).
    let same_name = |a: &str, b: &str| parent(a) == parent(b) && (a == b || differ_only_in_form(leaf(a), leaf(b)));
    let lands_alone: Vec<bool> = (0..plan.files.len())
        .map(|at| {
            !plan
                .files
                .iter()
                .enumerate()
                .any(|(other_at, other)| other_at != at && same_name(&other.mapped, &plan.files[at].mapped))
        })
        .collect();
    let mut alone = lands_alone.into_iter();
    plan.files.retain(|_| alone.next().unwrap_or(true));
    // A Rename picks the first free ` (N)` sibling as it goes, so a source that
    // maps onto one of those names may find it taken by the batch's own pick
    // and number on in turn, in an order the concurrent drivers don't fix
    // (`../../DETAILS.md` § "An item the batch itself placed"): its landing
    // isn't judged (clauses 1, 3, and 5 still are).
    let may_be_taken = |mapped: &str| {
        renamed
            .iter()
            .any(|(root, is_dir)| may_be_a_rename_pick(mapped, root, *is_dir))
    };
    plan.files
        .retain(|planned| planned.fate != Fate::Deliver || !may_be_taken(&planned.mapped));
    plan.folders.retain(|(_, mapped)| !may_be_taken(mapped));
    // What a clash meets can be a picked item itself, which this very transfer
    // carries off or lands on: which comes first decides, so it isn't judged.
    let picked_too = |mapped: &str| {
        transfer.source_volume == transfer.dest_volume
            && transfer
                .sources
                .iter()
                .any(|source| is_at_or_under(mapped, source) || is_at_or_under(source, mapped))
    };
    plan.clashes
        .retain(|clash| !picked_too(&clash.mapped) && !may_be_taken(&clash.mapped));
    plan
}

/// The policy a clash meets: a Stop reads the person's answer.
pub(super) fn effective_policy(transfer: &Transfer) -> ConflictResolution {
    match transfer.policy {
        ConflictResolution::Stop => transfer.answer,
        policy => policy,
    }
}

#[path = "rename_pick.rs"]
pub(super) mod rename_pick;
