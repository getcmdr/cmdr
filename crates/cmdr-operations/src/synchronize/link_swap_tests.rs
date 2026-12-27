//! A link and a folder that take each other's place within one volume (#2338), on this machine's
//! disk and on servers that know less: nothing goes that the link leads to, and an undo puts
//! everything back into its own folder, ❌ never through a link.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::testing::symlink;
use cmdr_fs::volume::{BackendKind, ListingProgress, NodeIdentity, RealPath, Volume, VolumeError, root_volume_id};
use cmdr_operation_log::types::Initiator;

use super::test_support::{Rig, both_on_this_machine, in_replacement, verdicts};
use super::{SyncDeleteHow, SyncSide, SyncStarted, SyncStep};
use crate::UndoReport;
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::types::ConflictResolution;
use crate::undo_test_support::{Journaled, Route};

use SyncSide::{Left, Right};

const DATED: &str = ".cmdr-sync/deleted/2026-12-27 120000";

/// The disk as an SFTP server shows it: it names no nodes.
struct Server {
    inner: Arc<dyn Volume>,
    /// Whether it says where a path leads. Some refuse the question.
    says_where: bool,
    /// How many seconds its clock is behind this computer's.
    behind: u64,
}

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

crate::forward_volume_methods!(impl Volume for Server, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }
    fn paths_are_os_visible(&self) -> bool {
        false
    }
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Sftp
    }
    fn node_identity<'a>(&'a self, _path: &'a AppPath) -> Answer<'a, Result<Option<NodeIdentity>, VolumeError>> {
        Box::pin(async { Ok(None) })
    }
    fn reached_node<'a>(&'a self, _path: &'a AppPath) -> Answer<'a, Option<FileId>> {
        Box::pin(async { None })
    }
    fn resolved_path<'a>(&'a self, path: &'a AppPath) -> Answer<'a, RealPath> {
        Box::pin(async move {
            match self.says_where {
                true => self.inner.resolved_path(path).await,
                false => RealPath::CantSay,
            }
        })
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move {
            let mut entries = self.inner.list_directory(path, on_progress).await?;
            for entry in &mut entries {
                entry.modified_at = entry.modified_at.map(|secs| secs - self.behind);
            }
            Ok(entries)
        })
    }
});

/// What holds both sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum On {
    Disk,
    Server { says_where: bool, behind: u64 },
}

const EVERYWHERE: [On; 3] = [
    On::Disk,
    On::Server {
        says_where: true,
        behind: 0,
    },
    On::Server {
        says_where: false,
        behind: 0,
    },
];

async fn rig_on(on: On) -> Rig {
    let mut rig = both_on_this_machine(false).await;
    if let On::Server { says_where, behind } = on {
        let server: Arc<dyn Volume> = Arc::new(Server {
            inner: Arc::clone(&rig.left),
            says_where,
            behind,
        });
        rig.engine.volumes().register(&root_volume_id(), Arc::clone(&server));
        rig.left = Arc::clone(&server);
        rig.right = server;
    }
    rig
}

fn aside() -> SyncDeleteHow {
    SyncDeleteHow::MoveAside {
        folder_rel_path: DATED.into(),
    }
}

/// `photos` on the left, copied into the place the steps before it empty.
async fn into_the_place(rig: &Rig) -> SyncStep {
    let mut step = in_replacement(rig.copy(Left, "photos", false).await, "photos");
    if let SyncStep::Copy { target, .. } = &mut step {
        *target = TargetExpectation::Absent;
    }
    step
}

/// The right's `photos/one.jpg` and its folder make room by `how` for the left's `photos`.
async fn folder_for_link(rig: &Rig, how: &SyncDeleteHow) -> Vec<SyncStep> {
    vec![
        in_replacement(rig.delete(Right, "photos/one.jpg", how.clone()).await, "photos"),
        in_replacement(rig.delete(Right, "photos", how.clone()).await, "photos"),
        into_the_place(rig).await,
    ]
}

async fn undo(rig: &Rig, started: &SyncStarted) -> UndoReport {
    rig.log.writer().flush_blocking().expect("the journal flushes");
    let events = Arc::new(CollectorEventSink::new());
    rig.engine
        .undo_operations(&started.part_operation_ids, Initiator::User, events as _)
        .await
}

fn bytes(rig: &Rig, side: SyncSide, rel: &str) -> Option<Vec<u8>> {
    std::fs::read(rig.native(side, rel)).ok()
}

/// Holds what a cell puts in the Trash, for its end to take out again.
#[cfg(target_os = "macos")]
fn trashes(rig: &Rig, rel: &str) -> crate::testing::TrashCleanup {
    crate::testing::TrashCleanup::of(&[&rig.native(Right, rel)])
}

/// ❗ A link that leads to the folder it would replace, into it, around it, or to itself leaves it
/// whole, however the link says so and however little the server does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_never_costs_the_folder_it_leads_to() {
    for on in EVERYWHERE {
        for target in [
            "<right>/photos",
            "<right>/photos/one.jpg",
            "../R/photos",
            "../R/photos/one.jpg",
            "../R",
            "..",
            ".",
            "photos",
            "../L/photos",
        ] {
            let rig = rig_on(on).await;
            rig.file(Right, "photos/one.jpg", b"the only copy").await;
            let held = match target.strip_prefix("<right>/") {
                Some(rel) => rig.native(Right, rel),
                None => PathBuf::from(target),
            };
            symlink(held, rig.native(Left, "photos")).expect("a link");

            let steps = folder_for_link(&rig, &SyncDeleteHow::Permanent).await;
            let (events, _) = rig.run(steps).await;

            assert_eq!(
                bytes(&rig, Right, "photos/one.jpg").as_deref(),
                Some(&b"the only copy"[..]),
                "{on:?}, {target}: {:?}",
                verdicts(&events)
            );
        }
    }
}

/// ❗ An Overwrite by a relative link that leads to the file it would replace keeps the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relative_link_never_overwrites_the_file_it_would_lead_to() {
    for on in EVERYWHERE {
        for target in ["x", "../R/x", "../R/../R/x", "sub/../x"] {
            let rig = rig_on(on).await;
            rig.mkdir(Left, "sub").await;
            rig.mkdir(Right, "sub").await;
            rig.file(Right, "x", b"the only copy").await;
            symlink(target, rig.native(Left, "x")).expect("a link");

            let (events, _) = rig.run(vec![rig.copy(Left, "x", true).await]).await;

            assert_eq!(
                bytes(&rig, Right, "x").as_deref(),
                Some(&b"the only copy"[..]),
                "{on:?}, {target}: {:?}",
                verdicts(&events)
            );
        }
    }
}

/// ❗ A folder in a link's place: what the link leads to is neither written nor removed through it,
/// by the run or by its undo, and the undo brings the link back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_replaces_a_link_and_an_undo_brings_the_link_back() {
    for on in EVERYWHERE {
        for how in [aside(), SyncDeleteHow::Trash] {
            if how == SyncDeleteHow::Trash && (on != On::Disk || !cfg!(target_os = "macos")) {
                continue;
            }
            let what = format!("{on:?}, {how:?}");
            let rig = rig_on(on).await;
            #[cfg(target_os = "macos")]
            let _trashed = trashes(&rig, "photos");
            rig.file(Left, "photos/one.jpg", b"new").await;
            rig.file(Right, "kept/one.jpg", b"behind the link").await;
            symlink("kept", rig.native(Right, "photos")).expect("a link");
            let steps = vec![
                in_replacement(rig.delete(Right, "photos", how).await, "photos"),
                into_the_place(&rig).await,
            ];

            let (events, started) = rig.run(steps).await;

            let said = verdicts(&events);
            assert!(
                std::fs::read_link(rig.native(Right, "photos")).is_err(),
                "{what}: {said:?}"
            );
            assert_eq!(
                bytes(&rig, Right, "photos/one.jpg").as_deref(),
                Some(&b"new"[..]),
                "{what}"
            );
            let undone = undo(&rig, &started).await;
            assert_eq!(
                std::fs::read_link(rig.native(Right, "photos")).ok(),
                Some(PathBuf::from("kept")),
                "{what}: {undone:?}"
            );
            assert_eq!(
                bytes(&rig, Right, "kept/one.jpg").as_deref(),
                Some(&b"behind the link"[..]),
                "{what}"
            );
            assert_eq!(
                bytes(&rig, Left, "photos/one.jpg").as_deref(),
                Some(&b"new"[..]),
                "{what}"
            );
        }
    }
}

/// ❗ Somebody's link in the place of a folder the run emptied, whatever its date says: one moved
/// there keeps an old date, and a server's clock may be behind. The file stays set aside.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_never_goes_home_through_a_link_put_there_since() {
    let slow_clock = On::Server {
        says_where: true,
        behind: 3_600,
    };
    for on in [On::Disk, EVERYWHERE[1], slow_clock] {
        for how in [aside(), SyncDeleteHow::Trash] {
            if how == SyncDeleteHow::Trash && (on != On::Disk || !cfg!(target_os = "macos")) {
                continue;
            }
            let rig = rig_on(on).await;
            #[cfg(target_os = "macos")]
            let _trashed = trashes(&rig, "photos/one.jpg");
            rig.file(Right, "photos/one.jpg", b"set aside").await;
            rig.mkdir(Left, "elsewhere").await;
            let link = rig.native(Left, "link");
            symlink(rig.native(Left, "elsewhere"), &link).expect("a link");
            date(&link, "202001010000");
            let steps = vec![
                rig.delete(Right, "photos/one.jpg", how.clone()).await,
                rig.delete(Right, "photos", how.clone()).await,
            ];
            let (_, started) = rig.run(steps).await;
            std::fs::rename(&link, rig.native(Right, "photos")).expect("the folder is gone");

            let undone = undo(&rig, &started).await;

            assert_eq!((undone.restored, undone.skipped), (0, 1), "{on:?}, {how:?}: {undone:?}");
            assert_eq!(bytes(&rig, Left, "elsewhere/one.jpg"), None, "{on:?}, {how:?}");
        }
    }
}

/// The folder a link replaces goes to the Trash, and comes back from there.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_a_link_replaces_goes_to_the_trash_and_back() {
    let rig = rig_on(On::Disk).await;
    let _trashed = trashes(&rig, "photos/one.jpg");
    rig.file(Left, "real/one.jpg", b"behind the link").await;
    rig.file(Right, "photos/one.jpg", b"the old one").await;
    symlink(rig.native(Left, "real"), rig.native(Left, "photos")).expect("a link");

    let steps = folder_for_link(&rig, &SyncDeleteHow::Trash).await;
    let (events, started) = rig.run(steps).await;

    let link = std::fs::read_link(rig.native(Right, "photos")).ok();
    assert_eq!(link, Some(rig.native(Left, "real")), "{:?}", verdicts(&events));
    let undone = undo(&rig, &started).await;
    assert!(std::fs::read_link(rig.native(Right, "photos")).is_err(), "{undone:?}");
    assert_eq!(
        bytes(&rig, Right, "photos/one.jpg").as_deref(),
        Some(&b"the old one"[..]),
        "{undone:?}"
    );
    assert_eq!(
        bytes(&rig, Left, "real/one.jpg").as_deref(),
        Some(&b"behind the link"[..])
    );
}

/// A link that was on the way all along is the way home from the Trash, too. One dated since isn't.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undo_goes_home_from_the_trash_through_an_older_link_only() {
    for (dated, comes_home) in [(None, true), (Some("203501010000"), false)] {
        let mut rig = rig_on(On::Disk).await;
        rig.file(Right, "x.txt", b"trashed").await;
        let link = rig.native(Left, "").parent().expect("a scratch folder").join("way");
        symlink(rig.native(Right, ""), &link).expect("a link to the right side");
        let made = crate::journal::now_secs();
        rig.right_root = crate::testing::app_path_of(&link);
        let _trashed = trashes(&rig, "x.txt");
        // The journal's clock is whole seconds, and the second a run starts in counts as after it.
        cmdr_fs::testing::wait_until_async(super::test_support::WAIT, "the next second", || {
            crate::journal::now_secs() > made
        })
        .await;
        let (_, started) = rig
            .run(vec![rig.delete(Right, "x.txt", SyncDeleteHow::Trash).await])
            .await;
        if let Some(dated) = dated {
            date(&link, dated);
        }

        let undone = undo(&rig, &started).await;

        assert_eq!(
            bytes(&rig, Right, "x.txt").is_some(),
            comes_home,
            "{dated:?}: {undone:?}"
        );
    }
}

/// Dates the link at `link` itself, `at` as `touch -t` takes it.
fn date(link: &std::path::Path, at: &str) {
    let touched = std::process::Command::new("touch")
        .args(["-h", "-t", at])
        .arg(link)
        .status()
        .expect("touch runs");
    assert!(touched.success(), "the link itself is dated");
}

/// A person's own move through a link kept the link's name at the other end. The link was there all
/// along, so an undo goes home through it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_of_a_linked_folder_comes_home_through_the_link() {
    let dir = tempfile::tempdir().expect("a scratch folder");
    let at = |rel: &str| dir.path().join(rel);
    for folder in ["real", "backup/linked"] {
        std::fs::create_dir_all(at(folder)).expect("a folder");
    }
    std::fs::write(at("real/x.txt"), b"moved").expect("a file");
    symlink(at("real"), at("linked")).expect("a link");
    let made = crate::journal::now_secs();
    cmdr_fs::testing::wait_until_async(super::test_support::WAIT, "the next second", || {
        crate::journal::now_secs() > made
    })
    .await;
    let rig = Journaled::new();
    let moved = rig
        .transfer(
            Route::on_the_disk(true),
            vec![crate::testing::app_path_of(&at("linked/x.txt"))],
            &crate::testing::app_path_of(&at("backup/linked")),
            ConflictResolution::Stop,
            Arc::clone(&rig.events) as _,
        )
        .await;
    assert!(at("backup/linked/x.txt").is_file(), "it moved");

    let undone = rig.undo(&moved).await;

    assert_eq!(
        std::fs::read(at("real/x.txt")).ok().as_deref(),
        Some(&b"moved"[..]),
        "{undone:?}"
    );
}
