//! A compress onto an existing archive, by file identity (`validate_aliases`). Runs
//! on every OS: on Windows the identity is read by path. The dialog already warned
//! that the archive gets replaced, so the only question left is whether that archive
//! might be one of the sources; `hide_identity_of` stands in a filesystem with no ids.

use super::*;

fn local() -> Arc<dyn Volume> {
    crate::host::testing::scratch_disk_root()
}

async fn validate(sources: &[PathBuf], archive: &Path) -> Result<(), WriteOperationError> {
    let local = local();
    validate_aliases(&Handle::current(), &local, sources, &local, archive).await
}

#[tokio::test]
async fn a_compress_onto_an_unrelated_archive_goes_ahead() {
    let dir = cmdr_fs::testing::TestDir::new("fresh_plan_identity_unrelated");
    let source_file = dir.join("notes.txt");
    let archive = dir.join("archive.zip");
    std::fs::write(&source_file, b"notes").unwrap();
    std::fs::write(&archive, b"an older, unrelated archive").unwrap();

    assert!(validate(std::slice::from_ref(&source_file), &archive).await.is_ok());
}

/// ❗ A source file it can't tell from the archive might BE the archive, which the new
/// zip would replace, so the compress refuses, and says why: ❌ never "inside the
/// source", which it isn't known to be.
#[tokio::test]
async fn a_compress_onto_an_archive_it_cant_tell_from_a_source_file_refuses() {
    let dir = cmdr_fs::testing::TestDir::new("fresh_plan_identity_unknown_file");
    let source_file = dir.join("notes.txt");
    let archive = dir.join("archive.zip");
    std::fs::write(&source_file, b"notes").unwrap();
    std::fs::write(&archive, b"an older, unrelated archive").unwrap();
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&source_file, &archive]);

    let result = validate(std::slice::from_ref(&source_file), &archive).await;

    assert!(
        matches!(result, Err(WriteOperationError::CantTellIfSameFile { ref path }) if *path == archive.display().to_string()),
        "got {result:?}"
    );
}

/// A folder is never the archive file, ids or not, so a folder source goes ahead.
#[tokio::test]
async fn a_compress_of_a_folder_onto_an_existing_archive_needs_no_ids() {
    let dir = cmdr_fs::testing::TestDir::new("fresh_plan_identity_unknown_folder");
    let source_folder = dir.join("docs");
    let archive = dir.join("archive.zip");
    std::fs::create_dir(&source_folder).unwrap();
    std::fs::write(source_folder.join("a.txt"), b"a").unwrap();
    std::fs::write(&archive, b"an older, unrelated archive").unwrap();
    let _unknown = cmdr_fs::testing::hide_identity_of(&[&source_folder, &archive]);

    assert!(validate(std::slice::from_ref(&source_folder), &archive).await.is_ok());
}
