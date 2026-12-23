//! Every start that would touch the wrong one of two files under a name refuses before anything
//! moves, and every write that would add a look-alike beside a file no lookup reaches (#2229).
//!
//! The doubled listing is pretended (`cmdr_fs::testing::PretendListing`), so each door is held on
//! every OS. The real thing, on a share macOS mounted: `mounted_twins_test.rs`.

use std::path::PathBuf;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::testing::{PretendListing, TestDir};
use cmdr_operation_log::types::Initiator;

use crate::OperationEventSink;
use crate::event_sinks::CollectorEventSink;
use crate::mutation_error::MutationError;
use crate::rename::{BulkRenameRow, RenameStartError};
use crate::source_binding::SourceFingerprint;
use crate::synchronize::{SyncDeleteHow, SyncRun, SyncSide, SyncStep};
use crate::target_binding::TargetExpectation;
use crate::target_names::FolderClash;
use crate::testing::{TestOperations, app_path_of, rename_target};
use crate::types::{SpaceShortfall, StartAnswers, VolumeCopyConfig, WriteOperationConfig, WriteOperationError};

/// What the mount lists for a server's `café.txt`, in either form.
const ROW: &str = "cafe\u{301}.txt";
/// How a person or a copy spells it.
const TYPED: &str = "caf\u{e9}.txt";

struct Share {
    engine: TestOperations,
    root: TestDir,
    _listing: PretendListing,
}

impl Share {
    /// `share/`, which lists `names`, beside an empty `out/`. `share/` really holds [`ROW`] when
    /// `reachable`, as the composed file is; else a lookup finds nothing there.
    fn listing(label: &str, names: &[&str], reachable: bool) -> Self {
        let root = TestDir::new(label);
        let share = root.join("share");
        std::fs::create_dir_all(&share).expect("the share");
        std::fs::create_dir_all(root.join("out")).expect("another folder");
        std::fs::write(share.join("plain.txt"), b"plain").expect("a file");
        if reachable {
            std::fs::write(share.join(ROW), b"composed").expect("the reachable twin");
        }
        let engine = TestOperations::new();
        engine.register_local_root();
        Self {
            engine,
            _listing: PretendListing::of(&share, names),
            root,
        }
    }

    /// Two files under one name.
    fn twins(label: &str) -> Self {
        Self::listing(label, &["plain.txt", ROW, ROW], true)
    }

    /// One file, which no lookup reaches.
    fn unreachable(label: &str) -> Self {
        let share = Self::listing(label, &["plain.txt", ROW], false);
        std::fs::write(share.native("out", TYPED), b"incoming").expect("a file to bring");
        share
    }

    fn native(&self, folder: &str, name: &str) -> PathBuf {
        self.root.join(folder).join(name)
    }

    fn app(&self, folder: &str, name: &str) -> AppPathBuf {
        app_path_of(&self.native(folder, name))
    }

    fn folder(&self, folder: &str) -> AppPathBuf {
        app_path_of(&self.root.join(folder))
    }

    /// The names a folder really holds, sorted.
    fn holds(&self, folder: &str) -> Vec<String> {
        let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(self.root.join(folder))
            .expect("the folder")
            .map(|entry| entry.expect("an entry").file_name_ref().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    async fn transfer(&self, copies: bool, from: AppPathBuf, to: &str) -> Result<(), WriteOperationError> {
        let (root, to) = ("root".to_string(), self.folder(to).wire().into_owned());
        let config = VolumeCopyConfig::default();
        let events = events();
        if copies {
            (self.engine)
                .start_volume_copy(
                    events,
                    root.clone(),
                    vec![from],
                    root,
                    to,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        } else {
            (self.engine)
                .start_volume_move(
                    events,
                    root.clone(),
                    vec![from],
                    root,
                    to,
                    config,
                    Initiator::User,
                    None,
                )
                .await
        }
        .map(|_| ())
    }

    async fn rename(&self, from: &str, to: &str) -> Result<(), MutationError> {
        let to = rename_target(&self.app("share", to));
        (self.engine)
            .rename_managed(self.app("share", from), to, false, "root".into(), Initiator::User)
            .await
    }

    async fn bulk_rename(&self, from: &str, to: &str) -> Result<(), WriteOperationError> {
        let row = BulkRenameRow {
            row_id: "1".into(),
            source: self.app("share", from),
            destination: self.app("share", to),
            expected_fingerprint: self.fingerprint(from),
        };
        match (self.engine)
            .start_renames(events(), "root".into(), vec![row], Initiator::User, None)
            .await
        {
            Ok(_) => Ok(()),
            Err(RenameStartError::Engine { error }) => Err(error),
            Err(other) => panic!("refused another way: {other:?}"),
        }
    }

    /// A rename that runs as a move, started the way `start` starts one.
    async fn rename_by_move(&self, start: MoveStart, from: &str, to: &str) -> Result<(), WriteOperationError> {
        let (folder_clash, initiator, answers) = match start {
            MoveStart::Single => (FolderClash::Merge, Initiator::User, None),
            MoveStart::Batch => (FolderClash::Skip, Initiator::User, None),
            MoveStart::Agents => (
                FolderClash::Skip,
                Initiator::Agent,
                Some(StartAnswers::skipping_clashes()),
            ),
        };
        let config = VolumeCopyConfig {
            answers,
            ..VolumeCopyConfig::default()
        }
        .held_to_its_answers();
        (self.engine)
            .start_renames_by_move(
                events(),
                "root".into(),
                vec![(self.app("share", from), to.to_string())],
                self.folder("share").wire().into_owned(),
                config,
                folder_clash,
                initiator,
                None,
            )
            .await
            .map(|_| ())
    }

    fn fingerprint(&self, name: &str) -> SourceFingerprint {
        SourceFingerprint::capture_local(&self.native("share", name)).expect("the item is there")
    }
}

/// Who starts a rename that runs as a move.
#[derive(Debug, Clone, Copy)]
enum MoveStart {
    Single,
    Batch,
    Agents,
}

impl MoveStart {
    const ALL: [Self; 3] = [Self::Single, Self::Batch, Self::Agents];
}

fn events() -> Arc<dyn OperationEventSink> {
    Arc::new(CollectorEventSink::new())
}

fn is_shared(result: &Result<(), WriteOperationError>) -> bool {
    matches!(result, Err(WriteOperationError::SharesItsName { path }) if path.ends_with(ROW))
}

fn is_taken(result: &Result<(), WriteOperationError>) -> bool {
    matches!(result, Err(WriteOperationError::DestinationExists { path }) if path.ends_with(TYPED))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_delete_or_trash_starts_on_a_name_two_files_share() {
    let share = Share::twins("twin-names-delete");
    let config = WriteOperationConfig::default;
    let rows = || vec![share.app("share", "plain.txt"), share.app("share", ROW)];
    for volume_id in [None, Some("root".to_string())] {
        let deleted = (share.engine)
            .delete_files_start(events(), rows(), config(), volume_id, Initiator::User, None)
            .await;
        assert!(is_shared(&deleted.map(|_| ())));
    }
    let trashed = (share.engine)
        .trash_files_start(events(), rows(), None, config(), Initiator::User, None)
        .await;
    assert!(is_shared(&trashed.map(|_| ())));
    assert_eq!(share.holds("share").len(), 2, "and nothing in the batch went");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_delete_starts_on_a_mounted_share_registered_as_its_own_volume() {
    let share = Share::twins("twin-names-own-volume");
    let volume = crate::local_disk::folder_volume(
        "Share",
        share.root.join("share"),
        cmdr_fs::volume::host::VolumeHost::detached(),
    );
    share.engine.volumes().register("smb-1", volume);
    let deleted = (share.engine)
        .delete_files_start(
            events(),
            vec![share.app("share", ROW)],
            WriteOperationConfig::default(),
            Some("smb-1".into()),
            Initiator::User,
            None,
        )
        .await;
    assert!(is_shared(&deleted.map(|_| ())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_copy_move_or_compress_starts_on_a_name_two_files_share() {
    let share = Share::twins("twin-names-transfer");
    for copies in [true, false] {
        assert!(is_shared(&share.transfer(copies, share.app("share", ROW), "out").await));
    }
    let compressed = (share.engine)
        .start_volume_compress(
            events(),
            "root".into(),
            vec![share.app("share", ROW)],
            "root".into(),
            share.app("out", "new.zip").wire().into_owned(),
            VolumeCopyConfig::default(),
            None,
            Initiator::User,
        )
        .await;
    assert!(is_shared(&compressed.map(|_| ())));
    assert!(share.holds("out").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rename_starts_on_a_name_two_files_share() {
    let share = Share::twins("twin-names-rename");
    let renamed = share.rename(ROW, "new.txt").await;
    assert!(matches!(renamed, Err(MutationError::SharesItsName { name }) if name == ROW));
    assert!(is_shared(&share.bulk_rename(ROW, "new.txt").await));
    assert_eq!(share.holds("share").len(), 2);
    assert!(!share.native("share", "new.txt").exists());
}

/// The route has its own start, and a caller can reach it without the checks of `rename_managed`
/// and `start_renames` in front, so it asks for itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rename_that_runs_as_a_move_starts_on_a_name_two_files_share() {
    let share = Share::twins("twin-names-rename-by-move");
    for start in MoveStart::ALL {
        let renamed = share.rename_by_move(start, ROW, "new.txt").await;
        assert!(is_shared(&renamed), "{start:?}: {renamed:?}");
    }
    assert_eq!(share.holds("share").len(), 2);
    assert!(!share.native("share", "new.txt").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_rename_that_runs_as_a_move_takes_a_name_nothing_can_reach() {
    let share = Share::unreachable("twin-names-land-by-move");
    for start in MoveStart::ALL {
        let renamed = share.rename_by_move(start, "plain.txt", TYPED).await;
        assert!(is_taken(&renamed), "{start:?}: {renamed:?}");
    }
    assert_eq!(share.holds("share"), ["plain.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_sync_deletes_or_copies_a_name_two_files_share() {
    let share = Share::twins("twin-names-sync");
    let steps = [
        SyncStep::Delete {
            side: SyncSide::Right,
            rel_path: ROW.into(),
            how: SyncDeleteHow::Permanent,
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        },
        SyncStep::Copy {
            from: SyncSide::Right,
            rel_path: ROW.into(),
            landing_rel_path: None,
            overwrite: false,
            source: share.fingerprint(ROW),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: None,
        },
    ];
    for step in steps {
        let run = SyncRun {
            left_volume_id: "root".into(),
            left_root: share.folder("out"),
            right_volume_id: "root".into(),
            right_root: share.folder("share"),
            steps: vec![step],
            progress_interval_ms: 50,
            space_shortfall: SpaceShortfall::Refuse,
            accept_hidden_links: false,
        };
        let started = share.engine.start_sync(events(), run, Initiator::User).await;
        assert!(is_shared(&started.map(|_| ())));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_copy_or_move_lands_beside_a_look_alike_nothing_can_reach() {
    let share = Share::unreachable("twin-names-landing");
    for copies in [true, false] {
        let landed = share.transfer(copies, share.app("out", TYPED), "share").await;
        assert!(is_taken(&landed), "{landed:?}");
    }
    assert_eq!(share.holds("share"), ["plain.txt"]);
    assert_eq!(share.holds("out").len(), 1, "the source stays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_new_or_renamed_item_takes_a_name_nothing_can_reach() {
    let share = Share::unreachable("twin-names-create");
    let root = || Some("root".to_string());
    let taken = |result: Result<(), MutationError>| matches!(result, Err(MutationError::AlreadyExists { name }) if name == TYPED);
    let folder = (share.engine)
        .create_directory_managed(root(), share.folder("share"), TYPED.into(), Initiator::User)
        .await;
    assert!(taken(folder.map(|_| ())));
    let file = (share.engine)
        .create_file_managed(root(), share.folder("share"), TYPED.into(), Initiator::User)
        .await;
    assert!(taken(file.map(|_| ())));
    assert!(taken(share.rename("plain.txt", TYPED).await));
    assert!(is_taken(&share.bulk_rename("plain.txt", TYPED).await));
    assert_eq!(share.holds("share"), ["plain.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_accented_file_still_goes_where_it_is_told() {
    let share = Share::listing("twin-names-ordinary", &["plain.txt", ROW], true);
    share.rename(ROW, "new.txt").await.expect("one file, one name");
    assert_eq!(share.holds("share"), ["new.txt", "plain.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_only_respells_its_own_name_is_free() {
    // The ohm sign and the Greek omega: a mount finds each by itself, so the lookup misses.
    let share = Share::listing("twin-names-respell", &["\u{2126}.txt"], false);
    std::fs::write(share.native("share", "\u{2126}.txt"), b"ohm").expect("a file");
    share.rename("\u{2126}.txt", "\u{3a9}.txt").await.expect("its own name");
}

/// A server that counts in UTF-16 units spells a rare character its own way, and the copy lands it
/// the disk's way (#1244), so the look-alike is asked for in the disk's spelling too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_off_another_kind_of_server_meets_its_look_alike_here() {
    use cmdr_fs::app_path::{AppNameBuf, Namer};
    use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume};

    const LISTED: &str = "cafe\u{301}\u{10FEFF}.txt";
    const INCOMING: &str = "caf\u{e9}\u{10FEFF}.txt";

    let share = Share::listing("twin-names-alphabets", &[LISTED], false);
    let server = Arc::new(
        InMemoryVolume::new("server")
            .with_backend_kind(BackendKind::Smb)
            .with_own_alphabet_only(),
    );
    assert_eq!(server.namer(), Namer::Units, "the server spells names in units");
    let name = AppNameBuf::from_native_text(INCOMING, Namer::Units).expect("a name");
    let source = cmdr_fs::app_path!("/").join(&name).expect("joins");
    server.create_file(&source, b"incoming").await.expect("a file to bring");
    share.engine.volumes().register("smb-1", server);

    for copies in [true, false] {
        let to = share.folder("share").wire().into_owned();
        let (events, from, config) = (events(), vec![source.clone()], VolumeCopyConfig::default());
        let (one, root) = ("smb-1".to_string(), "root".to_string());
        let started = if copies {
            (share.engine)
                .start_volume_copy(events, one, from, root, to, config, Initiator::User, None)
                .await
        } else {
            (share.engine)
                .start_volume_move(events, one, from, root, to, config, Initiator::User, None)
                .await
        };
        let refused = started.map(|_| ());
        assert!(
            matches!(&refused, Err(WriteOperationError::DestinationExists { .. })),
            "{refused:?}"
        );
    }
    assert_eq!(share.holds("share"), ["plain.txt"]);
}
