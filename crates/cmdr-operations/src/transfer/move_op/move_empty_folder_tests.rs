//! A staged move's empty folders in the history: each has a row naming where it came from, so an
//! undo brings it home (#2453). On `move_journal_tests.rs`' rig.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::{EntryType, RollbackState};

use super::journal_tests::MoveLoop;
use crate::types::WriteOperationConfig;

/// An empty folder has no file whose way home would make it again, so it needs a row of its own,
/// or an undo leaves it in neither place. In a destination far deeper than the source, so a folder
/// has to go by how deep it sits HERE, or the ones around it are tried before it left.
#[tokio::test]
async fn undoing_a_staged_move_brings_an_empty_folder_home() {
    for (label, folders, files) in [
        ("by itself", &["empty"][..], &[][..]),
        ("beside a file", &["empty", "empty/in"], &["empty/a.txt"]),
        ("in folders of its own", &["empty", "empty/in", "empty/in/er"], &[]),
    ] {
        let fixture = MoveLoop::new("op-staged-empty-folder");
        fixture.write("a/far/deeper/dst/keep.txt", b"theirs");
        for folder in folders {
            std::fs::create_dir_all(fixture.path("src").join(folder)).expect("mkdir");
        }
        for file in files {
            fixture.write(&format!("src/{file}"), b"mine");
        }
        let (home, there) = (fixture.path("src"), fixture.path("a/far/deeper/dst"));
        fixture.move_cross_fs(&[home.join("empty")], &there, &WriteOperationConfig::default());
        assert!(
            there.join("empty").is_dir() && !home.join("empty").exists(),
            "{label}: moved"
        );

        let outcome = fixture.attempt_rollback().await;

        for path in folders.iter().chain(files) {
            assert!(
                home.join(path).exists(),
                "{label}: {path} is in neither place: {outcome:?}"
            );
        }
        assert!(!there.join("empty").exists(), "{label}: {outcome:?}");
        let report = outcome.expect("the move can be undone");
        assert_eq!(report.final_state, RollbackState::RolledBack, "{label}: {report:?}");
    }
}

/// The row an empty folder gets names where it came from, and only it: the folders around it keep
/// the one that says "made here".
#[test]
fn only_an_empty_folder_of_a_staged_move_names_the_folder_it_came_from() {
    let fixture = MoveLoop::new("op-staged-empty-rows");
    fixture.write("src/album/a.txt", b"mine");
    std::fs::create_dir(fixture.path("src/album/empty")).expect("mkdir");
    std::fs::create_dir(fixture.path("dst")).expect("mkdir");
    fixture.move_cross_fs(
        &[fixture.path("src/album")],
        &fixture.path("dst"),
        &WriteOperationConfig::default(),
    );

    let items = fixture.items();
    let mut folders: Vec<(&str, &str)> = items
        .iter()
        .filter(|item| item.entry_type == EntryType::Dir)
        .map(|item| (item.source_path.as_str(), item.dest_path.as_deref().expect("a dest")))
        .collect();
    folders.sort_unstable();
    let text = |path: &str| {
        AppPathBuf::from_native(&fixture.path(path))
            .expect("plain text")
            .into_string()
    };
    let mut wanted = [
        (text("dst/album"), text("dst/album")),
        (text("src/album/empty"), text("dst/album/empty")),
    ];
    wanted.sort();
    assert_eq!(
        folders,
        wanted.iter().map(|(from, to)| (&**from, &**to)).collect::<Vec<_>>()
    );
}
