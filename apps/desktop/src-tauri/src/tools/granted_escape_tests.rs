//! Ways out of a grant, tried from the agent's side: what it can put in its own folders (links, files
//! that say they're a repository) and what it can send (empty fields, a volume beside them). Each cell holds the same two promises: nothing outside changes, and no answer
//! differs for a place outside that's there and one that isn't.

use std::os::unix::fs::symlink;

use cmdr_agent_tools::place::VolumeKind;
use serde_json::json;

use super::*;
use crate::tools::ToolError;
use crate::tools::ask::ToolAskResponse;
use crate::tools::grant_rig::{Given, Rig, rig, rig_with, token};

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
    crate::file_system::git::wiring::set_virtual_portal_enabled(true);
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

/// Every way to spell a place, there and not there: one answer, byte for byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_spelling_of_a_place_outside_tells_whether_its_there() {
    let rig = rig("spellings", Given::home(&[]).with_contents());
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
    for text in texts {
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
