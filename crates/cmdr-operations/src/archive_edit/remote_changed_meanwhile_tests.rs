//! Somebody saves the archive on the server or phone while Cmdr edits its pulled
//! copy: their version stays, byte for byte, the uploaded temp goes, and the edit
//! says why. The save comes at each step of the remote edit, ❌ never by the clock.
//! One during an outage is `remote_outage_tests`' `a_zip_saved_while_the_share_was_out_stays`.

use std::io::{Cursor, Write as _};
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::super::remote_tail::RemoteCommitProgress;
use super::{EditError, OriginalLook, RemoteCommit, pull_apply_upload_swap};
use crate::testing::{TestOperations, app_path_buf};
use crate::types::WriteOperationError;
use cmdr_archive::mutator::{self, AddEntry, AddSource, Changeset, NoHooks};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError, VolumeReadStream};

const ARCHIVE: &str = "/device/bundle.zip";

/// When the other save comes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    /// As the pull opens the archive.
    DuringThePull,
    /// With the working copy edited, before anything is uploaded.
    AfterTheEdit,
    DuringTheUpload,
    /// With the edited archive uploaded, right before the swap.
    BeforeTheSwap,
}

const EVERY_MOMENT: [Moment; 4] = [
    Moment::DuringThePull,
    Moment::AfterTheEdit,
    Moment::DuringTheUpload,
    Moment::BeforeTheSwap,
];

fn zip_holding(content: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    writer.start_file("notes.txt", stored).expect("entry");
    writer.write_all(content).expect("bytes");
    writer.finish().expect("finish").into_inner()
}

/// The other version: shorter, longer, and exactly as long, each with a date of its own.
fn other_versions() -> [(&'static str, Vec<u8>); 3] {
    [
        ("shorter", zip_holding(b"2nd")),
        ("longer", zip_holding(&[b'n'; 5_000])),
        ("the same size", zip_holding(b"THE NEXT VERSION!")),
    ]
}

/// A share somebody else saves to once, at `moment`.
struct Shared {
    inner: Arc<InMemoryVolume>,
    save: Box<dyn Fn() + Send + Sync>,
    saved: AtomicBool,
    moment: Option<Moment>,
    /// `false`: a server whose answers leave the size out, as some WebDAV ones do.
    gives_sizes: bool,
}

impl Shared {
    fn reached(&self, moment: Moment) {
        if self.moment == Some(moment) && !self.saved.swap(true, Ordering::SeqCst) {
            (self.save)();
        }
    }
}

impl Volume for Shared {
    crate::forward_volume_methods!(
        inner => name, root, lane_key, connection_state, connection_generation, attempt_reconnect,
        list_directory, exists, is_directory, create_file, create_directory, create_directory_all,
        apply_metadata, metadata_caps, folder_metadata, clear_blockers, delete, rename, get_space_info, local_path,
        supports_streaming, supports_unknown_length_writes, supports_export, supports_local_fs_access,
        operations_are_local, max_concurrent_ops, create_directory_errors_on_existing_dir, scan_for_copy,
        scan_for_copy_batch, scan_for_conflicts, write_from_stream, write_is_single_shot, publishes_writes_whole,
        supports_atomic_replace_rename,
    );

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mut entry = self.inner.get_metadata(path).await?;
            entry.size = entry.size.filter(|_| self.gives_sizes);
            Ok(entry)
        })
    }

    fn open_read_stream<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Box<dyn VolumeReadStream>, VolumeError>> + Send + 'a>> {
        self.reached(Moment::DuringThePull);
        self.inner.open_read_stream(path)
    }
}

async fn share(in_one_step: bool) -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new("Remote");
    let volume = match in_one_step {
        true => volume.with_atomic_replace_rename(),
        false => volume,
    };
    volume
        .create_directory(&app_path_buf("/device"))
        .await
        .expect("the folder");
    volume
        .create_file(&app_path_buf(ARCHIVE), &zip_holding(b"the first version"))
        .await
        .expect("the archive");
    Arc::new(volume)
}

/// Adds a file to the archive on `inner`, with `save` run at `moment`.
async fn edit(
    inner: &Arc<InMemoryVolume>,
    moment: Option<Moment>,
    since: Option<OriginalLook>,
    save: impl Fn() + Send + Sync + 'static,
) -> Result<(), EditError> {
    edit_on(true, inner, moment, since, save).await
}

/// [`edit`] on a server that says how large a file is, or doesn't.
async fn edit_on(
    gives_sizes: bool,
    inner: &Arc<InMemoryVolume>,
    moment: Option<Moment>,
    since: Option<OriginalLook>,
    save: impl Fn() + Send + Sync + 'static,
) -> Result<(), EditError> {
    let shared = Arc::new(Shared {
        inner: Arc::clone(inner),
        save: Box::new(save),
        saved: AtomicBool::new(false),
        moment,
        gives_sizes,
    });
    let uploading = Arc::clone(&shared);
    let commit = RemoteCommit {
        progress: Some(Arc::new(move |progress| {
            uploading.reached(match progress {
                RemoteCommitProgress::Transferring { .. } => Moment::DuringTheUpload,
                RemoteCommitProgress::Finishing => Moment::BeforeTheSwap,
            });
        })),
        since,
        ..RemoteCommit::default()
    };
    let editing = Arc::clone(&shared);
    let result = pull_apply_upload_swap(
        Arc::clone(&shared) as Arc<dyn Volume>,
        "remote",
        app_path_buf(ARCHIVE),
        Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(50))),
        commit,
        move |working: &Path| {
            let changeset = Changeset {
                adds: vec![AddEntry {
                    inner_path: "added.txt".to_string(),
                    source: AddSource::Bytes(b"fresh".to_vec()),
                }],
                ..Changeset::default()
            };
            mutator::apply(working, &changeset, &NoHooks).expect("the local edit");
            editing.reached(Moment::AfterTheEdit);
            Ok(())
        },
    )
    .await;
    assert_eq!(shared.saved.load(Ordering::SeqCst), moment.is_some(), "{moment:?} came");
    result
}

async fn read(volume: &InMemoryVolume) -> Vec<u8> {
    let mut stream = volume.open_read_stream(&app_path_buf(ARCHIVE)).await.expect("open");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("a chunk"));
    }
    bytes
}

async fn names(volume: &InMemoryVolume) -> Vec<String> {
    let entries = volume
        .list_directory(&app_path_buf("/device"), None)
        .await
        .expect("list");
    entries.into_iter().map(|e| e.name.wire().into_owned()).collect()
}

#[track_caller]
fn assert_changed(result: &Result<(), EditError>, label: &str) {
    assert!(
        matches!(result, Err(EditError::Op(WriteOperationError::ArchiveChangedMeanwhile { path })) if path == ARCHIVE),
        "{label}: the edit says that zip changed"
    );
}

#[tokio::test]
async fn a_zip_saved_on_the_share_meanwhile_stays() {
    for in_one_step in [true, false] {
        for moment in EVERY_MOMENT {
            for (size, other) in other_versions() {
                let label = format!("{moment:?}, {size}, one step: {in_one_step}");
                let volume = share(in_one_step).await;
                let (outside, theirs) = (Arc::clone(&volume), other.clone());

                let result = edit(&volume, Some(moment), None, move || {
                    outside.replace_file_from_outside(&app_path_buf(ARCHIVE), theirs.clone(), 1);
                })
                .await;

                assert_changed(&result, &label);
                assert_eq!(read(&volume).await, other, "{label}: their zip stays");
                assert_eq!(names(&volume).await, ["bundle.zip"], "{label}: no temp and no aside");
            }
        }
    }
}

/// A server that gives no date still gives the size, and that decides. An
/// untouched zip on one takes the edit.
#[tokio::test]
async fn without_a_date_the_size_decides() {
    for other in [Some(zip_holding(b"2nd")), None] {
        let volume = share(true).await;
        volume.set_modified_at(Path::new(ARCHIVE), None);
        let (outside, theirs) = (Arc::clone(&volume), other.clone());

        let result = edit(&volume, Some(Moment::BeforeTheSwap), None, move || {
            if let Some(theirs) = &theirs {
                outside.replace_file_from_outside(&app_path_buf(ARCHIVE), theirs.clone(), 1);
                outside.set_modified_at(Path::new(ARCHIVE), None);
            }
        })
        .await;

        match other {
            Some(other) => {
                assert_changed(&result, "another size");
                assert_eq!(read(&volume).await, other);
            }
            None => assert!(result.is_ok(), "an untouched zip takes the edit"),
        }
    }
}

/// A server that gives no size still gives the date, and that decides. One that gives
/// neither can't tell, so the zip there stays.
#[tokio::test]
async fn without_a_size_the_date_decides() {
    for in_one_step in [true, false] {
        for (saved, dated) in [(true, true), (false, true), (false, false)] {
            let label = format!("saved: {saved}, dated: {dated}, one step: {in_one_step}");
            let volume = share(in_one_step).await;
            if !dated {
                volume.set_modified_at(Path::new(ARCHIVE), None);
            }
            let before = read(&volume).await;
            let (outside, theirs) = (Arc::clone(&volume), zip_holding(b"THE NEXT VERSION!"));

            let result = edit_on(
                false,
                &volume,
                saved.then_some(Moment::BeforeTheSwap),
                None,
                move || {
                    outside.replace_file_from_outside(&app_path_buf(ARCHIVE), theirs.clone(), 1);
                },
            )
            .await;

            match (saved, dated) {
                (false, true) => assert!(result.is_ok(), "{label}: an untouched zip takes the edit"),
                (false, false) => {
                    assert_changed(&result, &label);
                    assert_eq!(read(&volume).await, before, "{label}");
                }
                (true, _) => {
                    assert_changed(&result, &label);
                    assert_eq!(read(&volume).await, zip_holding(b"THE NEXT VERSION!"), "{label}");
                }
            }
        }
    }
}

/// A zip somebody deleted isn't made again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_deleted_on_the_share_meanwhile_stays_gone() {
    for in_one_step in [true, false] {
        let volume = share(in_one_step).await;
        let outside = Arc::clone(&volume);

        let result = edit(&volume, Some(Moment::BeforeTheSwap), None, move || {
            let outside = Arc::clone(&outside);
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current()
                    .block_on(async { outside.delete(&app_path_buf(ARCHIVE)).await.expect("their delete") });
            });
        })
        .await;

        assert_changed(&result, "deleted");
        assert_eq!(names(&volume).await, Vec::<String>::new());
    }
}

/// An edit that stands on an earlier step (a move out's extract) runs only on
/// the zip that step saw.
#[tokio::test]
async fn a_zip_saved_since_an_earlier_step_stays() {
    let volume = share(true).await;
    let entry = volume.get_metadata(&app_path_buf(ARCHIVE)).await.expect("stat");
    let since = OriginalLook::of(&entry);
    assert!(
        edit(&volume, None, None, || {}).await.is_ok(),
        "an edit of its own lands and changes the zip"
    );
    let after = read(&volume).await;

    let result = edit(&volume, None, Some(since), || {}).await;

    assert_changed(&result, "since");
    assert_eq!(read(&volume).await, after);
}
