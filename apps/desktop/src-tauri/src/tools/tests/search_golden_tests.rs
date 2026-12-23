//! Golden results for `search`, through the dispatch on a mock app.
//!
//! Each cell pins the WHOLE answer (the result, or the refusal's code, message, and data), so a
//! handler that moves (into `cmdr-agent-tools`, #1993 M4) has to give the same bytes. Answers
//! compare as their serialized text, so key order counts (the app builds serde_json with
//! `preserve_order`). The tools-list fixture pins only schemas; these pin results.
//!
//! The pure shaping (every coverage flag and its sentence) is pinned by the shaper's own cells.
//! These drive the whole tool over a real index and a real walk, with an in-memory drive for the
//! ground, the way the search host's own cells do (`search/execute/tests/live_drive.rs`).
//!
//! A walked search's rows arrive in the walk's order, which is nothing a caller may lean on, so
//! `entries` compare sorted by path.

// The two test locks (one index at a time, one run at a time) are held across the call on purpose:
// the whole cell is the critical section, and a multi-thread runtime runs the search itself.
#![allow(
    clippy::await_holding_lock,
    reason = "the process-wide index and run locks span the whole cell"
)]

use std::sync::Arc;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, sftp_app_root, sftp_volume_id};
use cmdr_index::testing::host::{FakeVolumeProvider, test_lock};
use cmdr_index::{Index, NoopEventSink};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::file_system::index_provider::AppVolumeProvider;
use crate::file_system::volume::manager::get_volume_manager;
use crate::search::{live, volumes};
use crate::tools::{Caller, ToolCtx, ToolResult};

/// One call through `execute_tool`, as a direct-mode outside client, as the answer's text.
async fn call(params: Value) -> String {
    let app = tauri::test::mock_app();
    let ctx = ToolCtx {
        caller: Caller::External { direct: true },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked: None,
        agent: None,
    };
    answer_text(crate::tools::execute_tool(app.handle(), &ctx, "search", &params).await)
}

/// The whole answer as one comparable text: rows sorted by path, then serialized in key order.
fn answer_text(result: ToolResult) -> String {
    let value = match result {
        Ok(mut value) => {
            if let Some(entries) = value.get_mut("entries").and_then(Value::as_array_mut) {
                entries.sort_by_key(|entry| entry["path"].as_str().unwrap_or_default().to_string());
                // A file's change time is the minute the cell ran in.
                for entry in entries {
                    if let Some(fields) = entry.as_object_mut() {
                        fields.remove("modified");
                        fields.remove("modifiedHuman");
                    }
                }
            }
            json!({ "ok": value })
        }
        Err(error) => json!({ "code": error.code, "message": error.message, "data": error.data }),
    };
    serde_json::to_string(&value).expect("serializes")
}

/// The drive: an in-memory volume under the mount area, so no disk is touched and every OS runs
/// the same cell. `a/one.txt` (11 bytes), `a/nested/two.txt` (22), and `b/three.txt` (33).
fn drive(root: &str) -> Arc<InMemoryVolume> {
    let file = |name: &str, path: String, size: u64| FileEntry {
        size: Some(size),
        ..FileEntry::test_row(name, path, false, false)
    };
    let dir = |name: &str, path: String| FileEntry::test_row(name, path, true, false);
    Arc::new(
        InMemoryVolume::with_entries(
            "Search golden",
            vec![
                dir("a", format!("{root}/a")),
                dir("nested", format!("{root}/a/nested")),
                file("one.txt", format!("{root}/a/one.txt"), 11),
                file("two.txt", format!("{root}/a/nested/two.txt"), 22),
                dir("b", format!("{root}/b")),
                file("three.txt", format!("{root}/b/three.txt"), 33),
            ],
        )
        .with_root(root),
    )
}

/// An index over [`drive`], which the search walks live, the drive registered as a mounted
/// volume, and the guards that keep all of it in place.
struct Fixture {
    /// The drive's root, as the search names it.
    root: String,
    _data: tempfile::TempDir,
    _index: Index,
    _installed: Box<dyn std::any::Any>,
    _search_data: volumes::TestDataDirGuard,
    _serialized: std::sync::MutexGuard<'static, ()>,
    _one_run_at_a_time: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        get_volume_manager().unregister(DRIVE_ID);
    }
}

fn a_walkable_drive() -> Fixture {
    let serialized = test_lock();
    let one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let root = format!("{MOUNT_PREFIX}/{DRIVE_ID}");
    let provider = FakeVolumeProvider::shared();
    provider.register(DRIVE_ID, drive(&root)).mark_network(&root);
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(DRIVE_ID), drive(&root));
    let (index, installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&provider) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();
    let search_data = volumes::install_data_dir_for_test(data.path());
    Fixture {
        root,
        _data: data,
        _index: index,
        _installed: Box::new(installed),
        _search_data: search_data,
        _serialized: serialized,
        _one_run_at_a_time: one_run_at_a_time,
    }
}

/// An SFTP account registered the way a connected server is. Unregistered on drop.
const DRIVE_ID: &str = "search-golden-drive";

#[cfg(target_os = "macos")]
const MOUNT_PREFIX: &str = "/Volumes";
#[cfg(not(target_os = "macos"))]
const MOUNT_PREFIX: &str = "/media";

/// An SFTP account registered the way a connected server is. Unregistered on drop.
struct Server {
    volume_id: String,
    root: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        get_volume_manager().unregister(&self.volume_id);
    }
}

fn a_connected_sftp_server(username: &str) -> Server {
    let volume_id = sftp_volume_id("testnas.local", 22, username);
    let root = format!("{}/srv/data", sftp_app_root("testnas.local", 22, username));
    let entries = vec![FileEntry::test_row(
        "report.txt",
        format!("{root}/report.txt"),
        false,
        false,
    )];
    get_volume_manager().register(
        &volume_id,
        Arc::new(
            InMemoryVolume::with_entries("NAS", entries)
                .with_root(&root)
                .with_backend_kind(BackendKind::Sftp),
        ),
    );
    Server {
        volume_id: volume_id.into_unswept(),
        root,
    }
}

impl Fixture {
    /// An answer's text with this cell's scratch folder named `<root>`, in both spellings the
    /// answer uses (the absolute path, and a row's home-relative parent).
    fn masked(&self, text: &str) -> String {
        let home = cmdr_fs::tilde::home_folder().unwrap_or_default();
        let relative = self.root.strip_prefix(&home).map(|rest| format!("~{rest}"));
        let text = text.replace(&self.root, "<root>");
        match relative {
            Some(relative) => text.replace(&relative, "<root>"),
            None => text,
        }
    }
}

/// One golden: the whole answer, as text.
fn pin(name: &str, text: &str, expected: &str) {
    assert_eq!(text, expected, "golden `{name}`");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_walked_search_answers_its_rows_its_counts_and_the_ground_it_added() {
    let fixture = a_walkable_drive();
    let text = call(json!({ "pattern": "*.txt", "scope": format!("{}/a", fixture.root), "excludeSystemDirs": false, "maxWaitSeconds": 10 })).await;
    pin(
        "walked",
        &fixture.masked(&text),
        r##"{"ok":{"targetVolumeId":"search-golden-drive","matchCount":2,"matchCountHuman":"2 matches","returned":2,"truncated":false,"entries":[{"name":"two.txt","path":"<root>/a/nested/two.txt","parentPath":"<root>/a/nested","isDirectory":false,"sizeBytes":22,"sizeHuman":"22 B"},{"name":"one.txt","path":"<root>/a/one.txt","parentPath":"<root>/a","isDirectory":false,"sizeBytes":11,"sizeHuman":"11 B"}],"coverage":{"complete":true,"stillWalking":false,"foldersFound":2,"capped":false,"hiddenByExcludes":0,"permissionDenied":[],"offLimits":[],"declined":[],"stillCovering":[],"unresolvedScopes":[],"uncoveredScopes":[],"abandonedGround":false,"abandonedLocations":0,"failedRoots":[]},"notes":["Cmdr walked 2 folders it hasn't indexed. It remembers them for half a minute, so searching there again right away is instant."]}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_count_only_search_answers_the_counts_and_coverage_with_no_rows() {
    let fixture = a_walkable_drive();
    let text = call(json!({ "pattern": "*.txt", "scope": format!("{}/a", fixture.root), "countOnly": true, "excludeSystemDirs": false, "maxWaitSeconds": 10 })).await;
    pin(
        "count_only",
        &fixture.masked(&text),
        r##"{"ok":{"targetVolumeId":"search-golden-drive","matchCount":2,"matchCountHuman":"2 matches","returned":0,"truncated":false,"entries":[],"coverage":{"complete":true,"stillWalking":false,"foldersFound":2,"capped":false,"hiddenByExcludes":0,"permissionDenied":[],"offLimits":[],"declined":[],"stillCovering":[],"unresolvedScopes":[],"uncoveredScopes":[],"abandonedGround":false,"abandonedLocations":0,"failedRoots":[]},"notes":["Cmdr walked 2 folders it hasn't indexed. It remembers them for half a minute, so searching there again right away is instant."]}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_cap_reports_a_floor_and_the_cap() {
    let fixture = a_walkable_drive();
    let text = call(json!({ "pattern": "*.txt", "scope": fixture.root.clone(), "limit": 1, "excludeSystemDirs": false, "maxWaitSeconds": 10 })).await;
    // Which row a capped run keeps is the walk's order, so the cell pins everything around the rows.
    let mut answer: Value = serde_json::from_str(&text).expect("it's JSON");
    answer["ok"]["entries"] = json!(["<one row>"]);
    pin(
        "capped",
        &fixture.masked(&serde_json::to_string(&answer).expect("serializes")),
        r##"{"ok":{"targetVolumeId":"search-golden-drive","matchCount":3,"matchCountHuman":"≥ 3 matches","returned":1,"truncated":false,"entries":["<one row>"],"coverage":{"complete":true,"stillWalking":false,"foldersFound":4,"capped":true,"hiddenByExcludes":0,"permissionDenied":[],"offLimits":[],"declined":[],"stillCovering":[],"unresolvedScopes":[],"uncoveredScopes":[],"abandonedGround":false,"abandonedLocations":0,"failedRoots":[]},"notes":["Cmdr walked 4 folders it hasn't indexed. It remembers them for half a minute, so searching there again right away is instant."]}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_scope_is_not_covered_and_the_answer_says_so() {
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    let data = tempfile::tempdir().expect("index data dir");
    let (_index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::new(AppVolumeProvider))
        .install_for_test();
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let server = a_connected_sftp_server("test_user_1-search-golden");
    let text = call(
        json!({ "pattern": "report", "scope": server.root.clone(), "excludeSystemDirs": false, "maxWaitSeconds": 10 }),
    )
    .await;
    pin(
        "server",
        &text
            .replace(&server.root, "<root>")
            .replace(&server.volume_id, "<volume>"),
        r##"{"ok":{"targetVolumeId":"<volume>","matchCount":0,"matchCountHuman":"≥ 0 matches","returned":0,"truncated":false,"entries":[],"coverage":{"complete":false,"stillWalking":false,"foldersFound":0,"capped":false,"hiddenByExcludes":0,"permissionDenied":[],"offLimits":[],"declined":[],"stillCovering":[],"unresolvedScopes":[],"uncoveredScopes":["<root>"],"abandonedGround":false,"abandonedLocations":0,"failedRoots":[]},"notes":["Note: Cmdr can't search <root> yet: search reads a drive index, and nothing indexes or walks a server over SFTP or WebDAV. Browse it with list_dir instead."]}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_size_that_does_not_parse_is_refused_with_the_format_to_use() {
    pin(
        "bad_size_min",
        &call(json!({ "pattern": "a", "sizeMin": "lots" })).await,
        r##"{"code":-32602,"message":"Couldn't parse size: \"lots\". Use a format like \"1 MB\" (1,000,000 bytes) or \"500 KiB\" (512,000 bytes).","data":{"refusal":"badSize","field":"sizeMin","got":"lots"}}"##,
    );
    pin(
        "bad_size_max",
        &call(json!({ "pattern": "a", "sizeMax": " 12 parsecs " })).await,
        r##"{"code":-32602,"message":"Couldn't parse size: \"12 parsecs\". Use a format like \"1 MB\" (1,000,000 bytes) or \"500 KiB\" (512,000 bytes).","data":{"refusal":"badSize","field":"sizeMax","got":" 12 parsecs "}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_date_that_does_not_parse_is_refused() {
    pin(
        "bad_date_after",
        &call(json!({ "pattern": "a", "modifiedAfter": "yesterday" })).await,
        r##"{"code":-32602,"message":"Invalid date 'yesterday': the 'year' component could not be parsed","data":{"refusal":"badDate","field":"modifiedAfter","got":"yesterday"}}"##,
    );
    pin(
        "bad_date_before",
        &call(json!({ "pattern": "a", "modifiedBefore": "1969-12-31" })).await,
        r##"{"code":-32602,"message":"Date '1969-12-31' is before unix epoch","data":{"refusal":"badDate","field":"modifiedBefore","got":"1969-12-31"}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_sort_is_an_invalid_param_not_defaulted() {
    pin(
        "bad_sort",
        &call(json!({ "pattern": "a", "sortBy": "alphabetical" })).await,
        r##"{"code":-32602,"message":"'sortBy' takes one of 'relevance', 'size', or 'modified'; got \"alphabetical\".","data":{"refusal":"invalidParams","field":"sortBy","got":"alphabetical","takes":"one of 'relevance', 'size', or 'modified'"}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_that_does_not_exist_is_a_typed_miss_not_a_search() {
    let text = call(json!({ "pattern": "a", "volumeId": "no-such-volume-test" })).await;
    pin(
        "unknown_volume",
        &text,
        r##"{"ok":{"miss":"unknownVolume","location":{"volumeId":"no-such-volume-test","path":"/"},"detail":"No volume has the id `no-such-volume-test`. Call list_volumes for the ids, or send the path alone."}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_scope_across_two_volumes_is_refused_and_so_is_a_pattern_that_is_no_regex() {
    let fixture = a_walkable_drive();
    let server = a_connected_sftp_server("test_user_1-search-golden-spans");
    let spanning = call(json!({ "pattern": "a", "scope": format!("{}, {}", server.root, fixture.root) })).await;
    pin(
        "spans_volumes",
        &spanning.replace(&server.volume_id, "<volume>"),
        r##"{"code":-32602,"message":"A search covers one volume at a time. Narrow the scope to a single volume, or search them one by one.","data":{"refusal":"scopeSpansVolumes","volumeIds":["<volume>","search-golden-drive"]}}"##,
    );
    let regex =
        call(json!({ "pattern": "(", "patternType": "regex", "scope": fixture.root.clone(), "maxWaitSeconds": 10 }))
            .await;
    pin(
        "bad_regex",
        &fixture.masked(&regex),
        r##"{"code":-32602,"message":"Invalid pattern: regex parse error:\n    (\n    ^\nerror: unclosed group","data":{"refusal":"queryRefused"}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_search_of_walked_ground_is_served_from_the_index() {
    let fixture = a_walkable_drive();
    let params = json!({ "pattern": "*.txt", "scope": format!("{}/a", fixture.root), "maxWaitSeconds": 10 });
    call(params.clone()).await;
    let text = call(params).await;
    pin(
        "indexed",
        &fixture.masked(&text),
        r##"{"ok":{"targetVolumeId":"search-golden-drive","matchCount":2,"matchCountHuman":"2 matches","returned":2,"truncated":false,"entries":[{"name":"two.txt","path":"<root>/a/nested/two.txt","parentPath":"<root>/a/nested","isDirectory":false,"sizeBytes":22,"sizeHuman":"22 B"},{"name":"one.txt","path":"<root>/a/one.txt","parentPath":"<root>/a","isDirectory":false,"sizeBytes":11,"sizeHuman":"11 B"}],"coverage":{"complete":true,"stillWalking":false,"foldersFound":0,"capped":false,"hiddenByExcludes":0,"permissionDenied":[],"offLimits":[],"declined":[],"stillCovering":[],"unresolvedScopes":[],"uncoveredScopes":[],"abandonedGround":false,"abandonedLocations":0,"failedRoots":[]},"notes":[]}}"##,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pattern_type_or_a_type_outside_its_enum_is_an_invalid_param() {
    pin(
        "bad_pattern_type",
        &call(json!({ "patternType": "fuzzy" })).await,
        r##"{"code":-32602,"message":"'patternType' takes one of 'glob' or 'regex'; got \"fuzzy\".","data":{"refusal":"invalidParams","field":"patternType","got":"fuzzy","takes":"one of 'glob' or 'regex'"}}"##,
    );
    pin(
        "bad_type",
        &call(json!({ "type": "symlink" })).await,
        r##"{"code":-32602,"message":"'type' takes one of 'file' or 'dir'; got \"symlink\".","data":{"refusal":"invalidParams","field":"type","got":"symlink","takes":"one of 'file' or 'dir'"}}"##,
    );
}
