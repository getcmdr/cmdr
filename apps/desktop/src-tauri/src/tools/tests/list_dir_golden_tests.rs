//! Golden results for `list_dir`, through the dispatch on a mock app.
//!
//! Each cell pins the WHOLE answer (the result's serialized text, or the refusal's code, message,
//! and data), so a handler that moves (into `cmdr-agent-tools`, #1993 M3b) has to give the same
//! bytes, key order included (the app builds serde_json with `preserve_order`). The tools-list
//! fixture pins only schemas; these pin results.
//!
//! Each cell registers a volume rooted at a scratch folder of its own and lists inside it, so the
//! read is a LIVE one: no drive index runs in a test, and the volume has no stored one. The index and offline tiers have no cell here (they need a running
//! or a saved index); the shapers behind them are pinned by `read/listing/tests.rs` and
//! `transcript_179_tests.rs`, which move or adapt with the handler.
//!
//! Modified times are set to a fixed instant (12:13 UTC, so every zone from UTC-12 to UTC+11
//! speaks the same date).

use std::io::Write;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::test_support::{TestDir, native_app_path};
use crate::tools::{Caller, ToolCtx, ToolResult};

const INVALID_PARAMS: i32 = crate::tools::error_codes::INVALID_PARAMS;

/// 2023-11-14T12:13:20Z.
const MODIFIED: u64 = 1_699_964_000;

/// One call through `execute_tool`, as a direct-mode outside client.
async fn call(params: Value) -> ToolResult {
    let app = tauri::test::mock_app();
    let ctx = ToolCtx {
        caller: Caller::External { direct: true },
        cancel: CancellationToken::new(),
        conversation_id: None,
        asked: None,
        agent: None,
    };
    crate::tools::execute_tool(app.handle(), &ctx, "list_dir", &params).await
}

/// The whole answer as comparable text: the result, or the refusal's code, message, and data.
fn whole(result: ToolResult) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(error) => json!({ "code": error.code, "message": error.message, "data": error.data }).to_string(),
    }
}

fn dated(path: &std::path::Path) {
    // Read-only handle: a folder can't be opened for writing, and `futimens` needs ownership only.
    #[cfg(unix)]
    let file = std::fs::File::open(path).expect("open to date");
    // Windows opens a folder only with `FILE_FLAG_BACKUP_SEMANTICS`, and `SetFileTime` needs
    // `FILE_WRITE_ATTRIBUTES` (a plain read handle is refused with "Access is denied").
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .expect("open to date")
    };
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(MODIFIED))
        .expect("set the modified time");
}

fn write_file(path: &std::path::Path, bytes: usize) {
    std::fs::write(path, vec![b'x'; bytes]).expect("write a file");
    dated(path);
}

/// The volume every cell registers over its scratch folder.
const VOLUME_ID: &str = "list-dir-golden";

/// A scratch folder `docs/` + `a.txt` (3 bytes) + `b.txt` (1,000 bytes) registered as the volume
/// [`VOLUME_ID`] (named "Golden folder"), and its app path.
fn scratch(label: &str) -> (TestDir, String) {
    let dir = TestDir::new(label);
    std::fs::create_dir_all(dir.join("docs")).expect("dir");
    dated(&dir.join("docs"));
    write_file(&dir.join("a.txt"), 3);
    write_file(&dir.join("b.txt"), 1_000);
    crate::file_system::volume::manager::get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(VOLUME_ID),
        std::sync::Arc::new(cmdr_local::LocalVolume::local_folder(
            "Golden folder",
            &*dir,
            crate::volume_host::host(),
        )),
    );
    let path = native_app_path(&*dir).wire().into_owned();
    (dir, path)
}

/// The volume block the scratch volume carries with no space polled: just its id.
const VOLUME: &str = r#""volume":{"id":"list-dir-golden"}"#;

fn row(name: &str, size: Option<u64>, is_directory: bool) -> String {
    let mut out = format!(r#"{{"name":"{name}""#);
    if is_directory {
        out.push_str(r#","isDirectory":true"#);
    }
    if let Some(size) = size {
        let human = cmdr_fs::byte_size::format_size(size);
        out.push_str(&format!(r#","size":{size},"sizeHuman":"{human}""#));
    }
    out.push_str(&format!(r#","modified":{MODIFIED},"modifiedHuman":"2023-11-14"}}"#));
    out
}

const LIVE_NOTE: &str = "Read live just now, because the drive index doesn't list this folder. Folder sizes need the index, so they're absent.";

fn listing(path: &str, children: &[String], total: usize, offset: usize, truncated: bool, sorted_by: &str) -> String {
    let mut out = format!(
        r#"{{"location":{{"volumeId":"list-dir-golden","path":{path:?}}},"coverage":{{"source":"live","indexStatus":"off","authoritative":true,"note":{LIVE_NOTE:?}}},{VOLUME},"children":[{}],"total":{total},"returned":{}"#,
        children.join(","),
        children.len()
    );
    if offset > 0 {
        out.push_str(&format!(r#","offset":{offset}"#));
    }
    if truncated {
        out.push_str(r#","truncated":true"#);
    }
    out.push_str(&format!(r#","sortedBy":"{sorted_by}"}}"#));
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_folder_lists_its_children_by_name_with_the_coverage_it_earned() {
    let (_dir, path) = scratch("list-dir-golden-live");
    let expected = listing(
        &path,
        &[
            row("docs", None, true),
            row("a.txt", Some(3), false),
            row("b.txt", Some(1_000), false),
        ],
        3,
        0,
        false,
        "name",
    );
    // Name order is the panes': folders first, names collated (#2107).
    assert_eq!(whole(call(json!({ "path": path })).await), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordering_paging_and_the_type_filter_shape_the_page() {
    let (_dir, path) = scratch("list-dir-golden-paging");

    // Size, biggest first; the folder's size is unknown, so it sorts last.
    let by_size = listing(
        &path,
        &[
            row("b.txt", Some(1_000), false),
            row("a.txt", Some(3), false),
            row("docs", None, true),
        ],
        3,
        0,
        false,
        "size",
    );
    assert_eq!(whole(call(json!({ "path": path, "sortBy": "size" })).await), by_size);

    // A middle page of the name-descending order: the folder still leads, each group flips.
    let page = listing(&path, &[row("b.txt", Some(1_000), false)], 3, 1, true, "name");
    assert_eq!(
        whole(call(json!({ "path": path, "order": "desc", "limit": 1, "offset": 1 })).await),
        page
    );

    // Only files: the total counts what matched, and modified-ascending ties break on name.
    let files = listing(
        &path,
        &[row("a.txt", Some(3), false), row("b.txt", Some(1_000), false)],
        2,
        0,
        false,
        "modified",
    );
    assert_eq!(
        whole(call(json!({ "path": path, "type": "file", "sortBy": "modified", "order": "asc" })).await),
        files
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_is_not_there_and_a_file_are_typed_misses() {
    let (_dir, path) = scratch("list-dir-golden-misses");
    let gone = format!("{path}/gone");
    assert_eq!(
        whole(call(json!({ "path": gone })).await),
        json!({
            "miss": "notFound",
            "location": { "volumeId": VOLUME_ID, "path": gone },
            "detail": "Nothing is at this path on Golden folder. List its parent folder to check the spelling.",
        })
        .to_string()
    );
    let file = format!("{path}/a.txt");
    assert_eq!(
        whole(call(json!({ "path": file })).await),
        json!({
            "miss": "notAFolder",
            "location": { "volumeId": VOLUME_ID, "path": file },
            "detail": "This path is a file, so there's no folder to list. Call `inspect_file` to read about it, or list its parent folder.",
        })
        .to_string()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_volume_is_a_typed_miss_with_where_the_path_would_live() {
    let (_dir, path) = scratch("list-dir-golden-volume");
    let answer = whole(call(json!({ "path": path, "volumeId": "no-such-volume" })).await);
    let value: Value = serde_json::from_str(&answer).expect("an answer");
    assert_eq!(value["miss"], "unknownVolume");
    assert_eq!(value["location"], json!({ "volumeId": "no-such-volume", "path": path }));
    // The whole text, so the order of the miss's keys is pinned too.
    assert_eq!(answer, golden_volume_not_found(&path));
}

fn golden_volume_not_found(path: &str) -> String {
    // Built from the shipped answer on 2026-12-19 and read through once: the miss names the volume
    // it can't find and lists none nearby for a path on the boot disk.
    json!({
        "miss": "unknownVolume",
        "location": { "volumeId": "no-such-volume", "path": path },
        "detail": "No volume has the id `no-such-volume`. Call list_volumes for the ids, or send the path alone.",
    })
    .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_lists_as_a_folder_read_from_inside_the_archive() {
    let (dir, path) = scratch("list-dir-golden-archive");
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.add_directory("docs", options).expect("add dir");
    writer.start_file("readme.txt", options).expect("start file");
    writer.write_all(b"hello").expect("write entry");
    std::fs::write(dir.join("release.zip"), writer.finish().expect("finish").into_inner()).expect("write zip");

    let answer: Value =
        serde_json::from_str(&whole(call(json!({ "path": format!("{path}/release.zip") })).await)).expect("an answer");
    assert_eq!(answer["coverage"]["source"], "archive");
    let names: Vec<&str> = answer["children"]
        .as_array()
        .expect("children")
        .iter()
        .filter_map(|child| child["name"].as_str())
        .collect();
    assert_eq!(names, ["docs", "readme.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_params_are_refused_with_the_field_what_it_got_and_what_it_takes() {
    let (_dir, path) = scratch("list-dir-golden-params");
    let refused =
        |message: &str, data: Value| json!({ "code": INVALID_PARAMS, "message": message, "data": data }).to_string();
    let invalid = |field: &str, got: Value, takes: &str| json!({ "refusal": "invalidParams", "field": field, "got": got, "takes": takes });
    assert_eq!(
        whole(call(json!({ "path": path, "sortBy": "color" })).await),
        refused(
            "'sortBy' takes one of 'name', 'size', or 'modified'; got \"color\".",
            invalid("sortBy", json!("color"), "one of 'name', 'size', or 'modified'")
        )
    );
    assert_eq!(
        whole(call(json!({ "path": path, "order": "sideways" })).await),
        refused(
            "'order' takes one of 'asc' or 'desc'; got \"sideways\".",
            invalid("order", json!("sideways"), "one of 'asc' or 'desc'")
        )
    );
    assert_eq!(
        whole(call(json!({ "path": path, "type": "socket" })).await),
        refused(
            "'type' takes one of 'file' or 'dir'; got \"socket\".",
            invalid("type", json!("socket"), "one of 'file' or 'dir'")
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_negative_or_fractional_limit_and_an_empty_path_are_refused_with_their_field() {
    let (_dir, path) = scratch("list-dir-golden-numbers");
    let refused = |field: &str, got: Value, takes: &str, message: String| {
        json!({
            "code": INVALID_PARAMS,
            "message": message,
            "data": { "refusal": "invalidParams", "field": field, "got": got, "takes": takes },
        })
        .to_string()
    };
    assert_eq!(
        whole(call(json!({ "path": path, "limit": -1 })).await),
        refused(
            "limit",
            json!(-1),
            "a non-negative whole number",
            "'limit' takes a non-negative whole number; got -1.".to_string()
        )
    );
    assert_eq!(
        whole(call(json!({ "path": path, "limit": 1.5 })).await),
        refused(
            "limit",
            json!(1.5),
            "a non-negative whole number",
            "'limit' takes a non-negative whole number; got 1.5.".to_string()
        )
    );
    assert_eq!(
        whole(call(json!({ "path": "" })).await),
        refused(
            "path",
            json!(""),
            "a folder path",
            "'path' takes a folder path; got \"\".".to_string()
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_offset_past_the_live_cap_is_refused_with_its_own_token() {
    let (_dir, path) = scratch("list-dir-golden-cap");
    assert_eq!(
        whole(call(json!({ "path": path, "offset": 10_000 })).await),
        json!({
            "code": INVALID_PARAMS,
            "message": "This folder is read live, which keeps its first 10,000 entries, so offset 10000 is past them. List a subfolder, or search it with a name pattern.",
            "data": { "refusal": "offsetPastLiveCap", "offset": 10_000, "cap": 10_000 },
        })
        .to_string()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_that_is_no_whole_number_is_refused_and_one_past_the_ceiling_clamps() {
    let (_dir, path) = scratch("list-dir-golden-limit");
    assert_eq!(
        whole(call(json!({ "path": path, "limit": "many" })).await),
        json!({
            "code": INVALID_PARAMS,
            "message": "'limit' takes a non-negative whole number; got \"many\".",
            "data": { "refusal": "invalidParams", "field": "limit", "got": "many", "takes": "a non-negative whole number" },
        })
        .to_string()
    );
    // 0 clamps up to one row.
    let one = whole(call(json!({ "path": path, "limit": 0 })).await);
    let value: Value = serde_json::from_str(&one).expect("an answer");
    assert_eq!(value["returned"], 1);
    assert_eq!(value["truncated"], true);
}
