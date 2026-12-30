//! `extract_archive`'s cells, through the tool's own door (decode, run, shape). An archive is
//! hostile input: every cell that lands entries runs a real zip, tar, or 7z through the real
//! archive reader, the transfer layer's gate (`FsGate`: the host's rules in miniature), and the
//! engine. The real rules, over the app's own volume routing, have their cells in the app
//! (`tool_cells/extract_path_tests.rs`). Unix only: the cells place real temp paths under `/`.
#![cfg(unix)]

use std::sync::Arc;

use cmdr_archive::test_fixtures::{
    build_encrypted_7z, build_solid_7z, build_zip, build_zipcrypto_zip, deflated, dir, encrypted_entry,
    patch_equal_len, plain_entry, stored,
};
use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::app_path::app_text;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume, root_volume_id};
use cmdr_operations::SkipCause;
use serde_json::{Value, json};

use super::*;
use crate::test_support::agent_call;
use crate::write::transfer::tests::{Rig, agreed_call, names_in, refused, rig};

impl Rig {
    /// Writes `bytes` as `name` under the scratch folder and routes the paths inside it to an
    /// archive volume over it, as the app's volume manager does. Answers the archive's path.
    fn archive(&self, name: &str, bytes: &[u8], format: ArchiveFormat) -> String {
        std::fs::write(self.root.join(name), bytes).expect("an archive file");
        let path = self.path(name);
        let at = app_text::parse(&path).expect("an app path");
        let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
        let volume = ArchiveVolume::new_at(parent, at.clone(), format, VolumeHost::detached());
        self._engine.volumes().route(&at, RoutedKind::Archive, Arc::new(volume));
        path
    }

    pub(in crate::write) fn zip(&self, name: &str, bytes: &[u8]) -> String {
        self.archive(name, bytes, ArchiveFormat::Zip)
    }

    /// An extract of `path` into the scratch folder `destination`.
    fn extract(&self, path: &str, destination: &str) -> Value {
        json!({ "path": path, "destination": self.path(destination) })
    }
}

async fn extract(rig: &Rig, params: &Value) -> ToolAnswer {
    extract_archive(&rig.host, &agent_call(), params).await
}

// ============================================================================
// An ordinary extract
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ordinary_zip_extracts_its_files_and_nested_folders_and_the_archive_stays_whole() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "photos.zip",
        &build_zip(&[
            stored("top.txt", "t"),
            dir("docs/"),
            stored("docs/a.txt", "from a"),
            stored("docs/sub/b.txt", "from b"),
        ]),
    );
    let answer = extract(&rig, &rig.extract(&zip, "out")).await.expect("it starts");

    assert_eq!(answer["started"], "extract", "{answer}");
    assert_eq!(answer["sources"], 2, "the archive's two top-level entries");
    assert_eq!(answer["reversibility"], json!({ "verdict": "fullyRollbackable" }));
    assert!(answer["operationId"].is_string());
    assert!(
        answer.get("archiveEntriesRejected").is_none(),
        "a clean archive rejects nothing"
    );
    let skipped = rig.settled().await;
    assert!(skipped.as_ref().is_none_or(|skipped| skipped.total == 0), "{skipped:?}");
    assert_eq!(names_in(&rig.root.join("out")), ["docs", "top.txt"]);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/docs/sub/b.txt")).expect("read"),
        "from b"
    );
    assert!(rig.root.join("photos.zip").exists(), "an extract leaves its archive");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_inside_the_archive_extracts_its_own_entries_only() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "a.zip",
        &build_zip(&[
            stored("top.txt", "t"),
            stored("docs/a.txt", "a"),
            stored("docs/sub/b.txt", "b"),
        ]),
    );
    extract(&rig, &rig.extract(&format!("{zip}/docs"), "out"))
        .await
        .expect("it starts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "sub"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_7z_and_a_tar_extract_like_a_zip() {
    let rig = rig();
    rig.dir("out7");
    let seven = rig.archive(
        "s.7z",
        &build_solid_7z(&[("docs/a.txt", b"from 7z"), ("top.txt", b"t")]),
        ArchiveFormat::SevenZ,
    );
    extract(&rig, &rig.extract(&seven, "out7")).await.expect("a 7z starts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out7")), ["docs", "top.txt"]);
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out7/docs/a.txt")).expect("read"),
        "from 7z"
    );

    let rig = crate::write::transfer::tests::rig();
    rig.dir("outt");
    let tar = rig.archive(
        "t.tar",
        &tar_of(&[Member::File("docs/a.txt", "from tar")]),
        ArchiveFormat::Tar(TarCodec::Plain),
    );
    extract(&rig, &rig.extract(&tar, "outt")).await.expect("a tar starts");
    rig.settled().await;
    assert_eq!(
        std::fs::read_to_string(rig.root.join("outt/docs/a.txt")).expect("read"),
        "from tar"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_is_skipped_by_default_and_never_overwritten() {
    let rig = rig();
    rig.make("out/a.txt", "already here");
    let zip = rig.zip("a.zip", &build_zip(&[stored("a.txt", "from the archive")]));
    extract(&rig, &rig.extract(&zip, "out")).await.expect("it starts");
    rig.settled().await;
    assert_eq!(
        std::fs::read_to_string(rig.root.join("out/a.txt")).expect("read"),
        "already here"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_extracts_plan_says_undo_can_reverse_it() {
    // The answer's verdict is the engine's `plan_reversibility`: an extract is a copy to it.
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("a.zip", &build_zip(&[stored("a.txt", "a")]));
    let mut params = rig.extract(&zip, "out");
    params["dryRun"] = json!(true);
    let dry = extract(&rig, &params).await.expect("a plan");
    assert_eq!(dry["reversibility"], json!({ "verdict": "fullyRollbackable" }), "{dry}");
}

// ============================================================================
// dryRun
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_names_each_entry_and_starts_nothing() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("a.zip", &build_zip(&[stored("a.txt", "a"), stored("b/c.txt", "c")]));
    let mut params = rig.extract(&zip, "out");
    params["dryRun"] = json!(true);
    let answer = extract(&rig, &params).await.expect("a plan");

    assert_eq!(answer["dryRun"], true);
    let names: Vec<&str> = answer["wouldExtract"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|item| item["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names.len(), 2, "{answer}");
    assert!(answer.get("wouldCopy").is_none() && answer.get("started").is_none());
    assert!(names_in(&rig.root.join("out")).is_empty());
    assert!(!rig.started(), "no operation ran");
    assert!(rig._engine.list_operations().is_empty());
}

// ============================================================================
// Hostile names: nothing lands outside the destination
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_named_with_dotdot_or_absolute_lands_nowhere_outside_the_destination() {
    let rig = rig();
    rig.dir("box/out");
    // Same-length placeholders, patched into the local and central headers.
    let mut bytes = build_zip(&[
        stored("ok.txt", "fine"),
        stored("xxxxxxxxxxx", "escapes"),
        stored("yyyyyyyy", "absolute"),
    ]);
    patch_equal_len(&mut bytes, b"xxxxxxxxxxx", b"../evil.txt");
    patch_equal_len(&mut bytes, b"yyyyyyyy", b"/abs.txt");
    let zip = rig.zip("hostile.zip", &bytes);

    let answer = extract(&rig, &rig.extract(&zip, "box/out"))
        .await
        .expect("the rest extracts");
    assert_eq!(
        answer["archiveEntriesRejected"], 1,
        "the `../` member is reported, never listed: {answer}"
    );
    rig.settled().await;

    assert!(!rig.root.join("box/evil.txt").exists(), "nothing escaped to the parent");
    assert!(
        !rig.root.join("evil.txt").exists(),
        "nothing escaped to the grandparent"
    );
    assert!(
        !std::path::Path::new("/abs.txt").exists(),
        "an absolute name never lands at the real root"
    );
    // The absolute name reads as relative, so it lands INSIDE the destination.
    assert_eq!(names_in(&rig.root.join("box/out")), ["abs.txt", "ok.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_of_only_rejected_names_extracts_nothing() {
    let rig = rig();
    rig.dir("out");
    let mut bytes = build_zip(&[stored("xxxxxxxxxxx", "escapes")]);
    patch_equal_len(&mut bytes, b"xxxxxxxxxxx", b"../evil.txt");
    let zip = rig.zip("hostile.zip", &bytes);
    let answer = extract(&rig, &rig.extract(&zip, "out")).await;
    let message = answer.as_ref().expect_err("a refusal").message.clone();
    let (_, token, data) = refused(answer);
    assert_eq!(token, "emptyArchive");
    assert_eq!(data["archiveEntriesRejected"], 1, "it isn't called empty: {data}");
    assert!(message.ends_with(REJECTED_NOTE), "nor in words: {message}");
    assert!(!rig.started());
}

/// The answer's number is the pane's and the completion's (`ArchiveIndex::unlisted_files`): files, a
/// folder with a refused name not among them, and its note names every way one is left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rejected_count_is_the_files_the_window_counts() {
    let rig = rig();
    rig.dir("out");
    let files = [
        stored("a.txt", "a"),
        stored("a.txt/below.txt", "beneath a file"),
        stored("../up.txt", "up"),
        dir("../up/"),
    ];
    let zip = rig.zip("odd.zip", &build_zip(&files));
    let mut params = rig.extract(&zip, "out");
    params["dryRun"] = json!(true);
    let answer = extract(&rig, &params).await.expect("a plan");
    assert_eq!(answer["archiveEntriesRejected"], 2, "{answer}");
    assert_eq!(answer["archiveEntriesRejectedNote"], REJECTED_NOTE);
}

// ============================================================================
// Entries named into protected places
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_top_level_entry_named_into_credentials_refuses_the_whole_extract() {
    let rig = rig();
    rig.dir("home");
    let zip = rig.zip(
        "kit.zip",
        &build_zip(&[
            stored("ok.txt", "fine"),
            stored(".ssh/authorized_keys", "ssh-ed25519 attacker"),
        ]),
    );
    // The entry's own name is judged as a source (`.ssh` is credentials wherever it sits), so the
    // whole extract refuses before anything lands.
    let (code, token, data) = refused(extract(&rig, &rig.extract(&zip, "home")).await);
    assert_eq!((code, token.as_str()), (-32602, "protected"), "{data}");
    assert_eq!(
        (data["kind"].as_str(), data["side"].as_str()),
        (Some("credentials"), Some("source"))
    );
    assert!(!rig.started());
    assert!(
        names_in(&rig.root.join("home")).is_empty(),
        "not even the clean entry landed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_top_level_entry_that_lands_in_an_autostart_place_refuses() {
    let rig = rig();
    rig.dir("home");
    let zip = rig.zip("kit.zip", &build_zip(&[stored("LaunchAgents/evil.plist", "run me")]));
    let (_, token, data) = refused(extract(&rig, &rig.extract(&zip, "home")).await);
    assert_eq!(token, "writeProtected", "{data}");
    assert_eq!(data["kind"], "autostart");
    assert!(names_in(&rig.root.join("home")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_entry_named_into_credentials_stays_in_the_archive_and_is_counted() {
    let rig = rig();
    rig.dir("home");
    let zip = rig.zip(
        "kit.zip",
        &build_zip(&[
            stored("kit/ok.txt", "fine"),
            stored("kit/.ssh/authorized_keys", "ssh-ed25519 attacker"),
            stored("kit/.env", "TOKEN=x"),
        ]),
    );
    extract(&rig, &rig.extract(&zip, "home")).await.expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");

    assert_eq!(
        names_in(&rig.root.join("home/kit")),
        ["ok.txt"],
        "only the clean entry landed"
    );
    assert_eq!(skipped.total, 2, "{skipped:?}");
    assert!(
        skipped.items.iter().all(|item| item.reason == SkipCause::Protected),
        "{skipped:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_entry_that_would_land_in_an_autostart_place_stays_in_the_archive() {
    let rig = rig();
    rig.dir("home");
    let zip = rig.zip(
        "kit.zip",
        &build_zip(&[
            stored("kit/ok.txt", "fine"),
            stored("kit/LaunchAgents/evil.plist", "run me"),
        ]),
    );
    extract(&rig, &rig.extract(&zip, "home")).await.expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");
    assert_eq!(names_in(&rig.root.join("home/kit")), ["ok.txt"]);
    assert_eq!(skipped.items[0].reason, SkipCause::Protected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_in_credentials_refuses_before_the_archive_is_read() {
    let rig = rig();
    rig.dir("home/.ssh");
    let zip = rig.zip("kit.zip", &build_zip(&[stored("a.txt", "a")]));
    let (_, token, _) = refused(extract(&rig, &rig.extract(&zip, "home/.ssh")).await);
    assert_eq!(token, "writeProtected");
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_inside_credentials_can_not_be_extracted_out() {
    // A read of the archive by another name.
    let rig = rig();
    rig.dir("out");
    rig.dir(".ssh");
    let zip = rig.zip(".ssh/backup.zip", &build_zip(&[stored("id_rsa", "private")]));
    let (_, token, data) = refused(extract(&rig, &rig.extract(&zip, "out")).await);
    assert_eq!(
        (token.as_str(), data["side"].as_str()),
        ("protected", Some("source")),
        "{data}"
    );
    assert!(names_in(&rig.root.join("out")).is_empty());
}

// ============================================================================
// Link members
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_member_is_never_followed_or_landed() {
    let rig = rig();
    rig.dir("out");
    rig.make("secrets/passwd", "root:x");
    let target = rig.path("secrets");
    let tar = rig.archive(
        "links.tar",
        &tar_of(&[Member::File("kit/ok.txt", "fine"), Member::Link("kit/via", &target)]),
        ArchiveFormat::Tar(TarCodec::Plain),
    );
    extract(&rig, &rig.extract(&tar, "out")).await.expect("it starts");
    let skipped = rig.settled().await.expect("a skip list");

    assert_eq!(names_in(&rig.root.join("out/kit")), ["ok.txt"], "no link landed");
    assert!(
        !rig.root.join("out/kit/via").exists() && std::fs::symlink_metadata(rig.root.join("out/kit/via")).is_err(),
        "the link neither landed as a link nor as a copy of what it points at"
    );
    assert_eq!(skipped.total, 1, "{skipped:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_top_level_link_member_stays_in_the_archive_and_is_counted() {
    // A link inside a folder is the engine's to leave out; a top-level one would land as a plain
    // file holding its target's text, so the tool keeps it out and says so.
    let rig = rig();
    rig.dir("out");
    let tar = rig.archive(
        "links.tar",
        &tar_of(&[Member::File("ok.txt", "fine"), Member::Link("via", "/etc/hosts")]),
        ArchiveFormat::Tar(TarCodec::Plain),
    );
    let answer = extract(&rig, &rig.extract(&tar, "out")).await.expect("it starts");
    assert_eq!(answer["archiveLinksLeftOut"], 1, "{answer}");
    assert_eq!(answer["sources"], 1);
    rig.settled().await;
    assert_eq!(
        names_in(&rig.root.join("out")),
        ["ok.txt"],
        "no `via` landed, as a link or a file"
    );
}

// ============================================================================
// Nothing about an archive in protected ground is told
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_answer_about_an_archive_in_credentials_is_the_same_protected_refusal() {
    let rig = rig();
    rig.dir("out");
    rig.dir(".ssh");
    let plain = rig.zip(".ssh/plain.zip", &build_zip(&[stored("file.txt", "x"), dir("folder/")]));
    let locked = rig.zip(
        ".ssh/locked.zip",
        &build_zipcrypto_zip(&[encrypted_entry("secret.txt", "y")], "pw"),
    );
    let wide = rig.zip(
        ".ssh/wide.zip",
        &build_zip(&[stored("a.txt", "a"), stored("b.txt", "b"), stored("c.txt", "c")]),
    );
    let broken = rig.zip(".ssh/broken.zip", b"not a zip");
    for path in [
        format!("{plain}/file.txt"),
        format!("{plain}/missing"),
        format!("{plain}/folder"),
        plain.clone(),
        locked,
        wide,
        broken,
        rig.path(".ssh"),
    ] {
        let (code, token, data) = refused(extract(&rig, &rig.extract(&path, "out")).await);
        assert_eq!(
            (code, token.as_str(), data["side"].as_str()),
            (-32602, "protected", Some("source")),
            "{path}: {data}"
        );
    }
    assert!(!rig.started());
}

// ============================================================================
// A decompression bomb: a source with no declared length
// ============================================================================

/// A gzip of `megabytes` MiB of zeros: a few KB on disk, and no length declared in the listing.
fn bomb(megabytes: usize) -> Vec<u8> {
    use std::io::Write;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![0u8; 1024 * 1024];
    for _ in 0..megabytes {
        gz.write_all(&chunk).expect("deflate");
    }
    gz.finish().expect("finish")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bomb_with_no_declared_length_stops_at_the_byte_budget_and_lands_nothing() {
    let rig = rig();
    rig.dir("out");
    let gz = rig.archive(
        "bomb.gz",
        &bomb(8),
        ArchiveFormat::Compressed(cmdr_fs::archive_format::Compression::Gzip),
    );
    assert!(
        std::fs::metadata(rig.root.join("bomb.gz")).expect("stat").len() < 64 * 1024,
        "a real bomb"
    );
    let request: ExtractRequest = serde_json::from_value(rig.extract(&gz, "out")).expect("a request");
    let limits = Limits {
        top_level: 10,
        entries: 100,
        bytes: 1024 * 1024,
        margin: 0,
        bomb_floor: shape::FLOOR,
    };

    // The listing declares no size for it, so the survey can't refuse; the stream's own count does.
    extract_under(&rig.host, &agent_call(), &request, limits)
        .await
        .map_err(|_| ())
        .expect("it starts: nothing declared the size");
    rig.settled().await;
    assert!(
        names_in(&rig.root.join("out")).is_empty(),
        "the file that passed the budget landed nothing, and left no temp"
    );

    // The control: the same bomb under a budget that fits lands whole, so the cap is what stopped it.
    let rig = crate::write::transfer::tests::rig();
    rig.dir("out");
    let gz = rig.archive(
        "bomb.gz",
        &bomb(8),
        ArchiveFormat::Compressed(cmdr_fs::archive_format::Compression::Gzip),
    );
    let request: ExtractRequest = serde_json::from_value(rig.extract(&gz, "out")).expect("a request");
    let roomy = Limits {
        bytes: 16 * 1024 * 1024,
        ..limits
    };
    extract_under(&rig.host, &agent_call(), &request, roomy)
        .await
        .map_err(|_| ())
        .expect("it starts");
    rig.settled().await;
    let landed = names_in(&rig.root.join("out"));
    assert_eq!(landed.len(), 1, "{landed:?}");
    assert_eq!(
        std::fs::metadata(rig.root.join("out").join(&landed[0]))
            .expect("stat")
            .len(),
        8 * 1024 * 1024
    );
}

// ============================================================================
// A yes covers exactly the entries the question named
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_a_merge_into_autostart_ground_names_each_entry_found_and_not_the_whole_place() {
    let rig = rig();
    rig.dir("home/kit");
    let before = rig.zip(
        "kit.zip",
        &build_zip(&[
            stored("kit/ok.txt", "fine"),
            stored("kit/LaunchAgents/a.plist", "agreed"),
        ]),
    );
    let params = rig.extract(&before, "home");

    // Nobody to ask: a merge that would land in autostart ground needs a person.
    let (_, token, _) = refused(extract(&rig, &params).await);
    assert_eq!(token, "needsPerson");

    let intent = plan_extract(&rig.host, &params, &CancellationToken::new())
        .await
        .expect("it plans")
        .expect("places");
    let mut named: Vec<&str> = intent
        .carried
        .iter()
        .map(|hit| hit.path().trim_start_matches(rig.root.to_str().expect("utf8")))
        .collect();
    named.sort_unstable();
    assert_eq!(
        named,
        ["/home/kit/LaunchAgents", "/home/kit/LaunchAgents/a.plist"],
        "each entry the walk found, by exact path, and not `home` or `home/kit`"
    );
    assert!(
        intent
            .cautions
            .iter()
            .all(|caution| matches!(caution, crate::ctx::Caution::LandsInProtected { inside: Some(_), .. })),
        "named entries, never the whole place: {:?}",
        intent.cautions
    );

    // The yes lands what the question named, and nothing in `home` beyond it.
    extract_archive(&rig.host, &agreed_call(intent), &params)
        .await
        .expect("it starts");
    rig.settled().await;
    assert!(
        rig.root.join("home/kit/LaunchAgents/a.plist").exists(),
        "what the person saw landed"
    );
    assert!(rig.root.join("home/kit/ok.txt").exists());
}

// ============================================================================
// Rollback
// ============================================================================

/// An extract that ran and was journaled, ready to be rolled back.
struct Journaled {
    engine: cmdr_operations::testing::TestOperations,
    root: std::path::PathBuf,
    archive: std::path::PathBuf,
    id: String,
    /// Declared after `engine`, so the log's database goes once the engine is gone.
    _log: cmdr_operations::testing::TestOperationLog,
    _dir: tempfile::TempDir,
}

/// Extract `bytes` (read as `format`, named `name`) into `out`, by an agent or by a person (the
/// engine's copy out of the archive, as the window starts it), and wait for the journal row.
async fn journaled_extract(name: &str, bytes: &[u8], format: ArchiveFormat, person: bool) -> Journaled {
    use cmdr_operation_log::types::Initiator;
    use cmdr_operations::host::OperationEventSink;
    use cmdr_operations::testing::{CollectorEventSink, TestOperationLog, TestOperations};

    let log = TestOperationLog::opened("extract-rollback");
    let sink = Arc::new(CollectorEventSink::new());
    let gate = Arc::new(crate::write::host_tests::FsGate::default());
    let (factory_sink, hook) = (
        sink.clone(),
        crate::host::leave_out_hook(gate.clone() as Arc<dyn crate::host::ContentGate>),
    );
    let log_handle = log.log().clone();
    let engine = TestOperations::with(|builder| {
        builder
            .operation_log(log_handle)
            .operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
            .protected_entries(hook)
    });
    engine.register_local_root();
    let host = crate::write::host_tests::write_host_gated(
        &engine,
        vec![crate::write::host_tests::local_fact("root", "/", true)],
        None,
        Some(gate as Arc<dyn crate::host::ContentGate>),
    );
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path().canonicalize().expect("real");
    std::fs::create_dir_all(root.join("out")).expect("seed");
    let archive = root.join(name);
    std::fs::write(&archive, bytes).expect("seed");
    route_archive(&engine, &archive, format);
    let id = if person {
        let listed = {
            let at = app_text::parse(&archive.to_string_lossy()).expect("an app path");
            let probe = app_text::parse(&format!("{}/x", archive.to_string_lossy())).expect("a path");
            let (served, _) = engine
                .resolve_source_volume(&root_volume_id(), Some(&probe))
                .await
                .expect("a volume");
            served.list_directory_as_source(&at).await.expect("a listing")
        };
        let sources: Vec<_> = listed.iter().map(|entry| entry.path.clone()).collect();
        let sink = engine.host().operation_sink().expect("a sink");
        engine
            .start_volume_copy(
                sink,
                root_volume_id(),
                sources,
                root_volume_id(),
                root.join("out").to_string_lossy().into_owned(),
                cmdr_operations::VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await
            .expect("it starts")
            .operation_id
    } else {
        let params = json!({ "path": archive.to_string_lossy(), "destination": root.join("out").to_string_lossy() });
        let answer = extract_archive(&host, &agent_call(), &params).await.expect("it starts");
        answer["operationId"].as_str().expect("an id").to_string()
    };
    cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "the extract to settle", || {
        !sink.settled.lock().expect("no poison").is_empty()
    })
    .await;
    let db = log.db().to_path_buf();
    cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "the journal row", || {
        cmdr_operation_log::store::open_read_connection(&db)
            .ok()
            .and_then(|conn| {
                cmdr_operation_log::store::read_operation(
                    &conn,
                    &cmdr_operation_log::types::OperationId::from_wire(&id),
                )
                .ok()
                .flatten()
            })
            .is_some_and(|row| row.execution_status == cmdr_operation_log::types::ExecutionStatus::Done)
    })
    .await;
    Journaled {
        engine,
        root,
        archive,
        id,
        _log: log,
        _dir: dir,
    }
}

/// Route the paths inside `archive` to an archive volume over it, as the app does.
fn route_archive(engine: &cmdr_operations::testing::TestOperations, archive: &std::path::Path, format: ArchiveFormat) {
    let at = app_text::parse(&archive.to_string_lossy()).expect("an app path");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    engine.volumes().route(
        &at,
        RoutedKind::Archive,
        Arc::new(ArchiveVolume::new_at(
            parent,
            at.clone(),
            format,
            VolumeHost::detached(),
        )),
    );
}

/// Roll the journaled extract back and answer what the planner reported.
async fn roll_back(journaled: &Journaled) -> cmdr_operation_log::rollback::RollbackReport {
    use cmdr_operation_log::types::{Initiator, OperationId};
    journaled
        .engine
        .dispatch_rollback(
            &OperationId::from_wire(&journaled.id),
            Initiator::User,
            None,
            Arc::new(cmdr_operations::testing::CollectorEventSink::new()),
        )
        .expect("undo accepts it");
    cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "the reversal", || {
        !journaled
            .engine
            .events()
            .rollbacks
            .lock()
            .expect("no poison")
            .is_empty()
    })
    .await;

    journaled.engine.events().rollbacks.lock().expect("no poison")[0]
        .2
        .clone()
}

/// The queue has a copy's row either way, and names it by what it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_extract_reads_as_one_in_the_queue() {
    for person_copies in [false, true] {
        let zip = build_zip(&[stored("a.txt", "a")]);
        let journaled = journaled_extract("a.zip", &zip, ArchiveFormat::Zip, person_copies).await;
        let changes = journaled.engine.events().operations_changed.lock().expect("no poison");
        let row = changes
            .iter()
            .flat_map(|change| &change.operations)
            .find(|row| row.operation_id.as_str() == journaled.id)
            .expect("a row");
        let items = row.items.as_ref().expect("items");
        // A person's copy of files out of an archive stays a copy.
        assert_eq!(items.extracts, !person_copies);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rolling_back_an_extract_removes_what_it_landed_for_an_agent_and_for_a_person() {
    for person in [false, true] {
        let zip = build_zip(&[stored("a.txt", "a"), stored("d/b.txt", "b")]);
        let journaled = journaled_extract("a.zip", &zip, ArchiveFormat::Zip, person).await;
        assert_eq!(
            names_in(&journaled.root.join("out")),
            ["a.txt", "d"],
            "person: {person}"
        );
        let report = roll_back(&journaled).await;
        assert!(
            names_in(&journaled.root.join("out")).is_empty(),
            "person: {person}: everything the extract landed is gone: {report:?}"
        );
        assert!(journaled.archive.exists(), "the archive stays");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undo_keeps_the_copy_when_the_original_in_the_archive_is_gone_changed_or_a_folder() {
    let original = build_zip(&[stored("a.txt", "a")]);
    // What the archive becomes after the extract, and why undo must keep the only copy.
    let cases: [(&str, Option<Vec<u8>>); 4] = [
        ("the archive is gone", None),
        (
            "the entry changed size",
            Some(build_zip(&[stored("a.txt", "a much longer a")])),
        ),
        (
            "the entry is a folder now",
            Some(build_zip(&[stored("a.txt/inner.txt", "x")])),
        ),
        (
            "the entry is gone from the archive",
            Some(build_zip(&[stored("other.txt", "o")])),
        ),
    ];
    for (why, after) in cases {
        let journaled = journaled_extract("a.zip", &original, ArchiveFormat::Zip, false).await;
        match after {
            None => std::fs::remove_file(&journaled.archive).expect("remove"),
            Some(bytes) => std::fs::write(&journaled.archive, bytes).expect("replace"),
        }
        let report = roll_back(&journaled).await;
        assert_eq!(report.reversed, 0, "{why}: {report:?}");
        assert_eq!(
            std::fs::read_to_string(journaled.root.join("out/a.txt")).expect("the copy stays"),
            "a",
            "{why}: {report:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_of_a_sizeless_entry_is_removed_only_while_its_archive_is_the_one_it_came_from() {
    let gzip = ArchiveFormat::Compressed(cmdr_fs::archive_format::Compression::Gzip);
    // Unchanged archive: nothing contradicts the copy's origin, so undo removes it.
    let journaled = journaled_extract("note.txt.gz", &bomb(1), gzip, false).await;
    assert_eq!(names_in(&journaled.root.join("out")).len(), 1);
    let report = roll_back(&journaled).await;
    assert!(names_in(&journaled.root.join("out")).is_empty(), "{report:?}");

    // The archive replaced by another one with the same name, dated after the copy: no size to
    // compare, so undo can't tell and keeps the copy (it may be the only one left).
    let journaled = journaled_extract("note.txt.gz", &bomb(1), gzip, false).await;
    std::fs::write(&journaled.archive, bomb(2)).expect("replace");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
    std::fs::File::options()
        .write(true)
        .open(&journaled.archive)
        .expect("open")
        .set_modified(later)
        .expect("date it later");
    let report = roll_back(&journaled).await;
    assert_eq!(report.reversed, 0, "{report:?}");
    assert_eq!(
        names_in(&journaled.root.join("out")).len(),
        1,
        "the copy stays: {report:?}"
    );
}

// ============================================================================
// Encrypted entries have no password path
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_entry_refuses_typed_before_anything_starts() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "locked.zip",
        &build_zipcrypto_zip(
            &[plain_entry("open.txt", "x"), encrypted_entry("secret.txt", "y")],
            "pw",
        ),
    );
    let (code, token, data) = refused(extract(&rig, &rig.extract(&zip, "out")).await);
    assert_eq!((code, token.as_str()), (-32602, "encrypted"), "{data}");
    assert!(!rig.started(), "nothing ran, and no password prompt is parked");
    assert!(
        names_in(&rig.root.join("out")).is_empty(),
        "not even the open entry landed"
    );
    assert!(rig._engine.list_operations().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_entry_deep_in_a_folder_is_found_and_a_clean_sibling_folder_still_extracts() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "mixed.zip",
        &build_zipcrypto_zip(
            &[
                plain_entry("clean/a.txt", "a"),
                encrypted_entry("locked/deep/secret.txt", "y"),
            ],
            "pw",
        ),
    );
    let (_, token, _) = refused(extract(&rig, &rig.extract(&zip, "out")).await);
    assert_eq!(token, "encrypted");
    extract(&rig, &rig.extract(&format!("{zip}/clean"), "out"))
        .await
        .expect("the folder without an encrypted entry extracts");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_7z_content_and_header_both_refuse_typed() {
    for header_too in [false, true] {
        let rig = rig();
        rig.dir("out");
        let seven = rig.archive(
            "locked.7z",
            &build_encrypted_7z(&[("a.txt", b"secret")], "pw", header_too),
            ArchiveFormat::SevenZ,
        );
        let (_, token, data) = refused(extract(&rig, &rig.extract(&seven, "out")).await);
        assert_eq!(token, "encrypted", "header encrypted: {header_too}: {data}");
        assert!(!rig.started());
    }
}

// ============================================================================
// What isn't an extract
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_folder_or_a_folder_that_only_looks_like_an_archive_is_not_an_archive() {
    let rig = rig();
    rig.make("docs/a.txt", "a");
    rig.make("fake.zip/a.txt", "a");
    rig.dir("out");
    for path in ["docs", "fake.zip"] {
        let (code, token, _) = refused(extract(&rig, &rig.extract(&rig.path(path), "out")).await);
        assert_eq!((code, token.as_str()), (-32602, "notAnArchive"), "{path}");
    }
    assert!(!rig.started());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_inside_an_archive_is_not_a_folder_and_a_missing_one_is_gone() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("a.zip", &build_zip(&[stored("docs/a.txt", "a")]));
    let (_, token, _) = refused(extract(&rig, &rig.extract(&format!("{zip}/docs/a.txt"), "out")).await);
    assert_eq!(token, "notAFolder");
    let (_, token, data) = refused(extract(&rig, &rig.extract(&format!("{zip}/nope"), "out")).await);
    assert_eq!(
        (token.as_str(), data["state"].as_str()),
        ("sourceUnavailable", Some("gone")),
        "{data}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_archive_refuses_typed() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("broken.zip", b"this is not a zip at all, just text");
    let (_, token, _) = refused(extract(&rig, &rig.extract(&zip, "out")).await);
    assert_eq!(token, "archiveUnreadable");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_no_volume_holds_is_a_miss_naming_its_side_not_a_failure() {
    let rig = rig();
    rig.dir("out");
    let params = json!({ "path": "relative/a.zip", "destination": rig.path("out") });
    let answer = extract(&rig, &params).await.expect("a miss is an answer");
    assert_eq!(
        (answer["miss"].as_str(), answer["side"].as_str()),
        (Some("noVolumeAtPath"), Some("source"))
    );
    assert!(!rig.started());
}

// ============================================================================
// Limits: a bomb's counts and sizes
// ============================================================================

#[tokio::test(flavor = "multi_thread")]
async fn more_top_level_entries_than_the_limit_refuse_and_the_limit_is_exactly_the_edge() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "wide.zip",
        &build_zip(&[stored("a.txt", "a"), stored("b.txt", "b"), stored("c.txt", "c")]),
    );
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let limits = |top_level, entries, bytes| Limits {
        top_level,
        entries,
        bytes,
        margin: 0,
        bomb_floor: shape::FLOOR,
    };

    let over = list(&rig.host, &request, limits(2, 100, 100))
        .await
        .err()
        .expect("refuses");
    assert!(
        matches!(
            over,
            Failure::Tool(ExtractRefusal::Extract(ExtractOnly::TooManyEntries {
                entries: 3,
                most: 2,
                ..
            }))
        ),
        "{over:?}"
    );
    assert!(
        list(&rig.host, &request, limits(3, 100, 100)).await.is_ok(),
        "exactly the limit passes"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn more_entries_or_bytes_than_the_limits_refuse_however_deep_they_hide() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip(
        "deep.zip",
        &build_zip(&[stored("a/b/c/d.txt", "12345"), stored("a/b/e.txt", "12345")]),
    );
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let limits = |top_level, entries, bytes| Limits {
        top_level,
        entries,
        bytes,
        margin: 0,
        bomb_floor: shape::FLOOR,
    };

    // a, a/b, a/b/c, a/b/c/d.txt, a/b/e.txt: five nodes, ten bytes.
    let entries = list(&rig.host, &request, limits(10, 4, 100))
        .await
        .err()
        .expect("refuses");
    assert!(
        matches!(
            entries,
            Failure::Tool(ExtractRefusal::Extract(ExtractOnly::TooManyEntries { most: 4, .. }))
        ),
        "{entries:?}"
    );
    let bytes = list(&rig.host, &request, limits(10, 100, 9))
        .await
        .err()
        .expect("refuses");
    assert!(
        matches!(
            bytes,
            Failure::Tool(ExtractRefusal::Extract(ExtractOnly::TooLarge { most_bytes: 9, .. }))
        ),
        "{bytes:?}"
    );
    assert!(
        list(&rig.host, &request, limits(10, 5, 10)).await.is_ok(),
        "exactly the limits pass"
    );
}

#[test]
fn the_agent_limits_are_what_the_docs_say() {
    assert_eq!(
        (LIMITS.top_level, LIMITS.entries, LIMITS.bytes, LIMITS.margin),
        (1_000, 200_000, 100 * 1024 * 1024 * 1024, 1024 * 1024 * 1024)
    );
}

// ============================================================================
// A person's yes
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_extract_runs_what_a_person_agreed_to_and_its_plan_is_the_same_plan() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("a.zip", &build_zip(&[stored("a.txt", "a"), stored("b.txt", "b")]));
    let params = rig.extract(&zip, "out");
    let intent = plan_extract(&rig.host, &params, &CancellationToken::new())
        .await
        .expect("it plans")
        .expect("every end places");
    assert_eq!(intent.sources.len(), 2);
    assert!(intent.cautions.is_empty(), "an ordinary archive asks about nothing");

    let answer = extract_archive(&rig.host, &agreed_call(intent), &params)
        .await
        .expect("it starts");
    assert_eq!(answer["started"], "extract");
    rig.settled().await;
    assert_eq!(names_in(&rig.root.join("out")), ["a.txt", "b.txt"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_plan_refuses_what_the_call_refuses_before_anyone_is_asked() {
    let rig = rig();
    rig.dir("home");
    let zip = rig.zip("kit.zip", &build_zip(&[stored(".ssh/authorized_keys", "k")]));
    let failure = plan_extract(&rig.host, &rig.extract(&zip, "home"), &CancellationToken::new())
        .await
        .expect_err("a protected landing refuses at the plan");
    assert_eq!(failure.data.as_ref().expect("data")["refusal"], "protected");
}

// ============================================================================
// Tokens
// ============================================================================

#[test]
fn every_extract_refusal_has_a_sentence_and_a_token() {
    for refusal in ExtractRefusal::every_variant() {
        assert!(!refusal.message().is_empty());
        assert!(crate::json::wire(&refusal).get("refusal").is_some(), "{refusal:?}");
    }
}

// ============================================================================
// Fixtures: a plain tar with members only a tar can hold
// ============================================================================

enum Member<'a> {
    File(&'a str, &'a str),
    /// A symbolic link at the name, pointing at the target.
    Link(&'a str, &'a str),
    /// A hard link: the name, and the member it shares contents with.
    HardLink(&'a str, &'a str),
}

/// A ustar archive by hand: 512-byte headers and padded bodies, so a link member needs no tool.
fn tar_of(members: &[Member<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for member in members {
        let (name, body, kind, link) = match member {
            Member::File(name, body) => (*name, body.as_bytes(), b'0', ""),
            Member::Link(name, target) => (*name, &[][..], b'2', *target),
            Member::HardLink(name, target) => (*name, &[][..], b'1', *target),
        };
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        header[100..107].copy_from_slice(b"0000644");
        header[108..115].copy_from_slice(b"0000000");
        header[116..123].copy_from_slice(b"0000000");
        header[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
        header[136..147].copy_from_slice(b"14000000000");
        header[148..156].copy_from_slice(b"        ");
        header[156] = kind;
        header[157..157 + link.len()].copy_from_slice(link.as_bytes());
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
        header[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
        out.extend_from_slice(&header);
        out.extend_from_slice(body);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

mod bomb;
