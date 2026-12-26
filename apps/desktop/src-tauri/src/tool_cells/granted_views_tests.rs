//! The app's own views under a grant (`app_state`, `read_resource`, and an outside client's
//! `resources/read`): what's outside is left out, and the view reads the same whatever is there.

use cmdr_fs::volume::VolumeId;
use cmdr_index::IndexVolumeKind;
use cmdr_operations::testing::QueuedOperationFixture;
use serde_json::{Value, json};
use tauri::{Emitter, Listener, Manager};
use tokio_util::sync::CancellationToken;

use super::tests::{row, stand, tab};
use crate::tool_cells::grant_rig::{Given, Rig, rig, token};
use cmdr_tools::testing::resources::read_resource_as;
use cmdr_tools::testing::{Caller, ToolCtx};
use cmdr_ui_state::archive_password::{
    ArchivePasswordPrompt, ArchivePasswordPromptStore, ArchivePromptMode, LockedContainer,
};
use cmdr_ui_state::dialog_state::{KnownDialog, SoftDialogTracker};
use cmdr_ui_state::pane_state::{MountErrorInfo, PaneSelection, PaneState, TypeToJumpInfo};

/// `uri` as an outside client's `resources/read` gets it, which the `read_resource` tool has to match.
async fn read(rig: &Rig, uri: &str) -> String {
    let direct = read_resource_as(rig.app.handle(), &rig.ctx(), uri)
        .await
        .unwrap_or_else(|refused| panic!("{uri}: {refused:?}"));
    let tool = rig
        .call("read_resource", json!({ "uri": uri }))
        .await
        .expect("the same view");
    assert_eq!(tool["text"], direct.text, "{uri}");
    direct.text
}

/// `uri` as a caller without a grant gets it.
async fn by_anyone(rig: &Rig, uri: &str) -> String {
    let ctx = ToolCtx::for_test(Caller::External { direct: true }, CancellationToken::new());
    read_resource_as(rig.app.handle(), &ctx, uri).await.expect("read").text
}

/// The left pane somewhere outside, as full of facts as one gets.
fn telling(rig: &Rig, folder: &str, names: &[&str]) -> impl Fn(&mut PaneState) {
    let (path, work) = (rig.text(folder), rig.text("Work"));
    let files: Vec<_> = names.iter().map(|name| row(&format!("{path}/{name}"))).collect();
    move |pane| {
        *pane = PaneState {
            path: path.clone(),
            volume_id: Some("secret-volume".into()),
            volume_name: Some("Secret volume".into()),
            cursor_index: files.len().saturating_sub(1),
            total_files: files.len(),
            loaded_end: files.len(),
            selection: PaneSelection::rows(0..files.len()),
            files: files.clone(),
            view_mode: "brief".into(),
            tabs: vec![tab("a", &path, true), tab("b", &work, false)],
            quick_filter: Some("secret-filter".into()),
            type_to_jump: Some(TypeToJumpInfo {
                buffer: "secret-typing".into(),
                indicator_visible: true,
                indicator_stale: false,
                last_matched_name: names.first().map(|name| (*name).to_string()),
            }),
            mount_error: Some(MountErrorInfo {
                share: "secret-share".into(),
                reason: "timeout".into(),
                message: "secret".into(),
            }),
            ..Default::default()
        };
    }
}

/// The plan's own line: the left pane in Documents, under a grant without it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_outside_is_withheld_whatever_is_in_it() {
    let rig = rig("views-pane", Given::home(&[]));
    let mut seen = Vec::new();
    for (folder, names) in [
        ("Documents", &["salary.txt", "secret.txt"][..]),
        ("Documents", &[]),
        ("Library/secret", &["secret.txt"]),
        (".ssh", &["id_ed25519"]),
    ] {
        let tell = telling(&rig, folder, names);
        stand(&rig, |left, _| tell(left));
        let mut views = Vec::new();
        for uri in [
            "cmdr://state",
            "cmdr://state?include=panes",
            "cmdr://state?include=panes&compact=true",
        ] {
            views.push(read(&rig, uri).await);
        }
        views.push(rig.call("app_state", json!({})).await.expect("the state").to_string());
        seen.push(views);
    }
    assert!(seen.windows(2).all(|pair| pair[0] == pair[1]), "{seen:#?}");
    let (state, app_state) = (&seen[0][1], &seen[0][3]);
    assert!(state.contains("path: outsideGrant"), "{state}");
    assert!(
        app_state.contains(r#""left":{"withheld":"outsideGrant"}"#),
        "{app_state}"
    );
    for view in &seen[0] {
        for secret in ["Documents", "salary", "ecret", "generation"] {
            assert!(!view.contains(secret), "'{secret}' in {view}");
        }
    }
    // The other pane, and the tab that's inside, read as ever.
    assert!(state.contains(&format!("path: {}", rig.text("Work"))), "{state}");
    assert!(
        state.contains("i:0 id:b Work"),
        "the tab inside, numbered as if it stood alone: {state}"
    );
    assert!(app_state.contains("reports"), "{app_state}");
}

/// What a row in a pane inside still can't say: how much is in the folders below that the grant leaves
/// out, what a link leads to, and when an entry that's outside itself changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_row_in_a_pane_inside_says_nothing_of_whats_outside() {
    let rig = rig("views-rows", Given::home(&[]));
    let home = rig.text("").trim_end_matches('/').to_string();
    let mut seen = Vec::new();
    for size in [1_000, 2_000_000] {
        stand(&rig, |left, _| {
            left.path = home.clone();
            left.view_mode = "full".into();
            left.cursor_index = 7;
            left.files = ["Documents", "Work"]
                .map(|name| cmdr_ui_state::pane_state::PaneFileEntry {
                    is_directory: true,
                    recursive_size: Some(size),
                    recursive_physical_size: Some(size * 3),
                    recursive_size_updating: Some(size > 1_000),
                    modified: Some(if name == "Documents" {
                        1_700_000_000 + size
                    } else {
                        1_700_000_000
                    }),
                    ..row(&rig.text(name))
                })
                .to_vec();
        });
        seen.push(read(&rig, "cmdr://state?include=panes").await);
    }
    assert_eq!(seen[0], seen[1]);
    assert!(
        seen[0].contains(" Documents\"") && seen[0].contains(" Work 2023-"),
        "{}",
        seen[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_lists_only_what_the_grant_covers() {
    let rig = rig("views-state", Given::home(&[]));
    stand(&rig, |_, _| {});
    let live = QueuedOperationFixture::park_on(rig.engine(), "views-state");
    let tracker = rig.app.state::<SoftDialogTracker>();
    tracker.open("archive-password".into());
    let prompts = ArchivePasswordPromptStore::default();
    rig.app.manage(prompts);
    let state = read(&rig, "cmdr://state").await;
    assert!(state.contains("operations: []\n"), "{state}");
    assert!(
        state.contains("dialogs:\n  - type: archive-password\n"),
        "open, with no telling which archive asks: {state}"
    );
    // It reads the disk's space for itself when nothing polls it, so there's a number to leave out.
    let _ = crate::space_poller::index_storage_low();
    let whole = by_anyone(&rig, "cmdr://state?include=volumes").await;
    assert!(whole.contains("totalBytes"), "{whole}");
    let volumes = read(&rig, "cmdr://state?include=volumes").await;
    let ids: Vec<&str> = volumes
        .lines()
        .filter_map(|line| line.strip_prefix("    id: "))
        .collect();
    assert!(
        ids.iter().all(|id| *id == "root"),
        "the disk home is on, and no other: {volumes}"
    );
    assert!(!volumes.contains("Bytes"), "{volumes}");

    rig.credit(Rig::AGENT, live.queued_id().as_str());
    let state = read(&rig, "cmdr://state?include=operations").await;
    assert!(
        state.contains(live.queued_id().as_str()) && !state.contains(live.holder_id().as_str()),
        "{state}"
    );
}

/// The app keeps the last few listings that went wrong, wherever they were, so one inside is there or not
/// depending on how many came after it outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_state_says_nothing_of_how_many_folders_outside_didnt_list() {
    let rig = rig("views-errors", Given::home(&[]));
    stand(&rig, |_, _| {});
    let went_wrong = |folder: &str| {
        let listing = cmdr_listing::ListingId::from_wire("listing-1");
        cmdr_ui_state::listing_errors::record(&listing, "root", &rig.text(folder), "gone", None);
    };
    went_wrong("Work/reports");
    let before = read(&rig, "cmdr://state").await;
    for _ in 0..30 {
        went_wrong("Documents/secret");
    }
    assert_eq!(read(&rig, "cmdr://state").await, before);
}

/// Folder importance, over scores for folders on both sides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn importance_ranks_counts_and_scores_only_whats_inside() {
    use cmdr_index::importance::PathClass;
    use cmdr_tools::testing::resources::importance::fixture::{scored_signals, write_db};

    let rig = rig("views-importance", Given::home(&[]));
    let data = crate::test_support::TestDir::new("views-importance-data");
    // SAFETY: `set_var` is unsound only under concurrent env access. nextest runs each test in its
    // own process, and nothing here reads the environment before this.
    unsafe {
        std::env::set_var("CMDR_DATA_DIR", data.as_ref());
    }
    let now = cmdr_tools::testing::resources::indexing::now_unix_seconds();
    let score = |folders: &[String]| {
        let paths: Vec<String> = folders.iter().map(|folder| rig.text(folder)).collect();
        let rows: Vec<_> = paths
            .iter()
            .map(|path| (path.trim_end_matches('/'), scored_signals(PathClass::ProjectRoot, now)))
            .collect();
        // Into the same files: a reader keeps its connection, and one to a file that's gone reads the old rows.
        write_db(&data, "root", &rows, now);
        write_db(&data, "smb-nas", &rows, now);
    };
    let uris = [
        "cmdr://importance".to_string(),
        "cmdr://importance?top=5".into(),
        "cmdr://importance?threshold=0.1".into(),
        format!("cmdr://importance?top=5&under={}", rig.text("Work")),
        format!("cmdr://importance?path={}", rig.text("Work")),
        format!("cmdr://importance?path={}", rig.text("").trim_end_matches('/')),
    ];
    let mut seen = Vec::new();
    let mut whole = Vec::new();
    let inside = ["Work", "Work/reports"].map(String::from);
    // The home folder itself among them: its score speaks of Documents too.
    let outside = ["", "Documents", "Documents/secret", "Library/secret"].map(String::from);
    for folders in [inside.to_vec(), [&inside[..], &outside[..]].concat()] {
        score(&folders);
        let mut views = Vec::new();
        for uri in &uris {
            views.push(read(&rig, uri).await);
        }
        seen.push(views);
        whole.push(by_anyone(&rig, "cmdr://importance?top=5").await);
    }
    assert_ne!(whole[0], whole[1], "the second world is there to be read");
    assert_eq!(seen[0], seen[1]);
    assert!(seen[0][1].contains(&rig.text("Work")), "{}", seen[0][1]);
    assert!(
        !seen[0].concat().contains("generation"),
        "it counts every scoring of the volume"
    );

    let refused = async |uri: String| {
        read_resource_as(rig.app.handle(), &rig.ctx(), &uri)
            .await
            .expect_err("outside")
    };
    for place in ["Documents", "Documents/nope"] {
        for key in ["path", "top=3&under"] {
            let answer = refused(format!("cmdr://importance?{key}={}", rig.text(place))).await;
            assert_eq!(token(&answer), "outsideGrant", "{key} {place}");
        }
    }
    let share = read(&rig, "cmdr://importance?top=3&volume=smb-nas").await;
    let nobody = read(&rig, "cmdr://importance?top=3&volume=nobody").await;
    assert_eq!(share.replace("smb-nas", "nobody"), nobody);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(
    clippy::await_holding_lock,
    reason = "the process-wide index lock spans the whole cell"
)]
async fn indexing_says_nothing_of_a_volume_outside() {
    let rig = rig("views-indexing", Given::home(&[]));
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = crate::test_support::TestDir::new("views-indexing-data");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let indexed = cmdr_index::testing::reserve_initializing_index_for_test;
    let _share = indexed(&VolumeId::from_wire("smb-nas"), IndexVolumeKind::Smb);
    let whole = by_anyone(&rig, "cmdr://indexing").await;
    assert!(whole.contains("smb-nas"), "it has an index: {whole}");

    let one = read(&rig, "cmdr://indexing?volume=smb-nas").await;
    assert_eq!(one, "No index found for volume 'smb-nas'.");
    let none = read(&rig, "cmdr://indexing").await;
    assert!(none.starts_with("No volumes"), "{none}");
    let _home = indexed(&cmdr_fs::volume::root_volume_id(), IndexVolumeKind::Local);
    let whole = read(&rig, "cmdr://indexing").await;
    assert!(whole.contains("root") && !whole.contains("smb-nas"), "{whole}");
    assert!(!read(&rig, "cmdr://indexing?volume=root").await.starts_with("No index"));
}

/// Which kinds of dialog are open, whoever opened them: that's the state of the app. What one is about is another
/// matter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_dialog_is_said_by_its_kind_whoever_opened_it() {
    let rig = rig("views-dialogs", Given::home(&[]));
    stand(&rig, |_, _| {});
    assert!(read(&rig, "cmdr://state?include=dialogs").await.contains("dialogs: []"));
    let tracker = rig.app.state::<SoftDialogTracker>();
    for kind in ["agent-grant", "tool-ask", "about", "transfer-confirmation"] {
        tracker.open(kind.into());
    }
    for (label, place) in [("viewer-1", "Documents/secret.txt"), ("viewer-2", "Work/plan.txt")] {
        let url = format!("viewer?path={}", rig.text(place).replace('/', "%2F"));
        tauri::WebviewWindowBuilder::new(&rig.app, label, tauri::WebviewUrl::App(url.into()))
            .build()
            .expect("a viewer window");
    }
    let dialogs = read(&rig, "cmdr://state?include=dialogs").await;
    for kind in ["agent-grant", "tool-ask", "about", "transfer-confirmation"] {
        assert!(dialogs.contains(&format!("- type: {kind}\n")), "{kind} in {dialogs}");
    }
    assert_eq!(dialogs.matches("- type: file-viewer").count(), 2, "{dialogs}");
    assert!(dialogs.contains("plan.txt") && !dialogs.contains("secret"), "{dialogs}");
    let (own, other) = (dialogs.find("plan.txt"), dialogs.rfind("- type: file-viewer"));
    assert!(
        own < other,
        "one outside comes last, wherever its path would sort: {dialogs}"
    );
    let whole = by_anyone(&rig, "cmdr://state?include=dialogs").await;
    assert!(whole.contains("secret.txt"), "there to be left out: {whole}");
}

/// The password prompt names its archive, which is said for one that's inside and for no other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_password_prompt_names_its_archive_only_when_its_inside() {
    let rig = rig("views-prompt", Given::home(&[]));
    stand(&rig, |_, _| {});
    rig.app.state::<SoftDialogTracker>().open("archive-password".into());
    rig.app.manage(ArchivePasswordPromptStore::default());
    for (place, said) in [("Documents/secret.zip", false), ("Work/photos.zip", true)] {
        std::fs::write(rig.text(place), "zip").expect("an archive");
        rig.app
            .state::<ArchivePasswordPromptStore>()
            .set(ArchivePasswordPrompt {
                archive_name: place.rsplit('/').next().unwrap_or_default().into(),
                archive_path: rig.text(place),
                parent_volume_id: "root".into(),
                container: LockedContainer::Archive,
                mode: ArchivePromptMode::Transfer,
                wrong_attempt: false,
                operation_id: Some("a-persons-op".into()),
            });
        let dialogs = read(&rig, "cmdr://state?include=dialogs").await;
        assert!(dialogs.contains("- type: archive-password"), "{dialogs}");
        assert_eq!(dialogs.contains(".zip"), said, "{dialogs}");
        assert!(!dialogs.contains("a-persons-op"), "{dialogs}");
        let whole = by_anyone(&rig, "cmdr://state?include=dialogs").await;
        assert!(whole.contains(place) && whole.contains("a-persons-op"), "{whole}");
    }
}

/// Settings hold paths and other free text the person wrote. The ones a grant can show are the kinds that
/// can't, and which those are never depends on a value.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_leave_out_every_one_that_can_hold_a_path() {
    let rig = rig("views-settings", Given::home(&[]));
    let handle = rig.app.handle().clone();
    let value = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let said = value.clone();
    rig.app.listen_any("mcp-get-all-settings", move |asked| {
        let asked: Value = serde_json::from_str(asked.payload()).expect("a payload");
        let place = said.lock().expect("no poison in a test").clone();
        let yaml = format!(
            "settings:\n  # General\n  - id: general.home\n    label: \"Start in\"\n    type: string\n    value: {place:?}\n    default: \"\"\n    modified: true\n  - id: general.dark\n    label: \"Dark\"\n    type: boolean\n    value: true\n    default: false\n    modified: true\n  - id: general.folders\n    label: \"Folders\"\n    type: string-array\n    value: [{place:?}]\n    default: []\n    modified: true\n\nshortcuts:\n  - id: app.quit\n    name: \"Quit\"\n    scope: App\n    shortcuts: [\"⌘Q\"]\n    defaults: [\"⌘Q\"]\n    modified: false"
        );
        let answer = json!({ "requestId": asked["requestId"], "ok": true, "data": yaml });
        handle.emit("mcp-response", answer).expect("the answer goes out");
    });
    let mut seen = Vec::new();
    for place in ["", "/Users/test_user_1/Documents/secret"] {
        *value.lock().expect("no poison in a test") = place.into();
        seen.push(read(&rig, "cmdr://settings").await);
    }
    assert_eq!(seen[0], seen[1]);
    assert!(
        seen[0].contains("general.dark") && seen[0].contains("app.quit"),
        "{}",
        seen[0]
    );
    assert!(
        !seen[0].contains("general.home") && !seen[0].contains("general.folders"),
        "{}",
        seen[0]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_log_refuses_and_the_dialogs_leave_out_the_persons_own() {
    let rig = rig("views-logs", Given::home(&[]));
    for uri in ["cmdr://logs", "cmdr://logs?filter=x"] {
        let direct = read_resource_as(rig.app.handle(), &rig.ctx(), uri)
            .await
            .expect_err("never");
        assert_eq!(token(&direct), "unscopedTool");
        assert_eq!(rig.refusal("read_resource", json!({ "uri": uri })).await, direct);
    }
    let known = |id: &str| KnownDialog {
        id: id.into(),
        description: None,
        blocks_operations: false,
    };
    let tracker = rig.app.state::<SoftDialogTracker>();
    tracker.register_known(vec![known("about"), known("agent-grant"), known("tool-ask")]);
    let granted = read(&rig, "cmdr://dialogs/available").await;
    assert!(granted.contains("about"), "{granted}");
    assert!(
        !granted.contains("agent-grant") && !granted.contains("tool-ask"),
        "{granted}"
    );
}

/// Everyone else reads what they always did, whichever way in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_without_a_grant_reads_the_views_as_ever() {
    let rig = rig("views-ungranted", Given::home(&[]));
    let tell = telling(&rig, "Documents", &["salary.txt"]);
    stand(&rig, |left, _| tell(left));
    let tracker = rig.app.state::<SoftDialogTracker>();
    tracker.register_known(vec![KnownDialog {
        id: "tool-ask".into(),
        description: None,
        blocks_operations: false,
    }]);
    let read_by = async |caller: Caller, uri: &str| {
        let ctx = ToolCtx::for_test(caller, CancellationToken::new());
        read_resource_as(rig.app.handle(), &ctx, uri).await.expect("read").text
    };
    let ungranted = Caller::Socket {
        standing: cmdr_grants::Standing::Ungranted,
    };
    for uri in ["cmdr://state?include=panes,dialogs", "cmdr://dialogs/available"] {
        let whole = read_by(Caller::External { direct: true }, uri).await;
        for caller in [ungranted, Caller::External { direct: false }] {
            assert_eq!(read_by(caller, uri).await, whole, "{uri}");
        }
    }
    let state = read_by(ungranted, "cmdr://state?include=panes").await;
    assert!(state.starts_with("generation: "), "{state}");
    for part in ["salary.txt", "Secret volume", "secret-typing", "secret-share"] {
        assert!(state.contains(part), "'{part}' in {state}");
    }
    assert!(
        read_by(ungranted, "cmdr://dialogs/available")
            .await
            .contains("tool-ask")
    );
}
