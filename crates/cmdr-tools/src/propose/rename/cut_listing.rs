//! Counts rename plans built while the thread's latest `list_pane_files` was cut.
//!
//! A big folder's listing stops at a page, and the system prompt requires the reply to say
//! it looked at N of M items. Nothing checks that the model obeyed, and a user who believes
//! every file was renamed when only the first page was is the failure. Refusing such a plan
//! is the fix, but only if models actually misstate coverage, so this counts first: one
//! `rename_plan_from_cut_listing` event per staged plan whose folder the model last saw cut.
//!
//! The plan is compared against the listing's NUMBERS, never against what the reply says:
//! reading the model's prose for a coverage claim is string matching that breaks on a
//! paraphrase or another language.
//!
//! ❌ Every property is a bucket or a categorical token. The folder path stays in memory
//! here to match a plan to its listing and never reaches the event.

use cmdr_fs::app_path::PathArithmetic;
use std::collections::HashMap;
use std::sync::Mutex;

use serde::Deserialize;
use tauri::{AppHandle, Manager, Runtime};

use super::store::RenameProposalSnapshot;
use crate::AgentToolResult;
use crate::from_app::{PlanFromCutListing, from_app};
use crate::propose::evidence::EvidenceScope;
use cmdr_fs::app_path::app_text::read_on_volume;
use cmdr_fs::ignore_poison::IgnorePoison;

/// The latest `list_pane_files` answer each chat thread was handed. Process-local: a plan
/// staged after a restart has no listing to compare with and counts nothing.
#[derive(Default)]
pub struct PaneListingCuts {
    latest: Mutex<HashMap<i64, ListingSeen>>,
}

/// What this counter reads off a `list_pane_files` result, by their wire names.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct ListingSeen {
    location: SeenFolder,
    total: usize,
    returned: usize,
}

/// The listed folder's half of its `location`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
struct SeenFolder {
    path: String,
}

impl PaneListingCuts {
    /// Remember what one `list_pane_files` result told the model. A problem result carries
    /// no listing and leaves the previous one standing; an elided one never reached the model.
    pub(crate) fn note_listing(&self, scope: EvidenceScope, result: &AgentToolResult) {
        let Some(thread) = scope.conversation_id() else {
            return;
        };
        if result.elided {
            return;
        }
        let Ok(seen) = ListingSeen::deserialize(&result.content) else {
            return;
        };
        self.latest.lock_ignore_poison().insert(thread, seen);
    }

    /// What to count when `plan` was built from a listing the thread saw cut, or
    /// `None` when there's nothing to count.
    fn cut_plan(&self, scope: EvidenceScope, plan: &RenameProposalSnapshot) -> Option<PlanFromCutListing> {
        let thread = scope.conversation_id()?;
        let seen = self.latest.lock_ignore_poison().get(&thread).cloned()?;
        if seen.returned >= seen.total {
            return None;
        }
        let folder = read_on_volume(&seen.location.path).ok()?;
        let rows = plan
            .rows
            .iter()
            .filter(|row| read_on_volume(&row.source_path).is_ok_and(|source| source.parent() == Some(&*folder)))
            .count();
        if rows == 0 {
            return None;
        }
        Some(PlanFromCutListing {
            rows,
            listing_returned: seen.returned,
            listing_total: seen.total,
            coverage: coverage_token(rows, &seen),
        })
    }
}

/// How the plan's row count in the listed folder compares with what the listing showed and
/// what the folder holds. `matches_total` is the case a refusal would target: a row for
/// every file, from a listing that showed fewer. Buckets alone can't say this (200 and 250
/// share one), which is why it's its own token.
fn coverage_token(rows: usize, seen: &ListingSeen) -> &'static str {
    if rows <= seen.returned {
        "within_returned"
    } else if rows < seen.total {
        "beyond_returned"
    } else if rows == seen.total {
        "matches_total"
    } else {
        "beyond_total"
    }
}

/// Record what a `list_pane_files` result handed the model. Called by the agent dispatcher.
pub fn note_pane_listing<R: Runtime>(app: &AppHandle<R>, scope: EvidenceScope, result: &AgentToolResult) {
    if let Some(cuts) = app.try_state::<PaneListingCuts>() {
        cuts.note_listing(scope, result);
    }
}

/// Count a staged plan if the folder it renames was last listed cut.
pub(super) fn count_plan_from_cut_listing<R: Runtime>(
    app: &AppHandle<R>,
    scope: EvidenceScope,
    plan: &RenameProposalSnapshot,
) {
    let Some(cuts) = app.try_state::<PaneListingCuts>() else {
        return;
    };
    if let Some(cut) = cuts.cut_plan(scope, plan) {
        (from_app().renames.note_plan_from_cut_listing)(cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::propose::evidence::{EvidenceSource, RenameEvidence};
    use crate::propose::rename::RenameProposalRowSnapshot;
    use cmdr_fs::volume::root_volume_id;
    use serde_json::json;

    const THREAD: EvidenceScope = EvidenceScope::Thread(7);

    fn listing(path: &str, total: usize, returned: usize) -> AgentToolResult {
        AgentToolResult {
            call_id: "list-1".to_string(),
            content: json!({
                "pane": "left",
                "location": { "volumeId": "root", "path": path },
                "scope": "folder",
                "total": total,
                "returned": returned,
                "truncated": total > returned,
                "entries": [],
            }),
            elided: false,
        }
    }

    fn plan(folder: &str, rows: usize) -> RenameProposalSnapshot {
        RenameProposalSnapshot {
            proposal_id: "proposal-1".to_string(),
            revision: 0,
            rows: (0..rows)
                .map(|i| RenameProposalRowSnapshot {
                    row_id: format!("row-{i}"),
                    source_name: format!("IMG_{i}.jpg"),
                    destination_name: format!("Photo {i}.jpg"),
                    source_path: format!("{folder}/IMG_{i}.jpg"),
                    volume_id: root_volume_id(),
                    evidence: RenameEvidence {
                        source: EvidenceSource::Filename,
                        detail: format!("IMG_{i}.jpg"),
                    },
                    coverage: None,
                })
                .collect(),
        }
    }

    fn cuts_after(result: &AgentToolResult) -> PaneListingCuts {
        let cuts = PaneListingCuts::default();
        cuts.note_listing(THREAD, result);
        cuts
    }

    #[test]
    fn a_plan_from_a_cut_listing_reports_how_its_rows_compare() {
        let cuts = cuts_after(&listing("/shots", 5_000, 200));

        let cut = cuts.cut_plan(THREAD, &plan("/shots", 150)).expect("counted");
        assert_eq!(
            cut,
            PlanFromCutListing {
                rows: 150,
                listing_returned: 200,
                listing_total: 5_000,
                coverage: "within_returned",
            }
        );

        let beyond = cuts.cut_plan(THREAD, &plan("/shots", 300)).expect("counted");
        assert_eq!(beyond.coverage, "beyond_returned");
    }

    /// The case step 2 would refuse: as many rows as the folder holds, from a listing that
    /// showed fewer.
    #[test]
    fn a_plan_with_a_row_for_every_file_is_its_own_token() {
        let cuts = cuts_after(&listing("/shots", 250, 200));

        let cut = cuts.cut_plan(THREAD, &plan("/shots", 250)).expect("counted");
        assert_eq!(cut.coverage, "matches_total");
    }

    #[test]
    fn a_whole_listing_counts_nothing() {
        let cuts = cuts_after(&listing("/shots", 40, 40));
        assert_eq!(cuts.cut_plan(THREAD, &plan("/shots", 40)), None);
    }

    #[test]
    fn a_plan_in_another_folder_counts_nothing() {
        let cuts = cuts_after(&listing("/shots", 5_000, 200));
        assert_eq!(cuts.cut_plan(THREAD, &plan("/elsewhere", 10)), None);
    }

    #[test]
    fn another_thread_or_no_thread_counts_nothing() {
        let cuts = cuts_after(&listing("/shots", 5_000, 200));
        let plan = plan("/shots", 10);
        assert_eq!(cuts.cut_plan(EvidenceScope::Thread(8), &plan), None);
        assert_eq!(cuts.cut_plan(EvidenceScope::NoThread, &plan), None);
    }

    /// The model saw only the latest listing it was handed, so that's the one a plan answers
    /// to; a later problem result is no listing and leaves it standing.
    #[test]
    fn the_latest_listing_wins_and_a_problem_result_does_not_erase_it() {
        let cuts = cuts_after(&listing("/shots", 5_000, 200));
        cuts.note_listing(THREAD, &listing("/shots", 40, 40));
        assert_eq!(cuts.cut_plan(THREAD, &plan("/shots", 40)), None);

        cuts.note_listing(THREAD, &listing("/shots", 5_000, 200));
        cuts.note_listing(
            THREAD,
            &AgentToolResult {
                call_id: "list-2".to_string(),
                content: json!({ "problem": "The focused pane's listing isn't available yet" }),
                elided: false,
            },
        );
        assert!(cuts.cut_plan(THREAD, &plan("/shots", 40)).is_some());
    }

    #[test]
    fn an_elided_listing_never_reached_the_model() {
        let mut result = listing("/shots", 5_000, 200);
        result.elided = true;
        let cuts = cuts_after(&result);
        assert_eq!(cuts.cut_plan(THREAD, &plan("/shots", 10)), None);
    }
}
