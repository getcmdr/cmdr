//! `folder_sizes`' cells: which source answers each path, the qualifier a size earns, what a link
//! and an unknown folder say, and the shaped answer's counts and cut. The index is a fake the
//! cell fills; the live stat and the dispatch are pinned by the app's golden cells
//! (`apps/desktop/src-tauri/src/tool_cells/tests/folder_sizes_golden_tests.rs`).

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::byte_size::format_size;
use cmdr_index::Freshness;
use cmdr_index::store::{DirStats, EntryRow};
use serde_json::{Value, json};

use super::*;
use crate::host::{HostBuilder, VolumeFactsSource};
use crate::place::{IndexSources, VolumeFact, VolumeKind};
use crate::read::listing::PrivacyGate;
use crate::test_support::{DAYS, TEST_RESULT_TOKENS, agent_call};

/// A size as a model reads it: the qualifier (if any) in front of the one formatter's text.
fn spoken(qualifier: &str, bytes: u64) -> String {
    let size = format_size(bytes);
    if qualifier.is_empty() {
        size
    } else {
        format!("{qualifier} {size}")
    }
}

fn entry(name: &str, is_directory: bool, is_symlink: bool, size: Option<u64>) -> EntryRow {
    EntryRow {
        id: 1,
        parent_id: 0,
        name: name.to_string(),
        is_directory,
        is_symlink,
        logical_size: size,
        physical_size: size,
        modified_at: None,
        inode: None,
        tags: Vec::new(),
    }
}

fn stats(size: u64, complete: bool, stale: bool, pending: bool) -> DirStats {
    DirStats {
        path: "/x".to_string(),
        recursive_size: size,
        recursive_physical_size: size,
        recursive_file_count: 7,
        recursive_dir_count: 2,
        recursive_has_symlinks: false,
        recursive_size_pending: pending,
        recursive_size_pending_changes_in: None,
        recursive_size_complete: complete,
        recursive_size_stale: stale,
        shown_size: Default::default(),
    }
}

/// An index of the cell's own: rows and totals by (volume, path), one status for every volume.
#[derive(Default)]
struct FakeIndex {
    entries: HashMap<(String, String), EntryRow>,
    stats: HashMap<(String, String), DirStats>,
    freshness: Option<Freshness>,
    walked: Vec<String>,
}

impl FakeIndex {
    fn with(mut self, volume: &str, path: &str, row: EntryRow, total: Option<DirStats>) -> Self {
        self.entries.insert((volume.into(), path.into()), row);
        if let Some(total) = total {
            self.stats.insert((volume.into(), path.into()), total);
        }
        self
    }
}

impl IndexReads for FakeIndex {
    fn list_children(&self, _: &str, _: &str) -> Result<Option<Vec<EntryRow>>, String> {
        Ok(None)
    }

    fn entry(&self, volume_id: &str, path: &str) -> Result<Option<EntryRow>, String> {
        Ok(self.entries.get(&(volume_id.into(), path.into())).cloned())
    }

    fn dir_stats(&self, volume_id: &str, path: &str) -> Result<Option<DirStats>, String> {
        Ok(self.stats.get(&(volume_id.into(), path.into())).cloned())
    }

    fn dir_stats_batch(&self, volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        paths.iter().map(|path| self.dir_stats(volume_id, path)).collect()
    }

    fn volume_status(&self, _: &str) -> IndexVolumeFact {
        IndexVolumeFact {
            enabled: self.freshness.is_some(),
            freshness: self.freshness,
            signals_lost: false,
            rescans_due: Vec::new(),
        }
    }

    fn walked_roots(&self, _: &str) -> Vec<String> {
        self.walked.clone()
    }

    fn scan_skips(&self, _: &str, _: &str) -> bool {
        false
    }
}

fn volume(id: &str, root: &str, live: bool, index: IndexSources) -> VolumeFact {
    VolumeFact {
        id: id.to_string(),
        name: format!("{id} drive"),
        kind: VolumeKind::Local,
        root: root.to_string(),
        live,
        connection_state: None,
        earlier_roots: Vec::new(),
        index,
        share: None,
    }
}

/// A live boot disk with an index, and a saved drive at `/Volumes/archive` that left one on disk.
fn facts() -> VolumeFacts {
    VolumeFacts {
        volumes: vec![
            volume(
                "root",
                "/",
                true,
                IndexSources {
                    volume_id: "root".into(),
                    live: true,
                    stored: true,
                    stored_as_of: None,
                },
            ),
            volume(
                "archive",
                "/Volumes/archive",
                false,
                IndexSources {
                    volume_id: "archive".into(),
                    live: false,
                    stored: true,
                    stored_as_of: Some(1_699_964_000),
                },
            ),
        ],
        mount_areas: vec!["/Volumes".to_string()],
    }
}

/// `path` placed the way a call places it: on the drive named in the path, or on `archive` for
/// a path under its saved root (a drive that isn't connected is only reachable by its id).
fn resolved(path: &str) -> ResolvedLocation {
    resolve(
        &facts(),
        &LocationInput {
            volume_id: path.starts_with("/Volumes/archive").then(|| "archive".to_string()),
            path: path.to_string(),
        },
    )
    .expect("the path resolves")
}

/// What the index alone says about `path`: the row, or the stat it waits on.
fn from_index(index: &FakeIndex, path: &str) -> Pending {
    size_from_index(index, &facts(), &resolved(path), &DAYS, &mut HashMap::new()).expect("reads")
}

fn found(pending: Pending) -> Found {
    match pending {
        Pending::Done(Row::Found(found)) => *found,
        Pending::Done(Row::Missed(miss)) => panic!("a miss: {miss:?}"),
        Pending::Stat { .. } => panic!("waits on a stat"),
    }
}

fn fresh() -> FakeIndex {
    FakeIndex {
        freshness: Some(Freshness::Fresh),
        ..FakeIndex::default()
    }
}

// ── What each row earns ───────────────────────────────────────────────────────

#[test]
fn a_settled_folder_states_its_total_and_counts() {
    let index = fresh().with(
        "root",
        "/data",
        entry("data", true, false, None),
        Some(stats(4_200_000_000, true, false, false)),
    );
    let row = found(from_index(&index, "/data"));
    assert_eq!(row.kind, RowKind::Folder);
    assert_eq!(row.size.bytes, Some(4_200_000_000));
    assert!(!row.size.is_lower_bound && !row.size.is_updating && !row.stale);
    assert_eq!(row.counts, Some(Counts { files: 7, folders: 2 }));
    assert_eq!(row.why, None);
    assert_eq!(row.coverage.source, ListSource::Index);
    assert!(row.coverage.authoritative);
}

/// A folder with an unscanned subtree is a floor; one a walk is moving reads `~`, which
/// outranks the floor (motion can lower the number); a total from an older epoch says stale.
#[test]
fn a_folder_total_wears_the_qualifier_it_earned() {
    let wire = |total: DirStats, walked: Vec<String>| {
        let index = FakeIndex {
            walked,
            ..fresh().with("root", "/data", entry("data", true, false, None), Some(total))
        };
        let row = found(from_index(&index, "/data"));
        (
            human_size(
                row.size.bytes.expect("sized"),
                row.size.is_lower_bound,
                row.size.is_updating,
            ),
            row.stale,
        )
    };
    assert_eq!(
        wire(stats(1_000_000, false, false, false), vec![]).0,
        spoken("≥", 1_000_000)
    );
    assert_eq!(
        wire(stats(1_000_000, false, false, true), vec![]).0,
        spoken("~", 1_000_000)
    );
    assert_eq!(
        wire(stats(1_000_000, true, false, false), vec!["/elsewhere".into()]).0,
        spoken("", 1_000_000)
    );
    // A walker on the folder, or anywhere below it (the roll-up repairs its ancestors), moves it.
    assert_eq!(
        wire(stats(1_000_000, true, false, false), vec!["/data/sub".into()]).0,
        spoken("~", 1_000_000)
    );
    assert!(wire(stats(1_000_000, true, true, false), vec![]).1, "stale rides along");
}

#[test]
fn a_file_states_the_size_its_row_records() {
    let index = fresh().with("root", "/data/a.bin", entry("a.bin", false, false, Some(2_048)), None);
    let row = found(from_index(&index, "/data/a.bin"));
    assert_eq!(
        (row.kind, row.size.bytes, row.counts),
        (RowKind::File, Some(2_048), None)
    );
}

/// A file whose row records no size waits on one live stat, and keeps its row as the fallback.
#[test]
fn a_file_with_no_recorded_size_waits_on_a_stat() {
    let index = fresh().with("root", "/data/a.bin", entry("a.bin", false, false, None), None);
    let Pending::Stat { fallback, .. } = from_index(&index, "/data/a.bin") else {
        panic!("a sizeless file waits on a stat");
    };
    assert_eq!(fallback.expect("its row").why, Some(Why::NoSizeRecorded));
}

/// ❗ A link earns no total, even when the index holds totals under its name.
#[test]
fn a_symlinked_folder_earns_no_total() {
    let index = fresh().with(
        "root",
        "/data/current",
        entry("current", true, true, Some(11)),
        Some(stats(9_000_000_000, true, false, false)),
    );
    let row = found(from_index(&index, "/data/current"));
    assert_eq!(row.kind, RowKind::SymlinkToFolder);
    assert_eq!((row.size.bytes, row.counts, row.why), (None, None, Some(Why::Link)));
}

/// ❗ A folder a walk hasn't counted into yet has a total row of zero, incomplete. "≥ 0 B, 0 files"
/// would read as an empty folder.
#[test]
fn a_folder_nothing_has_counted_into_yet_is_unknown_not_an_empty_one() {
    let index = fresh().with(
        "root",
        "/data",
        entry("data", true, false, None),
        Some(DirStats {
            recursive_file_count: 0,
            recursive_dir_count: 0,
            ..stats(0, false, false, false)
        }),
    );
    let row = found(from_index(&index, "/data"));
    assert_eq!((row.size.bytes, row.counts, row.why), (None, None, Some(Why::NoTotal)));
    // A COMPLETE zero is a real empty folder.
    let empty = fresh().with(
        "root",
        "/data",
        entry("data", true, false, None),
        Some(DirStats {
            recursive_file_count: 0,
            recursive_dir_count: 0,
            ..stats(0, true, false, false)
        }),
    );
    assert_eq!(found(from_index(&empty, "/data")).size.bytes, Some(0));
}

#[test]
fn a_folder_the_index_holds_without_a_total_is_unknown_not_zero() {
    let index = fresh().with("root", "/data", entry("data", true, false, None), None);
    let row = found(from_index(&index, "/data"));
    assert_eq!((row.size.bytes, row.why), (None, Some(Why::NoTotal)));
}

/// No row in a live index: the path waits on one live stat, and nothing walks.
#[test]
fn a_path_no_live_index_holds_waits_on_a_stat() {
    let Pending::Stat { reader, fallback, .. } = from_index(&fresh(), "/data/new") else {
        panic!("waits on a stat");
    };
    assert_eq!(reader.location.volume_id, "root");
    assert!(fallback.is_none());
}

#[test]
fn a_drive_that_isnt_connected_answers_from_its_index_dated() {
    let index = fresh().with(
        "archive",
        "/Volumes/archive/old",
        entry("old", true, false, None),
        Some(stats(7_000_000, true, false, false)),
    );
    let row = found(from_index(&index, "/Volumes/archive/old"));
    assert_eq!(row.size.bytes, Some(7_000_000));
    assert_eq!(row.coverage.source, ListSource::OfflineIndex);
    assert!(!row.coverage.authoritative, "nothing has looked since");
    assert_eq!(row.coverage.as_of.as_deref(), Some("2023-11-14"));
}

#[test]
fn an_offline_path_its_index_lacks_is_a_not_connected_miss() {
    let Pending::Done(Row::Missed(miss)) = from_index(&fresh(), "/Volumes/archive/never-indexed") else {
        panic!("a miss");
    };
    assert_eq!(miss.miss, crate::place::MissToken::VolumeNotConnected);
}

#[test]
fn a_path_outside_every_volume_is_a_miss_row() {
    let miss = resolve(
        &facts(),
        &LocationInput {
            volume_id: Some("nope".into()),
            path: "/x".into(),
        },
    )
    .expect_err("no such volume");
    assert_eq!(
        LocationMissResult::from(miss).miss,
        crate::place::MissToken::UnknownVolume
    );
}

// ── The stat's result ─────────────────────────────────────────────────────────

fn reader() -> ResolvedLocation {
    resolved("/data/new")
}

fn status() -> IndexVolumeFact {
    IndexVolumeFact {
        enabled: true,
        freshness: Some(Freshness::Fresh),
        signals_lost: false,
        rescans_due: Vec::new(),
    }
}

fn after_stat(stat: Statted, fallback: Option<Found>) -> Row {
    row_from_stat(&facts(), &reader(), status(), fallback, Some(stat))
}

fn row_found(row: Row) -> Found {
    match row {
        Row::Found(found) => *found,
        Row::Missed(miss) => panic!("a miss: {miss:?}"),
    }
}

#[test]
fn a_statted_file_states_its_size_read_live() {
    let row = row_found(after_stat(
        Statted::Found {
            kind: RowKind::File,
            size: Some(512),
        },
        None,
    ));
    assert_eq!(row.size.bytes, Some(512));
    assert_eq!(row.coverage.source, ListSource::Live);
    assert!(row.coverage.authoritative);
}

/// ❗ A folder is never measured live: it answers its kind and says it's unsized.
#[test]
fn a_statted_folder_is_unsized_never_walked() {
    let row = row_found(after_stat(
        Statted::Found {
            kind: RowKind::Folder,
            size: None,
        },
        None,
    ));
    assert_eq!(
        (row.kind, row.size.bytes, row.why),
        (RowKind::Folder, None, Some(Why::NotIndexed))
    );
    assert!(!row.coverage.authoritative);
}

#[test]
fn a_statted_link_earns_no_size() {
    let row = row_found(after_stat(
        Statted::Found {
            kind: RowKind::SymlinkToFile,
            size: Some(9),
        },
        None,
    ));
    assert_eq!((row.size.bytes, row.why), (None, Some(Why::Link)));
}

#[test]
fn a_stat_that_states_no_size_keeps_the_index_row() {
    let index = fresh().with("root", "/data/new", entry("new", false, false, None), None);
    let Pending::Stat { fallback, .. } = from_index(&index, "/data/new") else {
        panic!("waits");
    };
    let row = row_found(after_stat(
        Statted::Found {
            kind: RowKind::File,
            size: None,
        },
        fallback.map(|found| *found),
    ));
    assert_eq!(row.why, Some(Why::NoSizeRecorded));
    assert_eq!(row.coverage.source, ListSource::Index);
}

#[test]
fn a_stat_that_couldnt_read_is_a_typed_miss_never_a_zero() {
    for (miss, token) in [
        (LiveMiss::NotFound, crate::place::MissToken::NotFound),
        (LiveMiss::PermissionDenied, crate::place::MissToken::PermissionDenied),
        (
            LiveMiss::Unreachable(Stall::Deadline),
            crate::place::MissToken::Unreachable,
        ),
        (
            LiveMiss::NeedsDiskAccess(PrivacyGate::Pending),
            crate::place::MissToken::NeedsDiskAccess,
        ),
    ] {
        let Row::Missed(row) = after_stat(Statted::Missed(miss), None) else {
            panic!("a miss row");
        };
        assert_eq!(row.miss, token);
    }
}

// ── The shaped answer ─────────────────────────────────────────────────────────

fn sized(path: &str, bytes: u64, lower: bool, updating: bool) -> Row {
    Row::Found(Box::new(Found {
        location: Location {
            volume_id: "root".into(),
            path: path.into(),
        },
        kind: RowKind::Folder,
        size: SizeClaim {
            bytes: Some(bytes),
            is_lower_bound: lower,
            is_updating: updating,
        },
        stale: false,
        counts: None,
        why: None,
        coverage: coverage(true, Some(Freshness::Fresh), true, None),
        via: None,
    }))
}

fn unsized_row(path: &str, why: Why) -> Row {
    let Row::Found(mut found) = sized(path, 0, false, false) else {
        unreachable!()
    };
    found.size = SizeClaim::unknown();
    found.why = Some(why);
    Row::Found(found)
}

fn shape(rows: Vec<Row>, budget: usize) -> Value {
    FolderSizes::shape(
        FolderSizesAnswer {
            rows,
            kept_to_grant: false,
        },
        budget,
    )
}

#[test]
fn the_answer_counts_unknown_rows_and_never_sums_them_as_zero() {
    let out = shape(
        vec![
            sized("/a", 1_000_000, false, false),
            unsized_row("/b", Why::NotIndexed),
            unsized_row("/c", Why::Link),
        ],
        TEST_RESULT_TOKENS,
    );
    assert_eq!((out["asked"].clone(), out["returned"].clone()), (json!(3), json!(3)));
    assert_eq!((out["sized"].clone(), out["unknown"].clone()), (json!(1), json!(2)));
    assert_eq!(out["combined"], json!(1_000_000));
    assert_eq!(
        out["combinedHuman"],
        json!(spoken("≥", 1_000_000)),
        "a sum over unknowns is a floor"
    );
    assert!(out.get("truncated").is_none());
    let rows = out["rows"].as_array().expect("rows");
    assert!(
        rows[1].get("size").is_none() && rows[1].get("sizeHuman").is_none(),
        "{:?}",
        rows[1]
    );
    assert_eq!(rows[1]["sizeUnknown"]["why"], json!("notIndexed"));
    assert_eq!(rows[2]["sizeUnknown"]["why"], json!("link"));
}

#[test]
fn a_clean_sum_has_no_qualifier_and_motion_outranks_a_floor() {
    let clean = shape(
        vec![
            sized("/a", 1_000_000, false, false),
            sized("/b", 2_000_000, false, false),
        ],
        TEST_RESULT_TOKENS,
    );
    assert_eq!(
        (clean["combined"].clone(), clean["combinedHuman"].clone()),
        (json!(3_000_000), json!(spoken("", 3_000_000)))
    );
    let moving = shape(
        vec![sized("/a", 1_000_000, true, false), sized("/b", 2_000_000, false, true)],
        TEST_RESULT_TOKENS,
    );
    assert_eq!(moving["combinedHuman"], json!(spoken("~", 3_000_000)));
}

#[test]
fn one_path_has_no_combined_row() {
    let out = shape(vec![sized("/a", 1_000_000, false, false)], TEST_RESULT_TOKENS);
    assert!(out.get("combined").is_none() && out.get("combinedHuman").is_none());
}

#[test]
fn a_sized_row_speaks_its_qualifier_inside_the_string() {
    let out = shape(vec![sized("/a", 1_000_000, true, false)], TEST_RESULT_TOKENS);
    let row = &out["rows"][0];
    assert_eq!(row["sizeHuman"], json!(spoken("≥", 1_000_000)));
    assert_eq!(row["sizeIsLowerBound"], json!(true));
    assert_eq!(row["kind"], json!("folder"));
    assert_eq!(row["coverage"]["source"], json!("index"));
}

#[test]
fn a_cut_answer_says_how_far_it_got_and_sums_only_what_it_shows() {
    let rows: Vec<Row> = (0..200)
        .map(|n| sized(&format!("/a-fairly-long-folder-name-{n}"), 1_000_000, false, false))
        .collect();
    let out = shape(rows, 400);
    let returned = out["returned"].as_u64().expect("count");
    assert!(returned < 200 && returned > 0, "{returned}");
    assert_eq!(out["truncated"], json!(true));
    assert_eq!(out["asked"], json!(200));
    assert_eq!(out["sized"].as_u64(), Some(returned));
    assert_eq!(out["combined"].as_u64(), Some(returned * 1_000_000));
    assert!(
        out["combinedHuman"].as_str().expect("spoken").starts_with('≥'),
        "a cut answer's sum is a floor: {out}"
    );
    assert!(out["note"].as_str().expect("a note").contains("Ask again"));
}

// ── The request ───────────────────────────────────────────────────────────────

struct Facts;

impl VolumeFactsSource for Facts {
    fn now(&self) -> Pin<Box<dyn Future<Output = VolumeFacts> + Send + '_>> {
        Box::pin(async { facts() })
    }
}

fn host(index: FakeIndex) -> Host {
    let builder: HostBuilder = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS);
    builder
        .volume_facts(Arc::new(Facts))
        .index_reads(Arc::new(index))
        .build()
}

async fn call(host: &Host, params: Value) -> ToolAnswer {
    folder_sizes(host, &agent_call(), &params).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_answers_each_path_in_order_from_the_index() {
    let index = fresh()
        .with(
            "root",
            "/data",
            entry("data", true, false, None),
            Some(stats(4_000_000, true, false, false)),
        )
        .with("root", "/data/a.bin", entry("a.bin", false, false, Some(2_000)), None);
    let out = call(
        &host(index),
        json!({ "paths": ["/data/a.bin", "/data", "/Volumes/gone/x"] }),
    )
    .await
    .expect("answers");
    let rows = out["rows"].as_array().expect("rows");
    assert_eq!(rows[0]["size"], json!(2_000));
    assert_eq!(rows[1]["size"], json!(4_000_000));
    assert_eq!(rows[1]["fileCount"], json!(7));
    assert_eq!(rows[2]["miss"], json!("noVolumeAtPath"));
    assert_eq!((out["sized"].clone(), out["unknown"].clone()), (json!(2), json!(1)));
}

#[tokio::test(flavor = "multi_thread")]
async fn too_few_too_many_and_empty_paths_are_invalid_params() {
    let host = host(fresh());
    let many: Vec<String> = (0..201).map(|n| format!("/data/{n}")).collect();
    for params in [
        json!({ "paths": [] }),
        json!({ "paths": many }),
        json!({ "paths": [""] }),
    ] {
        let failure = call(&host, params).await.expect_err("refused");
        assert_eq!(failure.data.expect("data")["refusal"], json!("invalidParams"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_index_says_unavailable() {
    let bare = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .volume_facts(Arc::new(Facts))
        .build();
    let failure = call(&bare, json!({ "paths": ["/data"] }))
        .await
        .expect_err("unavailable");
    assert_eq!(failure.data.expect("data")["refusal"], json!("unavailable"));
}

/// Every path a request carries crosses the path door as a read.
#[test]
fn the_paths_field_is_declared_a_read_path_by_its_type() {
    assert_eq!(
        crate::path_fields("folder_sizes"),
        [crate::PathField {
            pointer: "/paths/*".to_string(),
            usage: crate::PathUse::Read,
        }]
    );
}

#[test]
fn the_schema_bounds_the_paths() {
    let schema = crate::schemas::folder_sizes();
    let paths = &schema["properties"]["paths"];
    assert_eq!(
        (paths["minItems"].clone(), paths["maxItems"].clone()),
        (json!(1), json!(200))
    );
    assert_eq!(schema["required"], json!(["paths"]));
}

/// ❗ A repeated path, or one inside another path asked, is in the other's total already.
#[test]
fn a_sum_counts_a_repeated_or_nested_path_once() {
    let at = |path: &str, bytes| sized(path, bytes, false, false);
    let nested = Row::Found(Box::new({
        let Row::Found(found) = sized("/data/big.iso", 1_000_000, false, false) else {
            unreachable!()
        };
        Found {
            kind: RowKind::File,
            ..*found
        }
    }));
    let out = shape(
        vec![
            at("/data", 5_000_000),
            nested,
            at("/data", 5_000_000),
            at("/other", 1_000_000),
        ],
        TEST_RESULT_TOKENS,
    );
    assert_eq!(out["combined"], json!(6_000_000));
    assert_eq!(out["sized"], json!(4), "every row is still sized");
    assert!(out["combinedNote"].as_str().expect("a note").contains("count once"));
}

#[test]
fn a_sum_over_stale_or_stored_figures_is_approximate_and_says_so() {
    let Row::Found(mut stale) = sized("/a", 1_000_000, false, false) else {
        unreachable!()
    };
    stale.stale = true;
    let out = shape(
        vec![Row::Found(stale), sized("/b", 1_000_000, false, false)],
        TEST_RESULT_TOKENS,
    );
    assert_eq!(out["combinedHuman"], json!(spoken("~", 2_000_000)));
    assert!(out["combinedNote"].as_str().expect("a note").contains("stale"));
}

/// A stat that couldn't run leaves the index's own row standing.
#[test]
fn a_stat_that_couldnt_run_keeps_the_index_row() {
    let index = fresh().with("root", "/data/new", entry("new", false, false, None), None);
    let Pending::Stat { fallback, .. } = from_index(&index, "/data/new") else {
        panic!("waits")
    };
    let row = row_found(after_stat(
        Statted::Missed(LiveMiss::Unreachable(Stall::Busy)),
        fallback.map(|found| *found),
    ));
    assert_eq!(row.why, Some(Why::NoSizeRecorded));
}

#[test]
fn a_live_read_of_a_path_the_index_has_a_row_for_says_so() {
    let index = fresh().with("root", "/data/new", entry("new", false, false, None), None);
    let Pending::Stat { fallback, .. } = from_index(&index, "/data/new") else {
        panic!("waits")
    };
    let row = row_found(after_stat(
        Statted::Found {
            kind: RowKind::File,
            size: Some(5),
        },
        fallback.map(|found| *found),
    ));
    assert!(
        row.coverage
            .note
            .expect("note")
            .contains("has a row for this path but no size")
    );
}

/// A host that supplies no live seams still answers the index's rows, and the rest as misses.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_with_no_live_listing_degrades_to_index_rows_and_misses() {
    let index = fresh().with("root", "/data/a.bin", entry("a.bin", false, false, Some(2_000)), None);
    let out = call(&host(index), json!({ "paths": ["/data/a.bin", "/data/new"] }))
        .await
        .expect("answers");
    assert_eq!(out["rows"][0]["size"], json!(2_000));
    assert_eq!(out["rows"][1]["miss"], json!("unreachable"));
}
