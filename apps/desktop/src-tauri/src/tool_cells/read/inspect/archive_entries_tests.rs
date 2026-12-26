//! `find` over an archive's entry NAMES, and `offset` paging of both the matches and the
//! listing, over real archives on disk. Asserted on the wire JSON, the shape the model reads.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use cmdr_archive::test_fixtures::{
    FixtureFile, build_zip, build_zipcrypto_zip, dir as zip_dir, encrypted_entry, plain_entry, stored,
};
use serde_json::{Value, json};

use crate::test_support::{TestDir, ensure_scratch_root_volume};
use cmdr_agent_tools::estimate_serialized_tokens;
use cmdr_tools::testing::budget::MAX_TOOL_RESULT_TOKENS;
use cmdr_tools::testing::read::inspect::archive_entries::MAX_ARCHIVE_ENTRIES;
use cmdr_tools::testing::read::inspect::fixture::assert_text_only;
use cmdr_tools::testing::read::inspect::params::parse_params;
use cmdr_tools::testing::read::inspect::*;

fn text(name: impl Into<String>) -> FixtureFile {
    stored(name, b"x".to_vec())
}

fn write_bytes(dir: &TestDir, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn write_zip(dir: &TestDir, name: &str, entries: &[FixtureFile]) -> PathBuf {
    write_bytes(dir, name, &build_zip(entries))
}

/// The call's answer for `params` over `paths`, as the model reads it.
async fn ask(paths: &[&Path], params: Value) -> Value {
    ensure_scratch_root_volume();
    let mut call = params;
    call["paths"] = paths
        .iter()
        .map(|path| crate::test_support::native_app_path(path).wire().into_owned())
        .collect();
    let answer = serde_json::to_value(run(&call).await.expect("the call is well-formed")).unwrap();
    assert_text_only(&answer, "result");
    answer
}

/// The one row's `content` for `params` over `path`.
async fn content(path: &Path, params: Value) -> Value {
    ask(&[path], params).await["files"][0]["content"].clone()
}

/// The `nameMatches` of searching `path` for `query`.
async fn matches(path: &Path, query: &str) -> Value {
    content(path, json!({ "find": { "query": query } })).await["nameMatches"].clone()
}

fn strings(entries: &Value, key: &str) -> Vec<String> {
    entries
        .as_array()
        .unwrap_or_else(|| panic!("expected an array of entries, got {entries}"))
        .iter()
        .map(|entry| entry[key].as_str().expect("a string").to_string())
        .collect()
}

fn paths_in(matches: &Value) -> Vec<String> {
    strings(&matches["entries"], "path")
}

/// Ask page after page of `path`, resuming at offset + returned, and collect `key` of every
/// entry. `section` picks the paged part of a row's content.
async fn every_page(path: &Path, params: Value, section: fn(&Value) -> &Value, key: &str) -> (Vec<String>, usize) {
    let (mut seen, mut pages) = (Vec::new(), 0);
    loop {
        let mut call = params.clone();
        call["offset"] = json!(seen.len());
        let content = content(path, call).await;
        let page = section(&content);
        let entries = strings(&page["entries"], key);
        assert_eq!(page["returned"], json!(entries.len()));
        assert_eq!(
            page.get("offset").and_then(Value::as_u64).unwrap_or(0),
            seen.len() as u64
        );
        seen.extend(entries);
        pages += 1;
        assert_eq!(
            page["truncated"],
            json!((seen.len() as u64) < page["total"].as_u64().unwrap())
        );
        if page["truncated"] == json!(false) {
            return (seen, pages);
        }
        assert!(pages < 50, "paging makes no progress");
    }
}

// ── Matching names ────────────────────────────────────────────────────────────

#[tokio::test]
async fn find_matches_an_entry_name_three_folders_deep_with_its_path_size_and_date() {
    let dir = TestDir::new("inspect_names_deep");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[
            stored("one/two/three/README.md", b"hello".to_vec()),
            text("one/two/other.txt"),
            text("notes.txt"),
        ],
    );

    let content = content(&zip, json!({ "find": { "query": "readme" } })).await;
    assert_eq!(content["kind"], "archive");
    let found = &content["nameMatches"];
    assert_eq!(paths_in(found), ["one/two/three/README.md"]);
    let hit = &found["entries"][0];
    assert_eq!((&hit["isDir"], &hit["size"]), (&json!(false), &json!(5)));
    assert_eq!(hit["sizeHuman"], "5 B");
    assert!(hit["modified"].is_string() && hit["modifiedHuman"].is_string(), "{hit}");
    assert_eq!((&found["total"], &found["returned"]), (&json!(1), &json!(1)));
    assert_eq!(found["truncated"], false);
    assert!(found.get("scanIncomplete").is_none());

    // A name match can't pass for a content match, and the matches replace the listing.
    assert!(content.get("find").is_none(), "{content}");
    assert!(content.get("entries").is_none(), "{content}");
}

#[tokio::test]
async fn find_matches_folders_and_files_by_their_own_name_never_by_the_folder_above() {
    let dir = TestDir::new("inspect_names_own");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[zip_dir("docs/"), text("docs/notes.txt"), text("old/docs.txt")],
    );

    let found = matches(&zip, "docs").await;
    assert_eq!(
        paths_in(&found),
        ["docs", "old/docs.txt"],
        "`docs/notes.txt` sits under a match and isn't one"
    );
    assert_eq!(found["entries"][0]["isDir"], true);
    assert!(found["entries"][0].get("size").is_none(), "a folder has no size");
}

#[tokio::test]
async fn find_on_a_folder_inside_the_archive_searches_only_below_it() {
    let dir = TestDir::new("inspect_names_inner");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[text("README"), text("a/README"), text("a/b/README"), text("c/README")],
    );

    let content = content(&zip.join("a"), json!({ "find": { "query": "README" } })).await;
    assert_eq!(content["inner"], "a");
    assert_eq!(
        paths_in(&content["nameMatches"]),
        ["a/README", "a/b/README"],
        "paths run from the archive's root, so each joins onto the archive's path"
    );
}

#[tokio::test]
async fn find_on_names_keeps_the_regex_and_case_flags() {
    let dir = TestDir::new("inspect_names_flags");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[text("README"), text("readme.txt"), text("x/notes.txt")],
    );

    let cased = content(&zip, json!({ "find": { "query": "README", "caseSensitive": true } })).await;
    assert_eq!(paths_in(&cased["nameMatches"]), ["README"]);
    let regex = content(
        &zip,
        json!({ "find": { "query": "^(read|not).*\\.txt$", "regex": true } }),
    )
    .await;
    assert_eq!(paths_in(&regex["nameMatches"]), ["readme.txt", "x/notes.txt"]);
}

#[tokio::test]
async fn an_archive_with_no_matching_name_says_zero_rather_than_listing() {
    let dir = TestDir::new("inspect_names_none");
    let zip = write_zip(&dir, "bundle.zip", &[text("notes.txt")]);

    let content = content(&zip, json!({ "find": { "query": "readme" } })).await;
    assert_eq!(
        content["nameMatches"],
        json!({ "entries": [], "total": 0, "returned": 0, "truncated": false })
    );
    assert!(content.get("entries").is_none());
}

/// A Mac's archive often holds decomposed names while a person types composed ones, and a name the
/// model copied off a share arrives decomposed while the archive holds it composed.
#[tokio::test]
async fn a_name_matches_in_whichever_unicode_form_the_query_arrives() {
    let dir = TestDir::new("inspect_names_unicode");
    let (composed, decomposed) = ("r\u{e9}sum\u{e9}", "re\u{301}sume\u{301}");
    for (stored, query) in [(decomposed, composed), (composed, decomposed)] {
        let zip = write_zip(&dir, "bundle.zip", &[text(format!("{stored}.txt"))]);
        assert_eq!(matches(&zip, query).await["total"], 1, "{stored:?} for {query:?}");
    }
}

#[tokio::test]
async fn an_encrypted_entrys_name_matches_and_says_its_encrypted() {
    let dir = TestDir::new("inspect_names_encrypted");
    let zip = write_bytes(
        &dir,
        "locked.zip",
        &build_zipcrypto_zip(
            &[
                encrypted_entry("private/secret.txt", b"top secret".to_vec()),
                plain_entry("open.txt", b"public".to_vec()),
            ],
            "hunter2",
        ),
    );

    let content = content(&zip, json!({ "find": { "query": "secret" } })).await;
    let found = &content["nameMatches"];
    assert_eq!(paths_in(found), ["private/secret.txt"]);
    assert_eq!(found["entries"][0]["encrypted"], true);
    assert_eq!(content["hasEncryptedEntries"], true);
}

#[tokio::test]
async fn an_archive_inside_the_archive_matches_by_name_and_isnt_opened() {
    let dir = TestDir::new("inspect_names_nested");
    let zip = write_zip(
        &dir,
        "outer.zip",
        &[stored("needle.zip", build_zip(&[text("needle-inside.txt")]))],
    );

    assert_eq!(paths_in(&matches(&zip, "needle").await), ["needle.zip"]);
}

#[tokio::test]
async fn one_call_searches_a_zips_names_and_a_text_files_lines() {
    let dir = TestDir::new("inspect_names_mixed");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[
            stored("a/readme.txt", b"nothing here\n".to_vec()),
            stored("a/b.txt", b"see the readme\n".to_vec()),
        ],
    );
    let plain = write_bytes(&dir, "plain.txt", b"first\nthe readme says so\n");

    let answer = ask(
        &[&zip, &plain, &zip.join("a/b.txt")],
        json!({ "find": { "query": "readme" } }),
    )
    .await;
    let [archive, lines, member] = [0, 1, 2].map(|i| &answer["files"][i]["content"]);
    assert_eq!(paths_in(&archive["nameMatches"]), ["a/readme.txt"]);
    assert_eq!(lines["kind"], "text");
    assert_eq!(lines["find"]["lines"][0]["line"], 2);
    assert!(lines.get("nameMatches").is_none());
    assert_eq!(
        member["find"]["totalMatches"], 1,
        "a file inside the archive is still searched by its text"
    );
}

/// The runner's deadline flips the flag: what the walk saw is a floor, and it says so.
#[test]
fn a_walk_the_deadline_stopped_says_so() {
    ensure_scratch_root_volume();
    let dir = TestDir::new("inspect_names_cancel");
    let zip = write_zip(&dir, "bundle.zip", &[text("readme.txt")]);
    let params = parse_params(&json!({ "paths": ["/x"], "find": { "query": "readme" } })).unwrap();

    let row = inspect_path_asking(
        &crate::test_support::native_app_path(&zip).wire(),
        &params.into_ask(),
        &AtomicBool::new(true),
    );
    let found = &serde_json::to_value(row).unwrap()["content"]["nameMatches"];
    assert_eq!(found["scanIncomplete"], true, "{found}");
    assert_eq!(found["total"], 0);
}

// ── Paging ────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn more_matches_than_one_answer_holds_page_to_the_end() {
    let dir = TestDir::new("inspect_names_paged");
    let count = MAX_ARCHIVE_ENTRIES * 2 + 7;
    let mut entries: Vec<_> = (0..count).map(|i| text(format!("d{}/hit-{i:03}.txt", i % 3))).collect();
    entries.push(text("d1/miss.txt"));
    let zip = write_zip(&dir, "many.zip", &entries);
    let find = json!({ "find": { "query": "hit" } });

    let first = content(&zip, find.clone()).await["nameMatches"].clone();
    assert_eq!(
        (&first["total"], &first["returned"], &first["truncated"]),
        (&json!(count), &json!(MAX_ARCHIVE_ENTRIES), &json!(true)),
        "the total counts past the page"
    );

    let (mut seen, pages) = every_page(&zip, find, |content| &content["nameMatches"], "path").await;
    assert_eq!(pages, 3);
    seen.sort();
    let mut expected: Vec<String> = (0..count).map(|i| format!("d{}/hit-{i:03}.txt", i % 3)).collect();
    expected.sort();
    assert_eq!(seen, expected, "every match once, none skipped or repeated");
}

#[tokio::test]
async fn a_listing_past_the_entry_cap_pages_to_the_end() {
    let dir = TestDir::new("inspect_names_listing_paged");
    let expected: Vec<String> = (0..MAX_ARCHIVE_ENTRIES + 5).map(|i| format!("f-{i:03}.txt")).collect();
    let entries: Vec<_> = expected.iter().map(text).collect();
    let zip = write_zip(&dir, "many.zip", &entries);

    let (seen, pages) = every_page(&zip, json!({}), |content| content, "name").await;
    assert_eq!((seen, pages), (expected, 2));
}

#[tokio::test]
async fn an_offset_past_the_end_returns_nothing_and_keeps_the_honest_total() {
    let dir = TestDir::new("inspect_names_past_end");
    let zip = write_zip(&dir, "bundle.zip", &[text("hit-1"), text("hit-2")]);
    let past = json!({ "entries": [], "total": 2, "returned": 0, "offset": 50, "truncated": false });

    let found = content(&zip, json!({ "find": { "query": "hit" }, "offset": 50 })).await;
    assert_eq!(found["nameMatches"], past);

    let listed = content(&zip, json!({ "offset": 50 })).await;
    for key in ["entries", "total", "returned", "offset", "truncated"] {
        assert_eq!(listed[key], past[key], "{key}");
    }
}

/// 200 long paths outgrow one tool result, so the page is cut by size too, and still resumes.
#[tokio::test]
async fn a_page_of_long_paths_fits_one_tool_result_and_resumes() {
    let dir = TestDir::new("inspect_names_long");
    let folder = format!("{}/{}", "a".repeat(120), "b".repeat(120));
    let expected: Vec<String> = (0..MAX_ARCHIVE_ENTRIES)
        .map(|i| format!("{folder}/hit-{i:03}"))
        .collect();
    let entries: Vec<_> = expected.iter().map(text).collect();
    let zip = write_zip(&dir, "long.zip", &entries);
    let find = json!({ "find": { "query": "hit" } });

    let first = content(&zip, find.clone()).await["nameMatches"].clone();
    assert!(
        estimate_serialized_tokens(&first["entries"]) <= MAX_TOOL_RESULT_TOKENS + MAX_ARCHIVE_ENTRIES,
        "the page outgrew one tool result"
    );
    let (seen, pages) = every_page(&zip, find, |content| &content["nameMatches"], "path").await;
    assert!(pages > 1);
    assert_eq!(seen, expected);
}

/// An archive can record a name no disk could hold. Whole, one alone would outgrow a tool result, and
/// a page always carries at least one entry.
#[tokio::test]
async fn a_hostile_long_name_is_cut_and_says_so() {
    let dir = TestDir::new("inspect_names_hostile_long");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[text(format!("hit-{}", "x".repeat(60_000))), text("hit.txt")],
    );

    let found = matches(&zip, "hit").await;
    let listed = content(&zip, json!({})).await;
    for (page, key) in [(&found, "path"), (&listed, "name")] {
        assert_eq!((&page["total"], &page["returned"]), (&json!(2), &json!(2)));
        assert!(
            estimate_serialized_tokens(&page["entries"]) <= MAX_TOOL_RESULT_TOKENS,
            "one name outgrew a tool result"
        );
        let entries = page["entries"].as_array().unwrap();
        let long = entries
            .iter()
            .find(|entry| entry["nameCut"] == true)
            .expect("a cut name");
        assert!(long[key].as_str().unwrap().ends_with('…'));
        let whole = entries
            .iter()
            .find(|entry| entry[key] == "hit.txt")
            .expect("the real name");
        assert!(whole.get("nameCut").is_none(), "{whole}");
    }
}

// ── Names as paths ────────────────────────────────────────────────────────────

/// What a matched path can reach when the model asks for it next: only what the archive holds, and
/// never a protected place's contents, whose name may flow.
#[tokio::test]
async fn a_matched_path_leads_nowhere_but_into_the_archive() {
    let dir = TestDir::new("inspect_names_as_paths");
    write_bytes(&dir, "hit-outside.txt", b"outside");
    let zip = write_zip(
        &dir,
        "bundle.zip",
        &[
            text("../hit-outside.txt"),
            stored("/etc/hit-absolute", b"inside".to_vec()),
            text(".ssh/hit_rsa"),
        ],
    );

    let mut found = paths_in(&matches(&zip, "hit").await);
    found.sort();
    assert_eq!(found, [".ssh/hit_rsa", "etc/hit-absolute"], "a `..` name never lists");

    let next: Vec<PathBuf> = found.iter().map(|path| zip.join(path)).collect();
    let answer = ask(&[&next[0], &next[1]], json!({})).await;
    assert_eq!(answer["files"][0]["status"], "protected");
    assert_eq!(answer["files"][1]["content"]["window"]["content"], "inside");
}

#[test]
fn a_bad_offset_is_refused_before_any_file_opens() {
    for offset in [json!(-1), json!(1.5), json!("ten")] {
        assert!(
            parse_params(&json!({ "paths": ["/x"], "offset": offset })).is_err(),
            "{offset} isn't a count"
        );
    }
}
