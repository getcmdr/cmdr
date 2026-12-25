//! Quick filter: setting what a pane narrows its rows to while the user types or picks
//! tags, and carrying its cursor and selection into the new row space. What a filter
//! matches is `row_filter.rs`'s; this module is the pane setting.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::Inner;
use crate::ListingLookupError;
use crate::cached_listing::CachedListing;
use crate::listing_id::ListingId;
use crate::name_filter::NameFilter;
use crate::operations::PaneMarks;
use crate::pane_selection::PaneSelection;
use crate::row_filter::RowFilter;
use cmdr_fs::finder_tags::tag_key;

/// What a pane filters by, as its host parsed it: a row needs the name AND any of the tags.
// DEFAULT-OK: the empty filter shows every row, which is what an unfiltered pane does.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PaneFilter {
    /// The name pattern (`name_filter.rs`). Empty matches every name.
    pub name: String,
    /// Tag names, in any case or Unicode form. A name no shown row carries is ignored and comes
    /// back in `NameFilterResult::unknown_tags`, so a tag still being typed hides nothing.
    pub tags: Vec<String>,
    /// The name to filter by when `name` matches nothing: `name` without a last word that is
    /// the start of `tag:`, so typing `tag:` works where no file name holds those letters.
    pub name_fallback: Option<String>,
}

/// What a quick-filter change does with a filter that matches no row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnNoMatch {
    /// Refuse it and keep the previous filter (`accepted: false`): Total
    /// Commander's rule that typing only ever narrows down to the last match.
    Refuse,
    /// Apply it, and the pane shows no rows.
    Apply,
}

/// Where the pane's cursor and selection land after a quick-filter change, in
/// the new row space.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NameFilterResult {
    /// Whether the listing took the new filter. `false` only when the caller
    /// asked to refuse a filter nothing matches: the listing then keeps its
    /// previous filter, and the rest of this answer describes that one.
    pub accepted: bool,
    /// How many rows the pane shows under the new filter.
    pub total_count: usize,
    /// How many hidden items matching the filter revealing hidden files would
    /// add, counted only when `total_count` is zero (`CachedListing::hidden_count`).
    pub hidden_count: usize,
    /// The row of the file that was under the cursor, or `None` when the new
    /// filter leaves it out (or no file was given).
    pub new_cursor_index: Option<usize>,
    /// The rows of the previously selected files the new filter still shows. A
    /// selected file the filter leaves out drops out of the selection, so no
    /// operation ever acts on a row the user can't see.
    pub new_selected_indices: Vec<usize>,
    /// The diff sequence the new row space starts at, when the filter changed. Every
    /// `directory-diff` numbered up to it describes the old rows: the pane takes it
    /// as its last applied sequence and skips them. `None` when nothing changed.
    pub sequence: Option<u64>,
    /// The tags asked for that no row of the pane carries, as they were asked for. The
    /// listing filters by the others.
    pub unknown_tags: Vec<String>,
    /// Whether `name` matched nothing, so the listing filters by `name_fallback`.
    pub used_fallback: bool,
}

/// A [`PaneFilter`] as one listing takes it.
struct Resolved {
    filter: Option<RowFilter>,
    unknown_tags: Vec<String>,
    used_fallback: bool,
}

/// Drops the tags no row carries from `asked`, and falls back to its shorter name when the whole
/// one matches nothing. A tag the listing already filters by counts as known, so a pane whose last
/// file with it lost it keeps filtering rather than showing every row at the next keystroke.
fn resolve(listing: &CachedListing, include_hidden: bool, asked: &PaneFilter) -> Resolved {
    let mut wanted: HashMap<String, bool> = asked
        .tags
        .iter()
        .map(|name| tag_key(name).into_owned())
        .map(|key| {
            let is_on = listing.row_filter().is_some_and(|filter| filter.asks_for(&key));
            (key, is_on)
        })
        .collect();
    if wanted.values().any(|is_known| !is_known) {
        for entry in listing.entries().iter().filter(|entry| !entry.tags.is_empty()) {
            if !listing.shows_with_filter(entry, include_hidden, None) {
                continue;
            }
            for tag in &entry.tags {
                if let Some(is_known) = wanted.get_mut(&*tag_key(&tag.name)) {
                    *is_known = true;
                }
            }
        }
    }
    let unknown_tags = asked
        .tags
        .iter()
        .filter(|name| wanted.get(&*tag_key(name)) == Some(&false))
        .cloned()
        .collect();
    let keys: Vec<String> = wanted
        .into_iter()
        .filter_map(|(key, known)| known.then_some(key))
        .collect();
    let by_name = |name: &str| RowFilter::new(NameFilter::new(name), keys.clone());

    let whole = by_name(&asked.name);
    let shorter = asked
        .name_fallback
        .as_deref()
        .filter(|_| !matches_any(listing, include_hidden, whole.as_ref()));
    Resolved {
        used_fallback: shorter.is_some(),
        filter: shorter.map_or(whole, by_name),
        unknown_tags,
    }
}

/// Whether the pane would show any row under `filter`. Asked of every entry, not of the current
/// rows: a new filter needn't narrow the old one, so a row the old one hides may be its only match.
fn matches_any(listing: &CachedListing, include_hidden: bool, filter: Option<&RowFilter>) -> bool {
    listing
        .entries()
        .iter()
        .any(|entry| listing.shows_with_filter(entry, include_hidden, filter))
}

impl Inner {
    /// Sets (or, with an empty filter, clears) the pane's quick filter,
    /// and carries the cursor and selection into the new row space, all under ONE
    /// write lock so no diff or read can land between the old row space and the new.
    ///
    /// With `OnNoMatch::Refuse`, a filter that matches no row is refused and the old
    /// filter stays (`accepted: false`): Total Commander's rule that typing only
    /// ever narrows down to the last match, never past it. Deciding it here, under
    /// the same lock, is what makes the refusal exact; the frontend can't know the
    /// count before asking. It's decided last, on what [`resolve`] made of the request.
    ///
    /// Superseded pending transitions are dropped under the cache write lock, before
    /// a watcher can publish a transition in the new row space.
    #[cfg(test)]
    pub(crate) fn set_listing_name_filter(
        self: &std::sync::Arc<Self>,
        listing_id: &ListingId,
        pattern: Option<&str>,
        include_hidden: bool,
        cursor_filename: Option<&str>,
        selected_indices: &[usize],
        refuse_empty: bool,
    ) -> Result<NameFilterResult, ListingLookupError> {
        self.set_listing_name_filter_inner(
            listing_id,
            &PaneFilter {
                name: pattern.unwrap_or_default().to_string(),
                ..PaneFilter::default()
            },
            include_hidden,
            PaneMarks {
                cursor_filename,
                selection: Some(&PaneSelection::rows(selected_indices.iter().copied())),
            },
            if refuse_empty {
                OnNoMatch::Refuse
            } else {
                OnNoMatch::Apply
            },
            None,
            #[cfg(test)]
            || {},
        )
    }

    pub(crate) fn set_listing_name_filter_guarded(
        self: &std::sync::Arc<Self>,
        listing_id: &ListingId,
        filter: &PaneFilter,
        include_hidden: bool,
        marks: PaneMarks<'_>,
        on_no_match: OnNoMatch,
        expected_sequence: Option<u64>,
    ) -> Result<NameFilterResult, ListingLookupError> {
        self.set_listing_name_filter_inner(
            listing_id,
            filter,
            include_hidden,
            marks,
            on_no_match,
            expected_sequence,
            #[cfg(test)]
            || {},
        )
    }

    #[cfg_attr(
        test,
        allow(clippy::too_many_arguments, reason = "the test hook is the one argument over")
    )]
    pub(crate) fn set_listing_name_filter_inner(
        self: &std::sync::Arc<Self>,
        listing_id: &ListingId,
        filter: &PaneFilter,
        include_hidden: bool,
        marks: PaneMarks<'_>,
        on_no_match: OnNoMatch,
        expected_sequence: Option<u64>,
        #[cfg(test)] after_unlock: impl FnOnce(),
    ) -> Result<NameFilterResult, ListingLookupError> {
        let visibility = self.scratch_visibility();
        let tags_decide;
        let result = {
            let mut cache = self.write_cache();
            let (listing, publish) = cache
                .get_mut(listing_id)
                .ok_or_else(|| ListingLookupError::gone(listing_id))?;
            listing.reconcile_scratch(listing_id, visibility, &publish);
            super::operations::check_expected(listing_id, listing, expected_sequence)?;
            if expected_sequence.is_some() && listing.include_hidden() != include_hidden {
                return Err(ListingLookupError::changed(listing_id));
            }
            listing.touch();

            // By name: the filter change can show rows the pane didn't, so the selection
            // can't travel as a range here.
            let selected_names: Vec<String> = {
                let rows = listing.rows(include_hidden);
                let name_at = |row: usize| rows.get(row).map(|entry| entry.listed_name().into_owned());
                match marks.selection {
                    None => Vec::new(),
                    Some(PaneSelection::Rows { indices }) => indices.iter().filter_map(|&row| name_at(row)).collect(),
                    Some(range) => range.iter_within(0, rows.len()).filter_map(name_at).collect(),
                }
            };

            let previous = listing.row_filter().cloned();
            let resolved = resolve(listing, include_hidden, filter);
            let next = resolved.filter;
            let refused = on_no_match == OnNoMatch::Refuse
                && next.is_some()
                && next != previous
                && !matches_any(listing, include_hidden, next.as_ref());
            let changed = !refused && listing.set_row_filter(next);
            tags_decide = previous.as_ref().is_some_and(RowFilter::has_tags) || listing.filters_by_tag();
            // Under the write lock, so no diff can be sequenced between the switch and this.
            let sequence = if changed {
                let sequence = listing.advance_sequence();
                publish.drop_pending(listing_id);
                Some(sequence)
            } else {
                expected_sequence
            };

            let total_count = listing.rows(include_hidden).len();
            let hidden_count = listing.report_hidden_count(include_hidden, total_count);
            let rows = listing.rows(include_hidden);
            let names_to_rows: HashMap<std::borrow::Cow<'_, str>, usize> = rows
                .iter()
                .enumerate()
                .map(|(row, entry)| (entry.listed_name(), row))
                .collect();
            NameFilterResult {
                accepted: !refused,
                total_count,
                hidden_count,
                new_cursor_index: marks.cursor_filename.and_then(|name| names_to_rows.get(name).copied()),
                new_selected_indices: selected_names
                    .iter()
                    .filter_map(|name| names_to_rows.get(name.as_str()).copied())
                    .collect(),
                sequence,
                unknown_tags: resolved.unknown_tags,
                used_fallback: resolved.used_fallback,
            }
        };
        if tags_decide {
            // A tag filter wants the listing's tags whatever the pane says, and clearing one can
            // end that (`fact_sweep.rs`).
            self.replan_tag_sweep(listing_id);
        }
        #[cfg(test)]
        after_unlock();
        Ok(result)
    }
}
