//! A move onto the local disk of a name the disk has no spelling for: an SMB or Windows
//! share's unpaired surrogate (a unit escape) on macOS or Linux, whose names are bytes. The
//! destination refuses the leaf typed (`cmdr-local`'s `os_path`, `NativeRefusal::ForeignEscape`),
//! so the move fails and the source keeps its units, ❌ never a file literally named with the
//! escape's own UTF-8 and the source deleted.

#![cfg(unix)] // A unit escape has a native spelling on Windows

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppNameBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use crate::testing::TestOperations;
use crate::testing::bench::BenchEngine;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::transfer::volume::move_volumes_with_progress;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};

#[tokio::test(flavor = "multi_thread")]
async fn a_move_onto_the_local_disk_of_a_name_it_cant_spell_is_refused_typed_and_keeps_the_source() {
    let name = AppNameBuf::from_native_units(&[0x61, 0xD800, 0x2E, 0x74, 0x78, 0x74]).expect("a unit-escaped name");
    let source = Arc::new(InMemoryVolume::new("smb"));
    source.create_directory(app_path!("/src")).await.expect("/src");
    let source_path = app_path!("/src").join(&name).expect("joins");
    source
        .create_file(&source_path, b"units")
        .await
        .expect("the source file");

    let dest_dir = AppTestDir::new("foreign_escape_move");
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    // The refused name is asked about like any other, and Stop ends the move with the refusal.
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Stop, false));
    let outcome = move_volumes_with_progress(
        events.clone(),
        "op-foreign-escape-move",
        &state,
        Arc::clone(&source) as Arc<dyn Volume>,
        std::slice::from_ref(&source_path),
        BenchEngine::new().local_volume("/"),
        dest_dir.app_path(),
        &VolumeCopyConfig::default(),
    )
    .await;

    let failure = outcome.expect_err("the move is refused");
    assert_eq!(events.inner.conflicts.lock_ignore_poison().len(), 1, "asked once");
    assert!(
        matches!(failure.error, WriteOperationError::InvalidName { .. }),
        "{:?}",
        failure.error
    );
    let landed: Vec<_> = cmdr_fs::dir_read::read_dir(dest_dir.native())
        .expect("the destination")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert!(landed.is_empty(), "nothing landed: {landed:?}");
    assert_eq!(
        source.read_range(&source_path, 0, 16).await.expect("the source stays"),
        b"units"
    );
}
