//! A granted agent through the whole dispatch: what it sees and touches is what the person allowed, a
//! create inside runs and one outside asks, a pane tool never moves the window outside, and no answer
//! says whether something outside is there.

use cmdr_fs::volume::root_volume_id;
use std::path::PathBuf;

use cmdr_agent_tools::place::VolumeKind;
use cmdr_grants::{BroadPlaces, GrantPlaces, HomeRow, LentFolder};
use serde_json::json;
use tauri::Manager;

use crate::tool_cells::grant_rig::{Given, Rig, rig, rig_with, token};
use cmdr_tools::testing::ask::ToolAskResponse;
use cmdr_tools::testing::ask_plans::leaf_of;
use cmdr_tools::testing::granted::*;
use cmdr_tools::testing::policy::{CallFacts, ToolCtx};
use cmdr_tools::testing::registry::{Access, Reach};
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::pane_state::{PaneFileEntry, TabHistory};
use cmdr_ui_state::pane_state::{PaneState, TabInfo};
use serde_json::Value;

fn journaled(rig: &Rig) -> i64 {
    rig.log.writer().flush_blocking().expect("the journal's writer");
    cmdr_fs::sqlite_util::open_read_only(rig.log.db())
        .expect("the journal")
        .query_row("SELECT COUNT(*) FROM operations", [], |row| row.get(0))
        .expect("a count")
}

// ── Reads ───────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_home_folder_lists_and_a_lent_one_refuses_the_same_there_or_not() {
    let rig = rig("list", Given::home(&[]));
    std::fs::write(rig.home("Work/a.txt"), "a").expect("a file");
    let listed = rig
        .call("list_dir", json!({ "path": rig.text("Work") }))
        .await
        .expect("a home folder lists");
    let names: Vec<_> = listed["children"]
        .as_array()
        .expect("children")
        .iter()
        .map(|child| child["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, ["reports", "a.txt"]);

    let refused = rig.refusal("list_dir", json!({ "path": rig.text("Documents") })).await;
    assert_eq!(token(&refused), "outsideGrant");
    let guess = json!({ "path": rig.text("Documents/nope") });
    let missing = rig.refusal("list_dir", guess.clone()).await;
    std::fs::create_dir(rig.home("Documents/nope")).expect("a folder");
    assert_eq!(rig.refusal("list_dir", guess).await, missing);
    assert_eq!(token(&missing), "outsideGrant");
    assert_eq!(rig.touched.under(&rig.home("Documents")), Vec::<PathBuf>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_dir_reads_the_place_the_door_walked_and_never_walks_it_again() {
    let rig = rig("one-walk", Given::home(&[]));
    std::os::unix::fs::symlink(rig.home("Work/reports"), rig.home("latest")).expect("a link");
    rig.touched.clear();
    let listed = rig
        .call("list_dir", json!({ "path": rig.text("latest") }))
        .await
        .expect("listed");
    assert_eq!(listed["location"]["path"], rig.text("Work/reports"));
    for place in [rig.home("latest"), rig.home("Work/reports")] {
        assert_eq!(rig.touched.count(&place), 1, "{place:?}: {:?}", rig.touched.all());
    }
    rig.touched.clear();
    rig.call("folder_sizes", json!({ "paths": [rig.text("Work/reports")] }))
        .await
        .expect("sized");
    assert_eq!(rig.touched.count(&rig.home("Work/reports")), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_protected_place_a_contents_read_and_an_unscoped_tool_each_refuse_typed() {
    let rig = rig("refusals", Given::home(&[]));
    let protected = rig.refusal("list_dir", json!({ "path": rig.text(".ssh") })).await;
    assert_eq!(token(&protected), "protected");
    assert_eq!(protected.data.as_ref().expect("data")["kind"], "credentials");
    let contents = rig
        .refusal("inspect_file", json!({ "paths": [rig.text("Work/a.txt")] }))
        .await;
    assert_eq!(token(&contents), "contentsNotGranted");
    let unscoped = rig
        .refusal("about_item", json!({ "path": rig.text("Work/a.txt") }))
        .await;
    assert_eq!(token(&unscoped), "unscopedTool");
    for transfer in ["copy", "move"] {
        // Until G9a judges them, and the same whatever its places are.
        let refused = rig
            .refusal(
                transfer,
                json!({ "paths": [rig.text("Documents/a")], "destination": rig.text("Work") }),
            )
            .await;
        assert_eq!(token(&refused), "needsPerson", "{transfer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn contents_are_read_inside_only_when_the_grant_says_so() {
    let rig = rig("contents", Given::home(&[]).with_contents());
    std::fs::write(rig.home("Work/a.txt"), "hello").expect("a file");
    std::fs::write(rig.home("Documents/a.txt"), "secret").expect("a file");
    rig.call("inspect_file", json!({ "paths": [rig.text("Work/a.txt")] }))
        .await
        .expect("read");
    let refused = rig
        .refusal(
            "inspect_file",
            json!({ "paths": [rig.text("Work/a.txt"), rig.text("Documents/a.txt")] }),
        )
        .await;
    assert_eq!(token(&refused), "outsideGrant");
    assert_eq!(refused.data.as_ref().expect("data")["field"], "/paths/1");
}

// ── Creates ─────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_inside_runs_unasked_and_is_journaled() {
    let rig = rig("create", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Declined);
    let made = rig
        .call("create_folder", json!({ "parent": rig.text("Work"), "name": "new" }))
        .await
        .expect("made");
    assert!(rig.home("Work/new").is_dir());
    assert_eq!(made["reversibility"]["verdict"], "fullyRollbackable");
    assert_eq!(journaled(&rig), 1);
    assert!(asked.lock().expect("no poison").is_empty());
}

/// THE oracle for an asked create: declined, with the folder missing and then there. The question and
/// the answer are the same bytes, and nothing past the edge was looked at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_outside_asks_as_given_and_never_says_whats_there() {
    let rig = rig("create-outside", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Declined);
    let params = json!({ "parent": rig.text("Documents/guess"), "name": "new" });
    let missing = rig.refusal("create_folder", params.clone()).await;
    std::fs::create_dir_all(rig.home("Documents/guess/new")).expect("folders");
    let existing = rig.refusal("create_folder", params).await;
    assert_eq!(missing, existing);
    assert_eq!(token(&missing), "declined");
    assert_eq!(rig.touched.under(&rig.home("Documents")), Vec::<PathBuf>::new());
    let asked = asked.lock().expect("no poison");
    assert_eq!(asked[0], asked[1]);
    assert_eq!(
        asked[0],
        json!({
            "kind": "lightWrite",
            "action": "createFolder",
            "itemCount": 1,
            "items": [{ "name": "new", "folder": rig.text("Documents/guess"), "newName": null }],
            "leadsTo": null,
            "undo": null,
        })
    );
    assert_eq!(journaled(&rig), 0);
}

/// A plan follows links and asks the write rules, so planning a place outside would answer "protected" for
/// a folder that leads to credentials and ask about any other: a probe. So nobody plans it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_create_outside_isnt_planned_before_a_person_answers() {
    let rig = rig("create-unplanned", Given::home(&[]));
    std::os::unix::fs::symlink(rig.home(".ssh"), rig.home("Documents/keys")).expect("a link");
    rig.person(ToolAskResponse::Declined);
    for folder in ["Documents/keys", "Documents/gone"] {
        let refused = rig
            .refusal("create_folder", json!({ "parent": rig.text(folder), "name": "new" }))
            .await;
        assert_eq!(token(&refused), "declined", "{folder}");
    }
}

/// The volume named beside a path could have the resolver move it, to a place the question never showed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_never_moves_to_another_volume() {
    let rig = rig_with(
        "create-moved",
        |_| Given::home(&[]),
        |mounts| mounts.moved("moved", "home", "elsewhere"),
    );
    std::fs::create_dir_all(rig.at("elsewhere/Documents")).expect("a folder");
    let asked = rig.person(ToolAskResponse::Allowed);
    let refused = rig
        .refusal(
            "create_folder",
            json!({ "parent": rig.text("Documents"), "volumeId": "moved", "name": "new" }),
        )
        .await;
    assert_eq!(token(&refused), "changedWhileAsking");
    assert_eq!(asked.lock().expect("no poison").len(), 1);
    assert!(!rig.at("elsewhere/Documents/new").exists());
    assert!(!rig.home("Documents/new").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_yes_to_a_create_outside_makes_it_where_the_question_said() {
    let rig = rig("create-yes", Given::home(&[]));
    std::os::unix::fs::symlink(rig.home("Documents"), rig.home("Work/docs")).expect("a link");
    let asked = rig.person(ToolAskResponse::Allowed);
    rig.call(
        "create_file",
        json!({ "parent": rig.text("Work/docs"), "name": "new.txt" }),
    )
    .await
    .expect("a person said yes");
    assert!(rig.home("Documents/new.txt").is_file());
    let asked = asked.lock().expect("no poison");
    assert_eq!(
        asked[0]["leadsTo"],
        rig.text("Documents"),
        "a link is said, since its path hides it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_swapped_while_a_person_decides_makes_nothing() {
    let rig = rig("create-swap", Given::home(&[]));
    let link = rig.home("Work/docs");
    std::os::unix::fs::symlink(rig.home("Documents"), &link).expect("a link");
    let (swapped, to) = (link.clone(), rig.home("Downloads"));
    rig.person_after(ToolAskResponse::Allowed, move || {
        std::fs::remove_file(&swapped).expect("the link");
        std::os::unix::fs::symlink(&to, &swapped).expect("a link");
    });
    let refused = rig
        .refusal(
            "create_folder",
            json!({ "parent": rig.text("Work/docs"), "name": "new" }),
        )
        .await;
    assert_eq!(token(&refused), "changedWhileAsking");
    for folder in ["Documents/new", "Downloads/new"] {
        assert!(!rig.home(folder).exists(), "{folder}");
    }
}

/// The new entry is a place of its own: `Documents` in home is outside, there or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_name_that_is_a_place_outside_is_judged_as_one() {
    let rig = rig("create-name", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Declined);
    let documents = json!({ "parent": rig.text(""), "name": "Documents" });
    let existing = rig.refusal("create_folder", documents.clone()).await;
    std::fs::remove_dir(rig.home("Documents")).expect("an empty folder");
    let missing = rig.refusal("create_folder", documents).await;
    assert_eq!(existing, missing);
    assert_eq!(token(&missing), "declined", "a person was asked");
    assert_eq!(asked.lock().expect("no poison").len(), 2);

    let protected = rig
        .refusal("create_folder", json!({ "parent": rig.text("Work"), "name": ".ssh" }))
        .await;
    assert_eq!(token(&protected), "protected");
    for name in ["../Documents/x", "docs/x", "..", ""] {
        let refused = rig
            .refusal("create_folder", json!({ "parent": rig.text("Work"), "name": name }))
            .await;
        assert_eq!(refused.data, None, "{name}: a name is one name");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dry_run_plans_inside_and_refuses_outside_the_same_there_or_not() {
    let rig = rig("dry-run", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Allowed);
    let dry = |parent: String, name: &str| json!({ "parent": parent, "name": name, "dryRun": true });
    let planned = rig
        .call("create_folder", dry(rig.text("Work"), "new"))
        .await
        .expect("planned");
    assert_eq!(planned["dryRun"], true);
    assert!(!rig.home("Work/new").exists());

    let missing = rig
        .refusal("create_folder", dry(rig.text("Documents/guess"), "new"))
        .await;
    std::fs::create_dir_all(rig.home("Documents/guess/new")).expect("folders");
    let existing = rig
        .refusal("create_folder", dry(rig.text("Documents/guess"), "new"))
        .await;
    assert_eq!(missing, existing);
    assert_eq!(token(&missing), "outsideGrant");
    let by_name = rig.refusal("create_folder", dry(rig.text(""), "Documents")).await;
    assert_eq!(token(&by_name), "outsideGrant");
    assert_eq!(rig.touched.under(&rig.home("Documents")), Vec::<PathBuf>::new());
    assert!(asked.lock().expect("no poison").is_empty(), "a dry run needs nobody");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_history_off_a_create_inside_asks_and_says_it_cant_be_undone() {
    let rig = rig("history-off", Given::home(&[]));
    rig.log.log().set_recording(false);
    let asked = rig.person(ToolAskResponse::Declined);
    let refused = rig
        .refusal("create_folder", json!({ "parent": rig.text("Work"), "name": "new" }))
        .await;
    assert_eq!(token(&refused), "declined");
    assert_eq!(asked.lock().expect("no poison")[0]["undo"], "no");
    assert!(!rig.home("Work/new").exists());
}

/// A path that only a look could place has nothing honest to ask about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dot_dot_past_the_edge_is_refused_and_nobody_is_asked() {
    let rig = rig("dotted", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Allowed);
    let refused = rig
        .refusal(
            "create_folder",
            json!({ "parent": rig.text("Documents/x/../y"), "name": "new" }),
        )
        .await;
    assert_eq!(token(&refused), "outsideGrant");
    assert!(asked.lock().expect("no poison").is_empty());
}

// ── Panes ───────────────────────────────────────────────────────────────────

pub(super) fn row(path: &str) -> PaneFileEntry {
    PaneFileEntry {
        name: leaf_of(path).to_string(),
        path: path.to_string(),
        ..Default::default()
    }
}

pub(super) fn tab(id: &str, path: &str, active: bool) -> TabInfo {
    TabInfo {
        id: id.into(),
        path: path.into(),
        pinned: false,
        active,
        manual_column_widths: false,
        visible_columns: cmdr_menu::columns::FullColumnSet::DEFAULT,
        column_order: Vec::new(),
        history: Some(TabHistory {
            back: None,
            forward: None,
        }),
    }
}

/// Both panes in Work, the left one focused.
pub(super) fn stand(rig: &Rig, change: impl FnOnce(&mut PaneState, &mut PaneState)) {
    let work = rig.text("Work");
    let pane = PaneState {
        path: work.clone(),
        volume_id: Some(root_volume_id()),
        files: vec![row(&rig.text("Work/reports"))],
        tabs: vec![tab("a", &work, true)],
        ..Default::default()
    };
    let (mut left, mut right) = (pane.clone(), pane);
    change(&mut left, &mut right);
    let store = rig.app.state::<PaneStateStore>();
    store.set_left(left);
    store.set_right(right);
}

async fn inside(rig: &Rig, tool: &str, params: Value) -> Option<bool> {
    pane_facts(rig, tool, params).await.pane_inside
}

/// What the dispatch would ask `admit` about this call.
pub(super) async fn pane_facts(rig: &Rig, tool: &str, params: Value) -> CallFacts {
    use cmdr_tools::testing::table::{tool_access, tool_reach};
    let mut facts = CallFacts {
        access: tool_access(tool).expect("in the table"),
        reach: tool_reach(tool).expect("in the table"),
        pane_inside: None,
        write: None,
    };
    judge_the_pane(rig.app.handle(), &rig.ctx(), tool, &params, &mut facts)
        .await
        .expect("judged");
    facts
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_tool_needs_its_pane_inside_and_a_window_that_says_where_it_is() {
    let rig = rig("pane", Given::home(&[]));
    let scroll = json!({ "pane": "left", "index": 0, "rowRevision": 7 });
    let unknown = rig.refusal("scroll_to", scroll.clone()).await;
    assert_eq!(token(&unknown), "paneUnknown", "the window hasn't said yet");
    stand(&rig, |_, _| {});
    rig.call("scroll_to", scroll.clone()).await.expect("inside");
    stand(&rig, |left, _| left.path = rig.text("Documents"));
    assert_eq!(token(&rig.refusal("scroll_to", scroll).await), "paneOutsideGrant");
    rig.call("scroll_to", json!({ "pane": "right", "index": 0, "rowRevision": 7 }))
        .await
        .expect("the other pane is inside");
}

/// Refused before anything reaches the window, so the person's pane doesn't move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_back_to_a_folder_outside_refuses_without_moving_the_pane() {
    use tauri::Listener;
    let rig = rig("history", Given::home(&[]));
    let moved = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let heard = moved.clone();
    rig.app.listen_any("mcp-key", move |_| {
        heard.store(true, std::sync::atomic::Ordering::SeqCst)
    });
    let history = |back: Option<String>| {
        move |left: &mut PaneState, _: &mut PaneState| {
            left.tabs[0].history = Some(TabHistory { back, forward: None });
        }
    };
    stand(&rig, history(Some(rig.text("Documents"))));
    assert_eq!(token(&rig.refusal("nav_back", json!({})).await), "paneOutsideGrant");
    stand(&rig, |left, _| left.tabs[0].history = None);
    assert_eq!(token(&rig.refusal("nav_back", json!({})).await), "paneUnknown");
    assert!(!moved.load(std::sync::atomic::Ordering::SeqCst));
    stand(&rig, history(Some(rig.text("Work/reports"))));
    assert_eq!(inside(&rig, "nav_back", json!({})).await, Some(true));
    assert_eq!(
        inside(&rig, "nav_forward", json!({})).await,
        Some(true),
        "nowhere to go"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_place_a_pane_tool_lands_in_or_writes_to_has_to_be_inside() {
    let rig = rig("lands", Given::home(&[]));
    let documents = rig.text("Documents");
    let left = json!({ "pane": "left" });
    let both = |right: &str| {
        let right = right.to_string();
        move |_: &mut PaneState, pane: &mut PaneState| pane.path = right
    };
    for tool in ["initiate_copy", "initiate_move", "initiate_compress"] {
        stand(&rig, both(&documents));
        assert_eq!(inside(&rig, tool, left.clone()).await, Some(false), "{tool}");
        stand(&rig, both(""));
        assert_eq!(inside(&rig, tool, left.clone()).await, None, "{tool}");
        stand(&rig, |_, _| {});
        assert_eq!(inside(&rig, tool, left.clone()).await, Some(true), "{tool}");
    }
    stand(&rig, both(&documents));
    assert_eq!(
        inside(&rig, "initiate_delete", left.clone()).await,
        Some(true),
        "one pane's own"
    );

    stand(&rig, |_, _| {});
    assert_eq!(inside(&rig, "nav_to_parent", json!({})).await, Some(true));
    stand(&rig, |left, _| left.path = rig.text("").trim_end_matches('/').into());
    assert_eq!(
        inside(&rig, "nav_to_parent", json!({})).await,
        Some(false),
        "above home"
    );
    // Downloads isn't in this grant, wherever this computer keeps it. One that names none is unknown.
    let downloads = dirs::download_dir().map(|_| false);
    assert_eq!(inside(&rig, "go_to_latest_download", json!({})).await, downloads);

    for tool in ["create_folder_in_pane", "create_file_in_pane"] {
        let named = |name: &str| json!({ "pane": "left", "name": name });
        assert_eq!(inside(&rig, tool, named("new")).await, Some(true), "{tool}");
        assert_eq!(inside(&rig, tool, named("Documents")).await, Some(false), "{tool}");
        assert_eq!(inside(&rig, tool, named(".ssh")).await, Some(false), "{tool}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_what_is_under_the_cursor_is_judged_where_it_leads() {
    let rig = rig("cursor", Given::home(&[]));
    std::os::unix::fs::symlink(rig.home("Documents"), rig.home("Work/docs")).expect("a link");
    let under = |path: String| move |left: &mut PaneState, _: &mut PaneState| left.files = vec![row(&path)];
    stand(&rig, under(rig.text("Work/docs")));
    assert_eq!(inside(&rig, "open_under_cursor", json!({})).await, Some(false));
    stand(&rig, under(rig.text("Work/reports")));
    assert_eq!(inside(&rig, "open_under_cursor", json!({})).await, Some(true));
    stand(&rig, |left, _| left.cursor_index = 40);
    assert_eq!(
        inside(&rig, "open_under_cursor", json!({})).await,
        None,
        "a row the mirror doesn't hold"
    );
    // The viewer's default is the same file, and the door judges it like a named one.
    let viewer = json!({ "action": "open", "type": "file-viewer" });
    assert_eq!(token(&rig.refusal("dialog", viewer.clone()).await), "paneUnknown");
    stand(&rig, under(rig.text("Work/docs/a.txt")));
    assert_eq!(token(&rig.refusal("dialog", viewer).await), "outsideGrant");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_action_is_judged_by_every_tab_it_could_land_on() {
    let rig = rig("tabs", Given::home(&[]));
    let (work, documents) = (rig.text("Work"), rig.text("Documents"));
    let act = |action: &str, id: &str| json!({ "pane": "left", "action": action, "tabId": id });
    stand(&rig, |left, right| {
        left.tabs = vec![
            tab("a", &work, true),
            tab("b", &documents, false),
            tab("c", &work, false),
        ];
        right.path = documents.clone();
    });
    for (params, want) in [
        (act("activate", "b"), Some(false)),
        (act("activate", "c"), Some(true)),
        (act("activate", "gone"), None),
        (act("close", "a"), Some(false)),
        (act("close", "b"), Some(true)),
        (act("close_others", "b"), Some(false)),
        (act("close_others", "c"), Some(true)),
        (act("new", ""), Some(true)),
        (act("reopen", ""), None),
        (
            json!({ "pane": "left", "action": "move", "tabId": "c", "toIndex": 0 }),
            Some(true),
        ),
        (
            json!({ "pane": "left", "action": "move", "tabId": "c", "toPane": "right" }),
            Some(false),
        ),
    ] {
        assert_eq!(inside(&rig, "tab", params.clone()).await, want, "{params}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_is_selected_only_when_all_of_it_is_inside_and_an_unknown_one_reads_like_one_outside() {
    let drives = |_: &std::path::Path| Given {
        places: GrantPlaces::Broad {
            places: BroadPlaces {
                home: HomeRow::On {
                    lent: LentFolder::ALL.into_iter().collect(),
                },
                external_drives: true,
                ..BroadPlaces::NONE
            },
        },
        contents: false,
    };
    let rig = rig_with("select", drives, |mounts| {
        mounts.known("usb", VolumeKind::Local, "usb");
        mounts.known("nas", VolumeKind::Smb, "nas");
    });
    stand(&rig, |_, _| {});
    let by_id = |id: &str| json!({ "pane": "left", "volumeId": id });
    assert_eq!(inside(&rig, "select_volume", by_id("usb")).await, Some(true));
    let by_name = json!({ "pane": "left", "name": "Test usb" });
    assert_eq!(inside(&rig, "select_volume", by_name).await, Some(true));
    for id in ["nas", "root", "nothing-like-it"] {
        assert_eq!(inside(&rig, "select_volume", by_id(id)).await, Some(false), "{id}");
    }
}

/// With nothing selected and nothing named, `tag_in_pane` hears just that: the file under the cursor is neither its
/// to tag nor what the call is judged by (#2369).
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_with_nothing_selected_hears_that_wherever_the_cursor_is() {
    let rig = rig("tag-nothing", Given::home(&[]));
    for under_the_cursor in ["Work/reports", "Documents"] {
        stand(&rig, |left, _| left.files = vec![row(&rig.text(under_the_cursor))]);
        for params in [
            json!({ "pane": "left", "action": "clear" }),
            json!({ "pane": "left", "action": "add", "tags": ["Later"] }),
        ] {
            let refused = rig.refusal("tag_in_pane", params).await;
            assert_eq!(token(&refused), "noSelection", "{under_the_cursor}");
        }
    }
}

/// `tag_in_pane` writes with nobody asked, on the entries themselves, so a folder outside in a listing inside
/// isn't its to tag.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_is_judged_by_the_entries_it_writes_on() {
    let rig = rig("tag_in_pane", Given::home(&[]));
    stand(&rig, |left, _| {
        left.path = rig.text("").trim_end_matches('/').into();
        left.files = vec![row(&rig.text("Documents"))];
    });
    let tag = |more: Value| {
        let mut params = json!({ "pane": "left", "action": "set", "colors": ["red"] });
        params
            .as_object_mut()
            .expect("an object")
            .extend(more.as_object().expect("an object").clone());
        params
    };
    assert_eq!(
        inside(&rig, "tag_in_pane", tag(json!({ "names": ["Work"] }))).await,
        Some(true)
    );
    assert_eq!(
        inside(&rig, "tag_in_pane", tag(json!({ "names": ["Work", "Documents"] }))).await,
        Some(false)
    );
    assert_eq!(
        inside(&rig, "tag_in_pane", tag(json!({}))).await,
        Some(true),
        "with nothing selected it touches no entry, whatever the cursor is on"
    );
    let rename = tag(json!({ "action": "rename", "from": "a", "to": "b" }));
    assert_eq!(
        inside(&rig, "tag_in_pane", rename).await,
        None,
        "a rename goes through folders"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nav_to_path_refuses_a_folder_outside_before_the_window_hears_of_it() {
    let rig = rig("nav", Given::home(&[]));
    stand(&rig, |_, _| {});
    let refused = rig
        .refusal("nav_to_path", json!({ "pane": "left", "path": rig.text("Documents") }))
        .await;
    assert_eq!(token(&refused), "outsideGrant");
}

// ── The table, held to what the dispatch knows ──────────────────────────────

/// A write over path fields is either judged here or left for G9a: a new one can't slip between.
#[test]
fn every_write_over_path_fields_is_judged_here_or_asks_by_its_own_plan() {
    use cmdr_tools::testing::every_listed_tool;
    use cmdr_tools::testing::table::{tool_access, tool_has_ask_plan, tool_reach};
    let mut planned = Vec::new();
    for tool in every_listed_tool() {
        let facts = CallFacts {
            access: tool_access(&tool.name).expect("listed"),
            reach: tool_reach(&tool.name).expect("listed"),
            pane_inside: None,
            write: None,
        };
        if facts.reach != Reach::Inputs {
            continue;
        }
        match facts.access {
            Access::LightWrite => assert!(light_write(&tool.name, &facts).is_some(), "{}", tool.name),
            Access::Sensitive => {
                assert!(tool_has_ask_plan(&tool.name), "{}", tool.name);
                planned.push(tool.name);
            }
            _ => {}
        }
    }
    planned.sort();
    assert_eq!(
        planned,
        ["compress", "copy", "extract_archive", "move", "rename", "trash"]
    );
}

/// An agent nobody gave a grant keeps today's rule, byte for byte: what G6a's flip replaces.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_a_grant_still_gets_todays_rule() {
    let rig = rig("ungranted", Given::home(&[]));
    let socket = || {
        ToolCtx::for_socket(
            cmdr_agent_tools::granted::Lookup::ungranted(None),
            tokio_util::sync::CancellationToken::new(),
        )
    };
    let outside = || {
        ToolCtx::for_test(
            cmdr_tools::testing::Caller::External { direct: false },
            tokio_util::sync::CancellationToken::new(),
        )
    };
    for (tool, params) in [
        ("list_dir", json!({ "path": rig.text("Documents") })),
        ("list_dir", json!({ "path": rig.text("Documents/nope") })),
        ("inspect_file", json!({ "paths": [rig.text("Work/a")] })),
        ("nav_to_path", json!({ "pane": "left", "path": "relative" })),
        ("create_folder", json!({ "parent": rig.text("Documents"), "name": "" })),
    ] {
        let handle = rig.app.handle();
        assert_eq!(
            cmdr_tools::testing::execute_tool(handle, &socket(), tool, &params).await,
            cmdr_tools::testing::execute_tool(handle, &outside(), tool, &params).await,
            "{tool} {params}"
        );
    }
    let listed = cmdr_tools::testing::execute_tool(
        rig.app.handle(),
        &socket(),
        "list_dir",
        &json!({ "path": rig.text("Documents") }),
    )
    .await;
    assert!(listed.is_ok(), "{listed:?}");
}
