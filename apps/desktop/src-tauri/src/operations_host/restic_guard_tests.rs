//! Every write entry point refuses a path inside a restic repo's
//! `Browse snapshots` view, through the app's own registry, and leaves the
//! drive untouched; a copy OUT is routed, not refused.
//!
//! The engine's half (any routed path refuses) is pinned on fakes in
//! `crates/cmdr-operations/src/routed_writes_tests.rs`. What only the app can
//! pin is that the restic route CONFIRMS: the gate is lexical, `resolve` asks
//! the hub, and a real folder that merely shares the row's name stays writable.
//!
//! Each cell's drive holds a repo-shaped folder AND a real file at a path in
//! the view, which is the file the drive underneath would touch if a guard let
//! the write through.

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor};
use cmdr_fs::testing::test_volume_id;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use crate::volume_registry::get_volume_manager;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, RoutedKind, Volume, VolumeError};
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{
    BulkRenameRow, MutationError, ReadOnlySide, RenameStartError, SourceFingerprint, VolumeCopyConfig,
    WriteOperationConfig, WriteOperationError,
};

const REPO: &str = "/share/backups/test-restic";
const IN_VIEW: &str = "/share/backups/test-restic/Browse snapshots/latest";
const IN_VIEW_FILE: &str = "/share/backups/test-restic/Browse snapshots/latest/a.txt";
const LOOKALIKE: &str = "/share/photos/Browse snapshots";

/// `text` as the in-memory drive's (POSIX) app path.
fn ap(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a POSIX fixture path")
}

/// A drive under a fresh id in the app's registry, holding a repo at [`REPO`]
/// with a real file at [`IN_VIEW_FILE`], a real non-repo folder at
/// [`LOOKALIKE`] holding `x.txt`, and `/share/top.txt`.
async fn drive(tag: &str) -> (String, Arc<InMemoryVolume>) {
    let drive = Arc::new(InMemoryVolume::new("Share"));
    drive
        .create_file(&ap(&format!("{REPO}/config")), b"encrypted")
        .await
        .expect("config");
    for dir in ["data", "index", "keys", "snapshots"] {
        drive
            .create_directory(&ap(&format!("{REPO}/{dir}")))
            .await
            .expect("repo folder");
    }
    drive
        .create_file(&ap(IN_VIEW_FILE), b"a")
        .await
        .expect("a file the drive would touch");
    drive
        .create_file(&ap(&format!("{LOOKALIKE}/x.txt")), b"x")
        .await
        .expect("a real folder named like the row");
    drive.create_file(app_path!("/share/top.txt"), b"t").await.expect("top");
    let id = cmdr_fs::testing::unique_test_id(tag);
    get_volume_manager().register(&test_volume_id(&id), Arc::clone(&drive) as Arc<dyn Volume>);
    (id, drive)
}

fn refused_as(result: &Result<impl std::fmt::Debug, WriteOperationError>, side: ReadOnlySide) -> bool {
    matches!(result, Err(WriteOperationError::ReadOnlyDevice { side: s, .. }) if *s == side)
}

fn refused_read_only<T>(result: &Result<T, MutationError>) -> bool {
    matches!(
        result,
        Err(MutationError::Volume {
            error: VolumeError::ReadOnly(_)
        })
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_in_the_view_refuses_and_one_in_a_lookalike_folder_runs() {
    let engine = super::test_engine();
    let (id, drive) = drive("restic-guard-delete").await;

    let refused = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![ap(IN_VIEW_FILE)],
            WriteOperationConfig::default(),
            Some(test_volume_id(&id)),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&refused, ReadOnlySide::Source), "{refused:?}");
    assert!(drive.exists(&ap(IN_VIEW_FILE)).await);

    let allowed = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![ap(&format!("{LOOKALIKE}/x.txt"))],
            WriteOperationConfig::default(),
            Some(test_volume_id(&id)),
            Initiator::User,
            None,
        )
        .await;
    assert!(allowed.is_ok(), "a real folder of that name is ordinary: {allowed:?}");
}

/// The row selected beside the repo's real files refuses the whole delete,
/// before anything goes: the same answer as a git category row in a
/// multi-selection (`first_routed` asks every source).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_that_selects_the_row_refuses_whole() {
    let engine = super::test_engine();
    let (id, drive) = drive("restic-guard-delete-row").await;
    let row = ap(&format!("{REPO}/Browse snapshots"));

    let refused = engine
        .delete_files_start(
            Arc::new(CollectorEventSink::new()),
            vec![ap(&format!("{REPO}/config")), row],
            WriteOperationConfig::default(),
            Some(test_volume_id(&id)),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&refused, ReadOnlySide::Source), "{refused:?}");
    assert!(drive.exists(&ap(&format!("{REPO}/config"))).await, "nothing deleted");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renames_and_new_entries_in_the_view_refuse() {
    let engine = super::test_engine();
    let (id, drive) = drive("restic-guard-rename").await;

    let renamed = engine
        .rename_managed(
            ap(IN_VIEW_FILE),
            cmdr_operations::testing::rename_target(&ap(&format!("{IN_VIEW}/b.txt"))),
            false,
            test_volume_id(&id),
            Initiator::User,
        )
        .await;
    assert!(refused_read_only(&renamed), "{renamed:?}");

    let folder = engine
        .create_directory_managed(
            Some(test_volume_id(&id)),
            cmdr_operations::testing::app_path_of(Path::new(IN_VIEW)),
            "new".to_string(),
            Initiator::User,
        )
        .await;
    assert!(refused_read_only(&folder), "{folder:?}");

    let file = engine
        .create_file_managed(
            Some(test_volume_id(&id)),
            cmdr_operations::testing::app_path_of(Path::new(IN_VIEW)),
            "new.txt".to_string(),
            Initiator::User,
        )
        .await;
    assert!(refused_read_only(&file), "{file:?}");

    #[cfg(target_os = "macos")]
    {
        let numbered = engine
            .create_numbered_file(
                Some(test_volume_id(&id)),
                &cmdr_operations::testing::app_path_of(Path::new(IN_VIEW)),
                "pasted",
                "txt",
                b"x",
                Initiator::User,
            )
            .await;
        assert!(refused_read_only(&numbered), "{numbered:?}");
    }

    assert!(drive.exists(&ap(IN_VIEW_FILE)).await);
    assert!(!drive.exists(&ap(&format!("{IN_VIEW}/new"))).await);
    assert!(!drive.exists(&ap(&format!("{IN_VIEW}/new.txt"))).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bulk_rename_and_a_rename_as_move_in_the_view_refuse() {
    let engine = super::test_engine();
    let (id, drive) = drive("restic-guard-bulk").await;
    let row = BulkRenameRow {
        row_id: "1".to_string(),
        source: cmdr_operations::testing::app_path_of(Path::new(IN_VIEW_FILE)),
        destination: cmdr_operations::testing::app_path_of(&Path::new(IN_VIEW).join("b.txt")),
        expected_fingerprint: SourceFingerprint::capture_remote(
            drive.as_ref(),
            &cmdr_operations::testing::app_path_of(Path::new(IN_VIEW_FILE)),
        )
        .await
        .expect("a fingerprint"),
    };

    let bulk = engine
        .start_renames(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![row],
            Initiator::Agent,
            None,
        )
        .await;
    assert!(
        matches!(
            &bulk,
            Err(RenameStartError::Engine {
                error: WriteOperationError::ReadOnlyDevice {
                    side: ReadOnlySide::Source,
                    ..
                }
            })
        ),
        "{bulk:?}"
    );

    let out = engine
        .start_rename_by_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![(ap(IN_VIEW_FILE), "b.txt".to_string())],
            "/share".to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await;
    assert!(refused_as(&out, ReadOnlySide::Source), "{out:?}");

    let into = engine
        .start_rename_by_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![(app_path!("/share/top.txt").to_owned(), "top.txt".to_string())],
            IN_VIEW.to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await;
    assert!(refused_as(&into, ReadOnlySide::Destination), "{into:?}");

    assert!(drive.exists(&ap(IN_VIEW_FILE)).await);
    assert!(drive.exists(app_path!("/share/top.txt")).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_or_move_into_the_view_and_a_move_out_refuse() {
    let engine = super::test_engine();
    let (id, drive) = drive("restic-guard-transfer").await;

    let copy_in = engine
        .start_volume_copy(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![app_path!("/share/top.txt").to_owned()],
            test_volume_id(&id),
            IN_VIEW.to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&copy_in, ReadOnlySide::Destination), "{copy_in:?}");

    let move_in = engine
        .start_volume_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![app_path!("/share/top.txt").to_owned()],
            test_volume_id(&id),
            IN_VIEW.to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&move_in, ReadOnlySide::Destination), "{move_in:?}");

    let move_out = engine
        .start_volume_move(
            Arc::new(CollectorEventSink::new()),
            test_volume_id(&id),
            vec![ap(IN_VIEW_FILE)],
            test_volume_id(&id),
            "/share".to_string(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await;
    assert!(refused_as(&move_out, ReadOnlySide::Source), "{move_out:?}");

    assert!(drive.exists(app_path!("/share/top.txt")).await);
    assert!(drive.exists(&ap(IN_VIEW_FILE)).await);
    assert!(
        !drive.exists(app_path!("/share/a.txt")).await,
        "nothing was copied out by the move"
    );
}

/// ❗ A hand-picked selection (or an agent's) of the `Browse snapshots` view
/// beside the repo's real files can't run as one transfer: it reads through one
/// volume, so the first item would decide and every other one would fail (or a
/// move would end half-done). Refused whole, before anything is read, naming the
/// first item served by another volume, whichever comes first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_transfer_whose_sources_span_the_drive_and_the_view_refuses_whole() {
    let engine = super::test_engine();
    let (dest_id, dest) = drive("restic-guard-span-dest").await;
    let (id, drive) = drive("restic-guard-span").await;
    let real = Path::new(REPO).join("config");
    let in_view = PathBuf::from(IN_VIEW_FILE);

    for (sources, odd_one) in [
        (vec![real.clone(), in_view.clone()], &in_view),
        (vec![in_view.clone(), real.clone()], &real),
    ] {
        let copy = engine
            .start_volume_copy(
                Arc::new(CollectorEventSink::new()),
                test_volume_id(&id),
                cmdr_operations::testing::app_paths_of(sources.clone()),
                test_volume_id(&dest_id),
                "/share/out".to_string(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await;
        assert!(
            matches!(&copy, Err(WriteOperationError::SourcesSpanVolumes { path }) if crate::native_text::os_path(path) == odd_one.as_path()),
            "{copy:?}"
        );
        let moved = engine
            .start_volume_move(
                Arc::new(CollectorEventSink::new()),
                test_volume_id(&id),
                cmdr_operations::testing::app_paths_of(sources),
                test_volume_id(&dest_id),
                "/share/out".to_string(),
                VolumeCopyConfig::default(),
                Initiator::User,
                None,
            )
            .await;
        assert!(
            matches!(&moved, Err(WriteOperationError::SourcesSpanVolumes { .. })),
            "{moved:?}"
        );
    }

    assert!(drive.exists(&ap(&format!("{REPO}/config"))).await, "nothing moved");
    assert!(!dest.exists(app_path!("/share/out/config")).await, "nothing copied");
}

/// A copy OUT reads through the view: the source resolves to the restic route,
/// the volume a copy reads with `open_read_stream`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_out_resolves_its_source_to_the_view() {
    let engine = super::test_engine();
    let (id, _drive) = drive("restic-guard-copy-out").await;

    let (volume, route) = engine
        .resolve_source_volume(&test_volume_id(&id), Some(&ap(IN_VIEW_FILE)))
        .await
        .expect("a source volume");
    assert_eq!(route, Some(RoutedKind::Restic));
    assert_eq!(volume.root().wire(), format!("{REPO}/Browse snapshots"));

    let (parent, real) = engine
        .resolve_source_volume(&test_volume_id(&id), Some(&ap(&format!("{REPO}/config"))))
        .await
        .expect("a source volume");
    assert_eq!(real, None, "the repo's real files are the drive's");
    assert_eq!(parent.name(), "Share");
}

/// A drive whose listing of the repo folder fails (a NAS that won't answer),
/// so the restic route can't decide whether `REPO` is a repo. Everything else
/// is the in-memory drive's, writes included.
struct UndecidedDrive {
    inner: Arc<InMemoryVolume>,
}

impl Volume for UndecidedDrive {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn root(&self) -> &AppPath {
        self.inner.root()
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn is_writable(&self) -> bool {
        true
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        // ❗ By `Path` equality, which reads `\` as a separator on Windows: the restic route's
        // probe spells the repo root through `std::path` there (`\share\…`), so app text equality
        // missed it on the Windows lane. Goes when the route's probe speaks app paths.
        if path.wire() == REPO {
            return Box::pin(async {
                Err(VolumeError::IoError {
                    message: "the NAS didn't answer".into(),
                    raw_os_error: None,
                })
            });
        }
        self.inner.list_directory(path, on_progress)
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        self.inner.get_metadata(path)
    }

    fn create_directory<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        self.inner.create_directory(path)
    }
}

/// ❗ When the route can't tell whether the folder holds a repo (its listing
/// failed or outran the deadline), a write under `Browse snapshots` refuses:
/// letting it through would put a real `Browse snapshots/` folder inside what may
/// be a repo, which the view then hides forever. A read passes through to the
/// drive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_refuses_when_the_route_cant_decide() {
    let engine = super::test_engine();
    let (_, inner) = drive("restic-guard-undecided-backing").await;
    let id = cmdr_fs::testing::unique_test_id("restic-guard-undecided");
    get_volume_manager().register(
        &test_volume_id(&id),
        Arc::new(UndecidedDrive {
            inner: Arc::clone(&inner),
        }) as Arc<dyn Volume>,
    );

    let resolved = get_volume_manager()
        .resolve(
            &test_volume_id(&id),
            AppPath::from_normalized(IN_VIEW).expect("a canonical view path"),
        )
        .await;
    assert_eq!(resolved.routed, None, "a read goes to the drive");
    assert_eq!(resolved.unconfirmed, Some(RoutedKind::Restic));

    let folder = engine
        .create_directory_managed(
            Some(test_volume_id(&id)),
            cmdr_operations::testing::app_path_of(Path::new(IN_VIEW)),
            "new".to_string(),
            Initiator::User,
        )
        .await;
    assert!(refused_read_only(&folder), "{folder:?}");
    assert!(!inner.exists(&ap(&format!("{IN_VIEW}/new"))).await);
}
