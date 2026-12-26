//! What the tools need of the work the app runs: the quit gate, drive indexing, comparing two folders, renaming
//! by a mask, and the model behind `ai_search`.

use std::sync::Arc;

use futures_util::future::FutureExt;
use tauri::{AppHandle, Runtime};

use crate::analytics::item_count_bucket;
use crate::drive_indexing;
use crate::multi_rename::app_host::{app_multi_rename, loader_through};
use crate::sync::app::app_sync;
use crate::sync::error::SyncError;
use crate::sync::oneshot::{OneShot, OneShotEnd, compare_once};
use crate::sync::session::{NamedKeys, Proposal};
use crate::tools::from_app::{
    CompareAsk, CompareEnd, Comparison, Indexing, PlanFromCutListing, Quit, Renames, SyncProposal, Syncs, Translate,
};

pub(super) fn quit<R: Runtime>(app: &AppHandle<R>) -> Quit {
    let app = app.clone();
    Quit {
        request: Box::new(move || crate::quit::request_quit(&app)),
        confirm: || crate::quit::gate().confirm(),
        keep_working: || crate::quit::gate().cancel(),
    }
}

pub(super) fn indexing<R: Runtime>(app: &AppHandle<R>) -> Indexing {
    let app = app.clone();
    Indexing {
        enable: |volume_id| drive_indexing::enable_drive_index(volume_id).boxed(),
        rescan: |volume_id| drive_indexing::rescan_drive_index(volume_id).boxed(),
        disable: |volume_id| drive_indexing::disable_drive_index(volume_id).boxed(),
        forget: |volume_id| drive_indexing::forget_drive_index(volume_id).boxed(),
        photos: Box::new(move |volume_id| {
            let app = app.clone();
            async move { crate::media_index_state::volume_state(&app, &volume_id).await }.boxed()
        }),
    }
}

pub(super) fn sync() -> Syncs {
    Syncs {
        compare: |ask| compare(ask).boxed(),
        propose: |proposal| {
            let SyncProposal {
                proposer,
                left,
                right,
                mode,
                options,
                named,
            } = proposal;
            let named = NamedKeys {
                by: named.by,
                subfolders: named.subfolders,
                include_hidden: named.include_hidden,
                filter: named.filter,
            };
            app_sync().propose(Proposal::new(proposer, left, right, mode, options, named))
        },
    }
}

async fn compare(ask: CompareAsk) -> Result<Comparison, CompareEnd> {
    let runtime = app_sync().runtime();
    let done = compare_once(&ask.left, &ask.right, &ask.options, runtime, &ask.cancel, ask.budget).await;
    done.map(|OneShot { left, right, pairs }| Comparison { left, right, pairs })
        .map_err(|end| match end {
            OneShotEnd::TimedOut => CompareEnd::TimedOut,
            OneShotEnd::Failed(SyncError::Cancelled) => CompareEnd::Cancelled,
            OneShotEnd::Failed(SyncError::RootUnreadable { side, error }) => CompareEnd::RootUnreadable { side, error },
            OneShotEnd::Failed(SyncError::VolumeNotFound { side }) => CompareEnd::VolumeNotFound { side },
            OneShotEnd::Failed(SyncError::InvalidPath { side }) => CompareEnd::InvalidPath { side },
            OneShotEnd::Failed(SyncError::TooLarge { side }) => CompareEnd::TooLarge { side },
            OneShotEnd::Failed(other) => CompareEnd::Other(other.to_string()),
        })
}

pub(super) fn renames() -> Renames {
    Renames {
        media_over: |volume_id, folder| app_multi_rename().media_over(volume_id, folder),
        // No one watches a tool's read: the call's answer is its end.
        loader: |ask| loader_through(ask.disk, ask.volume_id, Arc::new(|_| {}), &ask.runtime),
        note_plan_from_cut_listing: |plan| {
            crate::analytics::events::capture("rename_plan_from_cut_listing", cut_plan_props(plan));
        },
    }
}

/// Counts go out as ranges, ❌ never as they are.
fn cut_plan_props(plan: PlanFromCutListing) -> serde_json::Value {
    serde_json::json!({
        "rows": item_count_bucket(plan.rows),
        "listing_returned": item_count_bucket(plan.listing_returned),
        "listing_total": item_count_bucket(plan.listing_total),
        "coverage": plan.coverage,
    })
}

pub(super) fn translate<R: Runtime>(app: &AppHandle<R>) -> Translate {
    let app = app.clone();
    Box::new(move |sentence| {
        let app = app.clone();
        // No type toggle to pass on, as the search dialog has: both files and folders.
        async move { crate::ai::search_translation::translate_search_query_with(&app, sentence, None).await }.boxed()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_from_a_cut_listing_is_counted_in_ranges() {
        let plan = PlanFromCutListing {
            rows: 250,
            listing_returned: 200,
            listing_total: 2_000,
            coverage: "beyond_returned",
        };
        assert_eq!(
            cut_plan_props(plan),
            serde_json::json!({
                "rows": "101-1000",
                "listing_returned": "101-1000",
                "listing_total": "1000+",
                "coverage": "beyond_returned",
            })
        );
    }

    /// Every value is a range or a token, ❌ never a raw count.
    #[test]
    fn every_prop_value_is_a_short_token_or_range() {
        let props = cut_plan_props(PlanFromCutListing {
            rows: 12,
            listing_returned: 200,
            listing_total: 5_000,
            coverage: "within_returned",
        });
        for (key, value) in props.as_object().expect("props are an object") {
            let s = value.as_str().unwrap_or_else(|| panic!("{key} is a string token"));
            assert!(
                s.len() <= 24 && !["12", "200", "5000"].contains(&s),
                "prop '{key}' carries a raw value: {s}"
            );
        }
    }
}
