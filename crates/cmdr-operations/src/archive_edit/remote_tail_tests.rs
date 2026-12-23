//! The lean commit of a remote zip edit (`remote_tail.rs`), against a non-local
//! `InMemoryVolume` whose server knobs stand in for SMB's copychunk and its
//! writer at an offset. What these pin: an add moves only its tail, every
//! other case uploads the whole archive exactly as before, and the remote
//! original is whole until the swap whatever happens.
//!
//! A real share is `cmdr-smb`'s `copy_test.rs`
//! (`smb_integration_copy_then_write_at_an_offset_rebuilds_the_file`, Docker).

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::super::super::state::{OperationIntent, WriteOperationState};
use super::super::super::testing::TestOperations;
use super::super::remote::pull_apply_upload_swap;
use super::RemoteCommitProgress;
use super::{LandedNote, RemoteCommit};
use cmdr_archive::mutator::{self, AddEntry, AddSource, Changeset, MutationHooks, TailRewrite};
use cmdr_fs::volume::{InMemoryVolume, Volume};

const ARCHIVE: &str = "/share/big.zip";

/// Hooks that hand what the mutator landed to the commit's note, as the op's
/// `MutatorHooks` do.
struct NotingHooks(LandedNote);
impl MutationHooks for NotingHooks {
    fn on_landed(&self, rewrite: Option<TailRewrite>) {
        self.0.record(rewrite);
    }
}

/// A zip with a stored entry big enough that "only the tail moved" is plain in
/// the byte counts.
fn original_zip() -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("big.bin", stored).expect("entry");
    writer.write_all(&vec![0x5a; 256 * 1024]).expect("bytes");
    writer.start_file("keep.txt", stored).expect("entry");
    writer.write_all(b"keep me").expect("bytes");
    writer.finish().expect("finish").into_inner()
}

/// A non-local share holding [`ARCHIVE`], with the server features asked for.
async fn share(copies: bool, writes_at_offset: bool, bytes: &[u8]) -> Arc<InMemoryVolume> {
    let mut volume = InMemoryVolume::new("Remote").with_atomic_replace_rename();
    if copies {
        volume = volume.with_copy_within();
    }
    if writes_at_offset {
        volume = volume.with_write_at_offset();
    }
    volume
        .create_directory(&crate::testing::app_path_buf("/share"))
        .await
        .expect("the folder");
    volume
        .create_file(&crate::testing::app_path_buf(ARCHIVE), bytes)
        .await
        .expect("the archive");
    Arc::new(volume)
}

fn running_state() -> Arc<WriteOperationState> {
    Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(50)))
}

async fn remote_bytes(volume: &InMemoryVolume) -> Vec<u8> {
    let mut stream = volume
        .open_read_stream(&crate::testing::app_path_buf(ARCHIVE))
        .await
        .expect("open the archive");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("a chunk"));
    }
    bytes
}

fn entries(bytes: Vec<u8>) -> HashMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("the archive parses");
    (0..archive.len())
        .map(|i| {
            let mut entry = archive.by_index(i).expect("entry");
            let name = entry.name().expect("a name").into_owned();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).expect("bytes");
            (name, content)
        })
        .collect()
}

async fn leftover_temps(volume: &InMemoryVolume) -> Vec<String> {
    volume
        .list_directory(&crate::testing::app_path_buf("/share"), None)
        .await
        .expect("list")
        .into_iter()
        .map(|entry| entry.name.wire().into_owned())
        .filter(|name| name.contains(".cmdr-tmp-"))
        .collect()
}

/// Runs `changeset` against the share's archive through the remote edit, with
/// `commit` and its note wired to the mutator. `meanwhile` runs on the working
/// copy's thread after the apply (another client touching the share).
async fn edit(
    volume: &Arc<InMemoryVolume>,
    state: Arc<WriteOperationState>,
    commit: RemoteCommit,
    changeset: Changeset,
    meanwhile: impl FnOnce() + Send + 'static,
) -> bool {
    let landed = commit.landed.clone();
    pull_apply_upload_swap(
        Arc::clone(volume) as Arc<dyn Volume>,
        "remote",
        crate::testing::app_path_buf(ARCHIVE),
        state,
        commit,
        move |working: &Path| -> Result<(), super::super::EditError> {
            mutator::apply(working, &changeset, &NotingHooks(landed)).expect("the local apply");
            meanwhile();
            Ok(())
        },
    )
    .await
    .is_ok()
}

fn adding(name: &str, bytes: &[u8]) -> Changeset {
    Changeset {
        adds: vec![AddEntry {
            inner_path: name.to_string(),
            source: AddSource::Bytes(bytes.to_vec()),
        }],
        ..Default::default()
    }
}

#[tokio::test]
async fn an_add_on_a_share_that_copies_moves_only_the_tail() {
    let original = original_zip();
    let volume = share(true, true, &original).await;

    let committed = edit(
        &volume,
        running_state(),
        RemoteCommit::default(),
        adding("new.txt", b"new"),
        || {},
    )
    .await;

    assert!(committed, "the edit commits");
    let after = remote_bytes(&volume).await;
    let back = entries(after.clone());
    assert_eq!(back.get("new.txt").map(Vec::as_slice), Some(&b"new"[..]));
    assert_eq!(back.get("keep.txt").map(Vec::as_slice), Some(&b"keep me"[..]));
    assert_eq!(back.get("big.bin").map(Vec::len), Some(256 * 1024));
    assert_eq!(volume.server_copies(), 1, "the server copied the original");
    let written = volume.bytes_written_at_offset();
    assert!(written > 0, "the tail went over the copy");
    assert!(
        written < 1024,
        "only the new entry and the directory crossed, not the 256 KiB entry (wrote {written})"
    );
    assert_eq!(
        &after[..original.len() - 200],
        &original[..original.len() - 200],
        "the original's entries are the server's own copy"
    );
    assert!(leftover_temps(&volume).await.is_empty(), "no temp is left behind");
}

/// Without copychunk, or without a writer at an offset, nothing is copied on
/// the server and the whole archive uploads as before.
#[tokio::test]
async fn a_share_without_both_features_uploads_the_whole_archive() {
    for (copies, writes_at_offset) in [(false, false), (true, false), (false, true)] {
        let volume = share(copies, writes_at_offset, &original_zip()).await;

        let committed = edit(
            &volume,
            running_state(),
            RemoteCommit::default(),
            adding("new.txt", b"new"),
            || {},
        )
        .await;

        assert!(committed);
        assert_eq!(
            volume.server_copies(),
            0,
            "copies {copies}, writes at offset {writes_at_offset}"
        );
        assert_eq!(volume.bytes_written_at_offset(), 0);
        assert!(entries(remote_bytes(&volume).await).contains_key("new.txt"));
        assert!(leftover_temps(&volume).await.is_empty());
    }
}

/// A delete physically removes bytes, so it never takes the lean commit.
#[tokio::test]
async fn a_delete_uploads_the_whole_archive() {
    let volume = share(true, true, &original_zip()).await;
    let changeset = Changeset {
        deletes: vec!["keep.txt".to_string()],
        ..Default::default()
    };

    let committed = edit(&volume, running_state(), RemoteCommit::default(), changeset, || {}).await;

    assert!(committed);
    assert_eq!(volume.server_copies(), 0);
    let back = entries(remote_bytes(&volume).await);
    assert!(!back.contains_key("keep.txt"));
    assert!(back.contains_key("big.bin"));
}

/// Another client replaced the archive after the pull: the server's copy isn't
/// what the edit started from, so building on it would splice two archives.
/// The check declines, the temp goes, and the whole edited archive uploads
/// (last writer wins, as a full upload always did).
#[tokio::test]
async fn an_archive_changed_on_the_share_since_the_pull_uploads_whole() {
    let original = original_zip();
    let volume = share(true, true, &original).await;
    let mut other = zip::ZipWriter::new(Cursor::new(Vec::new()));
    other
        .start_file("other.txt", zip::write::SimpleFileOptions::default())
        .expect("entry");
    other.write_all(&vec![b'o'; original.len()]).expect("bytes");
    let other = other.finish().expect("finish").into_inner();
    let outside = Arc::clone(&volume);
    let replace = move || outside.replace_file_from_outside(&crate::testing::app_path_buf(ARCHIVE), other, 1);

    let committed = edit(
        &volume,
        running_state(),
        RemoteCommit::default(),
        adding("new.txt", b"new"),
        replace,
    )
    .await;

    assert!(committed);
    assert_eq!(volume.server_copies(), 1, "the copy was made, then checked");
    assert_eq!(
        volume.bytes_written_at_offset(),
        0,
        "nothing went over a copy of the wrong archive"
    );
    let back = entries(remote_bytes(&volume).await);
    assert!(
        back.contains_key("new.txt") && back.contains_key("big.bin"),
        "the edit landed whole"
    );
    assert!(!back.contains_key("other.txt"));
    assert!(leftover_temps(&volume).await.is_empty(), "the declined temp is gone");
}

/// A cancel while the server copies leaves the original whole and no temp.
#[tokio::test]
async fn a_cancel_during_the_lean_commit_leaves_the_original() {
    let original = original_zip();
    let volume = share(true, true, &original).await;
    let state = running_state();
    let cancelling = Arc::clone(&state);
    let commit = RemoteCommit {
        progress: Some(Arc::new(move |progress| {
            if matches!(progress, RemoteCommitProgress::Transferring { .. }) {
                cancelling.intent().set_for_test(OperationIntent::Stopped);
            }
        })),
        landed: LandedNote::default(),
    };

    let committed = edit(&volume, state, commit, adding("new.txt", b"new"), || {}).await;

    assert!(!committed, "the edit stops");
    assert_eq!(remote_bytes(&volume).await, original, "the original is untouched");
    assert!(leftover_temps(&volume).await.is_empty(), "no temp is left behind");
}

/// The note offers a lean commit only for exactly one apply that was a lean
/// append: a second apply rebuilt the working copy from something other than
/// the remote original.
#[test]
fn the_note_offers_a_lean_commit_only_for_one_lean_apply() {
    let rewrite = TailRewrite {
        kept_len: 10,
        original_len: 30,
        original_cd_len: 15,
        original_cd_moved_to: 20,
        new_len: 50,
    };
    let nothing = LandedNote::default();
    assert_eq!(nothing.lean_append(), None);

    let once = LandedNote::default();
    once.record(Some(rewrite));
    assert_eq!(once.lean_append(), Some(rewrite));

    let full = LandedNote::default();
    full.record(None);
    assert_eq!(full.lean_append(), None);

    let twice = LandedNote::default();
    twice.record(Some(rewrite));
    twice.record(Some(rewrite));
    assert_eq!(twice.lean_append(), None);
}

/// ❗ Only an edit that SAID it changed nothing skips the upload: one that says nothing uploads,
/// and one that landed stays landed.
#[test]
fn only_an_edit_that_says_so_is_unchanged() {
    let silent = LandedNote::default();
    assert!(!silent.is_unchanged());

    let unchanged = LandedNote::default();
    unchanged.record_unchanged();
    assert!(unchanged.is_unchanged());
    assert_eq!(unchanged.lean_append(), None);

    let landed = LandedNote::default();
    landed.record(None);
    landed.record_unchanged();
    assert!(!landed.is_unchanged());

    let landed_after = LandedNote::default();
    landed_after.record_unchanged();
    landed_after.record(None);
    assert!(!landed_after.is_unchanged());
}
