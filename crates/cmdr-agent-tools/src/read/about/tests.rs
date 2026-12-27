//! `about_item`'s cells: the answer's shape over a card of the test's own, the wording each row
//! and note speaks in, the request's checks, and the biggest card Cmdr can draw still fits one
//! tool result. The app's golden cells (`apps/desktop/src-tauri/src/tool_cells/tests/about_item_golden_tests.rs`) pin the same
//! answers through its dispatch.

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_about::card::AboutCard;
use cmdr_about::digest::{AppData, SHOWN_CHILDREN};
use cmdr_about::digest::{ByteShare, FolderClass, FolderDigest, LibraryFolder, SizedChild};
use cmdr_about::fact::{AboutTarget, Fact};
use cmdr_about::model::{Speak, SpokenSize, for_model};
use cmdr_about::owner::{OwnerClaim, OwnerPlace};
use cmdr_about::payload::{GitContext, GitStatus, Identity, Importance, ImportanceBand, RecursiveSize, SizeCoverage};
use cmdr_about::text::{ItemText, MAX_ITEM_TEXT_CHARS};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::budget::estimate_serialized_tokens;
use crate::host::About;
use crate::place::MissToken;
use crate::test_support::{TEST_RESULT_TOKENS, agent_call};

/// Words for sizes and dates in the longest forms a host speaks.
struct LongWords;

impl Speak for LongWords {
    fn size(&self, _size: SpokenSize) -> String {
        "≥ 1,000.0 GiB (updating)".to_string()
    }

    fn date(&self, _secs: i64) -> String {
        "2026-12-19".to_string()
    }
}

/// What a lookup was asked, and the card it answers.
#[derive(Default)]
struct AskedOnce {
    asked: Mutex<Vec<(LocationInput, bool, bool)>>,
}

struct Scripted {
    answer: fn() -> Result<AboutLookup, Box<LocationMissResult>>,
    log: Arc<AskedOnce>,
}

impl About for Scripted {
    fn look_up<'a>(
        &'a self,
        place: LocationInput,
        user_started: bool,
        cancel: &'a CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<AboutLookup, Box<LocationMissResult>>> + Send + 'a>> {
        self.log
            .asked
            .lock()
            .expect("the log")
            .push((place, user_started, cancel.is_cancelled()));
        Box::pin(async { (self.answer)() })
    }
}

fn name_only_card() -> ModelCard {
    let card = AboutCard {
        target: AboutTarget::File,
        identity: Some(Fact::Known(Identity {
            name: ItemText::new("notes.txt"),
            name_hid: None,
            logical_size: Some(5),
            physical_size: None,
            created: None,
            modified: None,
            hard_links: None,
            symlink_target: None,
            mode: None,
        })),
        real_type: None,
        bundle: None,
        signature: None,
        download: None,
        cmdr_operation: None,
        last_opened: None,
        default_app: None,
        importance: None,
        owner: None,
        git: None,
        recursive_size: None,
        folder_digest: None,
        app_data: None,
        git_snapshot: None,
        image_contents: None,
    };
    for_model(&card, "/test_dir/notes.txt", None, &LongWords)
}

fn lookup(still_out: Vec<FactKind>, refused_in_background: bool) -> AboutLookup {
    AboutLookup {
        location: Location {
            volume_id: root_volume_id(),
            path: "/test_dir/notes.txt".to_string(),
        },
        card: name_only_card(),
        rows: vec![FactKind::Identity],
        still_out,
        refused_in_background,
    }
}

fn settled() -> Result<AboutLookup, Box<LocationMissResult>> {
    Ok(lookup(Vec::new(), false))
}

fn host_with(answer: fn() -> Result<AboutLookup, Box<LocationMissResult>>) -> (Host, Arc<AskedOnce>) {
    let log = Arc::new(AskedOnce::default());
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS)
        .about(Arc::new(Scripted {
            answer,
            log: Arc::clone(&log),
        }))
        .build();
    (host, log)
}

// ── The answer ──────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_settled_card_answers_location_about_and_where_each_row_comes_from() {
    let (host, _) = host_with(settled);

    let answer = about_item(&host, &agent_call(), &json!({ "path": "/test_dir/notes.txt" }))
        .await
        .expect("it answers");

    assert_eq!(
        answer["location"],
        json!({ "volumeId": "root", "path": "/test_dir/notes.txt" })
    );
    assert_eq!(answer["about"]["identity"]["state"], "known");
    assert_eq!(
        answer["howCmdrKnows"],
        json!({ "identity": "The file system's own record." })
    );
    assert!(answer.get("stillGathering").is_none(), "{answer:#}");
    assert!(answer.get("notes").is_none(), "{answer:#}");
}

#[tokio::test]
async fn rows_that_hadnt_answered_are_named_and_the_answer_says_so() {
    let (host, _) = host_with(|| Ok(lookup(vec![FactKind::LastOpened], false)));

    let answer = about_item(&host, &agent_call(), &json!({ "path": "/test_dir/notes.txt" }))
        .await
        .expect("it answers");

    assert_eq!(answer["stillGathering"], json!(["lastOpened"]));
    assert_eq!(answer["notes"], json!([STILL_GATHERING]));
}

#[tokio::test]
async fn a_background_turn_says_the_drive_wasnt_asked() {
    let (host, _) = host_with(|| Ok(lookup(Vec::new(), true)));

    let answer = about_item(&host, &agent_call(), &json!({ "path": "/test_dir/notes.txt" }))
        .await
        .expect("it answers");

    assert_eq!(answer["notes"], json!([REFUSED_IN_BACKGROUND]));
}

#[tokio::test]
async fn both_notes_come_in_that_order() {
    let (host, _) = host_with(|| Ok(lookup(vec![FactKind::Identity], true)));

    let answer = about_item(&host, &agent_call(), &json!({ "path": "/test_dir/notes.txt" }))
        .await
        .expect("it answers");

    assert_eq!(answer["notes"], json!([STILL_GATHERING, REFUSED_IN_BACKGROUND]));
}

/// A place that can't be described is an answer, ❌ never a refusal.
#[tokio::test]
async fn a_miss_is_an_answer() {
    let (host, _) = host_with(|| {
        Err(Box::new(LocationMissResult {
            miss: MissToken::UnknownVolume,
            location: LocationInput {
                volume_id: Some(test_volume_id("nope")),
                path: "/x".to_string(),
            },
            detail: "No volume has the id `nope`.".to_string(),
            root: None,
            nearby: None,
            same_share_as: None,
        }))
    });

    let answer = about_item(&host, &agent_call(), &json!({ "path": "/x", "volumeId": "nope" }))
        .await
        .expect("a miss is an answer");

    assert_eq!(answer["miss"], "unknownVolume");
    assert_eq!(answer["location"], json!({ "volumeId": "nope", "path": "/x" }));
}

// ── What the host is asked ──────────────────────────────────────────────────

#[tokio::test]
async fn the_host_is_asked_the_place_and_who_started_the_turn() {
    let (host, log) = host_with(settled);
    let mut background = agent_call();
    background.started = false;

    about_item(&host, &background, &json!({ "path": "~/a", "volumeId": "root" }))
        .await
        .expect("it answers");
    about_item(&host, &agent_call(), &json!({ "path": "/b", "volumeId": "" }))
        .await
        .expect("it answers");

    let asked = log.asked.lock().expect("the log");
    assert_eq!(asked[0].0.path, "~/a");
    assert_eq!(asked[0].0.volume_id.as_ref(), Some(&root_volume_id()));
    assert!(!asked[0].1, "a turn Cmdr started asks as Cmdr's");
    assert_eq!(asked[1].0.volume_id, None, "an empty volumeId counts as absent");
    assert!(asked[1].1);
}

#[tokio::test]
async fn the_hosts_lookup_hears_the_calls_stop() {
    let (host, log) = host_with(settled);
    let call = agent_call();
    call.cancel.cancel();

    about_item(&host, &call, &json!({ "path": "/a" }))
        .await
        .expect("it answers");

    assert!(log.asked.lock().expect("the log")[0].2);
}

// ── The request ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn an_empty_path_names_the_field() {
    let (host, log) = host_with(settled);

    let failure = about_item(&host, &agent_call(), &json!({ "path": "" }))
        .await
        .expect_err("refused");

    assert_eq!(failure.code, crate::ctx::INVALID_PARAMS);
    let data = failure.data.expect("typed data");
    assert_eq!(data["refusal"], "invalidParams");
    assert_eq!(data["field"], "path");
    assert!(log.asked.lock().expect("the log").is_empty(), "nothing was looked up");
}

#[tokio::test]
async fn a_path_that_isnt_text_is_a_decode_failure_naming_it() {
    let (host, _) = host_with(settled);

    let failure = about_item(&host, &agent_call(), &json!({ "path": 5 }))
        .await
        .expect_err("refused");

    let data = failure.data.expect("typed data");
    assert_eq!(data["refusal"], "invalidParams");
    assert_eq!(data["field"], "path");
    assert_eq!(data["got"], 5);
}

#[tokio::test]
async fn a_volume_id_that_isnt_text_is_a_decode_failure_naming_it() {
    let (host, log) = host_with(settled);

    let failure = about_item(&host, &agent_call(), &json!({ "path": "/a", "volumeId": 5 }))
        .await
        .expect_err("refused");

    let data = failure.data.expect("typed data");
    assert_eq!(data["refusal"], "invalidParams");
    assert_eq!(data["field"], "volumeId");
    assert!(log.asked.lock().expect("the log").is_empty(), "nothing was looked up");
}

#[tokio::test]
async fn a_host_without_the_lookup_says_so() {
    let host = Host::builder(tokio::runtime::Handle::current(), TEST_RESULT_TOKENS).build();

    let failure = about_item(&host, &agent_call(), &json!({ "path": "/a" }))
        .await
        .expect_err("unavailable");

    assert_eq!(failure.code, crate::ctx::INTERNAL_ERROR);
    assert_eq!(
        failure.data,
        Some(json!({ "refusal": "unavailable", "seam": "aboutCard" }))
    );
}

#[test]
fn the_schema_is_the_two_text_fields_with_path_required() {
    let schema = crate::schemas::about_item();
    assert_eq!(schema["required"], json!(["path"]));
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(schema["properties"]["path"]["type"], "string");
    assert_eq!(schema["properties"]["volumeId"]["type"], "string");
}

// ── The words ───────────────────────────────────────────────────────────────

/// Where each row's answer comes from, word for word: a model repeats an item's own claim as a
/// claim, so these sentences are the contract.
#[test]
fn every_row_says_where_it_comes_from_in_these_words() {
    let words = how_cmdr_knows;
    assert_eq!(words(FactKind::Identity), "The file system's own record.");
    assert_eq!(
        words(FactKind::RealType),
        "Cmdr matched the first bytes against known formats."
    );
    assert_eq!(
        words(FactKind::Bundle),
        "The app's Info.plist: what the app says about itself."
    );
    assert_eq!(
        words(FactKind::Signature),
        "The signature the item carries. Only checked: executableMatches means Cmdr compared the program to it; otherwise say it carries a signature from that signer."
    );
    assert_eq!(
        words(FactKind::Download),
        "What the downloading app wrote on the file. It travels with the file and anyone can write it: say it was recorded as downloaded from that site, never that it came from there."
    );
    assert_eq!(
        words(FactKind::CmdrOperation),
        "Cmdr's own operation log, matched to this exact file on disk."
    );
    assert_eq!(
        words(FactKind::LastOpened),
        "Spotlight's record. No record isn't never opened."
    );
    assert_eq!(words(FactKind::DefaultApp), "The app the OS opens it with.");
    for kind in [
        FactKind::Importance,
        FactKind::RecursiveSize,
        FactKind::FolderDigest,
        FactKind::AppData,
    ] {
        assert_eq!(words(kind), "Cmdr's drive index, as of its last scan.");
    }
    assert_eq!(
        words(FactKind::Owner),
        "By type: byBundleId matched an app's id, byName only a folder name (say probably), installedBy an installer's receipt, homebrew Homebrew's folders, insideApp the app around it."
    );
    assert_eq!(
        words(FactKind::Git),
        "The git repository around it. notInStatus means git listed no change, not that it's committed."
    );
    assert_eq!(
        words(FactKind::GitSnapshot),
        "The repository's history, as Cmdr's .git folder shows it."
    );
    assert_eq!(
        words(FactKind::ImageContents),
        "Cmdr's image index, from an on-device classifier and text recognition: taggedAs are labels, never a description of the scene, and recognizedText is whatever the picture shows."
    );
}

/// The two notes a lookup can add, word for word.
#[test]
fn the_two_notes_read_as_they_always_did() {
    assert_eq!(
        STILL_GATHERING,
        "The rows in stillGathering hadn't answered when Cmdr stopped waiting: say Cmdr couldn't tell those yet, never that there's nothing."
    );
    assert_eq!(
        REFUSED_IN_BACKGROUND,
        "Cmdr started this turn itself, so it didn't ask the drive this item is on (refusedInBackground). The user can ask, and Cmdr will look then."
    );
}

// ── The size ────────────────────────────────────────────────────────────────

/// The longest name an item's own text can carry.
fn long(prefix: &str) -> ItemText {
    ItemText::new(&format!("{prefix}{}", "x".repeat(MAX_ITEM_TEXT_CHARS)))
}

fn size(bytes: u64) -> RecursiveSize {
    RecursiveSize {
        logical: bytes,
        physical: bytes,
        files: 1_000,
        folders: 100,
        coverage: SizeCoverage::LowerBound,
        updating: true,
        has_symlinks: true,
    }
}

/// A card with every list at its cap and every name at its longest. Not a card any item gets (a
/// folder with an app's Library data), which is the point.
fn biggest_card() -> AboutCard {
    let child = |i: usize| SizedChild {
        name: long(&format!("child{i}")),
        path: format!("/Users/jane/{i}"),
        is_folder: i.is_multiple_of(2),
        size: Fact::Known(size(1_000_000 * i as u64)),
    };
    let children: Vec<SizedChild> = (0..SHOWN_CHILDREN).map(child).collect();
    let folders: Vec<LibraryFolder> = cmdr_about::digest::APP_DATA_PLACES
        .iter()
        .map(|(_, place)| LibraryFolder {
            name: long("com.example."),
            path: "/Users/jane/Library/x".to_owned(),
            place: *place,
            size: Fact::Known(size(2_000_000_000)),
        })
        .collect();
    AboutCard {
        target: AboutTarget::Folder,
        identity: Some(Fact::Known(Identity {
            name: long("name"),
            name_hid: None,
            logical_size: None,
            physical_size: None,
            created: Some(1_772_400_000),
            modified: Some(1_772_400_100),
            hard_links: Some(3),
            symlink_target: Some(long("target")),
            mode: None,
        })),
        real_type: None,
        bundle: None,
        signature: None,
        download: None,
        cmdr_operation: None,
        last_opened: None,
        default_app: None,
        importance: Some(Fact::Known(Importance {
            band: ImportanceBand::High,
            stale: true,
            reasons: vec!["projectMarker".to_owned(), "recentVisits".to_owned(), "size".to_owned()],
            reasons_besides_visits: Vec::new(),
            visits: Some(41),
        })),
        owner: Some(Fact::Known(OwnerClaim::ByName {
            app: long("App"),
            place: OwnerPlace::ApplicationSupport,
            app_path: Some("/Applications/App.app".to_owned()),
        })),
        git: Some(Fact::Known(GitContext {
            repo_root: long("/Users/jane/code/"),
            branch: Some(long("feature/")),
            status: Fact::Known(GitStatus::Untracked),
        })),
        recursive_size: Some(Fact::Known(size(5_000_000_000))),
        folder_digest: Some(Fact::Known(FolderDigest::of(
            Fact::Known(children.clone()),
            Fact::Known(children),
            ByteShare::unchanged(1_000_000, false, &Fact::Known(size(5_000_000_000))),
            Fact::Known(None),
            FolderClass::Plain,
        ))),
        app_data: Some(AppData::of(folders, vec![OwnerPlace::Logs])),
        git_snapshot: None,
        image_contents: None,
    }
}

/// The result has no list a model could page, so its biggest shape must fit whole.
#[test]
fn the_biggest_card_fits_one_tool_result() {
    let card = biggest_card();
    let path = format!("/Users/jane/{}", "y".repeat(MAX_ITEM_TEXT_CHARS));
    let rows: Vec<FactKind> = FactKind::ALL.to_vec();
    let answer = view(AboutLookup {
        location: Location {
            volume_id: root_volume_id(),
            path: path.clone(),
        },
        card: for_model(&card, &path, None, &LongWords),
        rows: rows.clone(),
        still_out: rows,
        refused_in_background: true,
    });
    let tokens = estimate_serialized_tokens(&answer);
    assert!(tokens <= TEST_RESULT_TOKENS, "estimated at {tokens}");
}
