//! An archive row's entries, all from the archive's cached index: one page of a folder's
//! children, or with `find` one page of the entries below it whose NAMES match, at any depth.
//! Nothing is opened, extracted, or read, so an archive inside the archive counts by its own
//! name only.
//!
//! The matches sit in their own field, `nameMatches`, ❌ never in `find`, which is where a text
//! row's matching lines go: a model that mixed the two up would claim a file's CONTENTS mention
//! something only its name does.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_archive::{ArchiveIndex, ArchiveNode};
use cmdr_fs::name_fold::every_form;
use serde::Serialize;

use super::spoken_modified;
use crate::file_viewer::Matcher;
use crate::search::format_size;
use crate::tools::fit_to_result_budget;

/// The most entries one archive row carries, listed or matched by name. Past it the row says
/// `truncated`, and the model resumes with `offset` + `returned`.
pub(crate) const MAX_ARCHIVE_ENTRIES: usize = 200;

/// The longest name or path an entry carries, in characters. Longer than a path macOS or
/// Linux opens (1,024 and 4,096 bytes), so a real entry comes whole, while an archive may record a
/// name of any length: a page always holds at least one entry, and this is what keeps that one
/// inside a tool result.
const MAX_ENTRY_TEXT_CHARS: usize = 4_096;

// ── Result DTOs ─────────────────────────────────────────────────────────────

/// One immediate child of the listed directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub name: String,
    #[serde(flatten)]
    pub facts: EntryFacts,
}

/// What the archive's index says of an entry, whether it was listed or matched by name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryFacts {
    pub is_dir: bool,
    /// Uncompressed bytes. Absent for a directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_human: Option<String>,
    /// RFC 3339 seconds in the user's zone with its offset, when the archive recorded
    /// one (a directory implied by a deeper entry's path has none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_human: Option<String>,
    /// `true` when the entry needs a password to extract; the tool has none, so such a
    /// path answers `unreadable { encrypted }`.
    #[serde(skip_serializing_if = "super::super::is_false")]
    pub encrypted: bool,
    /// `true` when the name or path beside this was cut at [`MAX_ENTRY_TEXT_CHARS`] (`…` marks
    /// it), so it no longer names the entry.
    #[serde(skip_serializing_if = "super::super::is_false")]
    pub name_cut: bool,
}

impl EntryFacts {
    /// `text`, the node's name or path, as the row carries it, and the facts beside it.
    fn beside(text: &str, node: &ArchiveNode) -> (String, Self) {
        let (text, name_cut) = match text.char_indices().nth(MAX_ENTRY_TEXT_CHARS) {
            Some((cut, _)) => (format!("{}…", &text[..cut]), true),
            None => (text.to_string(), false),
        };
        let size = if node.is_dir { None } else { node.size };
        let (modified, modified_human) = spoken_modified(unix_secs(node.modified));
        let facts = Self {
            is_dir: node.is_dir,
            size,
            size_human: size.map(format_size),
            modified,
            modified_human,
            encrypted: node.encrypted,
            name_cut,
        };
        (text, facts)
    }
}

/// One page of an archive row's entries, and the counts to resume from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryPage<T> {
    pub entries: Vec<T>,
    /// All there are, this page or not.
    pub total: usize,
    /// How many `entries` holds.
    pub returned: usize,
    /// Where this page started: resume with `offset` + `returned`.
    #[serde(skip_serializing_if = "is_zero")]
    pub offset: usize,
    /// More follow this page.
    pub truncated: bool,
}

impl<T: Serialize> EntryPage<T> {
    /// The page that starts at `offset`, from the entries there: as many as fit one tool
    /// result, since 200 long paths don't.
    pub(super) fn fitted(window: Vec<T>, total: usize, offset: usize) -> Self {
        let entries = fit_to_result_budget(window).items;
        Self {
            total,
            returned: entries.len(),
            offset,
            truncated: offset.saturating_add(entries.len()) < total,
            entries,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What an archive row holds of its entries: the folder's children, or with `find` the names
/// that match below it. Untagged and flattened, so each is its own field on the row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum ArchiveEntries {
    /// Immediate children: directories first, then names case-insensitively, as the pane
    /// lists them.
    Listing(EntryPage<ArchiveEntry>),
    Matching {
        name_matches: NameMatches,
    },
}

/// One entry whose own name matched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameMatch {
    /// `/`-separated from the archive's root, whichever folder was searched, so the archive's
    /// path plus this one is a path to ask about next.
    pub path: String,
    #[serde(flatten)]
    pub facts: EntryFacts,
}

/// The entries below the searched folder whose names match `find`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NameMatches {
    #[serde(flatten)]
    pub page: EntryPage<NameMatch>,
    /// `true` when the path's deadline stopped the walk: `total` is then a floor.
    #[serde(skip_serializing_if = "super::super::is_false")]
    pub scan_incomplete: bool,
}

// ── Building a page ─────────────────────────────────────────────────────────

/// The page of a directory's `children` that starts at `offset`. Pure.
pub(super) fn listing(children: &[ArchiveNode], offset: usize) -> EntryPage<ArchiveEntry> {
    let window = children
        .iter()
        .skip(offset)
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|node| {
            let (name, facts) = EntryFacts::beside(&node.name, node);
            ArchiveEntry { name, facts }
        })
        .collect();
    EntryPage::fitted(window, children.len(), offset)
}

/// A node's mtime as Unix seconds; a pre-1970 stamp is dropped rather than wrapped, as
/// the pane's `FileEntry` does.
pub(super) fn unix_secs(modified: Option<i64>) -> Option<u64> {
    modified.and_then(|secs| u64::try_from(secs).ok())
}

/// Every entry below `inner`, at any depth, in a stable order: a folder's children as the pane
/// lists them, then each subfolder's. Answers `Break` when `visit` stopped it.
pub(super) fn walk_below(
    index: &ArchiveIndex,
    inner: &str,
    mut visit: impl FnMut(&ArchiveNode) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut stack = vec![inner.to_string()];
    while let Some(dir) = stack.pop() {
        let children = index.list(&dir).unwrap_or_default();
        for node in &children {
            visit(node)?;
        }
        // Reversed, so the first subfolder is walked first.
        stack.extend(
            children
                .into_iter()
                .rev()
                .filter(|node| node.is_dir)
                .map(|node| node.path),
        );
    }
    ControlFlow::Continue(())
}

/// The page of entries below `inner` whose own name `matcher` matches, from the `offset`th
/// match on. Counts every match, so `total` holds past the page.
pub(super) fn name_matches(
    index: &ArchiveIndex,
    inner: &str,
    matcher: &Matcher,
    offset: usize,
    cancel: &AtomicBool,
) -> NameMatches {
    let mut total = 0;
    let mut window = Vec::new();
    let walked = walk_below(index, inner, |node| {
        if cancel.load(Ordering::Relaxed) {
            return ControlFlow::Break(());
        }
        if name_hits(matcher, &node.name) {
            if total >= offset && window.len() < MAX_ARCHIVE_ENTRIES {
                let (path, facts) = EntryFacts::beside(&node.path, node);
                window.push(NameMatch { path, facts });
            }
            total += 1;
        }
        ControlFlow::Continue(())
    });
    NameMatches {
        page: EntryPage::fitted(window, total, offset),
        scan_incomplete: walked.is_break(),
    }
}

/// Whether `matcher` matches `name` as the archive stores it, composed, or decomposed: a Mac's
/// archive may spell `é` as two characters where a typed query has one, and a name copied off a share
/// is the other way around. Either would report a wrong zero.
fn name_hits(matcher: &Matcher, name: &str) -> bool {
    every_form(name).iter().any(|form| {
        let mut hit = false;
        matcher.find_matches(form, |_, _| {
            hit = true;
            ControlFlow::Break(())
        });
        hit
    })
}
