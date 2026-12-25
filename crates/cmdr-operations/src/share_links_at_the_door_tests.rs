//! What no question before the start could cover: a link the mount gives away
//! (`share_links_given_away_tests.rs`) that an operation meets below what was picked, that turned up
//! after the question, or that something other than a delete, a move, or a copy changes. The calls
//! themselves refuse there (`cmdr_fs::dir_read::hidden_loops::refuse_acting_through`).

use super::*;

/// The person went on without a connection, and the folder holds a link the mount gives away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_on_still_stops_a_delete_at_a_link_the_mount_gives_away() {
    if skip_without_symlinks() {
        return;
    }
    for (to, name) in [("elsewhere/keep.txt", "a.txt"), ("elsewhere", "a folder")] {
        for volume_id in [SHARE, "root"] {
            let what = format!("{name} through {volume_id}");
            let rig = Rig::new("door-delete", Err(LinkDoubt::SignInNeeded));
            remove_link(&rig.at("picked/link")).expect("clear");
            symlink(rig.at(to), rig.at("picked").join(name)).expect("symlink");
            rig.give_links_away();
            match rig.delete(volume_id, "picked", true).await {
                Err(WriteOperationError::LinkOnMount { path, why, .. }) => {
                    assert_eq!(path, app_path_of(&rig.at("picked").join(name)).wire(), "{what}");
                    assert_eq!(why, LinkDoubt::SignInNeeded, "{what}");
                }
                other => panic!("{what}: {other:?}"),
            }
            rig.assert_target_kept(&what);
            assert!(is_link(&rig.at("picked").join(name)), "{what}");
        }
    }
}

/// A plain file when the delete asked, a link by the time its turn came.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_became_a_link_after_the_question_keeps_its_target() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("door-late", Err(LinkDoubt::NotReachable));
    rig.give_links_away();
    let (second, target) = (rig.at("picked/sub/more.txt"), rig.at("elsewhere/keep.txt"));
    let swap: Hook = Box::new({
        let second = second.clone();
        move || {
            std::fs::remove_file(&second).expect("clear");
            symlink(&target, &second).expect("symlink");
        }
    });
    let mount = Rig::volume_with(&rig.share, Reached::Mounted, &rig.questions, Some(swap));
    rig.engine.volumes().register(SHARE, mount);
    let events = Arc::new(CollectorEventSink::new());
    let picked = [rig.at("picked/own.txt"), second.clone()].map(|at| app_path_of(&at));
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            picked.to_vec(),
            WriteOperationConfig::default(),
            Some(SHARE.to_string()),
            Initiator::User,
            None,
        )
        .await;
    let outcome = Rig::outcome(&events, started).await;
    assert!(
        matches!(outcome, Err(WriteOperationError::LinkOnMount { .. })),
        "{outcome:?}"
    );
    rig.assert_target_kept("a link that turned up");
    assert!(is_link(&second));
}

/// The rename ran over the connection, which was gone when it was undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_links_rename_without_a_connection_leaves_both() {
    if skip_without_symlinks() {
        return;
    }
    let log = crate::testing::TestOperationLog::opened("door-undo");
    let journal = log.log().clone();
    let engine = TestOperations::with(move |builder| builder.operation_log(journal));
    let rig = Rig::on(engine, "door-undo", Ok(Reached::Directly));
    rig.rename_picked("picked/link", "new").await.expect("the rename");
    let mut op_id = None;
    wait_until_async(WAIT, "the rename to be journaled", || {
        let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read");
        let ops = cmdr_operation_log::store::recent_operations(&conn, 5).expect("ops");
        op_id = ops.into_iter().find(|op| op.ended_at.is_some()).map(|op| op.op_id);
        op_id.is_some()
    })
    .await;

    let mounted = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
    rig.engine.volumes().register(SHARE, mounted);
    let off = Err(LinkDoubt::SwitchedOffForShare);
    rig.engine.volumes().play_share(SHARE, &app_path_of(&rig.share), off);
    rig.give_links_away();
    let events = Arc::new(CollectorEventSink::new());
    let undone = OperationId::from_wire(op_id.expect("just found"));
    rig.engine
        .dispatch_rollback(&undone, Initiator::User, None, Arc::clone(&events) as _)
        .expect("the undo starts");
    wait_until_async(WAIT, "the undo to end", || {
        let conn = cmdr_operation_log::store::open_read_connection(log.db()).expect("read");
        let ops = cmdr_operation_log::store::recent_operations(&conn, 5).expect("ops");
        ops.len() > 1 && ops.iter().all(|op| op.ended_at.is_some())
    })
    .await;
    rig.assert_target_kept("an undo without a connection");
    assert!(is_link(&rig.at("picked/new")), "the link stays under its new name");
}

/// Saved through the mount, the archive the link leads to would be gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_of_a_linked_zip_is_refused_where_the_mount_gives_the_link_away() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("door-zip", Err(LinkDoubt::SwitchedOffForShare));
    let real = rig.at("real.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&real).expect("create"));
    for name in ["a.txt", "b.txt"] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .expect("start");
    }
    zip.finish().expect("finish");
    let linked = rig.at("box.zip");
    symlink(&real, &linked).expect("symlink");
    rig.give_links_away();
    let volumes = Arc::clone(rig.engine.volumes());
    let inside = cmdr_operation_log::rollback::VolumeLookup::get(&*volumes, SHARE).expect("registered");
    for zip in [&linked, &real] {
        volumes.route(
            &app_path_of(zip),
            cmdr_fs::volume::RoutedKind::Archive,
            Arc::clone(&inside),
        );
    }
    let before = std::fs::read(&real).expect("read");
    let outcome = rig.delete(SHARE, "box.zip/a.txt", false).await;
    assert!(
        matches!(outcome, Err(WriteOperationError::LinkOnMount { .. })),
        "{outcome:?}"
    );
    assert_eq!(std::fs::read(&real).expect("read"), before, "the archive is as it was");
    assert!(is_link(&linked));

    rig.delete(SHARE, "real.zip/a.txt", false)
        .await
        .expect("the archive itself");
    assert_ne!(
        std::fs::read(&real).expect("read"),
        before,
        "a real one is still edited"
    );
}

/// A mirror that puts a file where the share has a folder, or a file where it has a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_the_person_went_on_with_leaves_a_link_the_mount_gives_away() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("door-mirror", Err(LinkDoubt::SignInNeeded));
    rig.give_links_away();
    let steps = rig.file_for_picked(&mirrored::REVIEWED).await;
    let events = rig.mirror(steps, true).await;
    rig.assert_nothing_moved("a mirror over a folder with a link in it");
    let done: Vec<_> = events.source_items_done.lock_ignore_poison().clone();
    assert!(done.iter().all(|item| item.skip_reason.is_some()), "{done:?}");

    let rig = Rig::new("door-mirror-file", Err(LinkDoubt::SignInNeeded));
    remove_link(&rig.at("picked/link")).expect("clear");
    symlink(rig.at("elsewhere/keep.txt"), rig.at("picked/note.txt")).expect("symlink");
    rig.give_links_away();
    let reviewed = [
        "picked",
        "picked/own.txt",
        "picked/sub",
        "picked/sub/more.txt",
        "picked/note.txt",
    ];
    let steps = rig.file_for_picked(&reviewed).await;
    rig.mirror(steps, true).await;
    rig.assert_target_kept("a mirror over a folder with a link to a file in it");
    assert!(is_link(&rig.at("picked/note.txt")) && rig.at("picked/own.txt").exists());
}

/// The same where a folder above the replaced entry is the link: the entry is in the folder it leads
/// to, whose files nobody reviewed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_never_replaces_an_entry_behind_a_folder_the_mount_gives_away() {
    if skip_without_symlinks() {
        return;
    }
    let aside = SyncDeleteHow::MoveAside {
        folder_rel_path: ".cmdr-sync/deleted/2026-12-24 120000".into(),
    };
    for how in [SyncDeleteHow::Permanent, aside] {
        let what = format!("a mirror behind a link, {how:?}");
        let rig = Rig::new("door-mirror-behind", Err(LinkDoubt::SignInNeeded));
        rig.give_links_away();
        let newer = rig.disk.join("picked").join("link").join("deep");
        std::fs::create_dir_all(newer.parent().expect("a folder")).expect("mkdir");
        std::fs::write(&newer, b"a file now").expect("write");
        let volume = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
        let place = "picked/link/deep";
        let mut steps = Vec::new();
        for rel in ["picked/link/deep/below.txt", place] {
            let target = TargetExpectation::read(&*volume, &app_path_of(&rig.at(rel))).await;
            steps.push(SyncStep::Delete {
                side: SyncSide::Right,
                rel_path: rel.to_string(),
                how: how.clone(),
                target: target.expect("readable"),
                size_hint: None,
                replacement: Some(place.to_string()),
            });
        }
        steps.push(SyncStep::Copy {
            from: SyncSide::Left,
            rel_path: place.to_string(),
            landing_rel_path: None,
            overwrite: false,
            source: crate::SourceFingerprint::capture_local(&newer).expect("a fingerprint"),
            target: TargetExpectation::Absent,
            size_hint: None,
            replacement: Some(place.to_string()),
        });

        let events = rig.mirror(steps, true).await;

        rig.assert_nothing_moved(&what);
        let done: Vec<_> = events.source_items_done.lock_ignore_poison().clone();
        assert!(done.iter().all(|item| item.skip_reason.is_some()), "{what}: {done:?}");
    }
}

/// A synchronize deletes by path, so a folder on the way that's a link leads to somebody else's file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_never_goes_through_a_folder_the_mount_gives_away() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("door-sync", Err(LinkDoubt::SignInNeeded));
    rig.give_links_away();
    let (_, outcome) = rig.sync_away("picked/link/keep.txt", true).await;
    outcome.expect("the run finishes");
    rig.assert_nothing_moved("a synchronize");
}

/// On such a mount a tag's value replaces the content of the file the link leads to.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tag_never_goes_onto_a_link_the_mount_gives_away() {
    let rig = Rig::new("door-tag", Err(LinkDoubt::SwitchedOffForShare));
    symlink(rig.at("elsewhere/keep.txt"), rig.at("picked/file.txt")).expect("symlink");
    rig.give_links_away();
    let volume = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
    let link = app_path_of(&rig.at("picked/file.txt"));
    for outcome in [
        volume.write_xattr(&link, "user.tag", b"value").await,
        volume.remove_xattr(&link, "user.tag").await,
    ] {
        assert!(matches!(outcome, Err(VolumeError::LinkActsOnTarget(_))), "{outcome:?}");
    }
    rig.assert_target_kept("a tag");
}
