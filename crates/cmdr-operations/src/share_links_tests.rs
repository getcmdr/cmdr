//! Every operation that removes things, on a share the OS mounted whose listings call a link the
//! folder it points to (#2298): the link's target keeps its files, over the direct connection, and
//! where nobody can tell, nothing goes without the person's word.
//!
//! The share is a folder on the local disk that `hide_links_under` plays, served by a volume whose
//! rows and stats hide links too. Its direct connection is the same folder through a volume that
//! lists the way Samba does and names a link when asked (`crates/cmdr-smb`'s `entry_kind`).

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{
    FolderIds, HiddenLinks, TestDir, hide_links_under, skip_without_symlinks, symlink, wait_until_async,
};
use cmdr_fs::volume::{BackendKind, EntryKind, FolderTwins, FoldersGo, ListingProgress, Volume, VolumeError};
use cmdr_operation_log::types::{Initiator, OperationId, SkipReason};
use tokio_util::sync::CancellationToken;

use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{
    ConflictResolution, LinkDoubt, VolumeCopyConfig, WriteOperationConfig, WriteOperationError,
    WriteOperationStartResult,
};
use crate::{SyncDeleteHow, SyncRun, SyncSide, SyncStep, TargetExpectation};

const SHARE: &str = "smb://testnas.local/pub";
/// Long for a starved runner; every wait ends as soon as its operation does.
const WAIT: Duration = Duration::from_secs(60);

type Answer<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How the played share is reached.
#[derive(Clone, Copy, PartialEq)]
enum Reached {
    /// Through the OS's mount: every row and stat calls a link a folder.
    Mounted,
    /// Over Cmdr's own connection to a server that names a link when asked.
    Directly,
    /// The same, to a server too old to.
    DirectlyOnAnOldServer,
    /// The same, to an old server that still gives most links away when asked.
    DirectlyOnAServerWithHints,
    /// The same, and the person switched it off just now.
    DirectlyUntilSwitchedOff,
}

struct PlayedShare {
    inner: Arc<dyn Volume>,
    reached: Reached,
    /// How many folders the server was asked about.
    questions: Arc<AtomicUsize>,
    /// Runs right after the first delete, and the session is another one from then on.
    after_a_delete: Arc<std::sync::Mutex<Option<Hook>>>,
}

type Hook = Box<dyn FnOnce() + Send>;

impl PlayedShare {
    /// What `cmdr-local`'s volume asks of the mount right before it removes or renames
    /// (`refuse_acting_through`). A played share takes a link's target by itself, so it asks here.
    fn asked_at_the_door(&self, paths: &[&AppPath]) -> Result<(), VolumeError> {
        for path in paths.iter().filter(|_| self.reached == Reached::Mounted) {
            let at = path.to_native().expect("a path");
            cmdr_fs::dir_read::hidden_loops::refuse_acting_through(&at)
                .map_err(|e| VolumeError::from_io_at(&e, &at))?;
        }
        Ok(())
    }

    /// The server's own word on `path`, which only a direct connection to a current one gives. Read
    /// off the disk: `hide_links_under` hides it from every volume over the folder.
    fn names_a_link(&self, path: &AppPath) -> bool {
        matches!(self.reached, Reached::Directly | Reached::DirectlyOnAServerWithHints)
            && path.to_native().is_ok_and(|at| is_link(&at))
    }

    /// What a call on `path` through the mount lands on instead, where a link sits there.
    fn acts_through(&self, path: &AppPath) -> Option<PathBuf> {
        let at = path.to_native().ok()?;
        (self.reached == Reached::Mounted && is_link(&at))
            .then(|| std::fs::canonicalize(at).expect("it leads somewhere"))
    }

    fn hide(&self, mut rows: Vec<FileEntry>) -> Vec<FileEntry> {
        rows.iter_mut().for_each(|row| row.is_symlink = false);
        rows
    }
}

crate::forward_volume_methods!(impl Volume for PlayedShare, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn backend_kind(&self) -> BackendKind {
        match self.reached {
            Reached::Mounted => self.inner.backend_kind(),
            _ => BackendKind::Smb,
        }
    }

    fn local_path(&self) -> Option<AppPathBuf> {
        (self.reached == Reached::Mounted).then(|| self.inner.local_path()).flatten()
    }

    fn supports_streaming(&self) -> bool {
        true
    }

    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Answer<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move { Ok(self.hide(self.inner.list_directory(path, on_progress).await?)) })
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        _cancel: Option<&'a CancellationToken>,
    ) -> Answer<'a, Result<Vec<FileEntry>, VolumeError>> {
        self.list_directory(path, on_progress)
    }

    fn list_directory_as_source<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<Vec<FileEntry>, VolumeError>> {
        self.list_directory(path, None)
    }

    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<FileEntry, VolumeError>> {
        Box::pin(async move {
            let mut entry = self.inner.get_metadata(path).await?;
            entry.is_symlink = self.names_a_link(path);
            Ok(entry)
        })
    }

    fn entry_kind<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<EntryKind, VolumeError>> {
        Box::pin(async move {
            self.questions.fetch_add(1, Ordering::Relaxed);
            if self.names_a_link(path) {
                return Ok(EntryKind::Symlink);
            }
            self.inner.entry_kind(path).await
        })
    }

    fn connection_generation(&self) -> Option<u64> {
        (self.reached != Reached::Mounted).then(|| u64::from(self.after_a_delete.lock_ignore_poison().is_none()))
    }

    fn delete<'a>(&'a self, path: &'a AppPath) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            self.asked_at_the_door(&[path])?;
            match self.acts_through(path) {
                // Over the connection the link goes as itself.
                None if self.names_a_link(path) => {
                    remove_link(&path.to_native().expect("a path")).expect("the server removes the link");
                }
                Some(target) => std::fs::remove_file(target).expect("the mount takes a link's target"),
                None => self.inner.delete(path).await?,
            }
            if let Some(hook) = self.after_a_delete.lock_ignore_poison().take() {
                hook();
            }
            Ok(())
        })
    }

    fn rename<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Answer<'a, Result<(), VolumeError>> {
        Box::pin(async move {
            // Samba 4.22 and later rename a link as itself, but swap a file in where one leads.
            if force && self.names_a_link(to) {
                let target = std::fs::canonicalize(to.to_native().expect("a path")).expect("it leads somewhere");
                std::fs::rename(from.to_native().expect("a path"), target).expect("the swap");
                return Ok(());
            }
            match force {
                true => self.asked_at_the_door(&[from, to])?,
                false => self.asked_at_the_door(&[from])?,
            }
            match self.acts_through(from) {
                None if self.names_a_link(from) => {
                    std::fs::rename(from.to_native().expect("a path"), to.to_native().expect("a path"))
                        .expect("the server renames the link");
                    Ok(())
                }
                Some(target) => {
                    std::fs::rename(target, to.to_native().expect("a path")).expect("the mount moves a link's target");
                    Ok(())
                }
                None => self.inner.rename(from, to, force).await,
            }
        })
    }

    fn delete_with_cancel<'a>(
        &'a self,
        path: &'a AppPath,
        _cancel: Option<&'a CancellationToken>,
    ) -> Answer<'a, Result<(), VolumeError>> {
        self.delete(path)
    }

    /// `undecided` and `undecided link` beside it are one folder.
    fn undecided_folder<'a>(
        &'a self,
        picked: &'a [AppPathBuf],
        go: FoldersGo,
    ) -> Answer<'a, Result<Option<FolderTwins>, VolumeError>> {
        let place_of = |name: &str| picked.iter().position(|path| path.wire().ends_with(name));
        let (real, link) = (place_of("/undecided"), place_of("/undecided link"));
        let settled = go == FoldersGo::Whole && real.is_some() && link.is_some();
        let twins = match real {
            Some(picked) => Some((picked, "undecided link")),
            None => link.map(|picked| (picked, "undecided")),
        };
        let found = twins.filter(|_| !settled).map(|(picked, beside)| FolderTwins {
            picked,
            beside: beside.to_string(),
        });
        Box::pin(async move { Ok(found) })
    }

    fn tells_links_apart<'a>(&'a self) -> Answer<'a, Result<bool, VolumeError>> {
        Box::pin(async move {
            match self.reached {
                Reached::DirectlyUntilSwitchedOff => Err(VolumeError::DirectConnectionOff("pub".into())),
                reached => Ok(reached == Reached::Directly),
            }
        })
    }
});

/// `share/{elsewhere/{keep.txt, deep/below.txt}, picked/{own.txt, sub/more.txt, link -> elsewhere}}`,
/// mounted, beside a local disk with a folder of its own.
struct Rig {
    engine: TestOperations,
    /// Where the mount table has it, links on the way followed: a Mac's temp folder is behind one.
    share: PathBuf,
    _share_dir: TestDir,
    disk: TestDir,
    questions: Arc<AtomicUsize>,
    _hidden: HiddenLinks,
}

impl Rig {
    fn volume(share: &Path, reached: Reached, questions: &Arc<AtomicUsize>) -> Arc<dyn Volume> {
        Self::volume_with(share, reached, questions, None)
    }

    fn volume_with(
        share: &Path,
        reached: Reached,
        questions: &Arc<AtomicUsize>,
        after_a_delete: Option<Hook>,
    ) -> Arc<dyn Volume> {
        Arc::new(PlayedShare {
            inner: Arc::new(cmdr_local::LocalVolume::local_folder(
                "pub",
                share.to_path_buf(),
                crate::host::testing::pane_order_host(),
            )),
            reached,
            questions: Arc::clone(questions),
            after_a_delete: Arc::new(std::sync::Mutex::new(after_a_delete)),
        })
    }

    /// `direct` is what asking for the share's direct connection comes to.
    fn new(name: &str, direct: Result<Reached, LinkDoubt>) -> Self {
        Self::on(TestOperations::new(), name, direct)
    }

    /// [`new`](Self::new) on an engine of the test's own.
    fn on(engine: TestOperations, name: &str, direct: Result<Reached, LinkDoubt>) -> Self {
        let share_dir = TestDir::new(&format!("share-links-{name}"));
        // Windows' answer is a `\\?\` path, and its temp folder is behind no link.
        let share = match cfg!(windows) {
            true => share_dir.to_path_buf(),
            false => std::fs::canonicalize(&share_dir).expect("it's there"),
        };
        std::fs::create_dir_all(share.join("elsewhere").join("deep")).expect("mkdir");
        std::fs::write(share.join("elsewhere").join("keep.txt"), b"keep").expect("write");
        std::fs::write(share.join("elsewhere").join("deep").join("below.txt"), b"below").expect("write");
        std::fs::create_dir_all(share.join("picked").join("sub")).expect("mkdir");
        std::fs::write(share.join("picked").join("own.txt"), b"own").expect("write");
        std::fs::write(share.join("picked").join("sub").join("more.txt"), b"more").expect("write");
        symlink(share.join("elsewhere"), share.join("picked").join("link")).expect("symlink");
        let hidden = hide_links_under(&share, FolderIds::Kept);

        engine.register_local_root();
        let questions = Arc::new(AtomicUsize::new(0));
        let volumes = engine.volumes();
        volumes.register(SHARE, Self::volume(&share, Reached::Mounted, &questions));
        let direct = direct.map(|reached| Self::volume(&share, reached, &questions));
        volumes.play_share(SHARE, &app_path_of(&share), direct);
        Self {
            engine,
            share,
            _share_dir: share_dir,
            disk: TestDir::new(&format!("share-links-{name}-disk")),
            questions,
            _hidden: hidden,
        }
    }

    /// [`new`](Self::new) with a server that says which folders are links.
    fn connectable(name: &str) -> Self {
        Self::new(name, Ok(Reached::Directly))
    }

    /// From now on the mount gives its links away to who asks for an attribute nobody set.
    fn give_links_away(&self) {
        self._hidden.give_links_away();
    }

    fn at(&self, rel: &str) -> PathBuf {
        rel.split('/').fold(self.share.clone(), |path, name| path.join(name))
    }

    fn assert_target_kept(&self, what: &str) {
        let read = |rel: &str| std::fs::read(self.at(rel)).unwrap_or_default();
        assert_eq!(
            read("elsewhere/keep.txt"),
            b"keep",
            "{what}: the link's target keeps its file"
        );
        assert_eq!(read("elsewhere/deep/below.txt"), b"below", "{what}: and its folders");
        let held = cmdr_fs::dir_read::read_dir(self.at("elsewhere")).expect("list").count();
        assert_eq!(held, 2, "{what}: nothing new in it");
    }

    fn assert_nothing_moved(&self, what: &str) {
        self.assert_target_kept(what);
        assert!(
            self.at("picked/own.txt").exists() && self.at("picked/sub/more.txt").exists(),
            "{what}"
        );
        assert!(is_link(&self.at("picked/link")), "{what}: the link is still there");
    }

    /// Waits for a started operation to settle, and answers what it failed with.
    async fn outcome(
        events: &CollectorEventSink,
        started: Result<WriteOperationStartResult, WriteOperationError>,
    ) -> Result<(), WriteOperationError> {
        started?;
        wait_until_async(WAIT, "the operation to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        match events.errors.lock_ignore_poison().first() {
            Some(event) => Err(event.error.clone()),
            None => Ok(()),
        }
    }

    async fn delete(&self, volume_id: &str, rel: &str, accept: bool) -> Result<(), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let config = WriteOperationConfig {
            accept_hidden_links: accept,
            ..WriteOperationConfig::default()
        };
        let started = self
            .engine
            .delete_files_start(
                Arc::clone(&events) as _,
                vec![app_path_of(&self.at(rel))],
                config,
                Some(volume_id.to_string()),
                Initiator::User,
                None,
            )
            .await;
        Self::outcome(&events, started).await
    }

    async fn transfer(
        &self,
        is_move: bool,
        (from, source): (&str, PathBuf),
        (to, dest): (&str, PathBuf),
        accept: bool,
    ) -> Result<(), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig {
            accept_hidden_links: accept,
            ..VolumeCopyConfig::default()
        };
        let (from, sources, to) = (from.to_string(), vec![app_path_of(&source)], to.to_string());
        let dest = app_path_of(&dest).wire().into_owned();
        let sink = Arc::clone(&events) as _;
        let started = if is_move {
            let ops = &self.engine;
            ops.start_volume_move(sink, from, sources, to, dest, config, Initiator::User, None)
                .await
        } else {
            let ops = &self.engine;
            ops.start_volume_copy(sink, from, sources, to, dest, config, Initiator::User, None)
                .await
        };
        if let Ok(started) = &started {
            self.answer_overwrite(&events, &started.operation_id).await;
        }
        Self::outcome(&events, started).await
    }

    /// The person at the clash prompt, saying Overwrite to each clash until the operation settles:
    /// only their own word replaces a folder with a file.
    async fn answer_overwrite(&self, events: &CollectorEventSink, operation_id: &str) {
        let id = OperationId::from_wire(operation_id);
        let mut answered = 0;
        wait_until_async(WAIT, "the clashes to be answered", || {
            let asked: Vec<_> = {
                let conflicts = events.conflicts.lock_ignore_poison();
                conflicts.iter().skip(answered).map(|clash| clash.conflict_id).collect()
            };
            for clash in asked {
                self.engine
                    .resolve_write_conflict(&id, clash, ConflictResolution::Overwrite, false);
                answered += 1;
            }
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    /// `share/target/picked/link` as a real folder, so moving `picked` there merges into it.
    fn make_room_for_a_merge(&self) -> PathBuf {
        std::fs::create_dir_all(self.at("target/picked/link")).expect("mkdir");
        self.at("target")
    }
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Takes the link at `link` away as itself, whatever its share says of it. Windows removes a link to
/// a folder as a folder, and elsewhere `remove_dir` takes no link.
fn remove_link(link: &Path) -> std::io::Result<()> {
    assert!(is_link(link), "{}", link.display());
    std::fs::remove_file(link).or_else(|refused| std::fs::remove_dir(link).map_err(|_| refused))
}

fn doubt_of(outcome: Result<(), WriteOperationError>, what: &str) -> LinkDoubt {
    match outcome {
        Err(WriteOperationError::FoldersMayBeLinks { why, volume_id, .. }) => {
            assert_eq!(volume_id, SHARE, "{what}");
            why
        }
        other => panic!("{what}: expected the refusal for hidden links, got {other:?}"),
    }
}

// ── The server can say ────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_takes_the_link_and_leaves_its_target() {
    if skip_without_symlinks() {
        return;
    }
    // Addressed through the share, and through the local disk that holds the mount.
    for volume_id in [SHARE, "root"] {
        let rig = Rig::connectable("delete");
        rig.delete(volume_id, "picked", false)
            .await
            .expect("the delete finishes");
        rig.assert_target_kept(volume_id);
        assert!(!rig.at("picked").exists(), "{volume_id}: the folder went, link and all");
        assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 1, "{volume_id}");
    }
}

/// The link itself is picked: through the mount it looks like any folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_the_link_itself_leaves_its_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("delete-link");
    rig.delete(SHARE, "picked/link", false)
        .await
        .expect("the delete finishes");
    rig.assert_target_kept("the link alone");
    assert!(!is_link(&rig.at("picked/link")));
    assert!(rig.at("picked/own.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merging_move_on_the_share_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("merge");
    let target = rig.make_room_for_a_merge();
    rig.transfer(true, (SHARE, rig.at("picked")), (SHARE, target), false)
        .await
        .expect("the move finishes");
    rig.assert_target_kept("merge");
    assert!(rig.at("target/picked/own.txt").exists(), "the rest moved");
}

/// Nothing at the destination to merge with: one rename carries the link along, so nobody has to
/// be asked, on a share with no direct connection too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_move_on_the_share_asks_nobody() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("rename", Err(LinkDoubt::SwitchedOffForShare));
    std::fs::create_dir(rig.at("target")).expect("mkdir");
    rig.transfer(true, (SHARE, rig.at("picked")), (SHARE, rig.at("target")), false)
        .await
        .expect("the move finishes");
    rig.assert_target_kept("rename");
    assert!(is_link(&rig.at("target/picked/link")));
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_another_disk_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("cross");
    rig.transfer(true, (SHARE, rig.at("picked")), ("root", rig.disk.to_path_buf()), false)
        .await
        .expect("the move finishes");
    rig.assert_target_kept("another disk");
    assert!(!rig.at("picked").exists(), "the folder moved whole");
    assert!(rig.disk.join("picked").join("sub").join("more.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_another_server_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("server");
    let server: Arc<dyn Volume> =
        Arc::new(cmdr_fs::volume::InMemoryVolume::new("Server").with_space_info(10_000_000, 10_000_000));
    rig.engine.volumes().register("memory", Arc::clone(&server));
    rig.transfer(true, (SHARE, rig.at("picked")), ("memory", PathBuf::from("/")), false)
        .await
        .expect("the move finishes");
    rig.assert_target_kept("another server");
    assert!(!rig.at("picked").exists());
    assert!(server.exists(cmdr_fs::app_path!("/picked/own.txt")).await);
}

/// A file landing on a folder of its name, and a person's Overwrite: the folder goes as a tree.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwriting_a_folder_with_a_file_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    for is_move in [true, false] {
        let rig = Rig::connectable("overwrite");
        let file = rig.disk.join("picked");
        std::fs::write(&file, b"a file now").expect("write");
        rig.transfer(is_move, ("root", file), (SHARE, rig.share.to_path_buf()), false)
            .await
            .expect("the landing finishes");
        rig.assert_target_kept("overwrite");
        assert_eq!(std::fs::read(rig.at("picked")).expect("landed"), b"a file now");
        let left = cmdr_fs::dir_read::read_dir(&*rig.share).expect("list").count();
        assert_eq!(left, 2, "move: {is_move}: nothing set aside stays behind");
    }
}

/// Both sides the share's own: the rename engine's Overwrite.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwriting_a_folder_from_the_same_share_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("overwrite-same");
    std::fs::create_dir(rig.at("incoming")).expect("mkdir");
    std::fs::write(rig.at("incoming/picked"), b"a file now").expect("write");
    rig.transfer(
        true,
        (SHARE, rig.at("incoming/picked")),
        (SHARE, rig.share.to_path_buf()),
        false,
    )
    .await
    .expect("the move finishes");
    rig.assert_target_kept("overwrite on the share");
    assert_eq!(std::fs::read(rig.at("picked")).expect("landed"), b"a file now");
}

// ── Synchronize ───────────────────────────────────────────────────────

impl Rig {
    /// Removes `rel`, a file, from the share as a reviewed synchronize does.
    async fn sync_away(&self, rel: &str, accept: bool) -> (Arc<CollectorEventSink>, Result<(), WriteOperationError>) {
        self.sync_all_away(&[rel.to_string()], accept).await
    }

    async fn sync_all_away(
        &self,
        rels: &[String],
        accept: bool,
    ) -> (Arc<CollectorEventSink>, Result<(), WriteOperationError>) {
        let volume = Self::volume(&self.share, Reached::Mounted, &self.questions);
        let mut steps = Vec::new();
        for rel in rels {
            let target = TargetExpectation::read(&*volume, &app_path_of(&self.at(rel))).await;
            steps.push(SyncStep::Delete {
                side: SyncSide::Right,
                rel_path: rel.clone(),
                how: SyncDeleteHow::Permanent,
                target: target.expect("readable"),
                size_hint: None,
                replacement: None,
            });
        }
        let run = SyncRun {
            left_volume_id: "root".to_string(),
            left_root: app_path_of(&self.disk),
            right_volume_id: SHARE.to_string(),
            right_root: app_path_of(&self.share),
            steps,
            progress_interval_ms: 0,
            space_shortfall: crate::types::SpaceShortfall::Refuse,
            accept_hidden_links: accept,
        };
        let events = Arc::new(CollectorEventSink::new());
        let started = self
            .engine
            .start_sync(Arc::clone(&events) as _, run, Initiator::User)
            .await
            .map(|started| WriteOperationStartResult {
                operation_id: started.operation_id,
                operation_type: crate::types::WriteOperationType::Sync,
            });
        let outcome = Self::outcome(&events, started).await;
        (events, outcome)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_never_removes_through_a_link() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("sync");
    let (events, outcome) = rig.sync_away("picked/link/keep.txt", false).await;
    outcome.expect("the run finishes");
    rig.assert_nothing_moved("sync");
    let skipped_for = events.source_items_done.lock_ignore_poison()[0].skip_reason;
    assert_eq!(skipped_for, Some(SkipReason::TargetChanged));

    let (_, outcome) = rig.sync_away("picked/sub/more.txt", false).await;
    outcome.expect("the run finishes");
    assert!(
        !rig.at("picked/sub/more.txt").exists(),
        "a file in a real folder still goes"
    );
}

/// Files right in the root hold no folder to go through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_of_files_in_the_root_asks_nobody() {
    let rig = Rig::new("sync-root", Err(LinkDoubt::SwitchedOffForShare));
    std::fs::write(rig.at("extra.txt"), b"extra").expect("write");
    let (_, outcome) = rig.sync_away("extra.txt", false).await;
    outcome.expect("the run finishes");
    assert!(!rig.at("extra.txt").exists());
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0);
}

// ── Into an archive ───────────────────────────────────────────────────

impl Rig {
    /// A zip on the disk, and what moves into it.
    #[cfg(unix)] // The archive edit's local cells are POSIX's (`archive_edit/copy_into_tests.rs`).
    async fn move_into_a_zip(&self, accept: bool) -> Result<(), WriteOperationError> {
        use std::io::Write as _;
        let archive = self.disk.join("a.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).expect("create"));
        zip.start_file("old.txt", zip::write::SimpleFileOptions::default())
            .expect("start");
        zip.write_all(b"old").expect("write");
        zip.finish().expect("finish");
        let app = app_path_of(&archive);
        let volumes = Arc::clone(self.engine.volumes());
        let inside = cmdr_operation_log::rollback::VolumeLookup::get(&*volumes, "root").expect("registered");
        self.engine
            .volumes()
            .route(&app, cmdr_fs::volume::RoutedKind::Archive, inside);
        self.transfer(true, (SHARE, self.at("picked")), ("root", archive), accept)
            .await
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_an_archive_leaves_the_links_target() {
    let rig = Rig::connectable("zip");
    rig.move_into_a_zip(false).await.expect("the move finishes");
    rig.assert_target_kept("into a zip");
    assert!(!rig.at("picked/own.txt").exists(), "the folder's own files moved");
}

/// A move into a new archive: the compress reads over the connection its delete will use, so what
/// it packed is vouched for and goes, and the link's target stays though its files were packed too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_compresss_originals_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("originals");
    // A file from the very second the compress reads it could still be changing, so it would stay.
    for file in [
        "picked/own.txt",
        "picked/sub/more.txt",
        "elsewhere/keep.txt",
        "elsewhere/deep/below.txt",
    ] {
        let opened = std::fs::File::options().write(true).open(rig.at(file)).expect("open");
        let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        opened.set_modified(long_ago).expect("date it");
    }
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        remember_originals: true,
        ..VolumeCopyConfig::default()
    };
    let archive = app_path_of(&rig.disk.join("out.zip")).wire().into_owned();
    let packed = rig
        .engine
        .start_volume_compress(
            Arc::clone(&events) as _,
            SHARE.to_string(),
            vec![app_path_of(&rig.at("picked"))],
            "root".to_string(),
            archive,
            config,
            None,
            Initiator::User,
        )
        .await;
    let packed_by = packed.as_ref().expect("the compress starts").operation_id.clone();
    Rig::outcome(&events, packed).await.expect("the compress finishes");
    assert_eq!(
        rig.engine.volumes().times_share_was_asked(SHARE),
        1,
        "asked before it packs"
    );

    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        packed_by: Some(packed_by),
        ..WriteOperationConfig::default()
    };
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            vec![app_path_of(&rig.at("picked"))],
            config,
            Some(SHARE.to_string()),
            Initiator::User,
            None,
        )
        .await;
    Rig::outcome(&events, started).await.expect("the delete finishes");
    rig.assert_target_kept("a compress's originals");
    assert!(!rig.at("picked/own.txt").exists(), "what was packed goes");
}

/// What sits inside a zip on the share is no folder of the share, so nobody is asked, also with
/// the direct connection off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_of_an_archive_on_the_share_asks_nobody() {
    let rig = Rig::new("out-of-zip", Err(LinkDoubt::SwitchedOffForShare));
    let archive = rig.at("a.zip");
    std::fs::write(&archive, b"stands in for a zip").expect("write");
    let inside = Arc::new(cmdr_fs::volume::InMemoryVolume::new("a.zip"));
    let app = app_path_of(&archive);
    rig.engine
        .volumes()
        .route(&app, cmdr_fs::volume::RoutedKind::Archive, inside);
    let disk = ("root", rig.disk.to_path_buf());
    let moved = rig.transfer(true, (SHARE, archive.join("album")), disk, false).await;
    // The stand-in holds no `album`, so the move can't finish; what counts is why.
    assert!(
        !matches!(moved, Err(WriteOperationError::FoldersMayBeLinks { .. })),
        "{moved:?}"
    );
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0);
}

// ── Nobody can say ────────────────────────────────────────────────────

/// Every operation of the table, refused before anything is removed, with the same reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switched_off_share_refuses_each_operation_whatever_was_accepted() {
    if skip_without_symlinks() {
        return;
    }
    for why in [LinkDoubt::SwitchedOffForShare, LinkDoubt::SwitchedOffForAll] {
        for accept in [false, true] {
            let rig = Rig::new("off", Err(why));
            assert_eq!(doubt_of(rig.delete(SHARE, "picked", accept).await, "delete"), why);
            rig.assert_nothing_moved("delete");

            let disk = ("root", rig.disk.to_path_buf());
            let moved = rig.transfer(true, (SHARE, rig.at("picked")), disk, accept).await;
            assert_eq!(doubt_of(moved, "a move away"), why);
            rig.assert_nothing_moved("a move away");

            let target = rig.make_room_for_a_merge();
            let merged = rig
                .transfer(true, (SHARE, rig.at("picked")), (SHARE, target), accept)
                .await;
            assert_eq!(doubt_of(merged, "a merge"), why);
            rig.assert_nothing_moved("a merge");

            let file = rig.disk.join("picked");
            std::fs::write(&file, b"a file now").expect("write");
            let landed = rig
                .transfer(false, ("root", file), (SHARE, rig.share.to_path_buf()), accept)
                .await;
            assert_eq!(doubt_of(landed, "an overwrite"), why);
            rig.assert_nothing_moved("an overwrite");

            let (_, synced) = rig.sync_away("picked/link/keep.txt", accept).await;
            assert_eq!(doubt_of(synced, "a sync"), why);
            rig.assert_nothing_moved("a sync");

            #[cfg(unix)]
            {
                assert_eq!(doubt_of(rig.move_into_a_zip(accept).await, "into a zip"), why);
                rig.assert_nothing_moved("into a zip");
            }
        }
    }
}

/// "Couldn't ask" is never "it's a folder": each reason asks the person, and their yes is what
/// lets the operation run as it always did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_nobody_can_ask_waits_for_the_persons_word() {
    if skip_without_symlinks() {
        return;
    }
    for (direct, why) in [
        (Err(LinkDoubt::SignInNeeded), LinkDoubt::SignInNeeded),
        (Err(LinkDoubt::NotReachable), LinkDoubt::NotReachable),
        (Ok(Reached::DirectlyOnAnOldServer), LinkDoubt::ServerTooOld),
    ] {
        let rig = Rig::new("unknown", direct);
        assert_eq!(doubt_of(rig.delete(SHARE, "picked/sub", false).await, "delete"), why);
        rig.assert_nothing_moved("unasked");
        rig.delete(SHARE, "picked/sub", true)
            .await
            .expect("the person said go on");
        assert!(!rig.at("picked/sub").exists(), "{why:?}");
        rig.assert_target_kept("a folder with no link in it");
    }
}

/// An agent has nobody to ask, so an accepted doubt in its config counts for nothing.
#[test]
fn an_agents_answers_never_accept_a_doubt() {
    let answers = Some(crate::StartAnswers {
        ..crate::StartAnswers::skipping_clashes()
    });
    let transfer = VolumeCopyConfig {
        accept_hidden_links: true,
        answers: answers.clone(),
        ..VolumeCopyConfig::default()
    };
    assert!(!transfer.held_to_its_answers().accept_hidden_links);
    let delete = WriteOperationConfig {
        accept_hidden_links: true,
        answers,
        ..WriteOperationConfig::default()
    };
    assert!(!delete.held_to_its_answers().accept_hidden_links);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selection_of_files_asks_nobody() {
    let rig = Rig::new("files", Err(LinkDoubt::SwitchedOffForShare));
    rig.delete(SHARE, "elsewhere/keep.txt", false)
        .await
        .expect("a file goes as today");
    let file = rig.at("elsewhere/deep/below.txt");
    rig.transfer(true, (SHARE, file), ("root", rig.disk.to_path_buf()), false)
        .await
        .expect("a file moves as today");
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_off_the_share_and_a_local_disk_ask_nobody() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("copies", Err(LinkDoubt::SwitchedOffForShare));
    let disk = rig.disk.to_path_buf();
    rig.transfer(false, (SHARE, rig.at("picked")), ("root", disk.clone()), false)
        .await
        .expect("a copy goes as today");
    assert!(
        disk.join("picked").join("link").join("keep.txt").exists(),
        "following the link"
    );
    let events = Arc::new(CollectorEventSink::new());
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            vec![app_path_of(&disk.join("picked"))],
            WriteOperationConfig::default(),
            Some("root".to_string()),
            Initiator::User,
            None,
        )
        .await;
    Rig::outcome(&events, started)
        .await
        .expect("a local delete goes as today");
    rig.assert_nothing_moved("copies");
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0);
}

// ── The answer holds when the walk gets there ─────────────────────────

/// A real folder at the start, a link by the time the delete's lanes are free: the walk asks about
/// it then, ❌ never on the start's word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_became_a_link_while_the_delete_waited_is_a_link() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("late");
    assert!(
        rig.engine
            .hidden_links_guard(SHARE, &[app_path_of(&rig.at("picked"))])
            .await
            .is_none(),
        "asked while `sub` was a folder"
    );
    std::fs::remove_dir_all(rig.at("picked/sub")).expect("clear"); // allowed: a plain test folder
    symlink(rig.at("elsewhere"), rig.at("picked/sub")).expect("symlink");
    rig.delete(SHARE, "picked", false).await.expect("the delete finishes");
    rig.assert_target_kept("late link");
}

/// The direct connection is gone by the time the delete runs, switched off meanwhile: refused,
/// ❌ never through the mount instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_switched_off_after_the_question_refuses_the_start() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("off-late");
    let picked = [app_path_of(&rig.at("picked"))];
    assert!(rig.engine.hidden_links_guard(SHARE, &picked).await.is_none());
    let volumes = rig.engine.volumes();
    volumes.register(SHARE, Rig::volume(&rig.share, Reached::Mounted, &rig.questions));
    volumes.play_share(SHARE, &app_path_of(&rig.share), Err(LinkDoubt::SwitchedOffForShare));
    let outcome = rig.delete(SHARE, "picked", false).await;
    assert_eq!(doubt_of(outcome, "delete"), LinkDoubt::SwitchedOffForShare);
    rig.assert_nothing_moved("switched off meanwhile");
}

// ── A loop, once the person went on ───────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_back_up_refuses_the_delete_by_name() {
    if skip_without_symlinks() {
        return;
    }
    for volume_id in [SHARE, "root"] {
        let rig = Rig::new("loop", Err(LinkDoubt::SignInNeeded));
        // Past the folder that was picked, as `loop -> ..` leads: the walk hasn't been there.
        symlink(&rig.share, rig.at("picked/sub/round")).expect("symlink");
        match rig.delete(volume_id, "picked", true).await {
            Err(WriteOperationError::LinkLeadsBack { path, leads_to }) => {
                assert_eq!(path, app_path_of(&rig.at("picked/sub/round")).wire(), "{volume_id}");
                assert_eq!(leads_to, app_path_of(&rig.share).wire(), "{volume_id}");
            }
            other => panic!("{volume_id}: expected the link by name, got {other:?}"),
        }
        rig.assert_nothing_moved(volume_id);
    }
}

// ── What it costs ─────────────────────────────────────────────────────

/// One question per folder, none per file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_asks_once_per_folder() {
    let rig = Rig::connectable("cost");
    for folder in 0..50 {
        let at = rig.at("many").join(format!("d{folder}"));
        std::fs::create_dir_all(&at).expect("mkdir");
        for file in 0..4 {
            std::fs::write(at.join(format!("f{file}.txt")), b"x").expect("write");
        }
    }
    rig.delete(SHARE, "many", false).await.expect("the delete finishes");
    assert!(!rig.at("many").exists());
    let questions = rig.questions.load(Ordering::Relaxed);
    assert!(
        (50..70).contains(&questions),
        "the share was asked {questions}x about 50 folders"
    );
}

#[path = "share_links_go_on_tests.rs"]
mod go_on;

#[path = "share_links_mount_tests.rs"]
mod mounted;

#[path = "share_links_picked_tests.rs"]
mod picked;

#[path = "share_links_mirror_tests.rs"]
mod mirrored;

#[path = "share_links_put_back_tests.rs"]
mod put_back;

#[path = "share_links_given_away_tests.rs"]
mod given_away;

#[path = "share_links_at_the_door_tests.rs"]
mod at_the_door;
