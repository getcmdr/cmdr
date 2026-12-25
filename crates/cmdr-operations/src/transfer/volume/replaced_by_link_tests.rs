//! A link never overwrites what it leads to (#2436), through the volume engines: inside one server
//! that reads its links out, one that only says where a path really is, one that only names nodes,
//! and the local disk behind a volume.

use std::path::Path;

use super::super::super::conflict_responder_test_support::ConflictResponderSink;
use super::super::copy::copy_volumes_with_progress;
use super::super::move_cross::move_volumes_with_progress;
use super::super::move_same::move_within_same_volume_with_progress;
use super::super::rename_merge_test_support::{local_volume, local_volume_at, make_state, mkdir, read, write_file};
use super::*;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, SkipReasonCount, VolumeCopyConfig, WriteCompleteEvent};
use crate::wire_paths::os_key_under;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::skip_without_symlinks;
use cmdr_fs::volume::{BackendKind, InMemoryVolume, VolumeError};
use cmdr_operation_log::types::SkipReason;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

const THE_ONLY_COPY: &[u8] = b"the only copy";

fn config() -> VolumeCopyConfig {
    VolumeCopyConfig {
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

fn path(text: &str) -> &AppPath {
    AppPath::from_normalized(text).expect("a canonical path")
}

fn at(text: &str) -> AppPathBuf {
    path(text).to_owned()
}

/// Moves `source` into `into` on `volume`, every question answered Overwrite.
async fn overwrite_by_move(volume: Arc<dyn Volume>, source: AppPathBuf, into: AppPathBuf) -> WriteCompleteEvent {
    let engine = TestOperations::new();
    let state = make_state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
    let sink = Arc::clone(&events);
    move_within_same_volume_with_progress(sink, "op-link", &state, volume, &[source], &into, &config())
        .await
        .expect("the move ran");
    let complete = events.inner.complete.lock_ignore_poison();
    complete.first().expect("it completed").clone()
}

/// A move that renames counts its selected items, so a skip in a folder shows in the reasons alone.
fn assert_kept(complete: &WriteCompleteEvent, reason: SkipReason, what: &str) {
    assert_eq!(complete.skip_reasons, [SkipReasonCount { reason, count: 1 }], "{what}");
}

/// A server with the report's two albums: `/backup/Album` holds a file and a folder.
async fn server() -> Arc<InMemoryVolume> {
    let server = InMemoryVolume::new("server").with_space_info(1_000_000, 900_000);
    let server = Arc::new(server.with_links());
    for folder in [
        "/laptop",
        "/laptop/Album",
        "/backup",
        "/backup/Album",
        "/backup/Album/trip",
    ] {
        server.create_directory(path(folder)).await.unwrap();
    }
    for file in ["/backup/Album/photo.jpg", "/backup/Album/trip/day.jpg"] {
        server.create_file(path(file), THE_ONLY_COPY).await.unwrap();
    }
    server.create_file(path("/elsewhere.jpg"), b"elsewhere").await.unwrap();
    server
}

async fn holds(server: &InMemoryVolume, file: &str) -> bool {
    server.read_link_target(path(file)).await.ok() == Some(None) && server.exists(path(file)).await
}

/// Inside a server, the link selected or in a folder: full, relative, in other capitals, through
/// another link, and to the folder around it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_inside_a_server_keeps_what_the_link_leads_to() {
    for (name, target) in [
        ("photo.jpg", "/backup/Album/photo.jpg"),
        ("photo.jpg", "../../backup/Album/photo.jpg"),
        ("photo.jpg", "/backup/Album/PHOTO.jpg"),
        ("photo.jpg", "/shortcut"),
        ("photo.jpg", "/backup"),
        ("trip", "/backup/Album/trip"),
        ("trip", "../../backup/Album/trip/day.jpg"),
        ("trip", "/drive/Album/trip"),
    ] {
        for selected in [true, false] {
            let what = format!("{name} to {target}, selected: {selected}");
            let server = server().await;
            server.plant_symlink(Path::new("/shortcut"), Path::new("/backup/Album/photo.jpg"));
            server.plant_symlink(Path::new("/drive"), Path::new("backup"));
            let link = format!("/laptop/Album/{name}");
            server.plant_symlink(Path::new(&link), Path::new(target));
            let (source, into) = if selected {
                (at(&link), at("/backup/Album"))
            } else {
                (at("/laptop/Album"), at("/backup"))
            };

            let complete = overwrite_by_move(Arc::clone(&server) as Arc<dyn Volume>, source, into).await;

            assert!(holds(&server, "/backup/Album/photo.jpg").await, "{what}");
            assert!(holds(&server, "/backup/Album/trip/day.jpg").await, "{what}");
            let link_stays = server.read_link_target(path(&link)).await;
            assert_eq!(link_stays.unwrap(), Some(PathBuf::from(target)), "{what}");
            assert_eq!(complete.files_skipped, usize::from(selected), "{what}");
            assert_kept(&complete, SkipReason::LinkToDestination, &what);
        }
    }
}

/// One that leads elsewhere, nowhere, or around in a circle replaces, as the person said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_inside_a_server_still_replaces_with_an_unrelated_link() {
    for target in [
        "/elsewhere.jpg",
        "../../elsewhere.jpg",
        "/gone.jpg",
        "photo.jpg",
        "/backup/Album/trip",
    ] {
        let server = server().await;
        let link = "/laptop/Album/photo.jpg";
        server.plant_symlink(Path::new(link), Path::new(target));
        let volume = Arc::clone(&server) as Arc<dyn Volume>;
        let complete = overwrite_by_move(volume, at(link), at("/backup/Album")).await;
        let landed = server.read_link_target(path("/backup/Album/photo.jpg")).await;
        assert_eq!(landed.unwrap(), Some(PathBuf::from(target)));
        assert_eq!((complete.files_skipped, complete.skip_reasons), (0, vec![]), "{target}");
        assert!(!server.exists(path(link)).await, "{target}");
    }
}

/// What a server says about its links, over a real disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Says {
    /// Where a path really is, and what a link holds (SFTP).
    Where,
    /// Where the link leads, and not where the folder it lands in really is.
    WhereForTheLink,
    /// Which node a path reaches, and nothing else (NFS).
    Nodes,
    /// A link's own node, as one to follow (SMB).
    ItsOwnNode,
    Nothing,
}

struct Server {
    inner: Arc<dyn Volume>,
    says: Says,
}

crate::forward_volume_methods!(impl Volume for Server, inner => every_other_method {
    fn backend_kind(&self) -> BackendKind {
        match self.says {
            Says::ItsOwnNode => BackendKind::Smb,
            _ => BackendKind::Nfs,
        }
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }
    fn read_link_target<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<Option<PathBuf>, VolumeError>> + Send + 'a>> {
        match self.says {
            Says::Where => self.inner.read_link_target(path),
            _ => Box::pin(async { Err(VolumeError::NotSupported) }),
        }
    }
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<AppPathBuf>> + Send + 'a>> {
        match self.says {
            Says::Where => self.inner.resolved_path(path),
            Says::WhereForTheLink if path.names().any(|name| name == "photo.jpg") => self.inner.resolved_path(path),
            _ => Box::pin(async { None }),
        }
    }
    fn reached_node<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        match self.says {
            Says::Nodes => self.inner.reached_node(path),
            Says::ItsOwnNode => Box::pin(async {
                let own = self.inner.local_path().and_then(|root| os_key_under(&root, path));
                own.and_then(|own| FileId::at(&own, Follow::NotLinks))
            }),
            _ => Box::pin(async { None }),
        }
    }
});

/// Each server answers with what it has, and one that has nothing keeps both. A node can't say that
/// a link leads into a folder, so that keeps both too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_server_is_asked_what_it_can_say() {
    if skip_without_symlinks() {
        return;
    }
    let lost = Some(SkipReason::LinkToDestination);
    let unsure = Some(SkipReason::UnverifiablePrecondition);
    for (name, target, says, expected) in [
        ("photo.jpg", "backup/Album/photo.jpg", Says::Where, lost),
        ("photo.jpg", "backup/Album/photo.jpg", Says::Nodes, lost),
        ("photo.jpg", "backup/Album/photo.jpg", Says::Nothing, unsure),
        ("photo.jpg", "backup/Album/photo.jpg", Says::ItsOwnNode, unsure),
        ("photo.jpg", "backup", Says::Where, lost),
        ("photo.jpg", "backup", Says::Nodes, lost),
        ("trip", "backup/Album/trip", Says::Where, lost),
        ("trip", "backup/Album/trip", Says::Nodes, lost),
        ("trip", "backup/Album/trip/day.jpg", Says::Where, lost),
        ("trip", "backup/Album/trip/day.jpg", Says::Nodes, unsure),
        ("photo.jpg", "elsewhere.jpg", Says::Where, None),
        ("photo.jpg", "elsewhere.jpg", Says::Nodes, None),
        ("photo.jpg", "elsewhere.jpg", Says::WhereForTheLink, unsure),
        ("photo.jpg", "laptop", Says::Nodes, None),
        ("photo.jpg", "elsewhere.jpg", Says::Nothing, unsure),
        ("photo.jpg", "gone.jpg", Says::Where, None),
    ] {
        let what = format!("{name} to {target}, a server that says {says:?}");
        // At its real path, as a server's root is: macOS reaches its temp folder through a link.
        let (reached, _dir) = local_volume();
        let real = reached.resolved_path(reached.root()).await.expect("it's there");
        let root = &real.to_native().expect("a local path");
        let inner = local_volume_at(root);
        write_file(root, "backup/Album/photo.jpg", THE_ONLY_COPY);
        write_file(root, "backup/Album/trip/day.jpg", THE_ONLY_COPY);
        write_file(root, "elsewhere.jpg", b"elsewhere");
        mkdir(root, "laptop/Album");
        let link = root.join("laptop/Album").join(name);
        // Relative, as a server's own links read on every host.
        let up: PathBuf = ["..", ".."].into_iter().chain(target.split('/')).collect();
        cmdr_fs::testing::symlink(up, &link).unwrap();
        let volume: Arc<dyn Volume> = Arc::new(Server { inner, says });
        let source = crate::testing::under_root(&*volume, "laptop/Album");
        let into = crate::testing::under_root(&*volume, "backup");

        let complete = overwrite_by_move(volume, source, into).await;

        match expected {
            Some(reason) => {
                assert_eq!(read(root, "backup/Album/photo.jpg"), THE_ONLY_COPY, "{what}");
                assert_eq!(read(root, "backup/Album/trip/day.jpg"), THE_ONLY_COPY, "{what}");
                assert!(link.is_symlink(), "{what}: the link stays");
                assert_kept(&complete, reason, &what);
            }
            None => {
                assert!(root.join("backup/Album").join(name).is_symlink(), "{what}");
                assert_eq!(complete.files_skipped, 0, "{what}");
            }
        }
    }
}

/// Two volumes over one disk, as two of its folders open: a copy carries the link, so it's asked
/// there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_between_two_volumes_of_one_disk_keeps_what_the_link_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let (laptop, laptop_dir) = local_volume();
    let (backup, backup_dir) = local_volume();
    write_file(backup_dir.path(), "Album/photo.jpg", THE_ONLY_COPY);
    mkdir(laptop_dir.path(), "Album");
    let file = backup_dir.path().join("Album/photo.jpg");
    cmdr_fs::testing::symlink(&file, laptop_dir.path().join("Album/photo.jpg")).unwrap();

    let engine = TestOperations::new();
    let state = make_state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));
    let sources = [crate::testing::under_root(&*laptop, "Album")];
    let into = crate::testing::under_root(&*backup, "");
    copy_volumes_with_progress(
        events.clone(),
        "op-link",
        &state,
        laptop,
        &sources,
        backup,
        &into,
        &config(),
    )
    .await
    .unwrap_or_else(|e| panic!("{:?}", e.error));

    assert!(!file.is_symlink());
    assert_eq!(read(backup_dir.path(), "Album/photo.jpg"), THE_ONLY_COPY);
    let complete = events.inner.complete.lock_ignore_poison();
    assert_kept(
        complete.first().expect("it completed"),
        SkipReason::LinkToDestination,
        "copy",
    );
}

/// A link on one server says nothing about another, however its target reads.
#[tokio::test]
async fn a_link_to_the_same_path_on_another_server_asks_nothing() {
    let (one, other) = (server().await, server().await);
    one.plant_symlink(
        Path::new("/laptop/Album/photo.jpg"),
        Path::new("/backup/Album/photo.jpg"),
    );
    let engine = TestOperations::new();
    let state = make_state(&engine);
    let (one, other) = (one as Arc<dyn Volume>, other as Arc<dyn Volume>);
    let link = (&one, path("/laptop/Album/photo.jpg"), None);
    let kept = overwrite_keeps_both(&state, link, (&other, path("/backup/Album/photo.jpg"))).await;
    assert_eq!(kept.unwrap(), None);
}

/// Copies or moves `sources` of `from` into the root of `to`, every question answered Overwrite.
async fn overwrite_across(
    is_move: bool,
    (from, sources): (Arc<dyn Volume>, &[AppPathBuf]),
    to: Arc<dyn Volume>,
) -> WriteCompleteEvent {
    let engine = TestOperations::new();
    let state = make_state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, true));
    let sink = events.clone();
    let into = crate::testing::under_root(&*to, "");
    if is_move {
        move_volumes_with_progress(sink, "op-link", &state, from, sources, to, &into, &config()).await
    } else {
        copy_volumes_with_progress(sink, "op-link", &state, from, sources, to, &into, &config()).await
    }
    .unwrap_or_else(|e| panic!("{:?}", e.error));
    let complete = events.inner.complete.lock_ignore_poison();
    complete.first().expect("it completed").clone()
}

/// A server whose `/Album` holds links named `names`, each with the target `target` gives it.
async fn server_with_links(names: &[&str], target: impl Fn(&str) -> PathBuf) -> Arc<InMemoryVolume> {
    let server = InMemoryVolume::new("server").with_space_info(1_000_000, 900_000);
    let server = Arc::new(server.with_links());
    server.create_directory(path("/Album")).await.unwrap();
    for name in names {
        server.plant_symlink(&Path::new("/Album").join(name), &target(name));
    }
    server
}

/// A link from somewhere else (a backup, another server) is read where it lands: one that would
/// lead to itself there keeps the file, in a folder, picked alone, and picked among many.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copied_link_that_would_lead_to_itself_where_it_lands_keeps_the_file() {
    if skip_without_symlinks() {
        return;
    }
    let names = ["a.jpg", "b.jpg", "c.jpg", "d.jpg"];
    for full in [true, false] {
        for picked in [0, 1, 4] {
            let what = format!("full: {full}, links picked: {picked}");
            let (disk, dir) = local_volume();
            let under = if picked == 0 { "Album/" } else { "" };
            for name in names {
                write_file(dir.path(), &format!("{under}{name}"), THE_ONLY_COPY);
            }
            write_file(dir.path(), "elsewhere.jpg", b"elsewhere");
            let folder = dir.path().file_name().unwrap().to_owned();
            // `d.jpg` leads elsewhere, so it replaces.
            let target = |name: &str| match (name, full) {
                ("d.jpg", _) => dir.path().join("elsewhere.jpg"),
                (_, true) => dir.path().join(format!("{under}{name}")),
                (_, false) if picked == 0 => ["..", "Album", name].iter().collect(),
                (_, false) => Path::new("..").join(&folder).join(name),
            };
            let server = server_with_links(&names, target).await;
            let sources: Vec<AppPathBuf> = match picked {
                0 => vec![at("/Album")],
                _ => names[4 - picked..]
                    .iter()
                    .map(|name| at(&format!("/Album/{name}")))
                    .collect(),
            };
            let sources = if picked == 1 { vec![at("/Album/a.jpg")] } else { sources };

            let complete = overwrite_across(false, (server, &sources), disk).await;

            for name in ["a.jpg", "b.jpg", "c.jpg"] {
                let file = dir.path().join(format!("{under}{name}"));
                assert!(!file.is_symlink(), "{what}: {name}");
                assert_eq!(std::fs::read(&file).unwrap(), THE_ONLY_COPY, "{what}: {name}");
            }
            let replaced = dir.path().join(format!("{under}d.jpg"));
            assert_eq!(replaced.is_symlink(), picked != 1, "{what}: the other one replaces");
            let kept = if picked == 1 { 1 } else { 3 };
            let reason = SkipReason::LinkToDestination;
            assert_eq!(complete.files_skipped, kept, "{what}");
            assert_eq!(
                complete.skip_reasons,
                [SkipReasonCount { reason, count: kept }],
                "{what}"
            );
        }
    }
}

/// A move follows a link to another volume, so what lands is a file, and where the link's text
/// would lead on this side says nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_link_that_lands_as_its_file_still_replaces() {
    if skip_without_symlinks() {
        return;
    }
    let (disk, dir) = local_volume();
    write_file(dir.path(), "Album/photo.jpg", b"old");
    let folder = dir.path().file_name().unwrap().to_str().unwrap();
    // `/Album/photo.jpg` leads to a file of the server's own, by words that name the old one here.
    let server = server_with_links(&["photo.jpg"], |_| {
        ["..", "..", folder, "Album", "photo.jpg"].iter().collect()
    })
    .await;
    for holds_it in [format!("/{folder}"), format!("/{folder}/Album")] {
        server.create_directory(path(&holds_it)).await.unwrap();
    }
    let real = format!("/{folder}/Album/photo.jpg");
    server.create_file(path(&real), b"new").await.unwrap();
    let complete = overwrite_across(true, (server, &[at("/Album")]), disk).await;
    let landed = dir.path().join("Album/photo.jpg");
    assert!(!landed.is_symlink());
    // What this server's double hands out for a link's bytes, which is none.
    assert_ne!(std::fs::read(landed).unwrap(), b"old");
    assert_eq!((complete.files_skipped, complete.skip_reasons), (0, vec![]));
}
