//! What each read says when its fresh index may have missed changes (#2152), through the tools'
//! own handlers over one fake index, so the three can't come to disagree.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_index::store::{DirStats, EntryRow};
use cmdr_search::run::{AnswerEnding, CoverageKind, LiveAnswer, SearchRunCoverage, WalkEnding};
use cmdr_search::{SearchQuery, TagCoverage};
use serde_json::{Value, json};

use super::*;
use crate::Host;
use crate::host::{GrantedGround, IndexReads, LiveSearch, LiveSearchError, VolumeFactsSource};
use crate::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use crate::read::{folder_sizes, list_dir, search};
use crate::test_support::{TEST_RESULT_TOKENS, agent_call};

/// An index standing as given. `/data` and everything under it is a folder holding one file.
pub(in crate::read) struct Standing(pub(in crate::read) Arc<Mutex<IndexVolumeFact>>);

impl IndexReads for Standing {
    fn list_children(&self, _: &str, _: &str) -> Result<Option<Vec<EntryRow>>, String> {
        Ok(Some(vec![row("a.txt", false)]))
    }

    fn entry(&self, _: &str, path: &str) -> Result<Option<EntryRow>, String> {
        Ok(Some(row(path.rsplit('/').next().unwrap_or_default(), true)))
    }

    fn dir_stats(&self, _: &str, path: &str) -> Result<Option<DirStats>, String> {
        Ok(Some(DirStats {
            path: path.to_string(),
            recursive_size: 1_000,
            recursive_physical_size: 1_000,
            recursive_file_count: 1,
            recursive_dir_count: 0,
            recursive_has_symlinks: false,
            recursive_size_pending: false,
            recursive_size_pending_changes_in: None,
            recursive_size_complete: true,
            recursive_size_stale: false,
            shown_size: Default::default(),
        }))
    }

    fn dir_stats_batch(&self, volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        paths.iter().map(|path| self.dir_stats(volume_id, path)).collect()
    }

    fn volume_status(&self, _: &str) -> IndexVolumeFact {
        self.0.lock().expect("the standing").clone()
    }

    fn walked_roots(&self, _: &str) -> Vec<String> {
        Vec::new()
    }

    fn scan_skips(&self, _: &str, _: &str) -> bool {
        false
    }
}

fn row(name: &str, is_directory: bool) -> EntryRow {
    EntryRow {
        id: 1,
        parent_id: 0,
        name: name.to_string(),
        is_directory,
        is_symlink: false,
        logical_size: (!is_directory).then_some(1_000),
        physical_size: None,
        modified_at: None,
        inode: None,
        tags: Vec::new(),
    }
}

/// A search that found one match on ground of the given kind, and what happens to the index while
/// it runs.
struct OneMatch {
    kind: CoverageKind,
    meanwhile: Option<(Arc<Mutex<IndexVolumeFact>>, IndexVolumeFact)>,
}

impl LiveSearch for OneMatch {
    fn run(&self, _: SearchQuery, _: Option<&str>, _: Duration) -> Result<LiveAnswer, LiveSearchError> {
        if let Some((standing, next)) = &self.meanwhile {
            *standing.lock().expect("the standing") = next.clone();
        }
        Ok(LiveAnswer {
            target_volume_id: "root".to_string(),
            entries: Vec::new(),
            match_count: 1,
            dirs_found: 0,
            ending: AnswerEnding::Settled(Box::new(SearchRunCoverage {
                walk: WalkEnding::NothingToWalk,
                kind: self.kind,
                permission_denied: Vec::new(),
                off_limits: Vec::new(),
                declined: Vec::new(),
                still_covering: Vec::new(),
                unresolved_scopes: Vec::new(),
                uncovered_scopes: Vec::new(),
                abandoned_ground: false,
                abandoned_locations: 0,
                failed_roots: Vec::new(),
                tag_coverage: TagCoverage::AllRead,
                capped: false,
                target_volume_id: "root".to_string(),
                hidden_by_excludes: 0,
                hidden_in_system_dirs: 0,
            })),
        })
    }

    fn run_within(
        &self,
        query: SearchQuery,
        on_index: Option<&str>,
        budget: Duration,
        _: Arc<dyn GrantedGround>,
    ) -> Result<(LiveAnswer, Vec<String>), LiveSearchError> {
        Ok((self.run(query, on_index, budget)?, Vec::new()))
    }

    fn volume_of(&self, _: &SearchQuery, _: Option<&str>) -> Option<String> {
        Some("root".to_string())
    }

    fn home_dir(&self) -> Option<String> {
        None
    }
}

/// One live boot disk with an index.
pub(in crate::read) struct BootDisk;

impl VolumeFactsSource for BootDisk {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        Box::pin(async {
            VolumeFacts {
                volumes: vec![VolumeFact {
                    id: "root".to_string(),
                    name: "Test drive".to_string(),
                    kind: VolumeKind::Local,
                    root: "/".to_string(),
                    live: true,
                    connection_state: None,
                    earlier_roots: Vec::new(),
                    index: IndexSources {
                        volume_id: "root".to_string(),
                        live: true,
                        stored: true,
                        stored_as_of: None,
                    },
                    share: None,
                }],
                mount_areas: vec!["/Volumes".to_string()],
            }
        })
    }
}

/// A fresh index that missed nothing.
fn settled() -> IndexVolumeFact {
    IndexVolumeFact {
        enabled: true,
        freshness: Some(Freshness::Fresh),
        signals_lost: false,
        rescans_due: Vec::new(),
    }
}

fn signals_lost() -> IndexVolumeFact {
    IndexVolumeFact {
        signals_lost: true,
        ..settled()
    }
}

fn rescan_due(path: &str) -> IndexVolumeFact {
    IndexVolumeFact {
        rescans_due: vec![path.to_string()],
        ..settled()
    }
}

fn host(index: IndexVolumeFact, searched: CoverageKind) -> Host {
    host_where(index, searched, None)
}

/// A host whose index stands as `then` once a search has run.
fn host_where(index: IndexVolumeFact, searched: CoverageKind, then: Option<IndexVolumeFact>) -> Host {
    let standing = Arc::new(Mutex::new(index));
    let search = OneMatch {
        kind: searched,
        meanwhile: then.map(|then| (Arc::clone(&standing), then)),
    };
    Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .volume_facts(Arc::new(BootDisk))
        .index_reads(Arc::new(Standing(standing)))
        .live_search(Arc::new(search))
        .build()
}

async fn listed(index: IndexVolumeFact, path: &str) -> Value {
    let host = host(index, CoverageKind::Covered);
    let answer = list_dir(&host, &agent_call(), &json!({ "path": path })).await;
    answer.expect("an answer")["coverage"].clone()
}

async fn sized(index: IndexVolumeFact, path: &str) -> Value {
    let host = host(index, CoverageKind::Covered);
    let answer = folder_sizes(&host, &agent_call(), &json!({ "paths": [path] })).await;
    answer.expect("an answer")["rows"][0]["coverage"].clone()
}

async fn searched(index: IndexVolumeFact, kind: CoverageKind, scope: Option<&str>) -> Value {
    let host = host(index, kind);
    let params = scope.map_or_else(|| json!({}), |scope| json!({ "scope": scope }));
    search(&host, &agent_call(), &params).await.expect("an answer")
}

#[tokio::test]
async fn an_index_that_missed_nothing_vouches_for_its_answers_as_before() {
    for coverage in [listed(settled(), "/data").await, sized(settled(), "/data").await] {
        assert_eq!(
            coverage,
            json!({ "source": "index", "indexStatus": "fresh", "authoritative": true })
        );
    }
    let found = searched(settled(), CoverageKind::Covered, None).await;
    assert_eq!(found["coverage"]["complete"], true);
    assert_eq!(found["matchCountHuman"], "1 match");
    assert_eq!(found["notes"], json!([]));
}

#[tokio::test]
async fn lost_signals_make_every_read_of_the_volume_uncertain_and_say_why() {
    let note = MissedChanges::SignalsLost.note();
    for coverage in [
        listed(signals_lost(), "/data").await,
        sized(signals_lost(), "/data").await,
    ] {
        assert_eq!(coverage["authoritative"], false, "{coverage}");
        assert_eq!(coverage["note"], note);
        assert_eq!(coverage["indexStatus"], "fresh", "the badge's own word stays");
    }
    let found = searched(signals_lost(), CoverageKind::Covered, Some("/data")).await;
    assert_eq!(found["coverage"]["complete"], false, "{found}");
    assert_eq!(found["notes"], json!([format!("Note: {note}")]));
}

/// The queue names folders, so only an answer that touches one is uncertain: the folder itself,
/// anything in it, and a folder above it, whose total and search hold what's below.
#[tokio::test]
async fn a_queued_rescan_makes_only_the_ground_it_touches_uncertain() {
    let index = || rescan_due("/data/project");
    for (path, vouched) in [
        ("/data/project", false),
        ("/data/project/src", false),
        ("/data", false),
        ("/data/project-2", true),
        ("/other", true),
    ] {
        for coverage in [listed(index(), path).await, sized(index(), path).await] {
            assert_eq!(coverage["authoritative"], vouched, "{path}: {coverage}");
            assert_eq!(coverage.get("note").is_none(), vouched, "{path}: {coverage}");
        }
        let found = searched(index(), CoverageKind::Covered, Some(path)).await;
        assert_eq!(found["coverage"]["complete"], vouched, "{path}: {found}");
    }
    let whole = searched(index(), CoverageKind::Covered, None).await;
    assert_eq!(
        whole["coverage"]["missedChanges"], "rescanDue",
        "the whole drive holds it"
    );
}

/// A search over ground no index covers reads the drive itself, so the index can't mislead it.
/// One that took even part of its rows from the index still can.
#[tokio::test]
async fn a_search_that_only_walked_the_drive_stays_certain() {
    let walked = searched(signals_lost(), CoverageKind::Live, Some("/data")).await;
    assert_eq!(walked["coverage"]["complete"], true, "{walked}");
    assert_eq!(walked["notes"], json!([]));
    let mixed = searched(signals_lost(), CoverageKind::Mixed, Some("/data")).await;
    assert_eq!(mixed["coverage"]["complete"], false, "{mixed}");
}

/// A search can take a while, so a rescan that ends while it runs doesn't vouch for the rows it had
/// already read, and a signal lost meanwhile counts too.
#[tokio::test]
async fn a_search_answers_for_the_index_before_and_after_it_ran() {
    for (before, after) in [
        (rescan_due("/data/project"), settled()),
        (signals_lost(), settled()),
        (settled(), rescan_due("/data/project")),
    ] {
        for scope in [json!({}), json!({ "scope": "/data" }), json!({ "volumeId": "root" })] {
            let host = host_where(before.clone(), CoverageKind::Covered, Some(after.clone()));
            let found = search(&host, &agent_call(), &scope).await.expect("an answer");
            assert_eq!(
                found["coverage"]["complete"], false,
                "{before:?} then {after:?}, {scope}: {found}"
            );
        }
    }
}

/// The index finds a folder in any case and either Unicode form (macOS, Windows), so the doubt has
/// to find it too.
#[tokio::test]
async fn a_queued_rescan_is_found_however_the_folder_is_spelled() {
    for (queued, asked) in [
        ("/Data/Project", "/data/project"),
        ("/data/Ke\u{301}pek", "/data/K\u{e9}pek"),
    ] {
        for coverage in [
            listed(rescan_due(queued), asked).await,
            sized(rescan_due(queued), asked).await,
        ] {
            assert_eq!(coverage["authoritative"], false, "{asked}: {coverage}");
        }
    }
}

#[test]
fn only_a_fresh_index_that_missed_nothing_vouches() {
    let ground = ["/data".to_string()];
    assert!(settled().vouches_for(Some(&ground)));
    assert!(rescan_due("/other").vouches_for(Some(&ground)));
    assert!(!rescan_due("/other").vouches_for(None), "the whole volume holds it");
    assert!(!signals_lost().vouches_for(Some(&ground)));
    let stale = IndexVolumeFact {
        freshness: Some(Freshness::Stale),
        ..settled()
    };
    assert!(!stale.vouches_for(Some(&ground)));
}
