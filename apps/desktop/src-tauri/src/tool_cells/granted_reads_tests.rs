//! What a pane tool and a scoring tool answer under a grant: a pane's rows say nothing of an entry outside but its
//! name, where they stand included, and a pane that went elsewhere isn't said to be somewhere the caller wasn't given.

use cmdr_fs::entry::FileEntry;
use cmdr_listing::testing::{TestListing, TestListingGuard};
use serde_json::{Value, json};
use tauri::{Emitter, Listener};
use tokio_util::sync::CancellationToken;

use super::tests::{row, stand};
use crate::tool_cells::grant_rig::{Given, Rig, rig, rig_with, token};
use cmdr_tools::testing::resources::read_resource_as;
use cmdr_tools::testing::{Caller, ToolCtx, execute_tool};
use cmdr_ui_state::pane_state::{PaneFileEntry, PaneSelection};

/// A pane at home, its rows in `order` as a sort by size leaves them, all of them loaded. `documents` is how big and
/// how new Documents is.
fn home_sorted(rig: &Rig, sort: &str, order: &[&str], documents: u64) -> TestListingGuard {
    let home = rig.text("").trim_end_matches('/').to_string();
    let facts_of = |name: &str| if name == "Documents" { documents } else { 1_700_000_000 };
    stand(rig, |left, _| {
        left.path = home.clone();
        left.view_mode = "full".into();
        left.sort_field = sort.into();
        left.sort_order = "desc".into();
        left.total_files = order.len();
        left.loaded_end = order.len();
        left.row_revision = Some(7);
        // Both by number, as the window pushes them: the row under the cursor and the selected one stay the same two.
        left.cursor_index = order.iter().position(|name| *name == "Work").expect("Work");
        left.selection = PaneSelection::rows(order.iter().position(|name| *name == "notes.txt"));
        left.files = order
            .iter()
            .map(|name| PaneFileEntry {
                is_directory: !name.contains('.'),
                modified: Some(facts_of(name)),
                ..row(&rig.text(name))
            })
            .collect();
    });
    let entries = order
        .iter()
        .map(|name| {
            let path = cmdr_fs::app_path::AppPathBuf::from_native(&rig.home(name)).expect("plain text");
            let name_of = cmdr_fs::app_path::AppName::from_listed_text(name)
                .expect("a name")
                .into_owned();
            let mut entry = FileEntry::new(name_of, path, !name.contains('.'), false);
            entry.size = Some(facts_of(name));
            entry.modified_at = Some(facts_of(name));
            entry
        })
        .collect();
    TestListing::new()
        .volume("root")
        .path(&home)
        .entries(entries)
        .insert(crate::listing_host::listings(), "granted-pane")
}

async fn state(rig: &Rig) -> String {
    let uri = "cmdr://state?include=panes";
    read_resource_as(rig.app.handle(), &rig.ctx(), uri)
        .await
        .expect("the state")
        .text
}

/// Documents is the biggest in one world and the smallest in the other, and every view of the pane reads the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_a_row_stands_says_nothing_of_a_place_outside() {
    let rig = rig("pane-order", Given::home(&[]));
    for sort in ["size", "modified", "created", "tags"] {
        let mut seen = Vec::new();
        for (order, documents) in [
            (["Documents", "Work", "notes.txt", "Desktop"], 9_999_999_999),
            (["Work", "notes.txt", "Desktop", "Documents"], 5),
        ] {
            let _listing = home_sorted(&rig, sort, &order, documents);
            let listed = rig.call("list_pane_files", json!({})).await.expect("the selection");
            let app_state = rig.call("app_state", json!({})).await.expect("the state");
            seen.push((state(&rig).await, app_state["left"].clone(), listed));
        }
        assert_eq!(seen[0], seen[1], "{sort}");
        let (yaml, app_state, listed) = &seen[0];
        assert!(yaml.contains("rowRevision: none"), "{yaml}");
        assert!(yaml.contains("i:0 d Work") && yaml.contains("[cur]"), "{yaml}");
        assert!(
            yaml.contains("Documents"),
            "its name is still the folder's to say: {yaml}"
        );
        assert_eq!(app_state["cursorItem"], "Work", "{app_state}");
        assert_eq!(app_state["selectedEntries"][0]["name"], "notes.txt", "{app_state}");
        assert_eq!(listed["entries"].as_array().expect("entries").len(), 1, "{listed}");
    }
}

/// The whole folder, with nothing selected: the entries outside come last, with a name and a kind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_panes_listing_gives_no_size_or_date_of_an_entry_outside() {
    let rig = rig("pane-listing", Given::home(&[]));
    let mut seen = Vec::new();
    for (order, documents) in [
        (["Documents", "Work", "notes.txt", "Desktop"], 9_999_999_999),
        (["Work", "notes.txt", "Desktop", "Documents"], 5),
    ] {
        for sort in ["size", "name"] {
            let _listing = home_sorted(&rig, sort, &order, documents);
            use tauri::Manager;
            let store = rig.app.state::<cmdr_ui_state::PaneStateStore>();
            let mut left = store.get_left();
            left.selection = PaneSelection::rows([]);
            store.set_left(left);
            seen.push(rig.call("list_pane_files", json!({})).await.expect("the folder"));
        }
    }
    assert_eq!(seen[0], seen[2], "by size");
    let names = |listed: &Value| {
        let rows = listed["entries"].as_array().expect("entries");
        rows.iter()
            .map(|row| row["name"].as_str().expect("a name").to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&seen[0]), ["Work", "notes.txt", "Desktop", "Documents"]);
    assert_eq!(
        names(&seen[1]),
        ["Documents", "Work", "notes.txt", "Desktop"],
        "by name, a pane's own order"
    );
    for listed in &seen {
        let rows = listed["entries"].as_array().expect("entries");
        let documents = rows.iter().find(|row| row["name"] == "Documents").expect("the row");
        assert_eq!(*documents, json!({ "name": "Documents", "isDirectory": true }));
    }
}

/// A link that leads to a folder stands among the folders, and one that doesn't among the files. An agent can put a
/// link to anywhere in a folder of its own, so where that one stands would say what's outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_a_link_stands_says_nothing_of_what_it_leads_to() {
    let rig = rig("pane-links", Given::home(&[]));
    for (sort, loaded) in [("name", 3), ("size", 3), ("name", 2)] {
        let mut seen = Vec::new();
        for (order, leads_to_a_folder) in [
            (["reports", "shortcut", "notes.txt"], true),
            (["reports", "notes.txt", "shortcut"], false),
        ] {
            let _listing = work_with_a_link(&rig, sort, &order, loaded, leads_to_a_folder);
            let listed = rig.call("list_pane_files", json!({})).await.expect("the folder");
            let app_state = rig.call("app_state", json!({})).await.expect("the state");
            seen.push((state(&rig).await, app_state["left"].clone(), listed));
        }
        assert_eq!(seen[0], seen[1], "{sort}, loaded: {loaded}");
        let (yaml, _, listed) = &seen[0];
        assert_eq!(listed["entries"].as_array().expect("entries").len(), 3, "{listed}");
        assert!(yaml.contains("d reports") && yaml.contains("[cur]"), "{yaml}");
        let _listing = work_with_a_link(&rig, sort, &["reports", "shortcut", "notes.txt"], loaded, true);
        let by_number = json!({ "pane": "left", "index": 1, "rowRevision": 7 });
        let refused = rig.refusal("move_cursor", by_number).await;
        assert!(refused.message.contains("no numbers here"), "{refused:?}");
    }
}

/// Work with `shortcut` in it, a link, the first `loaded` of its rows in the window.
fn work_with_a_link(rig: &Rig, sort: &str, order: &[&str], loaded: usize, leads_to_a_folder: bool) -> TestListingGuard {
    let is_directory = |name: &str| name == "reports" || (name == "shortcut" && leads_to_a_folder);
    stand(rig, |left, _| {
        left.view_mode = "full".into();
        left.sort_field = sort.into();
        left.total_files = order.len();
        left.loaded_end = loaded;
        left.row_revision = Some(7);
        left.files = order[..loaded]
            .iter()
            .map(|name| PaneFileEntry {
                is_directory: is_directory(name),
                ..row(&rig.text(&format!("Work/{name}")))
            })
            .collect();
    });
    let entries = order.iter().map(|name| {
        let place = rig.text(&format!("Work/{name}"));
        FileEntry::test_row(name, &place, is_directory(name), *name == "shortcut")
    });
    TestListing::new()
        .volume("root")
        .path(rig.text("Work"))
        .entries(entries.collect())
        .insert(crate::listing_host::listings(), "granted-links")
}

/// Which rows the window holds is a matter of where each stands: with Documents above them all there's room for one
/// fewer of the caller's own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_thats_only_partly_loaded_says_nothing_by_the_rows_it_holds() {
    use tauri::Manager;
    let rig = rig("pane-window", Given::home(&[]));
    let mut seen = Vec::new();
    for (order, documents) in [
        (["Documents", "Work", "notes.txt", "plan.txt"], 9_999_999_999),
        (["Work", "notes.txt", "plan.txt", "Documents"], 5),
    ] {
        let _listing = home_sorted(&rig, "size", &order, documents);
        let store = rig.app.state::<cmdr_ui_state::PaneStateStore>();
        let mut left = store.get_left();
        left.files.truncate(3);
        left.loaded_end = 3;
        store.set_left(left);
        let app_state = rig.call("app_state", json!({})).await.expect("the state");
        seen.push((state(&rig).await, app_state["left"].clone()));
    }
    assert_eq!(seen[0], seen[1]);
    assert!(
        seen[0].0.contains("i:0 d Work") && seen[0].0.contains("[cur]"),
        "{}",
        seen[0].0
    );
}

/// A row's number is where it stands, so a number that picks one would say it too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_row_is_picked_by_number_where_its_place_would_tell() {
    let rig = rig("pane-numbers", Given::home(&[]));
    let by_number = [
        ("move_cursor", json!({ "pane": "left", "index": 0, "rowRevision": 7 })),
        ("scroll_to", json!({ "pane": "left", "index": 0, "rowRevision": 7 })),
        (
            "select",
            json!({ "pane": "left", "start": 0, "count": 1, "rowRevision": 7 }),
        ),
    ];
    let heard = ["mcp-move-cursor", "mcp-scroll-to", "mcp-select"].map(|event| rig.heard(event));
    {
        let _listing = home_sorted(&rig, "size", &["Documents", "Work", "notes.txt"], 9);
        for (tool, params) in &by_number {
            let refused = rig.refusal(tool, params.clone()).await;
            assert!(refused.message.contains("no numbers here"), "{tool}: {refused:?}");
        }
    }
    assert!(
        heard.iter().all(|heard| heard.lock().expect("no poison").is_empty()),
        "the window moved"
    );
    let _listing = home_sorted(&rig, "name", &["Documents", "Work", "notes.txt"], 9);
    rig.call("scroll_to", by_number[1].1.clone())
        .await
        .expect("by name, a number says nothing");
    stand(&rig, |left, _| {
        left.sort_field = "size".into();
        left.row_revision = Some(7);
    });
    rig.call("scroll_to", by_number[1].1.clone())
        .await
        .expect("and in a folder it was given whole");
}

/// Where a pane went instead of the folder it was sent to is the person's business when it's outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_that_ended_up_outside_isnt_said_to_be_there() {
    let rig = rig("nav-elsewhere", Given::home(&[]));
    let landed = std::sync::Arc::new(std::sync::Mutex::new((String::new(), String::new())));
    let (handle, says) = (rig.app.handle().clone(), landed.clone());
    rig.app.listen_any("mcp-nav-to-path", move |asked| {
        let asked: Value = serde_json::from_str(asked.payload()).expect("a payload");
        let (outcome, path) = says.lock().expect("no poison in a test").clone();
        let answer = json!({ "requestId": asked["requestId"], "ok": true, "outcome": outcome, "path": path });
        handle.emit("mcp-response", answer).expect("the answer goes out");
    });
    let go = json!({ "pane": "left", "path": rig.text("Work/reports") });
    for outcome in ["navigated", "fell-back", "did-not-settle", "stalled"] {
        let mut answers = Vec::new();
        for place in ["Documents", "Documents/secret", "Library", "Work"] {
            *landed.lock().expect("no poison in a test") = (outcome.into(), rig.text(place));
            answers.push(format!("{:?}", rig.call("nav_to_path", go.clone()).await));
        }
        assert_eq!(answers[0], answers[1], "{outcome}");
        assert_eq!(answers[0], answers[2], "{outcome}");
        assert!(
            !answers[0].contains("Documents") && !answers[0].contains("OK:"),
            "{outcome}: {}",
            answers[0]
        );
        assert!(
            answers[3].contains(&rig.text("Work")),
            "one inside is named: {}",
            answers[3]
        );
        let anyone = ToolCtx::for_test(Caller::External { direct: true }, CancellationToken::new());
        *landed.lock().expect("no poison in a test") = (outcome.into(), rig.text("Documents"));
        let anyone = format!(
            "{:?}",
            execute_tool(rig.app.handle(), &anyone, "nav_to_path", &go).await
        );
        assert!(
            anyone.contains(&rig.text("Documents")),
            "for a caller without a grant: {anyone}"
        );
    }
}

/// A preview says a file's date when the mask asks for it, and counts a selection in the order the pane has it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_preview_gives_no_date_of_an_entry_outside_and_no_place_in_the_order() {
    use tauri::Manager;
    let rig = rig("rename-preview", Given::home(&[]));
    let handle = rig.app.handle().clone();
    rig.app.listen_any("mcp-sync-state", move |asked| {
        let asked: Value = serde_json::from_str(asked.payload()).expect("a payload");
        let answer = json!({ "requestId": asked["requestId"], "ok": true });
        handle.emit("mcp-response", answer).expect("the answer goes out");
    });
    let mut seen = Vec::new();
    for (order, documents) in [
        (["Documents", "Work", "notes.txt", "plan.txt"], 1_900_000_000),
        (["Work", "notes.txt", "plan.txt", "Documents"], 1_000_000_000),
    ] {
        let _listing = home_sorted(&rig, "size", &order, documents);
        let dated = json!({ "pane": "left", "names": ["Documents", "Work"], "nameMask": "[N] [YMD]" });
        let dated = rig.call("multi_rename", dated).await.expect("a preview");
        let store = rig.app.state::<cmdr_ui_state::PaneStateStore>();
        let mut left = store.get_left();
        left.selection = PaneSelection::rows(0..order.len());
        store.set_left(left);
        let counted = rig.call("multi_rename", json!({ "pane": "left", "nameMask": "[C] [N]" }));
        seen.push((dated, counted.await.expect("a preview")));
    }
    assert_eq!(seen[0], seen[1]);
    let (dated, counted) = &seen[0];
    assert!(dated.to_string().contains("Work 2023"), "its own has a date: {dated}");
    assert!(counted.to_string().contains("1 Work"), "its own count first: {counted}");
}

/// A folder no index holds is read off the disk, where an entry outside shows its size and its date.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_read_off_the_disk_gives_no_size_or_date_of_an_entry_outside() {
    let rig = rig("live-listing", Given::home(&[]));
    std::fs::write(rig.home("Work/plan.txt"), "mine").expect("a file");
    std::fs::create_dir_all(rig.home("Work/.docker")).expect("a folder");
    let protected = rig.home("Work/.docker/config.json");
    std::fs::write(&protected, "a token").expect("a file");
    let listed = async |folder: &str| {
        let params = json!({ "path": rig.text(folder).trim_end_matches('/') });
        rig.call("list_dir", params).await.expect("a listing")
    };
    let row = |listed: &Value, name: &str| {
        let rows = listed["children"].as_array().expect("rows");
        rows.iter().find(|row| row["name"] == name).cloned().expect("the row")
    };
    let home = listed("").await;
    assert_eq!(home["coverage"]["source"], "live", "{home}");
    assert_eq!(home["keptToGrant"], true);
    assert_eq!(
        row(&home, "Documents"),
        json!({ "name": "Documents", "isDirectory": true })
    );
    assert!(row(&home, "Work")["modified"].is_number(), "{home}");
    assert_eq!(
        row(&listed("Work/.docker").await, "config.json"),
        json!({ "name": "config.json" })
    );
    assert_eq!(row(&listed("Work").await, "plan.txt")["size"], 4);
}

/// One folder's score, over a home that scores for what's in Documents.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folders_score_is_said_only_where_its_all_inside() {
    use cmdr_index::importance::PathClass;
    use cmdr_tools::testing::resources::importance::fixture::{scored_signals, write_db};

    let data = crate::test_support::isolate_secrets();
    let rig = rig("score", Given::home(&[]));
    crate::test_support::ensure_scratch_root_volume();
    let home = rig.text("").trim_end_matches('/').to_string();
    let work = rig.text("Work");
    let now = cmdr_tools::testing::resources::indexing::now_unix_seconds();
    let scored = |class| scored_signals(class, now);
    write_db(
        &data,
        "root",
        &[
            (home.as_str(), scored(PathClass::ProjectRoot)),
            (work.as_str(), scored(PathClass::ProjectRoot)),
        ],
        now,
    );
    let score = async |path: &str| {
        let params = json!({ "path": path });
        rig.call("folder_importance", params).await.expect("an answer")
    };
    let of_home = score(&home).await;
    assert_eq!(of_home["status"], "notShown", "{of_home}");
    assert_eq!(of_home.get("score"), None, "{of_home}");
    let of_work = score(&work).await;
    assert_eq!(of_work["status"], "scored", "{of_work}");
    assert!(of_work["score"].is_number(), "{of_work}");
    for counts_the_volume in ["as_of_generation", "recompute_generation", "stale"] {
        assert_eq!(of_work.get(counts_the_volume), None, "{of_work}");
    }
    let anyone = ToolCtx::for_test(Caller::External { direct: true }, CancellationToken::new());
    let anyone = execute_tool(
        rig.app.handle(),
        &anyone,
        "folder_importance",
        &json!({ "path": &home }),
    )
    .await;
    let anyone = anyone.expect("an answer");
    assert!(
        anyone["score"].is_number() && anyone["as_of_generation"].is_number(),
        "{anyone}"
    );
}

/// The image index counts a volume's photos wherever they are, and holds what's on every volume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_facts_speak_of_no_volume_and_count_no_photo_outside() {
    use cmdr_agent_tools::place::VolumeKind;
    let _data = crate::test_support::isolate_secrets();
    cmdr_index::media_index::gate::set_enabled(true);
    let rig = rig_with(
        "image-facts",
        |_| Given::home(&[]).with_contents(),
        |mounts| {
            mounts.known("usb", VolumeKind::Local, "usb");
        },
    );
    std::fs::write(rig.home("Work/a.jpg"), "a picture").expect("a file");
    let params = json!({ "paths": [rig.text("Work/a.jpg")] });
    let answer = rig.call("image_facts", params.clone()).await.expect("an answer");
    assert_eq!(answer["facts"][0]["state"], "notIndexed", "{answer}");
    assert_eq!(answer["coverage"], json!([]), "{answer}");
    let there = json!({ "paths": [rig.text("Work/a.jpg")], "volumeId": "usb" });
    assert_eq!(token(&rig.refusal("image_facts", there).await), "outsideGrant");
}
