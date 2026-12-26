//! Golden results for `about_item`, through the dispatch on a mock app.
//!
//! The whole answer is pinned as text, key order included (the app builds `serde_json` with
//! `preserve_order`), so a handler that moves (into `cmdr-agent-tools`, #1993 M6) has to give the
//! same bytes. A local item's card carries clock times and platform rows, so those cells pin the
//! shape (key order) and the rows every platform answers the same way; the shares' cards are
//! fully deterministic and pinned whole.

use serde_json::{Value, json};

use super::about_item_tests::{ON_A_USER_TURN, ON_A_WAKE, about, counting_share, ensure_root_volume, path_of};
use crate::test_support::TestDir;
use crate::volume_registry::get_volume_manager;
use cmdr_tools::testing::Caller;

fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn text(value: &Value) -> String {
    serde_json::to_string(value).expect("serializes")
}

/// A local file: the card's three sections come in the order a model reads them, and the identity
/// row speaks in its field order.
#[tokio::test]
async fn a_local_file_answers_location_then_about_then_how_cmdr_knows() {
    ensure_root_volume();
    let dir = TestDir::new("about-golden-local");
    let file = dir.as_ref().join("notes.txt");
    std::fs::write(&file, "hello").expect("write the fixture");

    let answer = about(ON_A_USER_TURN, path_of(&file)).await.expect("it answers");

    assert_eq!(keys(&answer), ["location", "about", "howCmdrKnows"], "{answer:#}");
    let mut rows: Vec<&str> = keys(&answer["about"])
        .into_iter()
        .filter(|key| !["target", "path", "removal"].contains(key))
        .collect();
    let mut known: Vec<&str> = keys(&answer["howCmdrKnows"]);
    rows.sort_unstable();
    known.sort_unstable();
    assert_eq!(rows, known, "{answer:#}");
    assert!(known.contains(&"identity") && known.contains(&"realType"), "{answer:#}");
    assert_eq!(keys(&answer["location"]), ["volumeId", "path"]);
    assert_eq!(answer["location"]["volumeId"], "root");
    assert_eq!(
        &answer["about"]
            .as_object()
            .expect("an object")
            .keys()
            .take(4)
            .collect::<Vec<_>>()[..],
        ["target", "path", "removal", "identity"]
    );
    // Windows' `std` metadata carries no allocated size or link count, so those three keys are unix-only.
    let mut identity_keys = vec!["name", "logicalSize", "logicalSizeHuman"];
    if cfg!(unix) {
        identity_keys.extend(["physicalSize", "physicalSizeHuman"]);
    }
    identity_keys.extend(["created", "createdHuman", "modified", "modifiedHuman"]);
    if cfg!(unix) {
        identity_keys.push("hardLinks");
    }
    assert_eq!(keys(&answer["about"]["identity"]["value"]), identity_keys, "{answer:#}");
    assert_eq!(answer["howCmdrKnows"]["identity"], "The file system's own record.");
    assert_eq!(
        answer["howCmdrKnows"]["realType"],
        "Cmdr matched the first bytes against known formats."
    );
}

/// A protected path: name-level facts, `contentsStayHome` right after the path, every other row
/// `protected`.
#[cfg(unix)]
#[tokio::test]
async fn a_protected_file_leads_with_what_stays_home() {
    ensure_root_volume();
    let dir = TestDir::new("about-golden-protected");
    let keys_dir = dir.as_ref().join(".ssh");
    std::fs::create_dir(&keys_dir).expect("make the folder");
    std::fs::write(keys_dir.join("id_ed25519"), "x").expect("write the key");

    let answer = about(ON_A_USER_TURN, path_of(&keys_dir.join("id_ed25519")))
        .await
        .expect("it answers");

    assert_eq!(keys(&answer), ["location", "about", "howCmdrKnows"]);
    assert_eq!(
        &answer["about"]
            .as_object()
            .expect("an object")
            .keys()
            .take(5)
            .collect::<Vec<_>>()[..],
        ["target", "path", "contentsStayHome", "removal", "identity"]
    );
    assert_eq!(answer["about"]["contentsStayHome"], "credentials");
    assert_eq!(answer["about"]["identity"]["value"]["name"], "id_ed25519");
    // `lastOpened` is a macOS-only row (Spotlight), so it's pinned there only.
    let mut rows = vec!["realType", "download", "defaultApp"];
    if cfg!(target_os = "macos") {
        rows.push("lastOpened");
    }
    for row in rows {
        assert_eq!(
            answer["about"][row],
            json!({ "state": "unknown", "value": "protected" }),
            "{row}: {answer:#}"
        );
    }
}

/// A turn Cmdr started on a share: nothing asks the drive, the answer says so in `notes`, and the
/// whole answer is pinned.
#[tokio::test]
async fn a_background_turn_on_a_share_answers_refused_in_background() {
    let _share = counting_share("about-golden-wake-share");
    let params = json!({ "path": "/about-golden-wake-share/report.pdf", "volumeId": "about-golden-wake-share" });

    let answer = about(ON_A_WAKE, params).await.expect("it answers");
    get_volume_manager().unregister("about-golden-wake-share");

    assert_eq!(
        text(&answer),
        r#"{"location":{"volumeId":"about-golden-wake-share","path":"/about-golden-wake-share/report.pdf"},"about":{"target":"file","path":"/about-golden-wake-share/report.pdf","removal":[{"type":"cantTell"}],"identity":{"state":"unknown","value":"refusedInBackground"},"realType":{"state":"known","value":{"bytesNotRead":"volumeCantTell","extension":"pdf","extensionClaims":"pdf","agreement":"cantTell"}}},"howCmdrKnows":{"identity":"The file system's own record.","realType":"Cmdr matched the first bytes against known formats."},"notes":["Cmdr started this turn itself, so it didn't ask the drive this item is on (refusedInBackground). The user can ask, and Cmdr will look then."]}"#
    );
}

/// The same share on a turn a person started: the share is asked, and the whole answer is pinned
/// (no `notes`, no `stillGathering`).
#[tokio::test]
async fn a_user_turn_on_a_share_asks_it_and_answers_without_notes() {
    let _share = counting_share("about-golden-user-share");
    let params = json!({ "path": "/about-golden-user-share/report.pdf", "volumeId": "about-golden-user-share" });

    let answer = about(ON_A_USER_TURN, params).await.expect("it answers");
    get_volume_manager().unregister("about-golden-user-share");

    assert_eq!(
        text(&answer),
        r#"{"location":{"volumeId":"about-golden-user-share","path":"/about-golden-user-share/report.pdf"},"about":{"target":"file","path":"/about-golden-user-share/report.pdf","removal":[{"type":"cantTell"}],"identity":{"state":"unknown","value":"notFound"},"realType":{"state":"known","value":{"bytesNotRead":"volumeCantTell","extension":"pdf","extensionClaims":"pdf","agreement":"cantTell"}}},"howCmdrKnows":{"identity":"The file system's own record.","realType":"Cmdr matched the first bytes against known formats."}}"#
    );
}

/// A path no volume holds: the location contract's miss, an `Ok`.
#[tokio::test]
async fn a_path_on_an_unknown_volume_answers_the_miss_whole() {
    let answer = about(
        ON_A_USER_TURN,
        json!({ "path": "/x", "volumeId": "about-golden-no-such-volume" }),
    )
    .await
    .expect("a miss is an answer");

    assert_eq!(
        text(&answer),
        r#"{"miss":"unknownVolume","location":{"volumeId":"about-golden-no-such-volume","path":"/x"},"detail":"No volume has the id `about-golden-no-such-volume`. Call list_volumes for the ids, or send the path alone."}"#
    );
}

/// An outside client off direct mode: the policy's refusal, whole.
#[tokio::test]
async fn an_outside_client_off_direct_mode_is_refused_whole() {
    let error = about(Caller::External { direct: false }, json!({ "path": "/tmp" }))
        .await
        .expect_err("refused");

    assert_eq!(error.code, cmdr_tools::testing::error_codes::INVALID_PARAMS);
    assert_eq!(
        error.message,
        "Outside clients can't run about_item. Tell the person what you'd like done, and they'll do it in Cmdr."
    );
    assert_eq!(error.data, Some(json!({ "refusal": "directModeOff" })));
}

/// The schema gate answers a call with no `path` before the handler sees it.
#[tokio::test]
async fn a_call_without_a_path_is_stopped_by_the_schema_gate() {
    let error = about(ON_A_USER_TURN, json!({})).await.expect_err("refused");

    assert_eq!(error.code, cmdr_tools::testing::error_codes::INVALID_PARAMS);
    assert_eq!(error.message, "about_item needs path. It takes path and volumeId.");
    assert_eq!(
        error.data,
        Some(json!({
            "refusal": "invalidParams",
            "unknownProperties": [],
            "misplacedProperties": [],
            "missingProperties": ["path"],
            "accepted": ["path", "volumeId"]
        }))
    );
}

/// An empty `path` passes the schema gate (it's a string) and the tool refuses it, naming the
/// field.
#[tokio::test]
async fn an_empty_path_is_refused_naming_the_field() {
    let error = about(ON_A_USER_TURN, json!({ "path": "" })).await.expect_err("refused");

    assert_eq!(error.code, cmdr_tools::testing::error_codes::INVALID_PARAMS);
    assert_eq!(error.message, "'path' takes a path to a file or folder; got \"\".");
    assert_eq!(
        error.data,
        Some(json!({ "refusal": "invalidParams", "field": "path", "got": "", "takes": "a path to a file or folder" }))
    );
}

/// A `path` that isn't text passes the schema gate's required check and the tool refuses it,
/// naming the field and what it got.
#[tokio::test]
async fn a_path_that_isnt_text_is_refused_naming_the_field() {
    let error = about(ON_A_USER_TURN, json!({ "path": 5 })).await.expect_err("refused");

    assert_eq!(error.code, cmdr_tools::testing::error_codes::INVALID_PARAMS);
    assert_eq!(error.message, "'path' takes a string; got 5.");
    assert_eq!(
        error.data,
        Some(json!({ "refusal": "invalidParams", "field": "path", "got": 5, "takes": "a string" }))
    );
}

/// A `volumeId` that isn't text is refused too.
#[tokio::test]
async fn a_volume_id_that_isnt_text_is_refused_naming_the_field() {
    let error = about(ON_A_USER_TURN, json!({ "path": "/x", "volumeId": 5 }))
        .await
        .expect_err("refused");

    assert_eq!(error.message, "'volumeId' takes a string; got 5.");
    assert_eq!(
        error.data,
        Some(json!({ "refusal": "invalidParams", "field": "volumeId", "got": 5, "takes": "a string" }))
    );
}
