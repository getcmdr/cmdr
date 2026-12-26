//! What the tools hear of the running app, through its own answers (`host_wiring/tools/`): the host's seams, the
//! security log, the organization's policy, the `.git` portal's switch, and where a trash runs as a permanent delete.

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use serde_json::json;
#[cfg(all(test, unix))] // For the cells that place real links.
use tokio_util::sync::CancellationToken;

use cmdr_agent_tools::ContentTool;
use cmdr_main_db::types::TurnOrigin;
use cmdr_tools::testing::actions::async_tools::managed_write_refusal;
use cmdr_tools::testing::actions::validate_path_exists;
use cmdr_tools::testing::budget::MAX_TOOL_RESULT_TOKENS;
use cmdr_tools::testing::error_codes::INVALID_PARAMS;
use cmdr_tools::testing::hosted::host;
use cmdr_tools::testing::policy::note_content_read;
use cmdr_tools::testing::{Access, Caller, ToolError};

use crate::managed_policy::testing::{DISABLE_CLOUD_AI, DISABLE_USAGE_STATS, forcing, override_for_test};

#[test]
fn a_test_app_gets_one_host_with_the_engine() {
    let app = tauri::test::mock_app();
    let first = host(app.handle());
    assert!(first.engine().is_some(), "a test binary always has its engine");
    assert!(
        Arc::ptr_eq(&first, &host(app.handle())),
        "cached once the engine is there"
    );
    assert_eq!(first.max_result_tokens(), MAX_TOOL_RESULT_TOKENS);
}

#[test]
fn the_apps_host_answers_a_live_search_on_this_machines_calendar() {
    let app = tauri::test::mock_app();
    let host = host(app.handle());
    let search = host.live_search().expect("the app supplies a live search");
    assert_eq!(search.home_dir(), crate::search::host_home_dir());
    let at = 1_735_689_600;
    assert_eq!(
        host.days().format_date(at),
        cmdr_agent_tools::zone::format_local_date(at),
        "one calendar for every date a model reads"
    );
}

#[tokio::test]
async fn the_host_answers_the_apps_volume_facts() {
    let app = tauri::test::mock_app();
    let facts = host(app.handle()).volume_facts().await;
    assert!(facts.is_some(), "the app supplies the seam");
}

/// `list_dir` orders names with the very collator the panes sort with (#2107).
#[test]
fn the_apps_host_orders_names_with_the_panes_collator() {
    let app = tauri::test::mock_app();
    // Warm the listing engine's per-language cache first, so a sibling's concurrent first
    // ask can't swap the entry between the two reads.
    let _ = crate::listing_host::listings().collator();
    let panes = crate::listing_host::listings().collator();
    assert!(Arc::ptr_eq(&host(app.handle()).name_collator(), &panes));
}

#[test]
fn the_apps_host_answers_full_disk_access() {
    let app = tauri::test::mock_app();
    assert!(host(app.handle()).disk_access().is_some());
}

#[test]
fn only_an_outside_clients_content_read_is_logged_and_only_by_tool() {
    let capture = crate::security_log::testing::capture_events();
    note_content_read(
        Caller::Agent {
            origin: TurnOrigin::Text,
        },
        "inspect_file",
        Access::ReadContents,
    );
    note_content_read(Caller::External { direct: true }, "list_dir", Access::Read);
    note_content_read(Caller::External { direct: true }, "inspect_file", Access::ReadContents);
    assert_eq!(
        capture.events(),
        vec![crate::security_log::SecurityEvent::McpContentRead {
            tool: ContentTool::InspectFile
        }]
    );
}

/// A setting the organization manages never reaches the frontend: the client gets a typed
/// reason it can relay, not a sentence to parse.
#[test]
fn a_managed_setting_is_refused_with_a_typed_reason() {
    let _policy = override_for_test(forcing(&[DISABLE_USAGE_STATS]));
    let err = managed_write_refusal("analytics.enabled", &json!(true)).expect("refused");
    assert_eq!(err.code, ToolError::invalid_params("").code);
    assert_eq!(err.data, Some(json!({ "refusal": "managedByOrganization" })));
}

#[test]
fn only_the_disallowed_value_of_a_narrowed_setting_is_refused() {
    let _policy = override_for_test(forcing(&[DISABLE_CLOUD_AI]));
    assert!(managed_write_refusal("ai.provider", &json!("cloud")).is_some());
    assert!(managed_write_refusal("ai.provider", &json!("local")).is_none());
    assert!(managed_write_refusal("analytics.enabled", &json!(true)).is_none());
}

/// A path a ROUTE serves has no inode, so `Path::exists()` answers a confident
/// false and would refuse every `nav` into a repo's snapshots or into a zip.
#[tokio::test]
async fn validate_path_exists_lets_a_routed_path_through() {
    use crate::file_system::git;

    git::wiring::set_virtual_portal_enabled(true);
    assert!(
        validate_path_exists("/tmp/some-repo/.git/branches/main").await.is_ok(),
        "a snapshot path is the portal's to answer for"
    );
    assert!(
        validate_path_exists("/tmp/bundle.zip/inner.txt").await.is_ok(),
        "an archive-inner path is the archive volume's"
    );

    // The real files under `.git/` are ordinary local files, so they keep the check.
    let err = validate_path_exists("/tmp/some-repo/.git/config").await.unwrap_err();
    assert_eq!(err.code, INVALID_PARAMS);

    // And with the portal off, a snapshot path is an ordinary missing local path.
    git::wiring::set_virtual_portal_enabled(false);
    let err = validate_path_exists("/tmp/some-repo/.git/branches/main")
        .await
        .unwrap_err();
    assert_eq!(err.code, INVALID_PARAMS);
    git::wiring::set_virtual_portal_enabled(true);
}

#[cfg(target_os = "macos")]
#[test]
fn test_volume_list_not_empty() {
    // Verify we can list volumes for validation
    let locations = crate::volumes::list_locations(crate::network::smb_share_label::mounted);
    assert!(!locations.is_empty(), "Should have at least one volume");
    // Should have a main volume
    assert!(
        locations
            .iter()
            .any(|l| l.category == cmdr_fs::volume::LocationCategory::MainVolume),
        "Should have main volume"
    );
}

/// ❗ The engine opens a path for itself, so under a grant it's handed one of Cmdr's own, and nothing at all once
/// the picture's folder leads out.
#[cfg(unix)] // swaps a folder for a link
#[tokio::test]
async fn a_look_under_a_grant_is_at_a_copy_and_never_at_whats_outside() {
    use crate::tool_cells::grant_rig::{Given, rig};
    use cmdr_index::media_index::read::ImageFacts;
    use cmdr_tools::testing::actions::image_facts::{FactsState, ImageFactsResult};
    use cmdr_tools::testing::actions::image_look::{LookFn, look_now};
    use cmdr_tools::testing::read::inspect::held::Held;
    use std::path::Path;

    let rig = rig("look-held", Given::home(&[]).with_contents());
    for (folder, text) in [("Work/photos", "mine"), ("Documents/photos", "secret")] {
        std::fs::create_dir_all(rig.home(folder)).expect("a folder");
        std::fs::write(rig.home(folder).join("a.jpg"), text).expect("a file");
    }
    let place = rig.home("Work/photos/a.jpg");
    let own = place.clone();
    let look: LookFn = Arc::new(move |path: &Path| {
        assert_ne!(path, own, "the engine gets a path nobody else can swap");
        Some(ImageFacts {
            path: path.to_string_lossy().into_owned(),
            indexed: true,
            ocr_text: Some(std::fs::read_to_string(path).expect("a copy")),
            tags: Vec::new(),
        })
    });
    let asked = async || {
        let held = Some(Held::of(rig.scope()));
        let paths = vec![rig.text("Work/photos/a.jpg")];
        match look_now(Arc::clone(&look), held, paths, &CancellationToken::new()).await {
            ImageFactsResult::Ok { facts, .. } => facts,
            _ => panic!("expected an ok result"),
        }
    };
    assert_eq!(asked().await[0].text.as_deref(), Some("mine"));

    std::fs::rename(rig.home("Work/photos"), rig.home("Work/moved")).expect("moved away");
    std::os::unix::fs::symlink(rig.home("Documents/photos"), rig.home("Work/photos")).expect("a link");
    let led_out = asked().await;
    assert_eq!((led_out[0].state, &led_out[0].text), (FactsState::Unreadable, &None));
}

/// The agent reads the same "runs as a permanent delete" the user sees, from the same rule
/// (`suggested_ops::source_runs_as`): a trash group on a volume with no Trash deletes
/// for good once approved, so the agent never calls it undoable (#747).
#[test]
fn the_agent_hears_that_a_trash_group_on_a_volume_without_a_trash_runs_as_a_permanent_delete() {
    use crate::volume_registry::test_support::TestVolumeRegistration;
    use cmdr_fs::volume::InMemoryVolume;
    use cmdr_main_db::proposals::{GroupSummary, ProposalGroup};
    use cmdr_main_db::types::{ProposalStatus, ProposalVerb, Reversibility};
    use cmdr_operation_log::types::Initiator;
    use cmdr_suggested_ops::facts::RunsAs;
    use cmdr_tools::testing::suggestions::list::to_group_summary;

    let volume_id = "suggestions-list-no-trash-test";
    let _registration = TestVolumeRegistration::install(volume_id, Arc::new(InMemoryVolume::new("testshare")));
    let on_share = GroupSummary {
        group: ProposalGroup {
            proposer: Initiator::Agent,
            id: 1,
            set_id: 10,
            seq: 0,
            verb: ProposalVerb::Trash,
            status: ProposalStatus::Pending,
            source_volume_id: test_volume_id(volume_id),
            destination: None,
            destination_volume_id: None,
            reversible: Reversibility::RestoreMove,
            display_name: "group 1".to_string(),
            rationale: None,
            selector: None,
            created_at: 1_800_000_000,
            decided_at: None,
            revision: 0,
            source_folder: None,
        },
        live_op_count: 2,
        total_op_count: 2,
        retired_op_count: 0,
        server: None,
    };

    let out = to_group_summary(on_share);

    assert_eq!(out.runs_as, Some(RunsAs::PermanentDelete));
    assert_eq!(
        out.reversible,
        Reversibility::RestoreMove,
        "the verb's own promise, as the dialog shows it"
    );
    let wire = serde_json::to_value(&out).expect("serializes");
    assert_eq!(wire["runsAs"], "permanentDelete");
}
