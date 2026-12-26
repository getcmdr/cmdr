//! `cmdr://importance` builder tests, over a real `importance.db` written through
//! the store's own writer (no app, no index).
//!
//! Split by concern: the snapshot functions (the reads) and the pure text builders
//! (the formatting an agent reads). The builders are the risky part — a wrong label
//! silently misleads an agent — so they're asserted hardest.

use std::path::Path;

use super::*;
use crate::tools::resources::volumes::VolumeKind;
use cmdr_agent_tools::place::{IndexSources, VolumeFact, to_store_path};
use cmdr_fs::testing::test_volume_id;
use cmdr_index::importance::testing::{ImportanceWriter, WeightRow, importance_db_path};
use cmdr_index::importance::{FolderSignals, PathClass, SignalSet, Weights};

/// A folder's signals for a scored row that carries a real, explainable breakdown.
pub(crate) fn scored_signals(path_class: PathClass, now: u64) -> FolderSignals {
    let mut s = FolderSignals::neutral();
    s.path_class = path_class;
    s.mtime_secs = Some(now); // fresh ⇒ recency contributes
    s.distinct_extension_count = 4;
    s.file_count = 6;
    s
}

/// Write an `importance-{volume_id}.db` under `dir` with the given `(path, signals)`
/// rows at generation 1. Each row's stored score is the scorer's own output for its
/// signals, so `explain`'s recomputed breakdown matches the stored scalar.
pub(crate) fn write_db(dir: &Path, volume_id: &str, rows: &[(&str, FolderSignals)], now: u64) {
    let db_path = importance_db_path(dir, &test_volume_id(volume_id));
    let writer = ImportanceWriter::spawn(&db_path, None).expect("spawn writer");
    let weight_rows: Vec<WeightRow> = rows
        .iter()
        .map(|(path, signals)| {
            let score = cmdr_index::importance::score(signals, &SignalSet::all(), &Weights::default(), now);
            WeightRow {
                path: path.to_string(),
                score: score.value(),
                signals_json: serde_json::to_string(signals).expect("serialize signals"),
            }
        })
        .collect();
    writer.write_weights(1, weight_rows).expect("write");
    writer.flush_blocking().expect("flush");
    writer.shutdown();
}

// ── ?path= ───────────────────────────────────────────────────────────────────

#[test]
fn scored_path_reports_score_and_why() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = "/Users/test/Downloads";
    write_db(
        dir.path(),
        "root",
        &[(path, scored_signals(PathClass::UserContent, now))],
        now,
    );

    let snapshot = snapshot_path(dir.path(), &posix_boot(), path, now);
    let PathImportance::Scored {
        ref weight,
        ref explanation,
        ..
    } = snapshot
    else {
        panic!("expected Scored, got {snapshot:?}");
    };
    assert!(weight.score.value() > 0.0, "a UserContent folder scores above zero");
    assert!(explanation.is_some(), "a scored path carries its explain breakdown");

    let text = build_path_text(path, &snapshot);
    assert!(text.contains(path), "names the folder");
    assert!(text.contains("scored"), "labels the status");
    assert!(text.contains(&format_score(weight.score.value())), "shows the score");
    assert!(
        text.contains("\nwhy: userContent, changed today, 6 files, 4 types"),
        "says why in a ranked row's words: {text}"
    );
}

#[test]
fn floored_path_reports_the_reason() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    // A scored sibling so the volume DB exists, plus a node_modules that floors.
    write_db(
        dir.path(),
        "root",
        &[("/Users/test/proj", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );

    let node_modules = "/Users/test/proj/node_modules";
    let snapshot = snapshot_path(dir.path(), &posix_boot(), node_modules, now);
    assert_eq!(
        snapshot,
        PathImportance::Floored {
            reason: FloorReason::NameDenylisted
        },
        "a node_modules floors by its denylisted name"
    );

    let text = build_path_text(node_modules, &snapshot);
    assert!(text.contains("floored"), "labels it floored");
    assert!(text.contains("nameDenylisted"), "names the floor reason");
}

#[test]
fn floored_under_ancestor_reports_that_reason() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/Users/test/proj", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );

    let under = "/Users/test/proj/node_modules/react";
    let snapshot = snapshot_path(dir.path(), &posix_boot(), under, now);
    assert_eq!(
        snapshot,
        PathImportance::Floored {
            reason: FloorReason::UnderFlooredAncestor
        }
    );
    assert!(build_path_text(under, &snapshot).contains("underFlooredAncestor"));
}

#[test]
fn unscored_path_says_so() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/Users/test/proj", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );

    let ordinary = "/Users/test/some/ordinary/folder";
    let snapshot = snapshot_path(dir.path(), &posix_boot(), ordinary, now);
    assert_eq!(snapshot, PathImportance::Unscored);
    assert!(build_path_text(ordinary, &snapshot).contains("unscored"));
}

#[test]
fn path_with_no_importance_data_at_all_is_unscored_not_an_error() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir"); // no DBs written
    let snapshot = snapshot_path(dir.path(), &posix_boot(), "/Users/test/anything", now);
    assert_eq!(
        snapshot,
        PathImportance::Unscored,
        "no DB ⇒ unscored, never a read error"
    );
    // And a denylisted path still floors purely from the path, with no DB present.
    assert_eq!(
        snapshot_path(dir.path(), &posix_boot(), "/Users/test/x/node_modules", now),
        PathImportance::Floored {
            reason: FloorReason::NameDenylisted
        }
    );
}

// ── ?top= and ?threshold= ─────────────────────────────────────────────────────

#[test]
fn top_n_ranks_highest_first_across_volumes() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[
            ("/a", low_score_signals()),
            ("/b", scored_signals(PathClass::ProjectRoot, now)),
        ],
        now,
    );
    write_db(
        dir.path(),
        "smb-share",
        &[("/mnt/c", scored_signals(PathClass::UserContent, now))],
        now,
    );

    let folders = snapshot_top(dir.path(), 2, RankedScope::default(), now).expect("top");
    assert_eq!(folders.len(), 2, "capped at n across the merged volumes");
    assert!(
        folders[0].score >= folders[1].score,
        "highest score first (got {:?})",
        folders
    );

    let text = build_ranked_text("Top 2 folders:", &folders, None);
    assert!(text.contains(&folders[0].path), "lists the top folder's path");
    assert!(text.contains(&format_score(folders[0].score)), "shows its score");
}

#[test]
fn top_n_on_a_named_volume_scopes_to_it() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/a", scored_signals(PathClass::UserContent, now))],
        now,
    );
    write_db(
        dir.path(),
        "smb-share",
        &[("/mnt/c", scored_signals(PathClass::UserContent, now))],
        now,
    );

    let folders = snapshot_top(dir.path(), 10, on_volume("smb-share"), now).expect("top");
    assert_eq!(folders.len(), 1, "only the named volume's folders");
    assert_eq!(folders[0].path, "/mnt/c");
}

#[test]
fn top_n_on_an_unknown_volume_errors_honestly() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(dir.path(), "root", &[("/a", low_score_signals())], 1_000);
    let err = snapshot_top(dir.path(), 5, on_volume("nope"), 1_000).expect_err("unknown volume errors");
    assert!(err.contains("nope"), "the error names the volume: {err}");
}

#[test]
fn threshold_caps_rows_and_flags_truncation() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    // Write more scored folders than the cap, all above the threshold.
    let paths: Vec<String> = (0..THRESHOLD_ROW_CAP + 5)
        .map(|i| format!("/Users/test/f{i:03}"))
        .collect();
    let rows: Vec<(&str, FolderSignals)> = paths
        .iter()
        .map(|p| (p.as_str(), scored_signals(PathClass::UserContent, now)))
        .collect();
    write_db(dir.path(), "root", &rows, now);

    let (folders, truncated) = snapshot_threshold(dir.path(), 0.0, RankedScope::default(), now).expect("threshold");
    assert_eq!(folders.len(), THRESHOLD_ROW_CAP, "capped at the row cap");
    assert!(truncated, "more rows existed than the cap");

    let note = "more folders match";
    let text = build_ranked_text("Folders scoring at or above 0:", &folders, Some(note));
    assert!(text.contains(note), "the truncation note is rendered");
}

#[test]
fn threshold_below_cap_is_not_truncated() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[
            ("/high", scored_signals(PathClass::ProjectRoot, now)),
            ("/low", low_score_signals()),
        ],
        now,
    );
    let (folders, truncated) = snapshot_threshold(dir.path(), 0.5, RankedScope::default(), now).expect("threshold");
    assert!(!truncated, "fewer than the cap ⇒ no truncation");
    assert!(
        folders.iter().all(|f| agent_score(f.score) >= 0.5),
        "only folders at or above the threshold"
    );
}

fn on_volume(volume: &str) -> RankedScope<'_> {
    RankedScope {
        volume: Some(volume),
        ..RankedScope::default()
    }
}

fn ranked(rows: &[(&str, f64)]) -> Vec<RankedFolder> {
    rows.iter()
        .map(|(path, score)| RankedFolder {
            volume_id: test_volume_id("root"),
            path: path.to_string(),
            score: *score,
            why: String::new(),
            folded: 0,
            signals: FolderSignals::neutral(),
        })
        .collect()
}

const HOME: &str = "/Users/test";

fn paths_and_folds(folders: &[RankedFolder]) -> Vec<(&str, usize)> {
    folders.iter().map(|f| (f.path.as_str(), f.folded)).collect()
}

// ── Folding near-duplicates ───────────────────────────────────────────────────

/// The live root volume's shape (2026-10-26): a folder of projects scoring within a
/// hair of its best project, the projects' own members below them. They fold into
/// one row instead of filling the list; a descendant clearly above its parent and an
/// unrelated folder keep their own.
#[test]
fn near_duplicate_descendants_fold_into_the_folder_above() {
    let folders = collapse_descendants(
        ranked(&[
            ("/p/star", 0.995),
            ("/p/cmdr", 0.95),
            ("/p", 0.94),
            ("/p/smb2", 0.939),
            ("/p/cmdr/apps/desktop", 0.847),
            ("/docs", 0.6),
            ("/pp", 0.5),
        ]),
        None,
        HOME,
    );
    assert_eq!(
        paths_and_folds(&folders),
        vec![("/p/star", 0), ("/p", 3), ("/docs", 0), ("/pp", 0)],
        "cmdr, smb2, and cmdr's member fold into /p; /pp only shares a prefix"
    );
}

/// The folder the caller asked `under` is the one thing that doesn't absorb: its
/// children are what the caller wants listed. Their own members still fold.
#[test]
fn the_under_folder_lists_its_children() {
    let folders = collapse_descendants(
        ranked(&[
            ("/p/cmdr", 0.95),
            ("/p", 0.94),
            ("/p/smb2", 0.9),
            ("/p/cmdr/apps/desktop", 0.85),
        ]),
        Some("/p/"),
        HOME,
    );
    assert_eq!(
        paths_and_folds(&folders),
        vec![("/p/cmdr", 1), ("/p", 0), ("/p/smb2", 0)]
    );
}

/// Folding never crosses volumes: the same path on two volumes is two folders.
#[test]
fn folding_stays_on_one_volume() {
    let mut rows = ranked(&[("/share", 0.9), ("/share/photos", 0.8)]);
    rows[1].volume_id = test_volume_id("smb-share");
    assert_eq!(collapse_descendants(rows, None, HOME).len(), 2);
}

/// When folding eats the whole first window, the read widens until it fills: the live
/// root volume had 153 of its top 160 rows under one folder of projects.
#[test]
fn a_window_folded_away_widens_until_it_fills() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    let members: Vec<String> = (0..40).map(|i| format!("/Users/test/p/repo{i:02}")).collect();
    let mut rows: Vec<(&str, FolderSignals)> = members
        .iter()
        .map(|p| (p.as_str(), scored_signals(PathClass::ProjectRoot, now)))
        .collect();
    rows.push(("/Users/test/p", scored_signals(PathClass::ProjectRoot, now)));
    rows.push(("/Users/test/Documents", low_score_signals()));
    write_db(dir.path(), "root", &rows, now);

    let folders = snapshot_top(dir.path(), 2, RankedScope::default(), now).expect("top");
    assert_eq!(
        paths_and_folds(&folders),
        vec![("/Users/test/p", 40), ("/Users/test/Documents", 0)]
    );
    assert!(!folders[0].why.is_empty(), "a returned row says why");
}

/// `$HOME`, its ancestors, and a volume root never absorb: on the live root volume
/// (2026-10-26) `~` at 0.50 swallowed `Documents` at 0.51 and fifty more, leaving one
/// generic row where the user files things.
#[test]
fn home_and_its_ancestors_never_absorb() {
    let folders = collapse_descendants(
        ranked(&[
            ("/Users/test/Documents", 0.51),
            ("/Users/test", 0.50),
            ("/Users/test/Documents/tax", 0.45),
            ("/Users", 0.42),
            ("/", 0.3),
            ("/Users/test/Music", 0.3),
        ]),
        None,
        HOME,
    );
    assert_eq!(
        paths_and_folds(&folders),
        vec![
            ("/Users/test/Documents", 1),
            ("/Users/test", 0),
            ("/Users", 0),
            ("/", 0),
            ("/Users/test/Music", 0)
        ]
    );
}

#[test]
fn under_reads_only_that_subtree_through_the_snapshot() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[
            ("/Users/test/Documents", scored_signals(PathClass::UserContent, now)),
            ("/Users/test/Documents/tax", scored_signals(PathClass::UserContent, now)),
            ("/Users/test/projects", scored_signals(PathClass::ProjectRoot, now)),
        ],
        now,
    );
    let scope = RankedScope {
        volume: Some("root"),
        under: Some("/Users/test/Documents"),
        among: None,
    };
    let folders = snapshot_top(dir.path(), 10, scope, now).expect("top");
    let mut paths: Vec<&str> = folders.iter().map(|f| f.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(paths, vec!["/Users/test/Documents", "/Users/test/Documents/tax"]);

    let text = build_importance_resource(
        dir.path(),
        &VolumeFacts::default(),
        &query("top=5&under=/Users/test/Documents"),
        now,
    );
    assert!(!text.contains("/Users/test/projects"), "outside `under`: {text}");
    assert!(
        text.contains("under '/Users/test/Documents'"),
        "the header names the scope: {text}"
    );
}

/// Each visit adds a hundredth to the score and everything else about a folder is there to read, so
/// an exact score IS the count, and a threshold that compares exactly finds it digit by digit. An
/// agent gets a score too coarse for that, whichever way it asks.
#[test]
fn no_score_an_agent_reads_counts_the_visits() {
    let now = 1_000_000;
    let path = "/Users/test/ledger";
    let shown = |visits: u32| {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut signals = FolderSignals::neutral();
        signals.path_class = PathClass::UserContent;
        signals.visit_count = Some(visits);
        write_db(dir.path(), "root", &[(path, signals)], now);

        let one = build_path_text(path, &snapshot_path(dir.path(), &BootDisk::here(), path, now));
        let top = snapshot_top(dir.path(), 5, RankedScope::default(), now).expect("a ranking");
        let reached: Vec<bool> = (0..=200)
            .map(|step| {
                let threshold = f64::from(step) / 200.0;
                let (folders, _) =
                    snapshot_threshold(dir.path(), threshold, RankedScope::default(), now).expect("a ranking");
                !folders.is_empty()
            })
            .collect();
        (one, build_ranked_text("Top:", &top, None), reached)
    };

    let every_count: Vec<_> = (0..=10).map(shown).collect();
    let mut different = every_count.clone();
    different.dedup();
    assert!(
        different.len() <= 2,
        "eleven visit counts give {} different answers",
        different.len()
    );
}

/// `why` names the strongest signals in a few words each, strongest first, and
/// drops the ones that say nothing (visibility, a neutral path class) or that say how often
/// or how lately the person opened the folder, whatever they weigh.
#[test]
fn why_names_the_strongest_signals_tersely() {
    let now = 1_000_000;
    let mut signals = scored_signals(PathClass::ProjectRoot, now);
    signals.marker_depth = Some(0);
    signals.visit_count = Some(6);
    signals.last_used_secs = Some(now);
    let explanation = explain(&signals, &SignalSet::all(), &Weights::default(), now);
    let why = why_text(&signals, &explanation, now);
    assert!(why.starts_with("projectRoot"), "the path class leads: {why}");
    assert!(why.contains("changed today"), "{why}");
    assert_eq!(why, "projectRoot, has project files, changed today");
    assert!(!why.contains("visib"), "{why}");

    let quiet = why_text(
        &low_score_signals(),
        &explain(&low_score_signals(), &SignalSet::all(), &Weights::default(), now),
        now,
    );
    assert!(!quiet.contains("neutral"), "a neutral class isn't a reason: {quiet}");
}

// ── no query (overview) ────────────────────────────────────────────────────────

#[test]
fn overview_lists_each_scored_volume() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[
            ("/a", scored_signals(PathClass::UserContent, now)),
            ("/b", low_score_signals()),
        ],
        now,
    );

    let overview = snapshot_overview(dir.path());
    assert_eq!(overview.len(), 1, "one scored volume");
    assert_eq!(overview[0].volume_id, test_volume_id("root"));
    assert_eq!(overview[0].folder_count, 2, "both stored folders counted");
    assert_eq!(overview[0].generation, 1, "generation 1 after one pass");

    let text = build_overview_text(&overview);
    assert!(text.contains("root"), "names the volume");
    assert!(text.contains("?path="), "teaches the query syntax");
    assert!(text.contains("?top="), "teaches the top syntax");
    assert!(text.contains("?threshold="), "teaches the threshold syntax");
}

#[test]
fn overview_with_no_data_is_honest_and_still_teaches_syntax() {
    let dir = tempfile::tempdir().expect("temp dir"); // no DBs
    let overview = snapshot_overview(dir.path());
    assert!(overview.is_empty(), "no scored volumes");
    let text = build_overview_text(&overview);
    assert!(
        text.contains("?path="),
        "still teaches the syntax on a blind first read"
    );
    assert!(
        text.to_lowercase().contains("no importance data"),
        "says there's no data yet: {text}"
    );
}

// ── dispatch + tilde ───────────────────────────────────────────────────────────

#[test]
fn dispatch_routes_each_mode() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/Users/test/proj", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );

    // No query ⇒ overview.
    assert!(build_importance_resource(dir.path(), &VolumeFacts::default(), &query(""), now).contains("?path="));
    // ?path= ⇒ path block.
    let scored = build_importance_resource(
        dir.path(),
        &VolumeFacts::default(),
        &query("path=/Users/test/proj"),
        now,
    );
    assert!(scored.contains("scored"), "path mode: {scored}");
    // ?top= ⇒ ranked.
    assert!(
        build_importance_resource(dir.path(), &VolumeFacts::default(), &query("top=5"), now)
            .contains("/Users/test/proj")
    );
    // A malformed number is a helpful message, not a panic.
    assert!(build_importance_resource(dir.path(), &VolumeFacts::default(), &query("top=abc"), now).contains("top"));
}

/// A parsed query, as the door hands it to the builder when nothing in it moved.
fn query(text: &str) -> Query {
    super::super::parse_query(Some(text))
}

/// A host for paths with no `..`: none asks a volume, so none is held.
fn no_volumes() -> AppHost {
    AppHost::over(|_| None, std::time::Duration::from_secs(10))
}

#[tokio::test]
async fn tilde_in_a_path_expands_to_home() {
    // Seeds the row from the REAL home rather than setting `HOME` to a fake one.
    // ❌ Don't reintroduce `env::set_var("HOME", ...)`: the environment is
    // process-wide, so under a plain `cargo test` (threads, one process) it
    // poisons every concurrently-running test that resolves a home path —
    // `favorites::store`'s defaults and `go_to_path` among them — and mutating
    // the environment while other threads read it is UB besides. Reading the
    // real home costs nothing and tests the same expansion.
    let downloads = format!("{}/Downloads", cmdr_fs::tilde::home_folder().expect("a home folder"));
    // The store starts at the boot disk's root, so on Windows the row has no `C:`.
    let boot_root = cmdr_fs::mount_layout::boot_volume_root();
    let row = to_store_path(&downloads, &boot_root).expect("the home folder is on the boot disk");
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[(&row, scored_signals(PathClass::UserContent, now))],
        now,
    );

    let q = typed_query(Some("path=~/Downloads"), &no_volumes())
        .await
        .expect("the door reads it");
    assert_eq!(q.get("path"), Some(&downloads));
    let text = build_importance_resource(dir.path(), &VolumeFacts::default(), &q, now);
    assert!(text.contains("status: scored"), "~/Downloads is scored: {text}");
    assert!(text.contains(&format!("path: {downloads}")), "{text}");
}

/// `?path=` and `&under=` pass the same door as the tools' fields: a trailing separator goes,
/// and a `..` above the root is the tools' typed `pathOffRoot`, naming the query key.
#[tokio::test]
async fn the_query_paths_pass_the_agent_path_door() {
    let root = if cfg!(windows) { "C:/" } else { "/" };
    let q = typed_query(Some(&format!("top=5&under={root}a/b/")), &no_volumes())
        .await
        .expect("a plain path");
    assert_eq!(q.get("under").map(String::as_str), Some(format!("{root}a/b").as_str()));
    assert_eq!(q.get("top").map(String::as_str), Some("5"), "the rest is as sent");

    let refused = typed_query(Some(&format!("path={root}..")), &no_volumes())
        .await
        .expect_err("above the root");
    let data = refused.data.expect("typed data");
    assert_eq!(data["refusal"], "pathOffRoot");
    assert_eq!(data["field"], "path");
}

/// `&under=` on a named share's store is that store's share-relative path, ❌ never a boot-disk
/// place: it reads as POSIX text on every OS (no `C:` drive, no `~` from this disk's home), and
/// a `..`, with no volume there to answer it, is refused naming `under`.
#[tokio::test]
async fn under_on_a_named_store_reads_as_that_stores_path() {
    let q = typed_query(Some("top=5&volume=smb-test&under=/documents/"), &no_volumes())
        .await
        .expect("a store path");
    assert_eq!(q.get("under").map(String::as_str), Some("/documents"));

    for under in ["/documents/../photos", "~/documents", "documents"] {
        let refused = typed_query(Some(&format!("top=5&volume=smb-test&under={under}")), &no_volumes())
            .await
            .expect_err(under);
        assert_eq!(refused.data.expect("typed data")["field"], "under", "{under}");
    }
}

// ── A boot disk with a drive letter ──────────────────────────────────────────

/// macOS' and Linux' boot disk, whose rows are the machine's own paths.
fn posix_boot() -> BootDisk {
    BootDisk {
        root: "/".to_string(),
        home: Some(HOME.to_string()),
    }
}

/// Windows' boot disk: the app says `C:/Users/…`, its store `/Users/…`.
fn windows_boot() -> BootDisk {
    BootDisk {
        root: "C:/".to_string(),
        home: Some("C:/Users/test_user_1".to_string()),
    }
}

/// A boot disk's store and an external drive's, each with a `/Users/test_user_1/Documents`.
fn write_windows_dbs(dir: &Path, now: u64) {
    write_db(
        dir,
        "root",
        &[
            (
                "/Users/test_user_1/Documents",
                scored_signals(PathClass::UserContent, now),
            ),
            ("/projects", scored_signals(PathClass::ProjectRoot, now)),
        ],
        now,
    );
    write_db(
        dir,
        "drive-e",
        &[(
            "/Users/test_user_1/Documents",
            scored_signals(PathClass::UserContent, now),
        )],
        now,
    );
}

#[test]
fn a_path_with_a_drive_letter_finds_its_score() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_windows_dbs(dir.path(), now);
    let path_text = |path: &str| {
        build_on(
            &windows_boot(),
            dir.path(),
            &VolumeFacts::default(),
            &query(&format!("path={path}")),
            now,
        )
    };

    let scored = path_text("C:/Users/test_user_1/Documents");
    assert!(scored.contains("status: scored"), "{scored}");
    assert!(scored.contains("volume: root"), "{scored}");
    assert!(
        scored.contains("path: C:/Users/test_user_1/Documents"),
        "the answer names the folder as asked: {scored}"
    );
    let floored = path_text("C:/projects/node_modules");
    assert!(floored.contains("nameDenylisted"), "{floored}");
    let off_the_disk = path_text("Q:/projects");
    assert!(off_the_disk.contains("status: unscored"), "{off_the_disk}");
}

#[test]
fn a_ranking_under_a_drive_letter_reads_that_disk_and_names_rows_with_it() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_windows_dbs(dir.path(), now);
    let ranked = |q: &str| build_on(&windows_boot(), dir.path(), &VolumeFacts::default(), &query(q), now);

    for q in [
        "top=5&under=C:/Users/test_user_1",
        "top=5&volume=root&under=C:/Users/test_user_1",
        "threshold=0.1&under=C:/Users/test_user_1",
    ] {
        let text = ranked(q);
        assert!(text.contains("root  C:/Users/test_user_1/Documents"), "{q}: {text}");
        assert!(text.contains("under 'C:/Users/test_user_1'"), "{q}: {text}");
        assert!(!text.contains("projects"), "outside `under`: {q}: {text}");
        assert!(
            !text.contains("drive-e"),
            "the same folder on another drive is another folder: {q}: {text}"
        );
    }
    let whole = ranked("top=5");
    assert!(whole.contains("root  C:/projects"), "{whole}");
    assert!(
        whole.contains("drive-e  /Users/test_user_1/Documents"),
        "another volume's rows stay in its own store's space: {whole}"
    );
    let whole_disk = ranked("top=5&under=C:/");
    assert!(whole_disk.contains("root  C:/projects"), "{whole_disk}");
    assert!(!whole_disk.contains("drive-e"), "{whole_disk}");
    let share = ranked("top=5&volume=drive-e&under=/Users");
    assert!(share.contains("drive-e  /Users/test_user_1/Documents"), "{share}");
}

/// The boot disk at `boot_root`, and a drive connected at `drive_root`.
fn a_boot_disk_and_a_drive(boot_root: &str, drive_root: &str) -> VolumeFacts {
    let volume = |id: &str, root: &str| VolumeFact {
        id: id.to_string(),
        name: id.to_string(),
        kind: VolumeKind::Local,
        root: root.to_string(),
        live: true,
        connection_state: None,
        earlier_roots: Vec::new(),
        index: IndexSources::none(id),
        share: None,
    };
    VolumeFacts {
        volumes: vec![volume("root", boot_root), volume("drive-e", drive_root)],
        mount_areas: vec!["/Volumes".to_string()],
    }
}

/// A folder on a connected drive or share, as the panes name it, reads that volume's store.
/// The store starts at the volume's root, so the whole path is in no row of any store.
#[test]
fn a_folder_on_another_drive_finds_its_score() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/projects", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );
    write_db(
        dir.path(),
        "drive-e",
        &[("/projects/cmdr", scored_signals(PathClass::ProjectRoot, now))],
        now,
    );
    for (boot, drive_root) in [(posix_boot(), "/Volumes/backup"), (windows_boot(), "E:/")] {
        let facts = a_boot_disk_and_a_drive(&boot.root, drive_root);
        let read = |q: &str| build_on(&boot, dir.path(), &facts, &query(q), now);
        let drive = drive_root.trim_end_matches('/');

        let scored = read(&format!("path={drive}/projects/cmdr"));
        assert!(scored.contains("status: scored"), "{scored}");
        assert!(scored.contains("volume: drive-e"), "{scored}");
        assert!(scored.contains(&format!("path: {drive}/projects/cmdr")), "{scored}");
        let floored = read(&format!("path={drive}/projects/node_modules"));
        assert!(floored.contains("nameDenylisted"), "{floored}");
        for name in ["Library", "ProgramData"] {
            let own = read(&format!("path={drive}/{name}/x"));
            assert!(
                own.contains("status: unscored"),
                "the drive's own {name} is the user's: {own}"
            );
        }

        let ranked = read(&format!("top=5&under={drive}/projects"));
        assert!(ranked.contains("drive-e  /projects/cmdr"), "{ranked}");
        assert!(ranked.contains(&format!("under '{drive}/projects'")), "{ranked}");
        assert!(!ranked.contains("root  "), "another disk's folder: {ranked}");

        // The boot disk's folder of the same name is still the boot disk's.
        let boot_folder = format!("{}/projects", boot.root.trim_end_matches('/'));
        let on_boot = read(&format!("path={boot_folder}"));
        assert!(on_boot.contains("volume: root"), "{on_boot}");
    }
}

/// A cloud folder is a volume of its own that the BOOT disk's store scores, so it reads there.
#[test]
fn a_volume_with_no_store_of_its_own_reads_the_boot_disks() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    write_db(
        dir.path(),
        "root",
        &[("/Users/test/Cloud/plans", scored_signals(PathClass::UserContent, now))],
        now,
    );
    let facts = a_boot_disk_and_a_drive("/", "/Users/test/Cloud");
    let read = |q: &str| build_on(&posix_boot(), dir.path(), &facts, &query(q), now);
    let scored = read("path=/Users/test/Cloud/plans");
    assert!(scored.contains("status: scored"), "{scored}");
    let ranked = read("top=5&under=/Users/test/Cloud");
    assert!(ranked.contains("root  /Users/test/Cloud/plans"), "{ranked}");
}

/// `Library` or `tmp` at the top of a drive or a share is the user's own, with or without the
/// drive connected. `folder_importance` and "Tell me about this" read through here, and
/// called one floored for being the OS's.
#[test]
fn another_volumes_own_library_never_floors_as_the_oss() {
    let dir = tempfile::tempdir().expect("temp dir"); // no DBs written
    for folder in ["/Library/x", "/tmp", "/ProgramData/x"] {
        assert_eq!(
            snapshot_path_on(dir.path(), &test_volume_id("drive-that-is-offline"), folder, 1_000_000),
            PathImportance::Unscored,
            "{folder}"
        );
    }
    let os_folder = if cfg!(windows) { "/ProgramData/x" } else { "/Library/x" };
    assert_eq!(
        snapshot_path_on(dir.path(), &test_volume_id("root"), os_folder, 1_000_000),
        PathImportance::Floored {
            reason: FloorReason::HiddenOrSystem
        },
        "the boot disk's own still floors"
    );
}

/// Unconverted, the home folder matches no row, so the home row swallows everything
/// filed in it.
#[test]
fn the_home_folder_is_known_by_its_store_path() {
    assert_eq!(windows_boot().home_in_store(), "/Users/test_user_1");
    assert_eq!(posix_boot().home_in_store(), HOME);
    let elsewhere = BootDisk {
        home: Some("D:/Users/test_user_1".to_string()),
        ..windows_boot()
    };
    assert_eq!(
        elsewhere.home_in_store(),
        "",
        "a home on another drive isn't in this store"
    );
}

/// The same through a real read, with the home folder of whichever machine runs this.
#[test]
fn a_ranking_never_folds_into_this_machines_home_folder() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = BootDisk::here().home_in_store();
    assert!(home.len() > 1, "the test machine's home folder is on its boot disk");
    let documents = format!("{home}/Documents");
    write_db(
        dir.path(),
        "root",
        &[
            (&home, scored_signals(PathClass::ProjectRoot, now)),
            (&documents, scored_signals(PathClass::UserContent, now)),
        ],
        now,
    );
    let folders = snapshot_top(dir.path(), 5, RankedScope::default(), now).expect("top");
    assert_eq!(
        paths_and_folds(&folders),
        vec![(home.as_str(), 0), (documents.as_str(), 0)]
    );
}

/// The rows a grant leaves out take no room from the ones it keeps, however many score higher.
#[test]
fn rows_left_out_never_crowd_out_the_kept_ones() {
    let now = 1_000_000;
    let dir = tempfile::tempdir().expect("temp dir");
    let outside: Vec<String> = (0..=MAX_FOLD_WINDOW).map(|n| format!("/a/{n}")).collect();
    let mut rows: Vec<_> = outside
        .iter()
        .map(|path| (path.as_str(), scored_signals(PathClass::ProjectRoot, now)))
        .collect();
    rows.push(("/b", low_score_signals()));
    write_db(dir.path(), "root", &rows, now);
    let inside = |_: &VolumeId, path: &str| path == "/b";
    let scope = RankedScope::default();
    let top = snapshot_top_of(dir.path(), 5, scope, now, Some(&inside)).expect("top");
    assert_eq!(paths_and_folds(&top), vec![("/b", 0)]);
    let (above, more) = snapshot_threshold_of(dir.path(), 0.0, scope, now, Some(&inside)).expect("threshold");
    assert_eq!((paths_and_folds(&above), more), (vec![("/b", 0)], false));
}

/// On macOS and Linux a query is a store scope already: no volume is added, no path moves.
#[test]
fn a_posix_boot_disk_leaves_every_path_alone() {
    let boot = posix_boot();
    for path in ["/Users/test/Documents", "/", "/Volumes/backup/x"] {
        assert_eq!(boot.store_path_on("root", path), path);
        assert_eq!(boot.app_path_of("root", path), path);
        assert_eq!(boot.store_scope(None, Some(path)), (None, Some(path.to_string())));
    }
}

/// A folder that scores low but non-floored (neutral class, stale, monoculture-ish).
pub(crate) fn low_score_signals() -> FolderSignals {
    let mut s = FolderSignals::neutral();
    s.path_class = PathClass::Neutral;
    s.mtime_secs = Some(0); // ancient ⇒ recency ~0
    s.distinct_extension_count = 1;
    s.file_count = 1;
    s
}
