//! The link policy's backstop for a repeated node the server calls a folder.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::app_path::{AppPath, AppPathBuf};
use crate::entry::{FileEntry, ListedNode};
use crate::file_identity::FileId;
use crate::volume::descent::MAX_WALK_DEPTH;
use crate::volume::link_walk::{Descending, RootLinks, descend_into, walk_root};
use crate::volume::{BackendKind, EntryKind, ListingProgress, Volume, VolumeError};

/// A share whose every folder answers the same node id while its stat calls
/// each one a folder: a loop presented as a directory (older Samba's `loop ->
/// ..`), or a server whose ids can't be trusted.
struct RepeatingNodeShare;

impl Volume for RepeatingNodeShare {
    fn name(&self) -> &str {
        "Share"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Smb
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Ok(FileEntry::test_row("d", path.as_str(), true, false)) })
    }
    fn entry_kind<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(EntryKind::Directory) })
    }
    fn reached_node<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        Box::pin(async { Some(FileId::from_stored(1, 7)) })
    }
}

/// The walk goes on past the repeat, since a real folder is never dropped on a
/// guess, but no further than the depth backstop: bounded, ❌ never on to the
/// path limit.
#[tokio::test]
async fn a_repeated_node_the_server_calls_a_folder_stops_at_the_depth_backstop() {
    let share = RepeatingNodeShare;
    let root = AppPath::from_normalized("/top").expect("a canonical path").to_owned();
    let mut here = walk_root(&share, &root).await;
    let mut root_links = RootLinks::default();
    let mut text = root.as_str().to_owned();
    let mut levels = 0;
    let stopped = loop {
        text.push_str("/d");
        let child = AppPath::from_normalized(&text).expect("a canonical path").to_owned();
        match descend_into(&share, &child, false, None, &here, &root, &mut root_links).await {
            Ok(Descending::Into(next)) => {
                here = next;
                levels += 1;
                assert!(levels <= MAX_WALK_DEPTH, "the walk went past the backstop");
            }
            Ok(Descending::LoopsBack) => panic!("the server says it's a folder, so it isn't left out"),
            Err(e) => break e,
        }
    };

    assert_eq!(levels, MAX_WALK_DEPTH, "walked to the backstop, and no further");
    assert!(
        matches!(stopped, VolumeError::IoError { raw_os_error, .. } if raw_os_error == crate::os_error::OsErrorClass::LinkLoop.host_code()),
        "stopped with the link-loop error, got {stopped:?}"
    );
}

/// A share that counts `reached_node` round trips: the walk root `/top` is node
/// 1, the volume's root 2, every other folder 100. `…/loop` is a link the listing doesn't mark
/// (Samba), which `entry_kind` calls one.
#[derive(Default)]
struct CountingShare {
    reached: AtomicUsize,
}

impl Volume for CountingShare {
    fn name(&self) -> &str {
        "Share"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Smb
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Ok(FileEntry::test_row("d", path.as_str(), true, false)) })
    }
    fn entry_kind<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<EntryKind, VolumeError>> + Send + 'a>> {
        let kind = if path.as_str().ends_with("/loop") {
            EntryKind::Symlink
        } else {
            EntryKind::Directory
        };
        Box::pin(async move { Ok(kind) })
    }
    fn reached_node<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<FileId>> + Send + 'a>> {
        self.reached.fetch_add(1, Ordering::Relaxed);
        let node = match path.as_str() {
            "/" => 2,
            "/top" => 1,
            _ => 100,
        };
        Box::pin(async move { Some(FileId::from_stored(9, node)) })
    }
}

fn at(text: &str) -> AppPathBuf {
    AppPath::from_normalized(text).expect("a canonical path").to_owned()
}

/// Asks `descend_into` about `child` below the walk root `/top`, and how many
/// `reached_node` round trips that took.
async fn descend(child: &str, marked_link: bool, listed: Option<ListedNode>) -> (Descending, usize) {
    let share = CountingShare::default();
    let root = at("/top");
    let here = walk_root(&share, &root).await;
    let before = share.reached.load(Ordering::Relaxed);
    let descending = descend_into(
        &share,
        &at(child),
        marked_link,
        listed,
        &here,
        &root,
        &mut RootLinks::default(),
    )
    .await
    .expect("a folder the walk may decide on");
    (descending, share.reached.load(Ordering::Relaxed) - before)
}

#[tokio::test]
async fn a_folder_whose_row_names_its_node_costs_no_round_trip() {
    let (descending, round_trips) = descend("/top/d", false, Some(ListedNode::InFolder(5))).await;
    assert!(matches!(descending, Descending::Into(_)));
    assert_eq!(round_trips, 0, "the node comes off the row (#1544)");
}

#[tokio::test]
async fn a_loop_its_row_names_is_caught_on_the_first_lap_with_no_round_trip() {
    // The row names the walk root's own node: a link back up, listed as a folder.
    let (descending, round_trips) = descend("/top/loop", false, Some(ListedNode::InFolder(1))).await;
    assert!(matches!(descending, Descending::LoopsBack));
    assert_eq!(round_trips, 0);
}

#[tokio::test]
async fn a_marked_link_asks_where_it_leads() {
    // A marked link's row names the link itself, never the folder it reaches.
    let (descending, round_trips) = descend("/top/link", true, Some(ListedNode::InFolder(5))).await;
    assert!(matches!(descending, Descending::Into(_)));
    assert_eq!(round_trips, 1);
}

#[tokio::test]
async fn a_row_with_no_node_asks_where_it_leads() {
    let (_, round_trips) = descend("/top/d", false, None).await;
    assert_eq!(round_trips, 1);
}

/// A server that names no nodes but says where a path really is (SFTP): `/top/d/up` leads to
/// `/top`, `/top/d/aside` to a folder elsewhere. Counts the questions.
#[derive(Default)]
struct PathsOnlyServer {
    resolved: AtomicUsize,
}

impl Volume for PathsOnlyServer {
    fn name(&self) -> &str {
        "Server"
    }
    fn root(&self) -> &AppPath {
        AppPath::from_normalized("/").expect("a canonical literal")
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Sftp
    }
    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Ok(FileEntry::test_row("d", path.as_str(), true, false)) })
    }
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Option<AppPathBuf>> + Send + 'a>> {
        self.resolved.fetch_add(1, Ordering::Relaxed);
        let real = match path.as_str() {
            "/top/d/up" => at("/top"),
            "/top/d/aside" => at("/top/elsewhere"),
            _ => path.to_owned(),
        };
        Box::pin(async move { Some(real) })
    }
}

/// With no node to compare, a link back up its own path is told by where it leads, on the first
/// lap (a mirror cleared the only copy of a file for one, #2224). A link elsewhere is followed,
/// and a plain folder asks nothing.
#[tokio::test]
async fn a_server_that_names_no_nodes_is_asked_where_a_link_leads() {
    for (child, marked_link, loops_back, questions) in [
        ("/top/d/up", true, true, 2),
        ("/top/d/aside", true, false, 2),
        ("/top/d/sub", false, false, 0),
    ] {
        let server = PathsOnlyServer::default();
        let root = at("/top");
        let here = walk_root(&server, &root).await;
        let descending = descend_into(
            &server,
            &at(child),
            marked_link,
            None,
            &here,
            &root,
            &mut RootLinks::default(),
        )
        .await
        .expect("a folder the walk may decide on");
        assert_eq!(matches!(descending, Descending::LoopsBack), loops_back, "{child}");
        assert_eq!(server.resolved.load(Ordering::Relaxed), questions, "{child}");
    }
}
