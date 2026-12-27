//! Pairs two trees by name and gives each pair a [`Verdict`]. Pure and wasm-clean:
//! ⇧F2 (`cmdr-listing`'s `compare.rs`, built for the browser demo) pairs and
//! compares through [`pair_names`] and [`compare_files`], so its oracle tests in
//! `compare_test.rs` hold this module to them.
//!
//! - [`pair_names`]: one folder's two sibling lists, paired.
//! - [`compare_files`]: one pair, the rule ⇧F2 and the tree share.
//! - [`classify`]: both trees, depth-first pre-order, a folder row before its
//!   subtree.
//! - [`apply_content`]: the content pass's answer for one `ContentPending` row.
//!
//! Rules every caller can count on (the why: `DETAILS.md` § "Classification"):
//!
//! - **Names pair as ⇧F2 always did**: the exact spelling first, else a folded
//!   match (`cmdr_fs::name_fold::fold_name`: NFC and case), which counts only when
//!   the folded key is unique on BOTH sides.
//! - **A folder one side couldn't read ([`ChildState`] other than `Read`) is
//!   `Unknown`, and so is every pair under it**, ❌ never `LeftOnly` / `RightOnly`:
//!   that would plan a mirror's deletes against files nobody saw.
//! - **What a cut-off side doesn't list (`SyncTree::may_hold_more`) is `Unknown` on the other**: it may
//!   have come after the cut, and a mirror would delete the one copy left.
//! - **An item no path reaches (`SyncTree::unreached`) is `Unknown` and pairs with nothing**: any
//!   act on its row would meet the other file of its name.
//! - Two folders pair as `Equal` (folder dates aren't compared); a file against a
//!   folder or symlink is `TypeConflict`, and the subtree under the folder side is
//!   one-sided. A type conflict whose folder side holds anything unread or left out
//!   (filter, hidden) is `Unknown` with its whole subtree: replacing it would delete
//!   what nobody saw.
//! - Two symlinks holding the same target are `Equal`, whatever their dates. Where a side can't read
//!   its targets out, they compare by date and size.
//! - The name filter and `include_hidden` apply here, so typing a filter
//!   re-classifies without re-walking. The filter takes files and symlinks; folders
//!   always recurse. Hidden means a leading dot, and a hidden folder leaves with its
//!   subtree. Subfolders off compares the roots' files only: folders are left out.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;

use cmdr_fs::app_path::{Namer, respelled_text};
use cmdr_fs::entry::is_hidden_by_name;
use cmdr_fs::name_fold::fold_name;

use crate::model::{
    ChildState, CompareBy, CompareOptions, ContentOutcome, ItemId, NameFilter, NodeId, NodeKind, PlanAction, SyncItem,
    SyncMode, SyncNode, SyncPairs, SyncTree, Verdict,
};
use crate::plan::default_action;

/// One hour, the gap a daylight-saving change puts between a FAT drive's times and
/// everyone else's (`CompareOptions::ignore_hour_shift`).
const HOUR_SECS: i128 = 3_600;

// ── Pairing ──────────────────────────────────────────────────────────

/// Pairs one folder's two sibling lists by name: `(left index, right index)`, each
/// side's entries exactly once. The left list's order first (each with its
/// partner), then the right-only names in the right list's order.
///
/// The exact spelling pairs first; then a folded match (NFC and case) pairs only
/// when its key is unique on BOTH sides, so with `Report` and `report` on one side
/// and `REPORT` on the other, none of the three pairs. A name listed twice on one
/// side (a broken listing) pairs once; the other stays one-sided.
///
/// Names compare in one escape alphabet (`cmdr_fs::app_path::respelled_text`): a share and a
/// Linux disk each spell a name holding a plane-16 code point their own way. ❗ Unpaired, a
/// mirror would copy the left's over the right's, then delete it as an extra.
pub fn pair_names(left: &[&str], right: &[&str]) -> Vec<(Option<usize>, Option<usize>)> {
    let (left, right) = (in_one_alphabet(left), in_one_alphabet(right));
    let (left, right) = (borrowed(&left), borrowed(&right));
    pair_spelled(&left, &right)
}

fn in_one_alphabet<'a>(names: &[&'a str]) -> Vec<Cow<'a, str>> {
    names.iter().map(|name| respelled_text(name, Namer::Bytes)).collect()
}

fn borrowed<'a>(names: &'a [Cow<'_, str>]) -> Vec<&'a str> {
    names.iter().map(|name| &**name).collect()
}

/// [`pair_names`] over names already in one alphabet.
fn pair_spelled(left: &[&str], right: &[&str]) -> Vec<(Option<usize>, Option<usize>)> {
    let mut right_exact: HashMap<&str, usize> = HashMap::with_capacity(right.len());
    for (at, name) in right.iter().enumerate() {
        right_exact.entry(name).or_insert(at);
    }
    let mut left_partner: Vec<Option<usize>> = vec![None; left.len()];
    let mut right_taken = vec![false; right.len()];
    for (at, name) in left.iter().enumerate() {
        if let Some(&partner) = right_exact.get(name)
            && !right_taken[partner]
        {
            left_partner[at] = Some(partner);
            right_taken[partner] = true;
        }
    }
    if left_partner.iter().any(Option::is_none) && right_taken.iter().any(|taken| !taken) {
        pair_folded(left, right, &mut left_partner, &mut right_taken);
    }

    let mut pairs: Vec<(Option<usize>, Option<usize>)> = left_partner
        .iter()
        .enumerate()
        .map(|(at, partner)| (Some(at), *partner))
        .collect();
    pairs.extend(
        right_taken
            .iter()
            .enumerate()
            .filter(|(_, taken)| !**taken)
            .map(|(at, _)| (None, Some(at))),
    );
    pairs
}

/// The folded pass over what the exact pass left: a key pairs only when exactly
/// one name on each side folds to it (counting the exactly paired names too, so a
/// folded key never guesses between two spellings).
fn pair_folded(left: &[&str], right: &[&str], left_partner: &mut [Option<usize>], right_taken: &mut [bool]) {
    let left_keys: Vec<Cow<'_, str>> = left.iter().map(|name| fold_name(name)).collect();
    let right_keys = unique_keys(right);
    let mut left_counts: HashMap<&str, u32> = HashMap::with_capacity(left.len());
    for key in &left_keys {
        *left_counts.entry(key.as_ref()).or_default() += 1;
    }
    for (at, key) in left_keys.iter().enumerate() {
        if left_partner[at].is_some() || left_counts.get(key.as_ref()) != Some(&1) {
            continue;
        }
        if let Some(Some(partner)) = right_keys.get(key.as_ref())
            && !right_taken[*partner]
        {
            left_partner[at] = Some(*partner);
            right_taken[*partner] = true;
        }
    }
}

/// Folded key → the one name folding to it, or `None` when two do.
fn unique_keys<'a>(names: &[&'a str]) -> HashMap<Cow<'a, str>, Option<usize>> {
    let mut keys: HashMap<Cow<'a, str>, Option<usize>> = HashMap::with_capacity(names.len());
    for (at, name) in names.iter().enumerate() {
        keys.entry(fold_name(name))
            .and_modify(|slot| *slot = None)
            .or_insert(Some(at));
    }
    keys
}

// ── One pair ─────────────────────────────────────────────────────────

/// What a pair of same-named entries is, per `options`. Two folders are `Equal`
/// (their content decides); a kind mismatch (file, folder, symlink) is
/// `TypeConflict`. Content compares files only: a symlink pair compares by date
/// and size there. [`classify`] judges two symlinks by their targets where the walk
/// read them; ⇧F2, which reads none, stays with this.
///
/// By date and size: the right time is shifted by `time_offset_secs`, then times
/// within `tolerance_secs` (or, with `ignore_hour_shift`, an hour ± the tolerance
/// apart) are the same, and the sizes decide `Equal` or `Differs`. Times further
/// apart name the newer side whatever the sizes. A time or size the rule needs and
/// doesn't have is `Unknown`, ❌ never a guess.
pub fn compare_files(left: &SyncNode, right: &SyncNode, options: &CompareOptions) -> Verdict {
    if left.kind != right.kind {
        return Verdict::TypeConflict;
    }
    if left.kind == NodeKind::Dir {
        return Verdict::Equal;
    }
    match options.by {
        CompareBy::SizeOnly => by_size(left, right, Verdict::Equal),
        CompareBy::Content if left.kind == NodeKind::File => by_size(left, right, Verdict::ContentPending),
        CompareBy::Content | CompareBy::DateAndSize => by_date_and_size(left, right, options),
    }
}

/// Two symlinks whose targets are known. What a link holds is its target, so the same one makes them
/// `Equal` whatever their dates: a copied link is dated when it was made, and never settled by date.
/// Different targets differ under every rule; by a rule that reads times, the later one is newer.
fn compare_links(
    (left, left_target): (&SyncNode, &OsStr),
    (right, right_target): (&SyncNode, &OsStr),
    options: &CompareOptions,
) -> Verdict {
    if left_target == right_target {
        return Verdict::Equal;
    }
    match row_time_order(Some(left), Some(right), options) {
        Some(Ordering::Greater) => Verdict::LeftNewer,
        Some(Ordering::Less) => Verdict::RightNewer,
        Some(Ordering::Equal) | None => Verdict::Differs,
    }
}

/// The pairs of symlinks facing each other, by the same pairing [`classify`] uses, for the walk to
/// read their targets. With no filter: typing one re-classifies the trees and reads nothing.
#[cfg(cmdr_host)]
pub(crate) fn link_pairs(left: &SyncTree, right: &SyncTree, options: &CompareOptions) -> Vec<(NodeId, NodeId)> {
    let is_link = |tree: &SyncTree, id: NodeId| tree.node(id).kind == NodeKind::Symlink;
    if !left.holds_links() || !right.holds_links() {
        return Vec::new();
    }
    let unfiltered = CompareOptions {
        filter: NameFilter::default(),
        ..options.clone()
    };
    classify(left, right, &unfiltered)
        .iter()
        .filter_map(|(_, row)| row.left.zip(row.right))
        .filter(|&(l, r)| is_link(left, l) && is_link(right, r))
        .collect()
}

fn by_size(left: &SyncNode, right: &SyncNode, same: Verdict) -> Verdict {
    match (left.size, right.size) {
        (Some(l), Some(r)) if l == r => same,
        (Some(_), Some(_)) => Verdict::Differs,
        _ => Verdict::Unknown,
    }
}

fn by_date_and_size(left: &SyncNode, right: &SyncNode, options: &CompareOptions) -> Verdict {
    match time_order(left, right, options) {
        None => Verdict::Unknown,
        Some(Ordering::Equal) => by_size(left, right, Verdict::Equal),
        Some(Ordering::Greater) => Verdict::LeftNewer,
        Some(Ordering::Less) => Verdict::RightNewer,
    }
}

/// How the left time compares to the right one by `options`' time rule: the right
/// shifted by `time_offset_secs`, then within `tolerance_secs` (or, with
/// `ignore_hour_shift`, an hour ± it) the same. `None` when either lacks a time.
fn time_order(left: &SyncNode, right: &SyncNode, options: &CompareOptions) -> Option<Ordering> {
    let (l, r) = (left.mtime?, right.mtime?);
    let gap = i128::from(l) - (i128::from(r) + i128::from(options.time_offset_secs));
    let tolerance = i128::from(options.tolerance_secs);
    let same_time = gap.abs() <= tolerance || (options.ignore_hour_shift && (gap.abs() - HOUR_SECS).abs() <= tolerance);
    Some(if same_time { Ordering::Equal } else { gap.cmp(&0) })
}

/// A row's [`SyncItem::time_order`]: two entries of one kind that isn't a folder,
/// compared by a rule that reads times.
fn row_time_order(left: Option<&SyncNode>, right: Option<&SyncNode>, options: &CompareOptions) -> Option<Ordering> {
    let (left, right) = (left?, right?);
    let files = left.kind == right.kind && left.kind != NodeKind::Dir;
    (files && options.by != CompareBy::SizeOnly)
        .then(|| time_order(left, right, options))
        .flatten()
}

// ── The name filter ──────────────────────────────────────────────────

/// [`NameFilter`]'s patterns, folded once: `*` is any run, `?` any one character,
/// case and Unicode form ignored, and `*.*` takes every name (Total Commander's
/// "all files", dot or not).
struct Patterns {
    include: Vec<Vec<char>>,
    exclude: Vec<Vec<char>>,
}

impl Patterns {
    fn of(filter: &NameFilter) -> Self {
        let compile = |patterns: &[String]| -> Vec<Vec<char>> {
            patterns
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .map(|p| if p == "*.*" { "*" } else { p })
                .map(|p| fold_name(p).chars().collect())
                .collect()
        };
        Self {
            include: compile(&filter.include),
            exclude: compile(&filter.exclude),
        }
    }

    fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    fn takes(&self, name: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        let name: Vec<char> = fold_name(name).chars().collect();
        let matches = |pattern: &Vec<char>| wildcard_match(pattern, &name);
        (self.include.is_empty() || self.include.iter().any(matches)) && !self.exclude.iter().any(matches)
    }
}

/// `*` / `?` matching, linear-ish: backtracks only to the last `*`.
fn wildcard_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

// ── Both trees ───────────────────────────────────────────────────────

/// One folder pair's children, being emitted.
struct Frame {
    /// The folder pair's row; `None` at the roots.
    owner: Option<ItemId>,
    pairs: Vec<FramePair>,
    next: usize,
    /// Every pair here is `Unknown` (a side's folder wasn't read).
    unknown: bool,
    /// Something under here is unknown or was left out, so replacing the owner
    /// (a type conflict) would delete what nobody saw.
    incomplete: bool,
}

struct FramePair {
    left: Option<NodeId>,
    right: Option<NodeId>,
    /// The side without a row may hold this very item where no path reaches it, so the row isn't
    /// known to be extra.
    unsure: bool,
}

struct Classifier<'a> {
    left: &'a SyncTree,
    right: &'a SyncTree,
    options: &'a CompareOptions,
    patterns: Patterns,
    pairs: SyncPairs,
}

/// Pairs both trees and gives every pair its verdict, in depth-first pre-order: a
/// folder row comes right before its subtree. Actions start `Nothing`; `plan`
/// fills them. With hidden entries included, Subfolders on, and no filter, every
/// entry of each tree but the roots lands in exactly one row.
///
/// Siblings come in the left listing's order, then the right-only ones in the
/// right's: a walk that wants a display order sorts each listing before
/// `add_children`.
pub fn classify(left: &SyncTree, right: &SyncTree, options: &CompareOptions) -> SyncPairs {
    let mut classifier = Classifier {
        left,
        right,
        options,
        patterns: Patterns::of(&options.filter),
        pairs: SyncPairs::new(),
    };
    classifier.run();
    classifier.pairs
}

impl Classifier<'_> {
    fn run(&mut self) {
        let root = NodeId::ROOT;
        let unknown =
            self.left.child_state(root) != ChildState::Read || self.right.child_state(root) != ChildState::Read;
        let mut stack = vec![self.frame(None, Some(root), Some(root), unknown)];
        while let Some(frame) = stack.last_mut() {
            let Some(&FramePair {
                left: l,
                right: r,
                unsure,
            }) = frame.pairs.get(frame.next)
            else {
                self.close(&mut stack);
                continue;
            };
            frame.next += 1;
            let (owner, unknown) = (frame.owner, frame.unknown || unsure);
            let descend_into = match self.emit(owner, l, r, unknown) {
                Emitted::LeftOut => {
                    frame.incomplete = true;
                    None
                }
                Emitted::Row { id, verdict, descend } => {
                    if verdict == Verdict::Unknown {
                        frame.incomplete = true;
                    }
                    descend.then_some((id, verdict == Verdict::Unknown))
                }
                Emitted::Full => return,
            };
            if let Some((id, unknown)) = descend_into {
                let child = self.frame(Some(id), l, r, unknown);
                stack.push(child);
            }
        }
    }

    fn close(&mut self, stack: &mut Vec<Frame>) {
        let Some(done) = stack.pop() else {
            return;
        };
        if !done.incomplete {
            return;
        }
        if let Some(parent) = stack.last_mut() {
            parent.incomplete = true;
        }
        if let Some(owner) = done.owner
            && self.pairs.get(owner).verdict == Verdict::TypeConflict
        {
            self.mark_unknown_from(owner);
        }
    }

    /// Makes `owner` and every row after it (its subtree: the frame just closed)
    /// `Unknown`.
    fn mark_unknown_from(&mut self, owner: ItemId) {
        let ids: Vec<ItemId> = self.pairs.iter().skip(owner.index()).map(|(id, _)| id).collect();
        for id in ids {
            self.pairs.get_mut(id).verdict = Verdict::Unknown;
        }
    }

    /// The children of a folder pair (either side may be absent or not a folder),
    /// paired by name.
    fn frame(&self, owner: Option<ItemId>, l: Option<NodeId>, r: Option<NodeId>, unknown: bool) -> Frame {
        let listed = |tree: &SyncTree, node: Option<NodeId>| -> Vec<NodeId> {
            match node {
                Some(id) if tree.node(id).kind == NodeKind::Dir => tree.children(id).collect(),
                _ => Vec::new(),
            }
        };
        let left_ids = listed(self.left, l);
        let right_ids = listed(self.right, r);
        // An item no path reaches pairs with nothing, ❌ not even in the folded pass: counted there,
        // it would leave the file its name does open unpaired, for a mirror to delete. What the
        // other side has left under its name may be its copy, so that isn't known to be extra.
        let (left_ids, left_unreached): (Vec<_>, Vec<_>) =
            left_ids.into_iter().partition(|&id| !self.left.unreached(id));
        let (right_ids, right_unreached): (Vec<_>, Vec<_>) =
            right_ids.into_iter().partition(|&id| !self.right.unreached(id));
        let left_names: Vec<&str> = left_ids.iter().map(|&id| self.left.node(id).name.as_str()).collect();
        let right_names: Vec<&str> = right_ids.iter().map(|&id| self.right.node(id).name.as_str()).collect();
        let (left_keys, right_keys) = (
            unreached_keys(self.left, &left_unreached),
            unreached_keys(self.right, &right_unreached),
        );
        // Asked of a folder the side does list: below one it doesn't, everything is unknown already.
        let cut_off = |tree: &SyncTree, node: Option<NodeId>| {
            tree.may_hold_more() && node.is_some_and(|id| tree.node(id).kind == NodeKind::Dir)
        };
        let (left_cut, right_cut) = (cut_off(self.left, l), cut_off(self.right, r));
        let pairs = pair_names(&left_names, &right_names)
            .into_iter()
            .map(|(li, ri)| FramePair {
                left: li.map(|i| left_ids[i]),
                right: ri.map(|i| right_ids[i]),
                unsure: match (li, ri) {
                    (Some(li), None) => right_cut || holds_name(&right_keys, left_names[li]),
                    (None, Some(ri)) => left_cut || holds_name(&left_keys, right_names[ri]),
                    _ => false,
                },
            })
            .chain(left_unreached.into_iter().map(|id| FramePair {
                left: Some(id),
                right: None,
                unsure: true,
            }))
            .chain(right_unreached.into_iter().map(|id| FramePair {
                left: None,
                right: Some(id),
                unsure: true,
            }))
            .collect();
        // A folder holding entries the walk left out holds more than its rows: a
        // conflict over it can't be replaced as a whole.
        let left_out = |tree: &SyncTree, node: Option<NodeId>| {
            node.is_some_and(|id| tree.node(id).kind == NodeKind::Dir && tree.left_out(id))
        };
        Frame {
            owner,
            pairs,
            next: 0,
            unknown,
            incomplete: left_out(self.left, l) || left_out(self.right, r) || left_cut || right_cut,
        }
    }

    fn emit(&mut self, owner: Option<ItemId>, l: Option<NodeId>, r: Option<NodeId>, unknown: bool) -> Emitted {
        let left_node = l.map(|id| self.left.node(id));
        let right_node = r.map(|id| self.right.node(id));
        let Some(name) = left_node.or(right_node).map(|node| node.name.as_str()) else {
            return Emitted::LeftOut;
        };
        let any_dir = [left_node, right_node]
            .iter()
            .flatten()
            .any(|n| n.kind == NodeKind::Dir);
        let left_out = (!self.options.include_hidden && is_hidden_by_name(name))
            || (any_dir && !self.options.subfolders)
            || (!any_dir && !self.patterns.takes(name));
        if left_out {
            return Emitted::LeftOut;
        }
        let verdict = if unknown { Verdict::Unknown } else { self.verdict(l, r) };
        let item = SyncItem {
            parent: owner,
            left: l,
            right: r,
            verdict,
            time_order: row_time_order(left_node, right_node, self.options),
            default_action: PlanAction::Nothing,
            action: PlanAction::Nothing,
        };
        match self.pairs.push(item) {
            Ok(id) => Emitted::Row {
                id,
                verdict,
                descend: any_dir,
            },
            Err(_) => Emitted::Full,
        }
    }

    /// A pair's verdict when the folders above it were read on both sides.
    fn verdict(&self, l: Option<NodeId>, r: Option<NodeId>) -> Verdict {
        let read = |tree: &SyncTree, id: NodeId| {
            tree.node(id).kind != NodeKind::Dir || tree.child_state(id) == ChildState::Read
        };
        let verdict = match (l, r) {
            (Some(l), Some(r)) => {
                let (left, right) = (self.left.node(l), self.right.node(r));
                match (self.left.link_target(l), self.right.link_target(r)) {
                    (Some(l), Some(r)) => compare_links((left, l), (right, r), self.options),
                    _ => compare_files(left, right, self.options),
                }
            }
            (Some(_), None) => Verdict::LeftOnly,
            (None, Some(_)) => Verdict::RightOnly,
            (None, None) => Verdict::Unknown,
        };
        let both_read = l.is_none_or(|id| read(self.left, id)) && r.is_none_or(|id| read(self.right, id));
        if both_read { verdict } else { Verdict::Unknown }
    }
}

/// The names of `ids` as [`holds_name`] looks them up. Nothing, for the ordinary folder.
fn unreached_keys(tree: &SyncTree, ids: &[NodeId]) -> HashSet<String> {
    (ids.iter()).map(|&id| one_key(&tree.node(id).name)).collect()
}

/// Whether `name` could be one of `keys`, in any case and Unicode form.
fn holds_name(keys: &HashSet<String>, name: &str) -> bool {
    !keys.is_empty() && keys.contains(&one_key(name))
}

/// `name`'s folded key, whichever alphabet its volume spells names in.
fn one_key(name: &str) -> String {
    fold_name(&respelled_text(name, Namer::Bytes)).into_owned()
}

enum Emitted {
    Row {
        id: ItemId,
        verdict: Verdict,
        descend: bool,
    },
    LeftOut,
    /// The rows hit `u32::MAX`; the classification stops there.
    Full,
}

// ── The content pass ─────────────────────────────────────────────────

/// Settles one `ContentPending` row with what the content pass found: `Same` is
/// `Equal`, `Differs` is `Differs`, and an unreadable side is `Unknown`. The row's
/// `default_action` follows `mode`, and so does its `action` unless the user
/// changed it. Returns whether the row was pending (any other row is left alone).
pub fn apply_content(pairs: &mut SyncPairs, mode: SyncMode, item: ItemId, outcome: ContentOutcome) -> bool {
    let row = pairs.get_mut(item);
    if row.verdict != Verdict::ContentPending {
        return false;
    }
    row.verdict = match outcome {
        ContentOutcome::Same => Verdict::Equal,
        ContentOutcome::Differs => Verdict::Differs,
        ContentOutcome::Unreadable(_) => Verdict::Unknown,
    };
    let untouched = row.action == row.default_action;
    row.default_action = default_action(mode, row);
    if untouched {
        row.action = row.default_action;
    }
    true
}
