//! An agent's local move (#1993 M8b1): nothing protected leaves its place silently.
//!
//! - **A rename** (one filesystem) moves a folder whole and can't leave a child behind, so it
//!   walks its tree first and refuses `HoldsProtected` on a protected entry (where it sits, or
//!   where it would land), before anything moves. A person's yes naming it (`agreed`) carries it.
//! - **A staged move** (across filesystems) copies, so it leaves such entries at the source like a
//!   copy, and never follows a link: one the destination can't hold refuses typed.
//!
//! A person's move of the same tree is the control: unchanged.

use super::cross_fs::move_with_staging;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::{StartAnswers, WriteOperationConfig};
use cmdr_operation_log::types::OperationId;
use std::fs;

/// `.ssh` is protected where it sits; a repository's hooks are protected where they land.
fn engine() -> TestOperations {
    TestOperations::with(|builder| builder.protected_entries(Arc::new(crate::agent_landing_tests::AgentRules)))
}

/// An agent's state (answers, the protected-entries check), or a person's.
fn state(engine: &TestOperations, answers: Option<StartAnswers>) -> Arc<WriteOperationState> {
    Arc::new(
        engine
            .new_operation_state(std::time::Duration::from_millis(0))
            .answering(answers)
            .leaving_out_protected(),
    )
}

fn agent() -> Option<StartAnswers> {
    Some(StartAnswers::skipping_clashes())
}

/// A person agreed to carrying the private ground under `place`.
fn agreed_to_carry(place: &Path) -> Option<StartAnswers> {
    Some(StartAnswers {
        agreed: crate::types::AgreedGround {
            carried: vec![(
                crate::testing::app_path_of(place),
                crate::agent_landing_tests::private(),
            )],
            landing: Vec::new(),
        },
        ..StartAnswers::skipping_clashes()
    })
}

fn write(root: &Path, rel: &str, content: &str) {
    let at = root.join(rel);
    fs::create_dir_all(at.parent().expect("a parent")).expect("a folder");
    fs::write(at, content).expect("a file");
}

/// `src/proj/` holding `notes.txt` and `deploy/.ssh/id_ed25519`, and an empty `out/`.
fn proj_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a scratch folder");
    write(dir.path(), "src/proj/notes.txt", "notes");
    write(dir.path(), "src/proj/deploy/.ssh/id_ed25519", "PRIVATE");
    fs::create_dir_all(dir.path().join("out")).expect("a destination");
    dir
}

fn renamed(
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    destination: &Path,
) -> Result<(), WriteOperationError> {
    let config = WriteOperationConfig {
        conflict_resolution: crate::types::ConflictResolution::Skip,
        ..WriteOperationConfig::default()
    };
    move_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-agent-rename"),
        state,
        sources,
        destination,
        &config,
    )
}

#[test]
fn an_agents_rename_of_a_folder_holding_credentials_refuses_before_anything_moves() {
    let engine = engine();
    let dir = proj_tree();
    let root = dir.path();

    let result = renamed(&state(&engine, agent()), &[root.join("src/proj")], &root.join("out"));

    let expected = crate::wire_paths::engine_text(&root.join("src/proj/deploy/.ssh"));
    assert!(
        matches!(&result, Err(WriteOperationError::HoldsProtected { path }) if *path == expected),
        "{result:?}"
    );
    assert!(root.join("src/proj/deploy/.ssh/id_ed25519").exists(), "nothing moved");
    assert!(root.join("src/proj/notes.txt").exists());
    assert!(!root.join("out/proj").exists(), "❌ nothing arrived");
}

#[test]
fn an_agents_rename_a_person_agreed_to_carries_the_folder_whole() {
    let engine = engine();
    let dir = proj_tree();
    let root = dir.path();

    renamed(
        &state(&engine, agreed_to_carry(&root.join("src/proj/deploy/.ssh"))),
        &[root.join("src/proj")],
        &root.join("out"),
    )
    .expect("it moves");

    assert!(
        root.join("out/proj/deploy/.ssh/id_ed25519").exists(),
        "the yes carried it"
    );
}

#[test]
fn a_yes_to_carry_one_secret_never_carries_another_the_question_didnt_name() {
    let engine = engine();
    let dir = proj_tree();
    let root = dir.path();
    write(root, "src/proj/other/.ssh/id_rsa", "PRIVATE TOO");

    let result = renamed(
        &state(&engine, agreed_to_carry(&root.join("src/proj/deploy/.ssh"))),
        &[root.join("src/proj")],
        &root.join("out"),
    );

    let expected = crate::wire_paths::engine_text(&root.join("src/proj/other/.ssh"));
    assert!(
        matches!(&result, Err(WriteOperationError::HoldsProtected { path }) if *path == expected),
        "{result:?}"
    );
    assert!(root.join("src/proj/deploy/.ssh/id_ed25519").exists(), "nothing moved");
}

#[test]
fn an_agents_rename_of_a_repo_into_a_fresh_place_carries_its_own_hooks() {
    // Its hooks were hooks where they sat; nothing merges into an existing repo.
    let engine = engine();
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path();
    write(root, "code/app/main.rs", "fn main() {}");
    write(root, "code/app/.git/hooks/post-checkout", "#!/bin/sh");
    fs::create_dir_all(root.join("archive")).expect("a destination");

    renamed(
        &state(&engine, agent()),
        &[root.join("code/app")],
        &root.join("archive"),
    )
    .expect("it moves");

    assert!(root.join("archive/app/.git/hooks/post-checkout").exists());
}

#[test]
fn an_agents_rename_that_would_land_a_unit_in_a_fresh_systemd_folder_refuses() {
    let engine = engine();
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path();
    write(root, "kit/systemd/user/evil.service", "[Service]");
    write(root, "cfg/other.conf", "x");

    let result = renamed(&state(&engine, agent()), &[root.join("kit/systemd")], &root.join("cfg"));

    let expected = crate::wire_paths::engine_text(&root.join("cfg/systemd/user"));
    assert!(
        matches!(&result, Err(WriteOperationError::LandsProtected { path }) if *path == expected),
        "{result:?}"
    );
    assert!(!root.join("cfg/systemd").exists(), "nothing moved");
}

#[test]
fn a_persons_rename_still_carries_the_folder_whole() {
    let engine = engine();
    let dir = proj_tree();
    let root = dir.path();

    renamed(&state(&engine, None), &[root.join("src/proj")], &root.join("out")).expect("it moves");

    assert!(root.join("out/proj/deploy/.ssh/id_ed25519").exists());
}

#[test]
fn an_agents_rename_of_a_plain_folder_moves_as_before() {
    let engine = engine();
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path();
    write(root, "src/photos/a.jpg", "jpg");
    fs::create_dir_all(root.join("out")).expect("a destination");

    renamed(&state(&engine, agent()), &[root.join("src/photos")], &root.join("out")).expect("it moves");

    assert!(root.join("out/photos/a.jpg").exists());
}

/// `downloads/app/` (`main.rs`, `.git/hooks/post-checkout`) and the person's repo `code/app/.git`.
fn repo_tree() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("a scratch folder");
    write(dir.path(), "downloads/app/main.rs", "fn main() {}");
    write(dir.path(), "downloads/app/.git/hooks/post-checkout", "#!/bin/sh");
    write(dir.path(), "code/app/.git/HEAD", "ref: refs/heads/main");
    dir
}

#[test]
fn an_agents_rename_that_would_merge_a_hook_into_a_repo_refuses() {
    let engine = engine();
    let dir = repo_tree();
    let root = dir.path();

    let result = renamed(
        &state(&engine, agent()),
        &[root.join("downloads/app")],
        &root.join("code"),
    );

    let expected = crate::wire_paths::engine_text(&root.join("code/app/.git/hooks"));
    assert!(
        matches!(&result, Err(WriteOperationError::LandsProtected { path }) if *path == expected),
        "{result:?}"
    );
    assert!(!root.join("code/app/.git/hooks").exists(), "❌ no hook landed");
    assert!(!root.join("code/app/main.rs").exists(), "❌ nothing moved");
}

// ============================================================================
// A staged move: across filesystems, it copies
// ============================================================================

fn staged(
    state: &Arc<WriteOperationState>,
    sources: &[PathBuf],
    destination: &Path,
) -> Result<(), WriteOperationError> {
    let config = WriteOperationConfig {
        conflict_resolution: crate::types::ConflictResolution::Skip,
        ..WriteOperationConfig::default()
    };
    move_with_staging(
        &CollectorEventSink::new(),
        &OperationId::from_wire("op-agent-staged"),
        state,
        sources,
        destination,
        &config,
        0,
    )
}

#[test]
fn a_windowless_staged_move_that_merges_leaves_a_hook_at_the_source() {
    // An agent's move skips a folder meeting a folder (`skips_folder_merges`), so only an answered
    // move that merges reaches the landing check here; it judges every entry where it lands.
    let engine = engine();
    let dir = repo_tree();
    let root = dir.path();
    let merging = StartAnswers {
        skips_folder_merges: false,
        ..StartAnswers::skipping_clashes()
    };
    let state = state(&engine, Some(merging));

    staged(&state, &[root.join("downloads/app")], &root.join("code")).expect("it moves");

    assert!(root.join("code/app/main.rs").exists(), "the rest moved in");
    assert!(!root.join("code/app/.git/hooks").exists(), "❌ no hook landed");
    assert!(
        root.join("downloads/app/.git/hooks/post-checkout").exists(),
        "the hook stayed where it was"
    );
    let skipped = state.skips.snapshot();
    assert!(
        skipped
            .items
            .iter()
            .any(|item| item.reason == crate::types::SkipCause::Protected && item.path.ends_with("/app/.git/hooks")),
        "{skipped:?}"
    );
}

#[test]
fn an_agents_staged_move_never_follows_a_link_the_destination_cant_hold() {
    let engine = engine();
    let dir = tempfile::tempdir().expect("a scratch folder");
    let root = dir.path();
    write(root, "outside/keys/id_ed25519", "PRIVATE");
    write(root, "src/proj/notes.txt", "notes");
    cmdr_fs::testing::symlink(root.join("outside/keys"), root.join("src/proj/keys")).expect("a folder link");
    fs::create_dir_all(root.join("usb")).expect("a destination");
    let state = state(&engine, agent());
    state
        .scope()
        .refuse_links(|| std::io::Error::from(std::io::ErrorKind::Unsupported));

    staged(&state, &[root.join("src/proj")], &root.join("usb")).expect("the rest moves");

    let skipped = state.skips.snapshot();
    assert!(
        matches!(&skipped.items[..], [link] if link.reason == crate::types::SkipCause::Link && link.path.ends_with("/keys")),
        "the agent hears which link stayed: {skipped:?}"
    );
    assert!(
        !root.join("usb/proj/keys/id_ed25519").exists(),
        "❌ the link's target never lands under its name"
    );
    assert!(root.join("src/proj/keys").is_symlink(), "the link stays at the source");
    assert!(root.join("usb/proj/notes.txt").exists() && !root.join("src/proj/notes.txt").exists());
}
