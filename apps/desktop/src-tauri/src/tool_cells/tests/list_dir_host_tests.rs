//! `list_dir` through the crate's handler over a host of fixtures (`hosted/test_host.rs`): a live
//! read of a real folder through a real local volume, a read inside an archive, the privacy gate
//! ahead of both, and the misses a dropped session or a hung share answers. The pure shapers have
//! their cells in `crates/cmdr-agent-tools/src/read/listing/`; the index tiers, over the app's
//! real index, are `transcript_179_tests.rs`.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeFacts, VolumeKind};
use cmdr_fs::volume::{ConnectionState, Volume};
use serde_json::{Value, json};

use crate::test_support::{TestDir, native_app_path};
use crate::tool_cells::registry_volumes::RegistryVolumes;
use cmdr_agent_tools::LiveListing;
use cmdr_tools::testing::hosted::test_host::{Disk, NoIndex, Route, Volumes, call, host};

const VOLUME_ID: &str = "lan";

fn facts_for(root: &str, connection_state: Option<ConnectionState>) -> VolumeFacts {
    VolumeFacts {
        volumes: vec![VolumeFact {
            id: VOLUME_ID.to_string(),
            name: "testshare on testnas".to_string(),
            kind: VolumeKind::Smb,
            root: root.to_string(),
            live: true,
            connection_state,
            earlier_roots: Vec::new(),
            index: IndexSources::none(VOLUME_ID),
            share: None,
        }],
        mount_areas: Vec::new(),
    }
}

fn local_volume(dir: &TestDir) -> Arc<dyn Volume> {
    Arc::new(cmdr_local::LocalVolume::local_folder(
        "testshare",
        &**dir,
        crate::volume_host::host(),
    ))
}

/// One `list_dir` of `path` (an app path under `dir`'s root) through `volumes`; the answer, or
/// the refusal as text.
async fn list_with(
    dir: &TestDir,
    path: &str,
    params: Value,
    disk: Disk,
    volumes: impl LiveListing + 'static,
) -> Result<Value, String> {
    let root = native_app_path(dir).wire().into_owned();
    let host = host(facts_for(&root, None), volumes, disk, Arc::new(NoIndex));
    let mut params = params;
    params["path"] = json!(format!("{root}/{path}"));
    params["volumeId"] = json!(VOLUME_ID);
    cmdr_agent_tools::read::list_dir(&host, &call(), &params)
        .await
        .map_err(|failure| failure.message)
}

async fn list(dir: &TestDir, path: &str) -> Value {
    let volumes = RegistryVolumes::of(VOLUME_ID, local_volume(dir));
    list_with(dir, path, json!({}), Disk { question_open: false }, volumes)
        .await
        .expect("answers")
}

fn names(answer: &Value) -> Vec<&str> {
    answer["children"]
        .as_array()
        .unwrap_or_else(|| panic!("children in {answer}"))
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect()
}

// ── A real folder ─────────────────────────────────────────────────────────────

/// Every OS: on Windows the folder is a `C:/…` one, which `gate_local`'s link walk once
/// placed from `/` and missed (#1411).
#[tokio::test]
async fn a_live_read_lists_a_real_folder_through_its_volume() {
    let dir = TestDir::new("live-real-read");
    let folder = dir.join("documents");
    std::fs::create_dir_all(folder.join("2024")).expect("dirs");
    std::fs::write(folder.join("receipt.pdf"), b"%PDF").expect("file");
    let folder_text = native_app_path(&folder).wire().into_owned();
    let answer = list(&dir, "documents").await;

    assert_eq!(answer["coverage"]["source"], "live");
    assert_eq!(names(&answer), ["2024", "receipt.pdf"]);
    assert_eq!(answer["location"], json!({ "volumeId": "lan", "path": folder_text }));
}

#[tokio::test]
async fn a_missing_folder_read_live_is_a_typed_miss_not_an_empty_listing() {
    let dir = TestDir::new("live-real-missing");
    let root = native_app_path(&dir).wire().into_owned();
    let answer = list(&dir, "gone").await;
    assert_eq!(answer["miss"], "notFound");
    assert_eq!(
        answer["location"],
        json!({ "volumeId": "lan", "path": format!("{root}/gone") })
    );
    assert!(answer.get("children").is_none());
}

/// A file listed as a folder answered `unreachable`, "stopped answering … may have
/// disconnected", about the boot disk itself (seen 2026-11-27 on a plain `.zip`).
#[tokio::test]
async fn a_file_read_live_is_not_a_folder_and_not_an_unreachable_volume() {
    let dir = TestDir::new("live-real-file");
    std::fs::write(dir.join("notes.zip"), b"PK").expect("write file");
    let root = native_app_path(&dir).wire().into_owned();
    let answer = list(&dir, "notes.zip").await;
    assert_eq!(answer["miss"], "notAFolder");
    assert_eq!(
        answer["location"],
        json!({ "volumeId": "lan", "path": format!("{root}/notes.zip") })
    );
}

async fn dropped_read_detail(connection_state: Option<ConnectionState>) -> String {
    let dir = TestDir::new("live-dropped");
    let root = native_app_path(&dir).wire().into_owned();
    // The volume left between the resolve and the read: the dropped-session path.
    let host = host(
        facts_for(&root, connection_state),
        Volumes::none(),
        Disk { question_open: false },
        Arc::new(NoIndex),
    );
    let params = json!({ "path": format!("{root}/documents"), "volumeId": VOLUME_ID });
    let answer = cmdr_agent_tools::read::list_dir(&host, &call(), &params)
        .await
        .expect("answers");
    assert_eq!(answer["miss"], "unreachable");
    answer["detail"].as_str().expect("detail").to_string()
}

/// A session Cmdr owns that drops mid-read points the model at `connect_volume`, which waits
/// for the reconnect, instead of at the user. Regression anchor: a NAS whose smb2 session had
/// gone stale answered one read with "Tell the user it may have disconnected", so the agent
/// wrote it off for the whole answer while Cmdr reconnected it nine seconds later.
#[tokio::test]
async fn a_dropped_session_points_at_connect_volume_and_an_os_mount_at_the_user() {
    for state in [ConnectionState::Direct, ConnectionState::Disconnected] {
        let detail = dropped_read_detail(Some(state)).await;
        assert!(
            detail.contains("`connect_volume` with volumeId `lan`"),
            "{state:?}: {detail}"
        );
    }
    for state in [Some(ConnectionState::OsMount), None] {
        let detail = dropped_read_detail(state).await;
        assert!(!detail.contains("connect_volume"), "{state:?}: {detail}");
    }
}

// ── Inside an archive ─────────────────────────────────────────────────────────

/// A real zip's bytes. A `name` ending in `/` becomes a directory entry.
fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        if let Some(dir) = name.strip_suffix('/') {
            writer.add_directory(dir, opts).expect("add dir");
        } else {
            writer.start_file(*name, opts).expect("start file");
            writer.write_all(content).expect("write entry");
        }
    }
    writer.finish().expect("finish zip").into_inner()
}

fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
    std::fs::write(path, zip_bytes(entries)).expect("write zip");
}

/// A folder holding `release.zip` (a `docs/` folder, a file, a real nested zip
/// `nested.zip`, and `inner.zip`, a file named like a zip that isn't one) under
/// `guarded/`, so a policy can guard the archive's own path.
fn folder_with_release_zip(label: &str) -> TestDir {
    let dir = TestDir::new(label);
    std::fs::create_dir_all(dir.join("guarded")).expect("dir");
    let nested = zip_bytes(&[("notes.txt", b"nested notes")]);
    build_zip(
        &dir.join("guarded/release.zip"),
        &[
            ("docs/", b""),
            ("docs/guide.md", b"# Guide"),
            ("readme.txt", b"hello"),
            ("inner.zip", b"PK\x03\x04not-a-real-archive-body"),
            ("nested.zip", &nested),
        ],
    );
    dir
}

#[tokio::test]
async fn a_zip_root_lists_its_entries_and_says_they_come_from_an_archive() {
    let dir = folder_with_release_zip("live-archive-root");
    let answer = list(&dir, "guarded/release.zip").await;

    assert_eq!(
        names(&answer),
        ["docs", "inner.zip", "nested.zip", "readme.txt"],
        "{answer}"
    );
    assert_eq!(answer["coverage"]["source"], "archive");
    assert_eq!(answer["coverage"]["authoritative"], true);
    assert!(
        answer["coverage"]["note"]
            .as_str()
            .is_some_and(|note| note.contains("archive")),
        "{answer}"
    );
    let root = native_app_path(&dir).wire().into_owned();
    assert_eq!(
        answer["location"],
        json!({ "volumeId": VOLUME_ID, "path": format!("{root}/guarded/release.zip") })
    );
}

#[tokio::test]
async fn a_folder_inside_a_zip_lists_its_entries() {
    let dir = folder_with_release_zip("live-archive-sub");
    let answer = list(&dir, "guarded/release.zip/docs").await;

    assert_eq!(names(&answer), ["guide.md"], "{answer}");
    assert_eq!(answer["children"][0]["size"], 7);
    assert_eq!(answer["coverage"]["source"], "archive");
}

#[tokio::test]
async fn the_privacy_gate_refuses_a_guarded_archive_before_anything_reads_it() {
    let dir = folder_with_release_zip("live-archive-gated");
    let volumes = RegistryVolumes::of(VOLUME_ID, local_volume(&dir));
    let routed = Arc::clone(&volumes.routed);
    let answer = list_with(
        &dir,
        "guarded/release.zip/docs",
        json!({}),
        Disk { question_open: true },
        volumes,
    )
    .await
    .expect("answers");

    assert_eq!(answer["miss"], "needsDiskAccess", "{answer}");
    assert!(
        !routed.load(Ordering::SeqCst),
        "the resolve stats and sniffs the archive, so it must not run"
    );
}

/// An archive inside an archive lists through its own route, as the pane browses it.
#[tokio::test]
async fn an_archive_inside_an_archive_lists_its_entries() {
    let dir = folder_with_release_zip("live-archive-nested");
    let answer = list(&dir, "guarded/release.zip/nested.zip").await;

    assert_eq!(names(&answer), ["notes.txt"], "{answer}");
    assert_eq!(answer["coverage"]["source"], "archive");
}

/// A file inside an archive that's only NAMED like one: the archive can't be
/// opened, a fact about its bytes, ❌ never the share having stopped answering.
#[tokio::test]
async fn a_nested_file_named_like_an_archive_that_isnt_one_is_not_a_folder() {
    let dir = folder_with_release_zip("live-archive-not-nested");
    let answer = list(&dir, "guarded/release.zip/inner.zip").await;

    assert_eq!(answer["miss"], "notAFolder", "{answer}");
    assert!(
        answer["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("can't open it")),
        "{answer}"
    );
}

#[tokio::test]
async fn a_file_inside_a_zip_is_not_a_folder() {
    let dir = folder_with_release_zip("live-archive-file");
    let answer = list(&dir, "guarded/release.zip/readme.txt").await;

    assert_eq!(answer["miss"], "notAFolder", "{answer}");
}

/// An archive on a hung share can't be confirmed or ruled out, so the read is a
/// volume not answering, ❌ never a plain folder read off a guess.
#[tokio::test]
async fn an_archive_the_resolve_couldnt_decide_is_unreachable() {
    let dir = folder_with_release_zip("live-archive-undecided");
    let volumes = Volumes::of(VOLUME_ID, local_volume(&dir), Route::Undecided);
    let answer = list_with(
        &dir,
        "guarded/release.zip/docs",
        json!({}),
        Disk { question_open: false },
        volumes,
    )
    .await
    .expect("answers");

    assert_eq!(answer["miss"], "unreachable", "{answer}");
}
