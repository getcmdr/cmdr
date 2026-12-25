//! A picked file or link on a mounted share: Samba acts on what a link leads to when the OS's mount
//! asks, so a delete took that file and a move took that folder away. Over the direct connection a
//! link goes as itself; where there's none, everything goes as it always did, and nobody is asked.

use super::*;

impl Rig {
    /// Adds `picked/file.txt -> elsewhere/keep.txt`.
    fn with_a_link_to_a_file(self) -> Self {
        symlink(self.at("elsewhere/keep.txt"), self.at("picked/file.txt")).expect("symlink");
        self
    }

    fn is_direct(&self) -> bool {
        let volumes = Arc::clone(self.engine.volumes());
        let volume = cmdr_operation_log::rollback::VolumeLookup::get(&*volumes, SHARE).expect("registered");
        volume.backend_kind() == BackendKind::Smb
    }

    pub(super) async fn rename_picked(&self, rel: &str, name: &str) -> Result<(), crate::MutationError> {
        let to = crate::RenameTarget::edited_name(name);
        let from = app_path_of(&self.at(rel));
        self.engine
            .rename_managed(from, to, false, SHARE.to_string(), Initiator::User)
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_picked_link_to_a_file_leaves_that_file() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-delete").with_a_link_to_a_file();
    rig.delete(SHARE, "picked/file.txt", false).await.expect("the delete");
    rig.assert_target_kept("a picked link to a file");
    assert!(!is_link(&rig.at("picked/file.txt")), "the link went");
    assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0, "nobody is asked");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_a_picked_link_on_the_share_leaves_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    for name in ["link", "file.txt"] {
        let rig = Rig::connectable("picked-move").with_a_link_to_a_file();
        std::fs::create_dir(rig.at("target")).expect("mkdir");
        let picked = rig.at("picked").join(name);
        rig.transfer(true, (SHARE, picked.clone()), (SHARE, rig.at("target")), false)
            .await
            .expect("the move");
        rig.assert_target_kept(name);
        assert!(
            is_link(&rig.at("target").join(name)) && !is_link(&picked),
            "{name} moved"
        );
        // This disk renames a link as one, whoever asks; only the connection shows who did.
        assert!(rig.is_direct(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_a_picked_link_leaves_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-rename").with_a_link_to_a_file();
    for (name, new) in [("picked/link", "new"), ("picked/file.txt", "new.txt")] {
        rig.rename_picked(name, new).await.expect("the rename");
        rig.assert_target_kept(name);
        assert!(is_link(&rig.at("picked").join(new)), "{name} has its new name");
    }
}

/// A batch of renames goes the same way, before any row runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_rename_leaves_what_a_link_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-batch");
    let row = crate::BulkRenameRow {
        row_id: "0".to_string(),
        source: app_path_of(&rig.at("picked/link")),
        destination: app_path_of(&rig.at("picked/new")),
        expected_fingerprint: crate::SourceFingerprint::capture_local(&rig.at("picked/link")).expect("a fingerprint"),
    };
    let events = Arc::new(CollectorEventSink::new());
    let started = rig
        .engine
        .start_renames(
            Arc::clone(&events) as _,
            SHARE.to_string(),
            vec![row],
            Initiator::User,
            None,
        )
        .await
        .map(|started| started.operation)
        .expect("the batch starts");
    Rig::outcome(&events, Ok(started)).await.expect("the batch");
    rig.assert_target_kept("a batch rename");
    assert!(is_link(&rig.at("picked/new")));
}

/// A synchronize that removes a link lying right in its root holds no folder to ask about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_removes_a_link_in_its_root_as_a_link() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-sync");
    symlink(rig.at("elsewhere/keep.txt"), rig.at("extra.txt")).expect("symlink");
    let (_, outcome) = rig.sync_away("extra.txt", false).await;
    outcome.expect("the run finishes");
    rig.assert_target_kept("a synchronize");
    assert!(rig.is_direct());
}

/// Off the share, and into an archive: on their way before anything is read, over the connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_off_the_share_connects_before_it_reads_a_file() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-off").with_a_link_to_a_file();
    rig.transfer(
        true,
        (SHARE, rig.at("picked/file.txt")),
        ("root", rig.disk.to_path_buf()),
        false,
    )
    .await
    .expect("the move");
    rig.assert_target_kept("to another disk");
    assert_eq!(std::fs::read(rig.disk.join("file.txt")).expect("landed"), b"keep");
    assert!(rig.is_direct() && !is_link(&rig.at("picked/file.txt")));
}

/// No connection, for whatever reason: a file goes as it always did, without a question, and the
/// person's switch stays as they left it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_connection_a_file_goes_as_ever_and_nobody_is_asked() {
    for why in [
        LinkDoubt::SwitchedOffForShare,
        LinkDoubt::SwitchedOffForAll,
        LinkDoubt::SignInNeeded,
        LinkDoubt::NotReachable,
    ] {
        let rig = Rig::new("picked-none", Err(why));
        rig.delete(SHARE, "picked/own.txt", false).await.expect("a delete");
        rig.rename_picked("picked/sub/more.txt", "new.txt")
            .await
            .expect("a rename");
        let source = rig.at("picked/sub/new.txt");
        rig.transfer(true, (SHARE, source), ("root", rig.disk.to_path_buf()), false)
            .await
            .expect("a move");
        assert!(
            rig.disk.join("new.txt").exists() && !rig.at("picked/own.txt").exists(),
            "{why:?}"
        );
        assert!(!rig.is_direct());
        assert_eq!(rig.engine.volumes().times_share_was_asked(SHARE), 0, "{why:?}");
        assert_eq!(rig.engine.volumes().times_share_was_connected_soon(SHARE), 3, "{why:?}");
    }
}

/// The originals of a compress go over whatever it read them over: a connection made in between
/// would leave every one of them behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compresss_originals_never_change_connections_on_their_own() {
    let rig = Rig::connectable("picked-packed");
    let events = Arc::new(CollectorEventSink::new());
    let config = WriteOperationConfig {
        packed_by: Some("an earlier compress".to_string()),
        ..WriteOperationConfig::default()
    };
    let picked = vec![app_path_of(&rig.at("picked/own.txt"))];
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            picked,
            config,
            Some(SHARE.to_string()),
            Initiator::User,
            None,
        )
        .await;
    let _ = Rig::outcome(&events, started).await;
    assert_eq!(rig.engine.volumes().times_share_was_connected_soon(SHARE), 0);
}

/// What an Overwrite replaces can be a link too: through the mount, the file it leads to went, and
/// on macOS the new one with it (`mounted_links_test.rs`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwriting_a_link_to_a_file_leaves_that_file() {
    if skip_without_symlinks() {
        return;
    }
    for (is_move, from_the_share) in [(false, false), (true, false), (false, true), (true, true)] {
        let what = format!("move: {is_move}, from the share: {from_the_share}");
        let rig = Rig::connectable("picked-over").with_a_link_to_a_file();
        let (from, source) = match from_the_share {
            true => (SHARE, rig.at("file.txt")),
            false => ("root", rig.disk.join("file.txt")),
        };
        std::fs::write(&source, b"new").expect("write");
        rig.transfer(is_move, (from, source), (SHARE, rig.at("picked")), false)
            .await
            .expect("the transfer");
        rig.assert_target_kept(&what);
        let landed = rig.at("picked/file.txt");
        assert!(!is_link(&landed), "{what}: the link was replaced");
        assert_eq!(std::fs::read(landed).expect("landed"), b"new", "{what}");
        assert!(rig.is_direct(), "{what}");
    }
}

/// `~/nas/picked/file.txt`, with `nas` a link to the share: over the connection by the share's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_picked_link_through_a_link_to_the_share_leaves_its_file() {
    if skip_without_symlinks() {
        return;
    }
    for direct in [Ok(Reached::Directly), Err(LinkDoubt::SignInNeeded)] {
        let rig = Rig::new("picked-shortcut", direct).with_a_link_to_a_file();
        symlink(&rig.share, rig.disk.join("nas")).expect("symlink");
        let events = Arc::new(CollectorEventSink::new());
        let picked = app_path_of(&rig.disk.join("nas").join("picked").join("file.txt"));
        let started = rig
            .engine
            .delete_files_start(
                Arc::clone(&events) as _,
                vec![picked],
                WriteOperationConfig::default(),
                None,
                Initiator::User,
                None,
            )
            .await;
        Rig::outcome(&events, started).await.expect("the delete");
        rig.assert_target_kept("a picked link through a shortcut");
        assert!(!is_link(&rig.at("picked/file.txt")), "the link went");
        assert_eq!(rig.engine.volumes().times_share_was_connected_soon(SHARE), 1);
        assert_eq!(rig.is_direct(), direct.is_ok());
    }
}

/// The other half of a synchronize: a newer file takes the place of a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_that_replaces_a_link_leaves_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-sync-over");
    symlink(rig.at("elsewhere/keep.txt"), rig.at("extra.txt")).expect("symlink");
    let newer = rig.disk.join("extra.txt");
    std::fs::write(&newer, b"newer").expect("write");
    let volume = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
    let target = TargetExpectation::read(&*volume, &app_path_of(&rig.at("extra.txt")))
        .await
        .expect("readable");
    let run = SyncRun {
        left_volume_id: "root".to_string(),
        left_root: app_path_of(&rig.disk),
        right_volume_id: SHARE.to_string(),
        right_root: app_path_of(&rig.share),
        steps: vec![SyncStep::Copy {
            from: SyncSide::Left,
            rel_path: "extra.txt".to_string(),
            landing_rel_path: None,
            overwrite: true,
            source: crate::SourceFingerprint::capture_local(&newer).expect("a fingerprint"),
            target,
            size_hint: None,
            replacement: None,
        }],
        progress_interval_ms: 0,
        space_shortfall: crate::types::SpaceShortfall::Refuse,
        accept_hidden_links: false,
    };
    let events = Arc::new(CollectorEventSink::new());
    let started = rig.engine.start_sync(Arc::clone(&events) as _, run, Initiator::User);
    let started = started.await.map(|started| WriteOperationStartResult {
        operation_id: started.operation_id,
        operation_type: crate::types::WriteOperationType::Sync,
    });
    Rig::outcome(&events, started).await.expect("the run finishes");
    rig.assert_target_kept("a synchronize that replaces");
    assert!(rig.is_direct());
    assert_eq!(std::fs::read(rig.at("extra.txt")).expect("landed"), b"newer");
    assert!(!is_link(&rig.at("extra.txt")), "the link was replaced");
}

/// A new archive that takes the place of one that's a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compress_over_a_link_leaves_the_archive_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-zip");
    symlink(rig.at("elsewhere/keep.txt"), rig.at("old.zip")).expect("symlink");
    let events = Arc::new(CollectorEventSink::new());
    let config = VolumeCopyConfig {
        conflict_resolution: ConflictResolution::Overwrite,
        ..VolumeCopyConfig::default()
    };
    let started = rig
        .engine
        .start_volume_compress(
            Arc::clone(&events) as _,
            SHARE.to_string(),
            vec![app_path_of(&rig.at("picked/own.txt"))],
            SHARE.to_string(),
            app_path_of(&rig.at("old.zip")).wire().into_owned(),
            config,
            None,
            Initiator::User,
        )
        .await;
    Rig::outcome(&events, started).await.expect("the compress");
    rig.assert_target_kept("a compress over a link");
    assert!(!is_link(&rig.at("old.zip")), "the link was replaced");
    let scratch = |name: &str| name.contains(".cmdr-");
    let left: Vec<_> = cmdr_fs::dir_read::read_dir(&rig.share)
        .expect("list")
        .filter_map(|entry| entry.expect("an entry").file_name().into_string().ok())
        .filter(|name| scratch(name))
        .collect();
    assert!(left.is_empty(), "nothing of ours stays: {left:?}");
}

/// Editing a zip through a link saves into the zip it leads to, as on a local disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_of_a_linked_zip_lands_in_the_zip_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("picked-zip-edit");
    let real = rig.at("elsewhere/deep/real.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&real).expect("create"));
    for name in ["a.txt", "b.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .expect("start");
    }
    zip.finish().expect("finish");
    let linked = rig.at("box.zip");
    symlink(&real, &linked).expect("symlink");
    // The connection is up, as it is for a pane that listed the zip.
    crate::host::OperationVolumes::connect_share_soon(&**rig.engine.volumes(), SHARE).await;
    let volumes = Arc::clone(rig.engine.volumes());
    let inside = cmdr_operation_log::rollback::VolumeLookup::get(&*volumes, SHARE).expect("registered");
    volumes.route(&app_path_of(&linked), cmdr_fs::volume::RoutedKind::Archive, inside);
    let before = std::fs::read(&real).expect("read");
    let outcome = rig.delete(SHARE, "box.zip/a.txt", false).await;
    outcome.expect("the edit");
    assert!(is_link(&linked), "the link stays");
    assert_ne!(std::fs::read(&real).expect("read"), before, "the zip was edited");
}

/// Undoing a rename renames the link back, over the connection too: the share may be on its mount
/// again by then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_links_rename_leaves_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let log = crate::testing::TestOperationLog::opened("picked-undo");
    let journal = log.log().clone();
    let engine = TestOperations::with(move |builder| builder.operation_log(journal));
    let rig = Rig::on(engine, "picked-undo", Ok(Reached::Directly));
    rig.rename_picked("picked/link", "new").await.expect("the rename");
    assert!(is_link(&rig.at("picked/new")));

    let mounted = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
    rig.engine.volumes().register(SHARE, mounted);
    let mut op_id = None;
    wait_until_async(WAIT, "the rename to be journaled", || {
        let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read");
        let ops = cmdr_operation_log::store::recent_operations(&conn, 5).expect("ops");
        op_id = ops.into_iter().find(|op| op.ended_at.is_some()).map(|op| op.op_id);
        op_id.is_some()
    })
    .await;
    let events = Arc::new(CollectorEventSink::new());
    let undone = OperationId::from_wire(op_id.expect("just found"));
    rig.engine
        .dispatch_rollback(&undone, Initiator::User, None, Arc::clone(&events) as _)
        .expect("the undo starts");
    let back = rig.at("picked/link");
    wait_until_async(WAIT, "something to be back", || back.symlink_metadata().is_ok()).await;
    rig.assert_target_kept("an undo");
    assert!(is_link(&back), "it's the link that came back");
    assert!(rig.is_direct());
}
