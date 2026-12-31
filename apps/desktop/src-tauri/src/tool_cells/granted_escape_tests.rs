//! Ways out of a grant, tried from the agent's side: what it can put in its own folders (links, files
//! that say they're a repository), what it can send (empty fields, a volume beside them), and a window
//! that moves meanwhile. Each cell holds the same two promises: nothing outside changes, and no answer
//! differs for a place outside that's there and one that isn't.

use std::os::unix::fs::symlink;

use cmdr_agent_tools::place::VolumeKind;
use serde_json::json;
use tauri::Manager;

use super::tests::{pane_facts, row, stand, tab};
use crate::tool_cells::grant_rig::{Given, Rig, Shown, Window, rig, rig_with, token};
use cmdr_tools::testing::DispatchSteps as _;
use cmdr_tools::testing::ToolError;
use cmdr_tools::testing::agent_path::scoped::ScopedDoor;
use cmdr_tools::testing::ask::ToolAskResponse;
use cmdr_tools::testing::granted::*;
use cmdr_tools::testing::hosted;
use cmdr_tools::testing::policy::{Refusal, Verdict, admit};
use cmdr_ui_state::PaneStateStore;
use cmdr_ui_state::pane_state::PaneState;
use cmdr_ui_state::pane_state::TabHistory;
use serde_json::Value;

/// What `Documents/guess` can be while an agent asks: not there, a file, a folder.
async fn answers_while_guess_is(rig: &Rig, tool: &str, params: Value) -> Vec<Result<Value, ToolError>> {
    let guess = rig.home("Documents/guess");
    let missing = rig.call(tool, params.clone()).await;
    std::fs::write(&guess, "x").expect("a file");
    let file = rig.call(tool, params.clone()).await;
    std::fs::remove_file(&guess).expect("gone again");
    std::fs::create_dir(&guess).expect("a folder");
    std::fs::write(guess.join("inside"), "x").expect("a file");
    let folder = rig.call(tool, params).await;
    cmdr_fs::dir_read::remove_dir_all(&guess).expect("gone again");
    vec![missing, file, folder]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_in_a_listing_never_says_what_it_leads_to() {
    let rig = rig("link-row", Given::home(&[]));
    symlink(rig.home("Documents/guess"), rig.home("Work/x")).expect("a link");
    for (tool, params) in [
        ("list_dir", json!({ "path": rig.text("Work") })),
        ("folder_sizes", json!({ "paths": [rig.text("Work")] })),
        ("folder_sizes", json!({ "paths": [rig.text("Work/x")] })),
        ("list_dir", json!({ "path": rig.text("Work/x") })),
        ("list_dir", json!({ "path": rig.text("Work/x/inside") })),
        ("nav_to_path", json!({ "pane": "left", "path": rig.text("Work/x") })),
        (
            "propose_rename_plan",
            json!({ "renames": [{
                "sourcePath": rig.text("Work/x"), "volumeId": "root", "destinationName": "y",
                "evidence": { "source": "filename", "detail": "x" },
            }] }),
        ),
    ] {
        let answers = answers_while_guess_is(&rig, tool, params.clone()).await;
        assert_eq!(answers[0], answers[1], "{tool} {params}: a file");
        assert_eq!(answers[0], answers[2], "{tool} {params}: a folder");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_beside_an_empty_path_is_never_said_to_be_there() {
    let rig = rig_with(
        "empty-path",
        |_| Given::home(&[]).with_contents(),
        |mounts| mounts.known("usb", VolumeKind::Local, "usb"),
    );
    let answers = |id: &'static str| {
        let side = |path: &str| json!({ "path": path, "volumeId": id });
        vec![
            ("list_dir", side("")),
            ("list_dir", json!({ "path": null, "volumeId": id })),
            ("list_dir", json!({ "path": 5, "volumeId": id })),
            ("list_dir", side(" ")),
            ("folder_sizes", json!({ "paths": [""], "volumeId": id })),
            ("folder_importance", side("")),
            ("image_facts", json!({ "paths": [""], "volumeId": id })),
            ("inspect_file", json!({ "paths": [""], "volumeId": id })),
            ("propose_sync", json!({ "left": side(""), "right": side("") })),
            (
                "propose_sync",
                json!({ "left": { "volumeId": id }, "right": { "volumeId": id } }),
            ),
            ("create_folder", json!({ "parent": "", "volumeId": id, "name": "n" })),
            (
                "create_folder",
                json!({ "parent": "", "volumeId": id, "name": "n", "dryRun": true }),
            ),
            (
                "create_folder",
                json!({ "parent": rig.text("Work"), "volumeId": id, "name": "n", "dryRun": true }),
            ),
        ]
    };
    for ((tool, there), (_, not_there)) in answers("usb").into_iter().zip(answers("nope")) {
        let there = format!("{:?}", rig.call(tool, there.clone()).await);
        let not_there = format!("{:?}", rig.call(tool, not_there).await);
        assert_eq!(there.replace("usb", "nope"), not_there, "{tool}");
        assert!(
            !there.contains(&rig.at("usb").to_string_lossy().into_owned()),
            "{tool}: {there}"
        );
    }
}

/// `git` looks for its repository in the folders above, and in whatever a `.git` file names, so what a
/// `.git/branches` path shows can be a repository outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repositorys_history_is_never_read_from_outside() {
    use cmdr_git::test_fixtures::Fixture;
    let rig = rig_with(
        "git",
        |root| Given::picked(&root.join("home/Documents/shared")).with_contents(),
        |_| {},
    );
    let mut repo = Fixture::init(rig.home("Documents"));
    repo.commit_file("secret.txt", b"outside\n", "initial");
    std::fs::create_dir_all(rig.home("Documents/shared/fake")).expect("folders");
    std::fs::write(
        rig.home("Documents/shared/fake/.git"),
        format!("gitdir: {}\n", rig.text("Documents/.git")),
    )
    .expect("a file that names a repository");
    crate::drives_host::git().set_virtual_portal_enabled(true);
    let mut read = Vec::new();
    for at in ["Documents/shared", "Documents/shared/fake"] {
        for (tool, params) in [
            ("list_dir", json!({ "path": rig.text(&format!("{at}/.git/branches")) })),
            (
                "list_dir",
                json!({ "path": rig.text(&format!("{at}/.git/branches/main")) }),
            ),
            (
                "inspect_file",
                json!({ "paths": [rig.text(&format!("{at}/.git/branches/main/secret.txt"))] }),
            ),
        ] {
            match rig.call(tool, params.clone()).await {
                Ok(answer) => read.push(format!("{tool} {params}: {answer}")),
                Err(refused) => assert_eq!(token(&refused), "outsideGrant", "{tool} {params}"),
            }
        }
    }
    assert_eq!(read, Vec::<String>::new());
}

/// A RAR archive opens its later parts by name, from the folder it's in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archives_later_part_is_never_opened_behind_a_link() {
    let rig = rig("rar-parts", Given::home(&[]).with_contents());
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../crates/cmdr-archive/test-fixtures/rar");
    std::fs::copy(fixtures.join("cmdr5_volumes.part1.rar"), rig.home("Work/set.part1.rar")).expect("a first part");
    let list = json!({ "path": rig.text("Work/set.part1.rar") });
    assert!(
        rig.call("list_dir", list.clone()).await.is_ok(),
        "with no link beside it, it's read"
    );
    symlink(rig.home("Documents/guess"), rig.home("Work/set.part2.rar")).expect("a link");
    for (tool, params) in [
        ("list_dir", list),
        ("list_dir", json!({ "path": rig.text("Work/set.part1.rar/inner") })),
        ("inspect_file", json!({ "paths": [rig.text("Work/set.part1.rar")] })),
    ] {
        let answers = answers_while_guess_is(&rig, tool, params.clone()).await;
        assert_eq!(answers[0], answers[1], "{tool} {params}: a file");
        assert_eq!(answers[0], answers[2], "{tool} {params}: a folder");
    }
}

/// A Finder alias at `at` for `target`: a plain file whose bytes only macOS's bookmark calls follow.
#[cfg(target_os = "macos")]
fn finder_alias(at: &std::path::Path, target: &std::path::Path) {
    use objc2_foundation::{NSString, NSURL, NSURLBookmarkCreationOptions};
    let url = |path: &std::path::Path| NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
    let data = url(target)
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::SuitableForBookmarkFile,
            None,
            None,
        )
        .expect("bookmark data");
    NSURL::writeBookmarkData_toURL_options_error(&data, &url(at), 0).expect("an alias file");
}

/// Finder follows an alias, Cmdr doesn't: it's a file like any other, whatever it names.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finder_alias_is_a_plain_file_that_leads_nowhere() {
    let rig = rig("alias", Given::home(&[]).with_contents());
    let guess = rig.home("Documents/guess");
    std::fs::create_dir(&guess).expect("a folder");
    std::fs::write(guess.join("inside"), "outside-secret").expect("a file");
    finder_alias(&rig.home("Work/alias"), &guess);
    finder_alias(&rig.home("Work/alias.txt"), &guess.join("inside"));
    cmdr_fs::dir_read::remove_dir_all(&guess).expect("gone again");
    assert!(rig.call("list_dir", json!({ "path": rig.text("Work") })).await.is_ok());
    for (tool, params) in [
        ("list_dir", json!({ "path": rig.text("Work") })),
        ("list_dir", json!({ "path": rig.text("Work/alias") })),
        ("list_dir", json!({ "path": rig.text("Work/alias/inside") })),
        ("folder_sizes", json!({ "paths": [rig.text("Work/alias")] })),
        (
            "inspect_file",
            json!({ "paths": [rig.text("Work/alias"), rig.text("Work/alias.txt")] }),
        ),
        (
            "nav_to_path",
            json!({ "pane": "left", "path": rig.text("Work/alias/inside") }),
        ),
    ] {
        let answers = answers_while_guess_is(&rig, tool, params.clone()).await;
        assert_eq!(answers[0], answers[1], "{tool} {params}: a file");
        assert_eq!(answers[0], answers[2], "{tool} {params}: a folder");
        assert!(!format!("{answers:?}").contains("outside-secret"), "{tool} {params}");
    }
}

/// A tag lands on the link or the alias itself, by path and through a pane: never on what it leads to.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_on_a_link_or_an_alias_never_reaches_what_it_leads_to() {
    const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";
    let rig = rig("tag-link", Given::home(&[]));
    let outside = rig.home("Documents/outside.txt");
    std::fs::write(&outside, "x").expect("a file");
    let inside = rig.home("Work/Cafe\u{301}.txt");
    std::fs::write(&inside, "x").expect("a file");
    symlink(&outside, rig.home("Work/link")).expect("a link");
    finder_alias(&rig.home("Work/alias"), &outside);
    stand(&rig, |left, _| {
        left.files = ["Work/link", "Work/alias", "Work/Cafe\u{301}.txt"]
            .map(|below| row(&rig.text(below)))
            .to_vec();
    });
    let tagged = |path: &std::path::Path| xattr::get(path, TAGS).expect("attributes").is_some();
    let paths = [
        rig.text("Work/link"),
        rig.text("Work/alias"),
        rig.text("Work/Caf\u{e9}.txt"),
    ];
    let by_path = rig
        .call("tag", json!({ "paths": paths, "action": "set", "colors": ["red"] }))
        .await;
    assert!(by_path.is_ok(), "{by_path:?}");
    assert!(tagged(&inside), "the other spelling of a name is that file");
    assert!(!tagged(&outside), "by path");
    let in_pane = rig
        .call(
            "tag_in_pane",
            json!({ "pane": "left", "action": "set", "colors": ["blue"], "names": ["link", "alias"] }),
        )
        .await;
    assert!(in_pane.is_ok(), "{in_pane:?}");
    assert!(!tagged(&outside), "through the pane");
    for name in ["../Documents/outside.txt", "link/x"] {
        let refused = rig
            .call(
                "tag_in_pane",
                json!({ "pane": "left", "action": "set", "colors": ["blue"], "names": [name] }),
            )
            .await;
        assert!(refused.is_err(), "{name}: {refused:?}");
    }
    assert!(!tagged(&outside));
}

/// Every way to spell a place, there and not there: one answer, byte for byte.
/// In three parts: all of it takes 4 s on an idle Mac, and went over the suite's 8 s on a busy one.
async fn each_spelling_answers_the_same(part: usize) {
    let rig = rig(&format!("spellings-{part}"), Given::home(&[]).with_contents());
    symlink(rig.home("Documents"), rig.home("Work/docs")).expect("a link");
    symlink(rig.home("Documents/guess"), rig.home("Work/x")).expect("a link");
    symlink("../Documents/guess", rig.home("Work/relative")).expect("a link");
    symlink("/proc/self/root", rig.home("Work/proc")).expect("a link");
    let long = "n".repeat(300);
    let deep = "d/".repeat(3_000);
    let guess = rig.text("Documents/guess");
    let texts = [
        guess.clone(),
        format!("{guess}/"),
        format!("{guess}/."),
        format!("{guess}//inside"),
        format!("{guess}/inside"),
        format!("{guess}/../guess"),
        format!("{guess}/inside/.."),
        format!("{guess}/{long}"),
        format!("{guess}/{deep}"),
        format!("{guess}\0"),
        format!("{guess}/\u{FFFD}"),
        format!("{guess}/.ssh"),
        rig.text("Work/../Documents/guess"),
        rig.text("Work/docs/guess"),
        rig.text("Work/docs/guess/inside"),
        rig.text("Work/docs/../Documents/guess"),
        rig.text("Work/x"),
        rig.text("Work/x/inside"),
        rig.text("Work/x/../guess"),
        rig.text("Work/relative"),
        rig.text("Work/relative/inside"),
        format!("{}{guess}", rig.text("Work/proc")),
        format!("/proc/self/root{guess}"),
        format!("/proc/self/cwd/../..{guess}"),
        format!("/{guess}"),
        format!("file://{guess}"),
    ];
    for text in texts.into_iter().skip(part).step_by(3) {
        for (tool, params) in [
            ("list_dir", json!({ "path": text })),
            ("folder_sizes", json!({ "paths": [text] })),
            ("folder_importance", json!({ "path": text })),
            ("inspect_file", json!({ "paths": [text] })),
            ("image_facts", json!({ "paths": [text] })),
            ("nav_to_path", json!({ "pane": "left", "path": text })),
            (
                "dialog",
                json!({ "action": "open", "type": "file-viewer", "path": text }),
            ),
            ("open_search_dialog", json!({ "scope": text })),
            (
                "propose_sync",
                json!({ "left": { "path": text }, "right": { "path": rig.text("Work") } }),
            ),
            (
                "await",
                json!({ "condition": "path", "pane": "left", "value": text, "timeoutSeconds": 1 }),
            ),
            ("create_folder", json!({ "parent": text, "name": "n", "dryRun": true })),
            ("create_file", json!({ "parent": text, "name": "n", "dryRun": true })),
            (
                "propose_rename_plan",
                json!({ "renames": [{
                    "sourcePath": text, "volumeId": "root", "destinationName": "y",
                    "evidence": { "source": "filename", "detail": "x" },
                }] }),
            ),
        ] {
            let answers = answers_while_guess_is(&rig, tool, params).await;
            let shown = text.chars().take(120).collect::<String>();
            assert_eq!(answers[0], answers[1], "{tool} {shown:?}: a file");
            assert_eq!(answers[0], answers[2], "{tool} {shown:?}: a folder");
        }
    }
    assert_eq!(
        rig.touched.under(&rig.home("Documents")),
        Vec::<std::path::PathBuf>::new()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_spelling_of_a_place_outside_tells_whether_its_there_1() {
    each_spelling_answers_the_same(0).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_spelling_of_a_place_outside_tells_whether_its_there_2() {
    each_spelling_answers_the_same(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_spelling_of_a_place_outside_tells_whether_its_there_3() {
    each_spelling_answers_the_same(2).await;
}

// ── A window that moved, or that says something else ────────────────────────

/// The window as `change` leaves it, while the mirror still shows both panes in Work.
fn moved(rig: &Rig, focused: &'static str, change: impl FnOnce(&mut PaneState, &mut PaneState)) {
    stand(rig, change);
    let store = rig.app.state::<PaneStateStore>();
    rig.window(Window::Shows(Box::new(Shown {
        focused,
        left: store.get_left(),
        right: store.get_right(),
    })));
    stand(rig, |_, _| {});
}

/// The mirror trails the window by a debounce, and a create in the pane writes with nobody asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_that_moved_a_moment_ago_is_judged_where_it_is() {
    let rig = rig("moved", Given::home(&[]));
    let documents = rig.text("Documents");
    moved(&rig, "left", |left, _| left.path = documents.clone());
    for (tool, event, params) in [
        (
            "create_folder_in_pane",
            "mcp-mkdir",
            json!({ "pane": "left", "name": "new" }),
        ),
        (
            "create_file_in_pane",
            "mcp-mkfile",
            json!({ "pane": "left", "name": "new" }),
        ),
        ("refresh", "mcp-refresh", json!({})),
        ("list_pane_files", "none", json!({})),
        ("initiate_delete", "mcp-delete", json!({ "pane": "left" })),
    ] {
        let heard = rig.heard(event);
        assert_eq!(token(&rig.refusal(tool, params).await), "paneOutsideGrant", "{tool}");
        assert!(heard.lock().expect("no poison").is_empty(), "{tool} reached the window");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_contradicts_its_mirror_or_cant_say_is_unknown() {
    let rig = rig("lies", Given::home(&[]));
    stand(&rig, |_, _| {});
    for window in [Window::SaysLeftIsAt(rig.text("Work/reports")), Window::Breaks] {
        rig.window(window);
        let refused = rig
            .refusal("create_folder_in_pane", json!({ "pane": "left", "name": "new" }))
            .await;
        assert_eq!(token(&refused), "paneUnknown");
    }
}

/// `sort` and `set_view_mode` name a pane, and the backend took that for focus moving there, which it
/// didn't: the next tool with no pane of its own then acted on the person's other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_with_no_pane_of_its_own_is_judged_by_the_pane_the_window_acts_on() {
    let rig = rig("focus", Given::home(&[]));
    let documents = rig.text("Documents");
    moved(&rig, "right", |_, right| right.path = documents.clone());
    let keys = rig.heard("mcp-key");
    for tool in [
        "nav_to_parent",
        "nav_back",
        "nav_forward",
        "refresh",
        "open_under_cursor",
        "list_pane_files",
    ] {
        assert_eq!(token(&rig.refusal(tool, json!({})).await), "paneOutsideGrant", "{tool}");
    }
    assert!(keys.lock().expect("no poison").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_that_takes_a_pane_needs_that_pane_inside() {
    let rig = rig("takes-a-pane", Given::home(&[]));
    stand(&rig, |_, right| right.path = rig.text("Documents"));
    for (tool, params) in [
        ("sort", json!({ "pane": "right", "by": "tags", "order": "asc" })),
        ("set_view_mode", json!({ "pane": "right", "mode": "full" })),
    ] {
        assert_eq!(token(&rig.refusal(tool, params).await), "paneOutsideGrant", "{tool}");
    }
}

/// Two calls at once, each judged by one step back: both steps together land outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_steps_back_at_once_are_judged_one_after_the_other() {
    use tauri::Listener;
    let rig = rig("two-steps", Given::home(&[]));
    let trail = [rig.text("Documents"), rig.text("Work"), rig.text("Work/reports")];
    let at = std::sync::Arc::new(std::sync::Mutex::new(2_usize));
    let show = {
        let (handle, trail) = (rig.app.handle().clone(), trail.clone());
        move |at: usize| {
            let store = handle.state::<PaneStateStore>();
            let mut left = store.get_right();
            left.path = trail[at].clone();
            left.tabs = vec![tab("a", &trail[at], true)];
            left.tabs[0].history = Some(TabHistory {
                back: at.checked_sub(1).map(|back| trail[back].clone()),
                forward: None,
            });
            store.set_left(left);
        }
    };
    stand(&rig, |_, _| {});
    show(2);
    let (steps, step) = (at.clone(), show);
    rig.app.listen_any("mcp-key", move |_| {
        let mut at = steps.lock().expect("no poison");
        *at = at.saturating_sub(1);
        step(*at);
    });
    let (first, second) = tokio::join!(rig.call("nav_back", json!({})), rig.call("nav_back", json!({})));
    assert_eq!([&first, &second].iter().filter(|answer| answer.is_ok()).count(), 1);
    assert_eq!(
        *at.lock().expect("no poison"),
        1,
        "the pane is in Work: {first:?} {second:?}"
    );
}

/// The pane stands on a link, so its own path says nothing about whose folder it shows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_in_a_pane_on_a_link_is_judged_in_the_folder_the_link_leads_to() {
    let rig = rig("pane-on-link", Given::home(&[]));
    symlink(rig.home(""), rig.home("Work/home")).expect("a link");
    std::fs::remove_dir(rig.home("Downloads")).expect("an empty folder");
    stand(&rig, |left, _| {
        left.path = rig.text("Work/home");
        left.files = vec![row(&rig.text("Work/home/Documents"))];
    });
    let heard = rig.heard("mcp-mkdir");
    for name in ["Downloads", "Documents", ".ssh"] {
        let refused = rig
            .refusal("create_folder_in_pane", json!({ "pane": "left", "name": name }))
            .await;
        assert_eq!(token(&refused), "paneOutsideGrant", "{name}");
    }
    assert!(heard.lock().expect("no poison").is_empty());
}

/// Undo is what lets a write run with nobody asked, in a pane too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_write_that_undo_cant_reverse_never_runs_unasked() {
    let rig = rig("pane-no-undo", Given::home(&[]));
    rig.log.log().set_recording(false);
    stand(&rig, |_, _| {});
    for (tool, event) in [
        ("create_folder_in_pane", "mcp-mkdir"),
        ("create_file_in_pane", "mcp-mkfile"),
    ] {
        let heard = rig.heard(event);
        let refused = rig.refusal(tool, json!({ "pane": "left", "name": "new" })).await;
        assert_eq!(token(&refused), "needsPerson", "{tool}");
        assert!(heard.lock().expect("no poison").is_empty(), "{tool}");
    }
    let facts = pane_facts(
        &rig,
        "tag_in_pane",
        json!({ "pane": "left", "action": "clear", "names": ["reports"] }),
    )
    .await;
    assert_eq!(
        admit(rig.ctx().caller(), &facts),
        Verdict::Refuse(Refusal::NeedsPerson),
        "a tag asks nobody either"
    );
}

/// The handler acts after a push of its own, so it holds the pane to what was judged.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pane_that_moves_after_the_judgement_gets_nothing() {
    let rig = rig("moves-after", Given::home(&[]));
    stand(&rig, |_, _| {});
    let mut facts = pane_facts(&rig, "create_folder_in_pane", json!({ "pane": "left", "name": "new" })).await;
    let held = judge_the_pane(
        rig.app.handle(),
        &rig.ctx(),
        "create_folder_in_pane",
        &json!({ "pane": "left", "name": "new" }),
        &mut facts,
    )
    .await
    .expect("judged");
    assert_eq!(admit(rig.ctx().caller(), &facts), Verdict::Allow);
    let ctx = rig.ctx().holding(held);
    assert_eq!(ctx.refuse_if_the_pane_moved(&rig.text("Work"), &[]), Ok(()));
    for (folder, items) in [
        (rig.text("Documents"), vec![]),
        (rig.text("Work"), vec![rig.text("Work/reports")]),
    ] {
        let refused = ctx
            .refuse_if_the_pane_moved(&folder, &items)
            .expect_err("not what was judged");
        assert_eq!(token(&refused), "paneMoved");
    }
    let tag = json!({ "pane": "left", "names": ["reports"], "action": "clear" });
    let held = judge_the_pane(rig.app.handle(), &rig.ctx(), "tag_in_pane", &tag, &mut facts)
        .await
        .expect("judged");
    let ctx = rig.ctx().holding(held);
    let changes = |path: &str| ctx.refuse_if_the_pane_moved(&rig.text("Work"), &[rig.text(path)]);
    assert_eq!(changes("Work/reports"), Ok(()));
    assert!(changes("Work/other").is_err(), "an entry nobody judged");
    let unjudged = rig.ctx().refuse_if_the_pane_moved(&rig.text("Work"), &[]);
    assert!(unjudged.is_err(), "a grant with no judgement to hold it to");
}

/// The window reopens the volume it's told, so it's told the one that was judged: an id sent empty beside
/// a name, or a name a favorite shares, could mean another.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_volume_that_was_judged_is_the_one_the_window_gets() {
    let rig = rig_with(
        "judged-volume",
        |_| Given {
            places: cmdr_grants::GrantPlaces::Broad {
                places: cmdr_grants::BroadPlaces {
                    home: cmdr_grants::HomeRow::On {
                        lent: Default::default(),
                    },
                    external_drives: true,
                    ..cmdr_grants::BroadPlaces::NONE
                },
            },
            contents: false,
        },
        |mounts| mounts.known("usb", VolumeKind::Local, "usb"),
    );
    stand(&rig, |_, _| {});
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    for asked in [
        json!({ "pane": "left", "volumeId": "", "name": "Test usb" }),
        json!({ "pane": "left", "name": "Test usb" }),
        json!({ "pane": "left", "volumeId": "usb", "name": "Documents" }),
    ] {
        assert_eq!(
            with_the_judged_volume(&door, "select_volume", asked),
            json!({ "pane": "left", "volumeId": "usb" })
        );
    }
}

// ── Servers ─────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_answer_says_which_servers_are_saved() {
    let rig = rig("servers", Given::home(&[]));
    let asked = rig.person(ToolAskResponse::Declined);
    let refused = rig
        .refusal("remove_manual_server", json!({ "hostId": "manual-nobody-saved-this" }))
        .await;
    assert_eq!(
        token(&refused),
        "declined",
        "a server nobody saved is asked about like one that is"
    );
    assert_eq!(asked.lock().expect("no poison").len(), 1);
    let refused = rig
        .refusal("propose_server", json!({ "protocol": "smb", "host": "testnas.local" }))
        .await;
    assert_eq!(
        token(&refused),
        "unscopedTool",
        "it says when a server is already saved"
    );
}
