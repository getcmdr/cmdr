//! An agent's copy never dereferences a link inside a tree, on any route the volume engine takes
//! (#1993 M8b1): the walk decides per ENTRY, from the entry's own type, whether the link lands as
//! a link or stays at the source, counted `link` (`merge.rs`). A link the copy can't land as a link
//! (a source with no way to read its target, a destination whose proof fails, a copy inside one
//! volume, a share that lists a link as what it points to) used to be walked THROUGH: the bytes
//! it points at (`~/.ssh`, a profile) landed under the link's own name, which no rule protects.
//!
//! The source is a real folder behind a wrapper that answers the way each backend does, so the
//! links are real and following one really reads its target. A person's copy of the same tree is
//! the control: unchanged.

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{test_volume_id, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_local::LocalVolume;
use cmdr_operation_log::types::Initiator;
use tempfile::TempDir;

use crate::event_sinks::CollectorEventSink;
use crate::host::{Grounds, OperationEventSink, ProtectedEntries};
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, SkipCause, SkippedItems, StartAnswers, VolumeCopyConfig};

const WAIT: Duration = Duration::from_secs(10);

/// Protects nothing by name, so every left-out entry in these cells is a link.
struct ProtectsNothing;

impl ProtectedEntries for ProtectsNothing {
    fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }
    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        Grounds::NONE
    }
}

/// A local disk behind a backend that lists links and can't read a link's target: NFS, ADB, a
/// git portal, an archive.
mod no_target_seam {
    use super::*;
    use cmdr_fs::volume::{BackendKind, VolumeError};
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;

    pub(super) struct NoTargetSeam {
        pub(super) inner: Arc<LocalVolume>,
    }

    crate::forward_volume_methods!(impl Volume for NoTargetSeam, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<AppPathBuf> {
            None
        }
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Nfs
        }
        fn can_hold_links(&self) -> bool {
            false
        }
        fn read_link_target<'a>(
            &'a self,
            _path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
            Box::pin(async { Err(VolumeError::NotSupported) })
        }
    });
}

/// A local disk behind a server backend that lists and reads links (SFTP).
mod reads_links {
    use super::*;
    use cmdr_fs::volume::BackendKind;

    pub(super) struct ReadsLinks {
        pub(super) inner: Arc<LocalVolume>,
    }

    crate::forward_volume_methods!(impl Volume for ReadsLinks, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<AppPathBuf> {
            None
        }
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Sftp
        }
    });
}

/// A local disk listed the way a Samba share lists it: a link reads as what it points to, a folder
/// or a file, and only a stat (`entry_kind`, Samba 4.23+) names it. Its target can't be read.
mod samba_like {
    use super::*;
    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::volume::{BackendKind, ListingProgress, VolumeError};
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;

    pub(super) struct SambaLike {
        pub(super) inner: Arc<LocalVolume>,
    }

    impl SambaLike {
        async fn listed(&self, path: &AppPath) -> Result<Vec<FileEntry>, VolumeError> {
            let mut entries = self.inner.list_directory(path, None).await?;
            for entry in &mut entries {
                if entry.is_symlink {
                    // Samba serves what the link points at: a folder's kind, a file's size.
                    let reached = self.inner.get_metadata(&listed(entry)).await?;
                    entry.is_symlink = false;
                    entry.is_directory = reached.is_directory;
                    entry.size = reached.size;
                }
            }
            Ok(entries)
        }
    }

    crate::forward_volume_methods!(impl Volume for SambaLike, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn local_path(&self) -> Option<AppPathBuf> {
            None
        }
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Smb
        }
        fn can_hold_links(&self) -> bool {
            false
        }
        fn read_link_target<'a>(
            &'a self,
            _path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
            Box::pin(async { Err(VolumeError::NotSupported) })
        }
        fn list_directory<'a>(
            &'a self,
            path: &'a AppPath,
            _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
            Box::pin(self.listed(path))
        }
        fn list_directory_as_source<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
            Box::pin(self.listed(path))
        }
        /// The stat names the link, as Samba 4.23's does; one named `unstattable` won't answer.
        fn entry_kind<'a>(
            &'a self,
            path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<cmdr_fs::volume::EntryKind, VolumeError>> + Send + 'a>> {
            Box::pin(async move {
                if path.wire().ends_with("/unstattable") {
                    return Err(VolumeError::IoError {
                        message: "the server didn't answer".into(),
                        raw_os_error: None,
                    });
                }
                self.inner.entry_kind(path).await
            })
        }
    });
}

fn listed(entry: &cmdr_fs::entry::FileEntry) -> AppPathBuf {
    super::listed_name::listed_path(entry)
        .expect("a listed path")
        .into_owned()
}

/// `outside/keys/id_ed25519` (the bytes no copy may carry) and `src/proj/` holding `plain.txt`,
/// `keys -> outside/keys` (a link to a folder), and `key.txt -> outside/keys/id_ed25519` (a link
/// to a file).
fn tree() -> TempDir {
    let dir = TempDir::new().expect("a scratch folder");
    let root = dir.path();
    std::fs::create_dir_all(root.join("outside/keys")).expect("the keys folder");
    std::fs::write(root.join("outside/keys/id_ed25519"), b"PRIVATE").expect("a key");
    std::fs::create_dir_all(root.join("src/proj")).expect("the project");
    std::fs::write(root.join("src/proj/plain.txt"), b"plain").expect("a plain file");
    cmdr_fs::testing::symlink(root.join("outside/keys"), root.join("src/proj/keys")).expect("a folder link");
    cmdr_fs::testing::symlink(root.join("outside/keys/id_ed25519"), root.join("src/proj/key.txt"))
        .expect("a file link");
    dir
}

fn local(dir: &TempDir) -> Arc<LocalVolume> {
    Arc::new(LocalVolume::local_folder(
        "Src",
        dir.path().to_path_buf(),
        crate::host::testing::pane_order_host(),
    ))
}

fn engine() -> TestOperations {
    TestOperations::with(|builder| builder.protected_entries(Arc::new(ProtectsNothing)))
}

fn agent() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Stop,
        answers: Some(StartAnswers::skipping_clashes()),
        ..VolumeCopyConfig::default()
    }
}

fn person() -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Skip,
        ..VolumeCopyConfig::default()
    }
}

/// Copies `src/proj` from `source` into `dest_dir` on `dest`, both registered on `engine`, and
/// waits for it to settle cleanly.
async fn copy_proj(
    engine: &TestOperations,
    source: Arc<dyn Volume>,
    dest: Arc<dyn Volume>,
    dest_dir: &str,
    config: VolumeCopyConfig,
) -> Option<SkippedItems> {
    engine.volumes().register(&test_volume_id("src"), Arc::clone(&source));
    if !Arc::ptr_eq(&source, &dest) {
        engine.volumes().register(&test_volume_id("dest"), Arc::clone(&dest));
    }
    let dest_id = if Arc::ptr_eq(&source, &dest) { "src" } else { "dest" };
    let collector = Arc::new(CollectorEventSink::new());
    engine
        .start_volume_copy(
            collector.clone() as Arc<dyn OperationEventSink>,
            test_volume_id("src"),
            vec![crate::testing::under_root(&*source, "src/proj")],
            test_volume_id(dest_id),
            dest_dir.to_string(),
            config,
            Initiator::AiClient,
            None,
        )
        .await
        .expect("the copy starts");
    wait_until_async(WAIT, "the copy to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        collector.errors.lock_ignore_poison().is_empty(),
        "{:?}",
        collector.errors.lock_ignore_poison()
    );
    collector.settled.lock_ignore_poison()[0].skipped.clone()
}

fn links_left(skipped: &SkippedItems) -> Vec<String> {
    let mut names: Vec<String> = skipped
        .items
        .iter()
        .filter(|item| item.reason == SkipCause::Link)
        .filter_map(|item| item.path.rsplit('/').next().map(str::to_string))
        .collect();
    names.sort();
    names
}

async fn in_memory_dest(dest: InMemoryVolume) -> Arc<InMemoryVolume> {
    let dest = Arc::new(dest);
    dest.create_directory(&crate::testing::app_path_buf("/out"))
        .await
        .expect("a destination");
    dest
}

async fn landed(dest: &InMemoryVolume, path: &str) -> bool {
    dest.exists(&crate::testing::app_path_buf(path)).await
}

/// ❌ Nothing the links point at landed, and the plain file did.
async fn assert_no_link_followed(dest: &InMemoryVolume) {
    assert!(landed(dest, "/out/proj/plain.txt").await, "the plain file still lands");
    assert!(
        !landed(dest, "/out/proj/keys/id_ed25519").await,
        "❌ a folder link's target never lands under the link's name"
    );
    assert!(!landed(dest, "/out/proj/key.txt").await, "❌ nor a file link's bytes");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_cant_read_a_link_target_leaves_the_link_out() {
    let dir = tree();
    let engine = engine();
    let source: Arc<dyn Volume> = Arc::new(no_target_seam::NoTargetSeam { inner: local(&dir) });
    let dest = in_memory_dest(InMemoryVolume::new("Dest").with_links()).await;

    let skipped = copy_proj(&engine, source, dest.clone(), "/out", agent())
        .await
        .expect("a skip list");

    assert_no_link_followed(&dest).await;
    assert_eq!(links_left(&skipped), vec!["key.txt", "keys"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_destination_whose_link_proof_fails_leaves_the_link_out() {
    let dir = tree();
    let engine = engine();
    let source: Arc<dyn Volume> = Arc::new(reads_links::ReadsLinks { inner: local(&dir) });
    let dest = in_memory_dest(InMemoryVolume::new("Dest").with_links_refused()).await;

    let skipped = copy_proj(&engine, source, dest.clone(), "/out", agent())
        .await
        .expect("a skip list");

    assert_no_link_followed(&dest).await;
    assert_eq!(links_left(&skipped), vec!["key.txt", "keys"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_inside_one_volume_leaves_the_link_out() {
    let dir = tree();
    std::fs::create_dir_all(dir.path().join("out")).expect("a destination");
    let engine = engine();
    let volume: Arc<dyn Volume> = Arc::new(reads_links::ReadsLinks { inner: local(&dir) });
    let out = crate::testing::under_root(&*volume, "out");

    let skipped = copy_proj(&engine, Arc::clone(&volume), volume, out.as_str(), agent())
        .await
        .expect("a skip list");

    let landed = dir.path().join("out/proj");
    assert!(landed.join("plain.txt").exists(), "the plain file still lands");
    assert!(
        !landed.join("keys/id_ed25519").exists(),
        "❌ a folder link's target never lands under the link's name"
    );
    assert_eq!(links_left(&skipped), vec!["key.txt", "keys"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_that_lists_a_link_as_its_target_leaves_the_link_out() {
    let dir = tree();
    let engine = engine();
    let source: Arc<dyn Volume> = Arc::new(samba_like::SambaLike { inner: local(&dir) });
    let dest = in_memory_dest(InMemoryVolume::new("Dest").with_links()).await;

    let skipped = copy_proj(&engine, source, dest.clone(), "/out", agent())
        .await
        .expect("a skip list");

    assert_no_link_followed(&dest).await;
    assert_eq!(links_left(&skipped), vec!["key.txt", "keys"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_copy_from_the_same_share_is_unchanged() {
    let dir = tree();
    let engine = engine();
    let source: Arc<dyn Volume> = Arc::new(samba_like::SambaLike { inner: local(&dir) });
    let dest = in_memory_dest(InMemoryVolume::new("Dest").with_links()).await;

    copy_proj(&engine, source, dest.clone(), "/out", person()).await;

    assert!(
        landed(&dest, "/out/proj/keys/id_ed25519").await,
        "a person's copy materializes the link, as before"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_entry_a_share_wont_stat_is_left_out_as_a_maybe_link_and_the_rest_copies() {
    // One entry's stat failing doesn't fail its whole folder: it can't be told from a link, so it
    // stays out (counted `link`), and its siblings still land.
    let dir = tree();
    std::fs::write(dir.path().join("src/proj/unstattable"), b"?").expect("an odd file");
    let engine = engine();
    let source: Arc<dyn Volume> = Arc::new(samba_like::SambaLike { inner: local(&dir) });
    let dest = in_memory_dest(InMemoryVolume::new("Dest").with_links()).await;

    let skipped = copy_proj(&engine, source, dest.clone(), "/out", agent())
        .await
        .expect("a skip list");

    assert_no_link_followed(&dest).await;
    assert!(!landed(&dest, "/out/proj/unstattable").await);
    assert_eq!(links_left(&skipped), vec!["key.txt", "keys", "unstattable"]);
}

/// ❗ A picked link that leads to a folder around the destination is refused before anything is
/// copied, wherever a transfer follows it: an agent's copy inside one server, and a move between two
/// volumes that show one disk. Followed, the walk found its own copies in there and copied them
/// again, until a name was too long (#2338). One that leads elsewhere is still followed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_link_around_the_destination_is_refused() {
    use crate::testing::under_root;
    use crate::transfer::volume::{copy_volumes_with_progress, move_volumes_with_progress};
    use crate::types::WriteOperationError;
    for moves in [false, true] {
        for (target, refused) in [("..", true), ("../to", true), ("../outside", false)] {
            let what = format!("moves: {moves}, {target}");
            let dir = TempDir::new().expect("a scratch folder");
            let root = dir.path();
            for folder in ["from", "to/deep", "outside"] {
                std::fs::create_dir_all(root.join(folder)).expect("a folder");
            }
            std::fs::write(root.join("outside/a.txt"), b"a").expect("a file");
            cmdr_fs::testing::symlink(target, root.join("from/link")).expect("a link");
            let source: Arc<dyn Volume> = match moves {
                true => local(&dir),
                false => Arc::new(reads_links::ReadsLinks { inner: local(&dir) }),
            };
            let dest = if moves {
                local(&dir) as Arc<dyn Volume>
            } else {
                Arc::clone(&source)
            };
            let config = if moves { person() } else { agent() };
            let engine = engine();
            let mut state = engine.new_operation_state(Duration::from_millis(50));
            state.answers = config.answers.clone();
            let state = Arc::new(state);
            let sources = [under_root(&*source, "from/link")];
            let into = under_root(&*dest, "to/deep");
            let id = cmdr_operation_log::types::OperationId::from_wire("around");
            let events = Arc::new(CollectorEventSink::new());

            let ended = if moves {
                move_volumes_with_progress(events, &id, &state, source, &sources, dest, &into, &config).await
            } else {
                copy_volumes_with_progress(events, &id, &state, source, &sources, dest, &into, &config).await
            };

            let landed = std::fs::read_dir(root.join("to/deep")).expect("listed").count();
            if refused {
                let error = ended.expect_err(&what).error;
                let inside = matches!(error, WriteOperationError::DestinationInsideSource { .. });
                assert!(inside, "{what}: {error:?}");
                assert_eq!(landed, 0, "{what}: nothing was copied");
            } else {
                assert!(ended.is_ok(), "{what}: {ended:?}");
                assert!(root.join("to/deep/link/a.txt").is_file(), "{what}");
            }
        }
    }
}
