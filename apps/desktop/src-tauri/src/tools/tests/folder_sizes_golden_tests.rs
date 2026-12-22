//! Golden results for `folder_sizes`, through the dispatch on a mock app.
//!
//! Each cell registers a volume over a scratch folder and sizes paths inside it. No drive index
//! runs in a test, so every path takes the LIVE tier (one bounded stat each): a file's size, a
//! folder's kind with no total (never walked), a link with none, and a missing path as a typed
//! miss. The index tiers have no cell here (they need a running or a saved index); the crate's
//! cells pin them over a fake (`cmdr-agent-tools`' `read/sizes/tests.rs`).

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::test_support::{TestDir, native_app_path};
use crate::tools::{Caller, ToolCtx, ToolResult};

const INVALID_PARAMS: i32 = crate::tools::error_codes::INVALID_PARAMS;

/// The volume every cell registers over its scratch folder.
const VOLUME_ID: &str = "folder-sizes-golden";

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
    crate::tools::execute_tool(app.handle(), &ctx, "folder_sizes", &params).await
}

/// The whole answer as comparable text: the result, or the refusal's code, message, and data.
fn whole(result: ToolResult) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(error) => json!({ "code": error.code, "message": error.message, "data": error.data }).to_string(),
    }
}

/// A scratch folder `docs/` + `a.txt` (3 bytes) + `b.txt` (1,000 bytes) + a link `current` to
/// `docs`, registered as [`VOLUME_ID`], and its app path.
fn scratch(label: &str) -> (TestDir, String) {
    let dir = TestDir::new(label);
    std::fs::create_dir_all(dir.join("docs")).expect("dir");
    std::fs::write(dir.join("a.txt"), [b'x'; 3]).expect("a file");
    std::fs::write(dir.join("b.txt"), vec![b'x'; 1_000]).expect("a file");
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.join("docs"), dir.join("current")).expect("a link");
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

fn live_coverage(authoritative: bool) -> Value {
    json!({
        "source": "live",
        "indexStatus": "off",
        "authoritative": authoritative,
        "note": "Read live just now, because the drive index holds no row for this path.",
    })
}

fn at(path: &str) -> Value {
    json!({ "volumeId": VOLUME_ID, "path": path })
}

fn size_text(bytes: u64) -> String {
    cmdr_fs::byte_size::format_size(bytes)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_state_their_size_and_a_folder_is_never_walked_to_measure() {
    let (_dir, path) = scratch("folder-sizes-golden-live");
    let (a, b, docs) = (format!("{path}/a.txt"), format!("{path}/b.txt"), format!("{path}/docs"));
    let expected = json!({
        "asked": 3,
        "returned": 3,
        "sized": 2,
        "unknown": 1,
        "combined": 1_003,
        "combinedHuman": format!("≥ {}", size_text(1_003)),
        "rows": [
            { "location": at(&a), "kind": "file", "size": 3, "sizeHuman": size_text(3), "coverage": live_coverage(true) },
            { "location": at(&b), "kind": "file", "size": 1_000, "sizeHuman": size_text(1_000), "coverage": live_coverage(true) },
            {
                "location": at(&docs),
                "kind": "folder",
                "sizeUnknown": {
                    "why": "notIndexed",
                    "detail": "The drive index doesn't cover this folder, so it has no size, and Cmdr doesn't walk a folder live to measure it. Say it's unknown, never zero.",
                },
                "coverage": live_coverage(false),
            },
        ],
    })
    .to_string();
    assert_eq!(whole(call(json!({ "paths": [a, b, docs] })).await), expected);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_symlinked_folder_earns_no_total_and_a_missing_path_is_a_typed_miss() {
    let (_dir, path) = scratch("folder-sizes-golden-link");
    let (link, gone) = (format!("{path}/current"), format!("{path}/gone"));
    let answer: Value = serde_json::from_str(&whole(call(json!({ "paths": [link, gone] })).await)).expect("an answer");
    let rows = &answer["rows"];
    assert_eq!(
        rows[0]["kind"], "symlink",
        "a link is answered without a stat, so its target kind is unknown"
    );
    assert_eq!(rows[0]["sizeUnknown"]["why"], "link");
    assert!(rows[0].get("size").is_none(), "{}", rows[0]);
    assert_eq!(
        rows[1],
        json!({
            "miss": "notFound",
            "location": at(&gone),
            "detail": "Nothing is at this path on Golden folder. List its parent folder to check the spelling.",
        })
    );
    assert_eq!(
        (answer["sized"].clone(), answer["unknown"].clone()),
        (json!(0), json!(2))
    );
    assert!(answer.get("combined").is_none(), "nothing sized, nothing to sum");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_volume_is_a_typed_miss_row() {
    let (_dir, path) = scratch("folder-sizes-golden-volume");
    let answer: Value = serde_json::from_str(&whole(
        call(json!({ "paths": [format!("{path}/a.txt")], "volumeId": "no-such-volume" })).await,
    ))
    .expect("an answer");
    assert_eq!(answer["rows"][0]["miss"], "unknownVolume");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_params_are_refused_with_the_field_what_it_got_and_what_it_takes() {
    let refused = |got: Value, message: String| {
        json!({
            "code": INVALID_PARAMS,
            "message": message,
            "data": { "refusal": "invalidParams", "field": "paths", "got": got, "takes": "1 to 200 paths, none empty" },
        })
        .to_string()
    };
    assert_eq!(
        whole(call(json!({ "paths": [] })).await),
        refused(
            json!([]),
            "'paths' takes 1 to 200 paths, none empty; got [].".to_string()
        )
    );
    assert_eq!(
        whole(call(json!({ "paths": [""] })).await),
        refused(
            json!([""]),
            "'paths' takes 1 to 200 paths, none empty; got [\"\"].".to_string()
        )
    );
}
