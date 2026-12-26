//! `search` under a grant, over a real drive index of the rig's whole disk: what a grant leaves out is
//! never found, never counted, and never hinted at.

// The process-wide index and run locks span the whole cell, as the search goldens hold them.
#![allow(
    clippy::await_holding_lock,
    reason = "the process-wide index and run locks span the whole cell"
)]

use std::path::Path;
use std::sync::MutexGuard;

use cmdr_agent_tools::place::VolumeKind;
use cmdr_grants::LentFolder;
use cmdr_index::store::{DirStatsById, IndexStore, ROOT_ID};
use cmdr_index::testing::host::test_lock;
use cmdr_index::testing::scan::{
    stamp_boot_disk_policy_for_test, test_install_root_read_pool, test_read_pool_lock, test_uninstall_root_read_pool,
};
use cmdr_index::{Index, NoopEventSink};
use serde_json::{Value, json};

use crate::file_system::index_provider::AppVolumeProvider;
use crate::search::{live, volumes};
use crate::test_support::TestDir;
use crate::tool_cells::grant_rig::{Given, Rig, rig, rig_reading_the_index, rig_with, token};
use cmdr_tools::testing::ToolError;

/// The boot disk's index, holding what the rig's folder holds when it's (re)built.
struct Indexed {
    data: TestDir,
    _index: Index,
    _installed: Box<dyn std::any::Any>,
    _search_data: volumes::TestDataDirGuard,
    _serialized: MutexGuard<'static, ()>,
    _root_pool: MutexGuard<'static, ()>,
    _one_run_at_a_time: MutexGuard<'static, ()>,
}

impl Drop for Indexed {
    fn drop(&mut self) {
        test_uninstall_root_read_pool();
        volumes::forget_volume_for_test("root");
    }
}

impl Indexed {
    /// The index of `rig`'s disk, every folder listed but the `unlisted` ones (named below the rig's
    /// folder), and every folder's recursive size known.
    fn of(rig: &Rig, unlisted: &[&str]) -> Self {
        let (serialized, one_run_at_a_time) = (test_lock(), live::test_registry_lock());
        let data = TestDir::new("granted-search-data");
        let (index, installed) = Index::builder()
            .data_dir(&*data)
            .volumes(std::sync::Arc::new(AppVolumeProvider))
            .events(NoopEventSink::shared())
            .install_for_test();
        let search_data = volumes::install_data_dir_for_test(&data);
        let indexed = Self {
            data,
            _index: index,
            _installed: Box::new(installed),
            _search_data: search_data,
            _serialized: serialized,
            _root_pool: test_read_pool_lock(),
            _one_run_at_a_time: one_run_at_a_time,
        };
        indexed.read(rig, unlisted);
        indexed
    }

    /// Builds the index again from what's on the disk now.
    fn read(&self, rig: &Rig, unlisted: &[&str]) {
        test_uninstall_root_read_pool();
        volumes::forget_volume_for_test("root");
        let path = self.data.join("index-root.db");
        for file in ["index-root.db", "index-root.db-wal", "index-root.db-shm"] {
            let _ = std::fs::remove_file(self.data.join(file));
        }
        let _store = IndexStore::open(&path).expect("an index");
        let conn = IndexStore::open_write_connection(&path).expect("a write connection");
        IndexStore::update_meta(&conn, "volume_path", "/").expect("meta");
        stamp_boot_disk_policy_for_test(&conn).expect("today's exclusions");
        let mut listed = vec![ROOT_ID];
        let mut above = ROOT_ID;
        let root = rig.at("");
        for name in root.components().filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        }) {
            above = IndexStore::insert_entry_v2(&conn, above, &name, true, false, None, None, None, None)
                .expect("a folder above");
            listed.push(above);
        }
        let unlisted: Vec<_> = unlisted.iter().map(|folder| rig.at(folder)).collect();
        // allowed-discarded-outcome: only the folder above wants a folder's size, and the root has none.
        add_tree(&conn, above, &root, &unlisted, &mut listed);
        IndexStore::mark_dirs_listed(&conn, &listed, 1).expect("listed");
        test_install_root_read_pool(path).expect("the index's reads");
    }
}

/// Adds what's in `folder` below `id`, sizes included. Answers how many bytes that is.
fn add_tree(
    conn: &rusqlite::Connection,
    id: i64,
    folder: &Path,
    unlisted: &[std::path::PathBuf],
    listed: &mut Vec<i64>,
) -> u64 {
    let mut total = 0;
    for entry in cmdr_fs::dir_read::read_dir(folder).expect("a folder").flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        let kind = entry.file_type().expect("a kind");
        let size = if kind.is_file() {
            entry.metadata().expect("a size").len()
        } else {
            0
        };
        let known = kind.is_file().then_some(size);
        let row = IndexStore::insert_entry_v2(
            conn,
            id,
            &name,
            kind.is_dir(),
            kind.is_symlink(),
            known,
            known,
            Some(1_700_000_000),
            None,
        )
        .expect("a row");
        total += size;
        if kind.is_dir() && !unlisted.contains(&path) {
            listed.push(row);
            total += add_tree(conn, row, &path, unlisted, listed);
        }
    }
    let sized = DirStatsById {
        entry_id: id,
        recursive_logical_size: total,
        recursive_physical_size: total,
        ..DirStatsById::default()
    };
    IndexStore::upsert_dir_stats_by_id(conn, &[sized]).expect("a folder's size");
    total
}

fn found(answer: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = answer["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("entries: {answer}"))
        .iter()
        .map(|row| row["name"].as_str().expect("a name"))
        .collect();
    names.sort_unstable();
    names
}

async fn search(rig: &Rig, params: Value) -> Value {
    rig.call("search", params).await.expect("the search answers")
}

/// The plan's own line: a grant without Documents, and a name that's only there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_never_finds_or_counts_what_the_grant_leaves_out() {
    let rig = rig("search", Given::home(&[]));
    std::fs::write(rig.home("Work/report-mine.txt"), "mine").expect("a file");
    std::fs::write(rig.home("Work/node_modules-report.txt"), "mine").expect("a file");
    let indexed = Indexed::of(&rig, &[]);
    let params = json!({ "pattern": "report", "type": "file" });
    let only_mine = search(&rig, params.clone()).await;
    assert_eq!(found(&only_mine), ["node_modules-report.txt", "report-mine.txt"]);
    let missing = search(&rig, json!({ "pattern": "salary" })).await;
    assert_eq!((found(&missing), &missing["matchCount"]), (vec![], &json!(0)));

    // Everywhere a grant without lent folders leaves out, hidden folders and never-grantable ones too.
    std::fs::create_dir_all(rig.home("Documents/node_modules")).expect("a folder");
    std::fs::create_dir_all(rig.at("elsewhere")).expect("a folder");
    for place in [
        "home/Documents/report-salary.txt",
        "home/Documents/node_modules/report-salary.txt",
        "home/Library/report-salary.txt",
        "home/.Trash/report-salary.txt",
        "home/.ssh/report-salary.txt",
        "elsewhere/report-salary.txt",
    ] {
        std::fs::write(rig.at(place), "secret").expect("a file");
    }
    indexed.read(&rig, &["home/Documents/node_modules", "elsewhere"]);
    assert_eq!(search(&rig, params).await, only_mine, "nothing says there's more");
    assert_eq!(search(&rig, json!({ "pattern": "salary" })).await, missing);
    let counted = search(&rig, json!({ "pattern": "salary", "countOnly": true })).await;
    assert_eq!(counted["matchCount"], 0);
}

/// A folder matters more for what's below it, the places left out included, and a person's search puts files
/// from a folder that matters first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_searchs_order_says_nothing_of_whats_outside() {
    use cmdr_index::importance::PathClass;
    use cmdr_tools::testing::resources::importance::fixture::{scored_signals, write_db};

    let rig = rig("search-order", Given::home(&[]));
    for file in ["report-a.txt", "Work/report-b.txt", "Work/reports/report-c.txt"] {
        std::fs::write(rig.home(file), "mine").expect("a file");
    }
    let indexed = Indexed::of(&rig, &[]);
    let home = rig.text("").trim_end_matches('/').to_string();
    let (work, reports) = (rig.text("Work"), rig.text("Work/reports"));
    let mut seen = Vec::new();
    // The home folder as it scores beside a project in Documents, and as it does without one.
    for home_class in [PathClass::ProjectRoot, PathClass::Neutral] {
        let scored = |class| scored_signals(class, 1_700_000_000);
        let rows = [
            (home.as_str(), scored(home_class)),
            (work.as_str(), scored(PathClass::UserContent)),
            (reports.as_str(), scored(PathClass::UserContent)),
        ];
        write_db(&indexed.data, "root", &rows, 1_700_000_000);
        indexed.read(&rig, &[]);
        let all = search(&rig, json!({ "pattern": "report-", "type": "file" })).await;
        let first = search(&rig, json!({ "pattern": "report-", "type": "file", "limit": 1 })).await;
        seen.push((all, first));
    }
    assert_eq!(seen[0], seen[1]);
}

/// Every other folder keeps its importance: a file from one that matters more comes first, as in a person's search.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_puts_a_file_from_a_folder_that_matters_first() {
    use cmdr_index::importance::PathClass;
    use cmdr_tools::testing::resources::importance::fixture::{scored_signals, write_db};

    let rig = rig("search-importance", Given::home(&[]));
    for folder in ["Work/a", "Work/b"] {
        std::fs::create_dir_all(rig.home(folder)).expect("a folder");
        std::fs::write(rig.home(folder).join("report.txt"), "mine").expect("a file");
    }
    let indexed = Indexed::of(&rig, &[]);
    let (a, b) = (rig.text("Work/a"), rig.text("Work/b"));
    for (matters, other) in [(&a, &b), (&b, &a)] {
        let rows = [
            (matters.as_str(), scored_signals(PathClass::ProjectRoot, 1_700_000_000)),
            (other.as_str(), scored_signals(PathClass::Neutral, 1_700_000_000)),
        ];
        write_db(&indexed.data, "root", &rows, 1_700_000_000);
        indexed.read(&rig, &[]);
        let answer = search(&rig, json!({ "pattern": "report.txt" })).await;
        assert_eq!(
            answer["entries"][0]["path"],
            format!("{matters}/report.txt"),
            "{answer}"
        );
        assert_eq!(answer["matchCount"], 2);
    }
}

/// The plan's own line: a home's total under a grant without Documents, off the drive index.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_homes_size_counts_no_folder_the_grant_leaves_out() {
    let rig = rig_reading_the_index("sizes", Given::home(&[]));
    std::fs::write(rig.home("Work/plan.bin"), vec![0; 5_000]).expect("a file");
    let indexed = Indexed::of(&rig, &[]);
    let home = rig.text("").trim_end_matches('/').to_string();
    let asked = async || {
        let sizes = rig.call("folder_sizes", json!({ "paths": [&home] })).await;
        let listed = rig.call("list_dir", json!({ "path": &home, "sortBy": "size" })).await;
        (sizes.expect("the sizes"), listed.expect("a listing"))
    };
    let before = asked().await;
    assert_eq!(before.0["rows"][0]["size"], 5_000, "{}", before.0);
    assert_eq!(before.1["size"]["recursiveSize"], 5_000, "{}", before.1);
    assert_eq!(
        before.1["children"][0]["name"], "Work",
        "the biggest it was given: {}",
        before.1
    );

    for place in ["Documents/huge.bin", "Library/huge.bin", ".ssh/huge.bin"] {
        std::fs::write(rig.home(place), vec![0; 500_000]).expect("a file");
    }
    indexed.read(&rig, &["home/Documents"]);
    let after = asked().await;
    assert_eq!(after.0, before.0);
    assert_eq!(after.1, before.1);
}

/// A folder's size counts what's in the folders below it that the grant leaves out, and a filter or an
/// order by size reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_says_no_folders_size_and_filters_by_none() {
    let rig = rig("search-sizes", Given::home(&[]));
    std::fs::write(rig.home("Work/big.bin"), vec![0; 5_000]).expect("a file");
    let indexed = Indexed::of(&rig, &[]);
    let folders = json!({ "pattern": "home", "type": "dir", "sortBy": "size" });
    let bigger = json!({ "sizeMin": "4 KB" });
    let answers = async || (search(&rig, folders.clone()).await, search(&rig, bigger.clone()).await);
    let before = answers().await;
    assert_eq!(found(&before.0), ["home"]);
    assert_eq!(before.0["entries"][0].get("sizeBytes"), None, "{}", before.0);
    assert_eq!(found(&before.1), ["big.bin"], "files alone: {}", before.1);

    std::fs::write(rig.home("Documents/huge.bin"), vec![0; 500_000]).expect("a file");
    indexed.read(&rig, &[]);
    assert_eq!(answers().await, before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_reaches_a_ticked_folder_and_a_picked_one_and_nothing_beside_it() {
    let lent = rig("search-lent", Given::home(&[LentFolder::Documents]));
    std::fs::write(lent.home("Documents/report.txt"), "mine").expect("a file");
    std::fs::write(lent.home("Downloads/report.txt"), "not mine").expect("a file");
    {
        let _indexed = Indexed::of(&lent, &[]);
        let answer = search(&lent, json!({ "pattern": "report.txt" })).await;
        assert_eq!(answer["matchCount"], 1);
        assert_eq!(answer["entries"][0]["path"], lent.text("Documents/report.txt"));
    }
    let picked = rig_with(
        "search-picked",
        |root| Given::picked(&root.join("home/Work/reports")),
        |_| {},
    );
    std::fs::write(picked.home("Work/reports/plan.txt"), "mine").expect("a file");
    std::fs::write(picked.home("Work/plan.txt"), "not mine").expect("a file");
    let _indexed = Indexed::of(&picked, &[]);
    let answer = search(&picked, json!({ "pattern": "plan.txt" })).await;
    assert_eq!(answer["matchCount"], 1);
    assert_eq!(answer["entries"][0]["path"], picked.text("Work/reports/plan.txt"));
}

/// A folder the index hasn't read is said when it's inside, since nothing walks it for a granted caller,
/// and never when it's outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_says_which_folder_inside_the_index_doesnt_cover() {
    let rig = rig("search-coverage", Given::home(&[]));
    let indexed = Indexed::of(&rig, &["home/Documents", "home/Library"]);
    let whole = search(&rig, json!({ "pattern": "report" })).await;
    assert_eq!(whole["coverage"]["complete"], true, "{whole}");
    indexed.read(&rig, &["home/Documents", "home/Work"]);
    let partly = search(&rig, json!({ "pattern": "report" })).await;
    assert_eq!(partly["coverage"]["complete"], false, "{partly}");
    assert_eq!(partly["coverage"]["notIndexed"], json!([rig.text("Work")]));
    assert_eq!(partly["coverage"]["keptToGrant"], true);
    assert!(!partly.to_string().contains("Documents"), "{partly}");
}

/// A volume beside the scope: one the grant leaves out reads like one nobody has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_search_of_a_volume_outside_reads_like_one_of_no_volume() {
    let rig = rig_with(
        "search-volume",
        |_| Given::home(&[]),
        |mounts| {
            mounts.known("usb", VolumeKind::Local, "usb");
            mounts.server("nas", VolumeKind::Sftp, "sftp://test_user_1@testnas.local:22");
        },
    );
    let _indexed = Indexed::of(&rig, &[]);
    let refused = async |params: Value| rig.refusal("search", params).await;
    let mut answers: Vec<ToolError> = Vec::new();
    for id in ["usb", "nas", "nobody"] {
        for scope in [None, Some(rig.text("Work"))] {
            let mut params = json!({ "pattern": "a", "volumeId": id });
            if let Some(scope) = scope {
                params["scope"] = json!(scope);
            }
            let mut answer = refused(params).await;
            assert_eq!(token(&answer), "outsideGrant", "{id}");
            answer.message = answer.message.replace(id, "<id>");
            answer.data = answer
                .data
                .map(|data| serde_json::from_str(&data.to_string().replace(id, "<id>")).expect("json"));
            answers.push(answer);
        }
    }
    assert!(answers.windows(2).all(|pair| pair[0] == pair[1]), "{answers:?}");
    let named = search(&rig, json!({ "pattern": "Work", "volumeId": "root" })).await;
    assert_eq!(found(&named), ["Work"], "the disk home is on, by its id");
    let relative = refused(json!({ "pattern": "a", "scope": "Work" })).await;
    assert_eq!(token(&relative), "outsideGrant");
}
