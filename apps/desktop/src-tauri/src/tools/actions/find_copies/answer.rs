//! What `find_copies` answers: a row per file asked about, and what the volumes behind the rows can
//! vouch for. The work is `../find_copies.rs`'s.

use cmdr_agent_tools::{IndexReads as _, IndexVolumeFact};
use serde::Serialize;
use serde_json::Value;

use super::super::{ToolError, ToolResult, fit_to_result_budget};
use super::distinct::CopyRow;
use super::{Area, NotSearched};
use crate::location::Location;
use crate::location::miss::LocationMissResult;
use crate::location::resolve::LocationInput;
use crate::tools::hosted::index_reads::AppIndexReads;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FileAnswer {
    /// The file as asked.
    pub(super) file: LocationInput,
    /// `checked`, `empty` (no bytes to prove: every empty file matches), `notAFile`,
    /// `unreadable`, `notReached` (the budget ran out first), or `miss`.
    pub(super) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) miss: Option<LocationMissResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) location: Option<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) size: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) size_human: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) copies: Option<Vec<CopyRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) copy_count: Option<usize>,
    /// The file itself at another path, so no copy: a hard link, or the share's other address.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) same_file: Vec<Location>,
    /// The file itself or a copy: nothing tells which, so it proves nothing.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) maybe_same_file: Vec<Location>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) same_size_different: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unreadable: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) not_checked: Option<u64>,
}

impl FileAnswer {
    pub(super) fn with_status(file: &LocationInput, status: &'static str) -> Self {
        Self {
            file: file.clone(),
            status,
            miss: None,
            location: None,
            size: None,
            size_human: None,
            copies: None,
            copy_count: None,
            same_file: Vec::new(),
            maybe_same_file: Vec::new(),
            same_size_different: None,
            unreadable: None,
            not_checked: None,
        }
    }
}

/// How an area's index stood when the call searched it.
pub(super) struct Standing {
    pub(super) index: IndexVolumeFact,
    pub(super) unresolved: Vec<String>,
}

impl Standing {
    pub(super) fn now(area: &Area) -> Self {
        Self {
            index: AppIndexReads.volume_status(&area.index_volume_id),
            unresolved: Vec::new(),
        }
    }

    /// Takes in how the index stands before another search. The worst one stays: a rescan that
    /// ends mid-call doesn't vouch for the searches before it.
    pub(super) fn before_a_search(&mut self, area: &Area, now: IndexVolumeFact) {
        if self.index.vouches_for(area.include_paths.as_deref()) {
            self.index = now;
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SearchedVolume<'a> {
    volume_id: &'a str,
    name: &'a str,
    /// `list_dir`'s own block for this index.
    coverage: Value,
    /// Scope folders the index doesn't hold, so nothing looked in them.
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    unresolved_scopes: &'a [String],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Answer<'a> {
    results: Vec<FileAnswer>,
    total: usize,
    returned: usize,
    truncated: bool,
    searched: Vec<SearchedVolume<'a>>,
    not_searched: Vec<NotSearched>,
    /// Said when a file has no copies and an index searched can't vouch for that.
    #[serde(skip_serializing_if = "Option::is_none")]
    caveat: Option<String>,
    /// Why some candidates are `notChecked`: `timeBudget`, `byteBudget`, or `cancelled`.
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<&'static str>,
}

/// The call's answer: the rows, and what the volumes behind them can vouch for.
pub(super) fn shape(
    results: Vec<FileAnswer>,
    areas: &[Area],
    standings: &[Standing],
    skipped: &[(usize, &'static str)],
    mut not_searched: Vec<NotSearched>,
    stopped: Option<&'static str>,
) -> ToolResult {
    let mut searched = Vec::new();
    let mut unsure: Vec<&str> = Vec::new();
    for (at, (area, standing)) in areas.iter().zip(standings).enumerate() {
        if let Some(&(_, reason)) = skipped.iter().find(|(i, _)| *i == at) {
            not_searched.push(NotSearched {
                volume_id: area.index_volume_id.clone(),
                name: area.name.clone(),
                reason,
            });
        } else {
            let coverage = serde_json::to_value(
                standing
                    .index
                    .coverage(standing.unresolved.is_empty(), area.include_paths.as_deref()),
            )
            .map_err(|e| ToolError::internal(e.to_string()))?;
            if coverage["authoritative"] != true {
                unsure.push(&area.name);
            }
            searched.push(SearchedVolume {
                volume_id: &area.index_volume_id,
                name: &area.name,
                coverage,
                unresolved_scopes: &standing.unresolved,
            });
        }
    }
    let none_found = results.iter().any(|row| row.copy_count == Some(0));
    let caveat = (none_found && !unsure.is_empty()).then(|| {
        format!(
            "No copies found isn't proof there are none: the index of {} may be missing files (see its coverage). Check the folder you'd expect a copy in, or say it's unproven.",
            unsure.join(", ")
        )
    });
    let fitted = fit_to_result_budget(results);
    let answer = Answer {
        total: fitted.total,
        returned: fitted.items.len(),
        truncated: fitted.truncated,
        results: fitted.items,
        searched,
        not_searched,
        caveat,
        stopped,
    };
    serde_json::to_value(answer).map_err(|e| ToolError::internal(e.to_string()))
}
