//! What follows a person's answer about hidden links, and the ways onto a share that name it some
//! other way: the "go on" reaches every engine, and a share reached through a link is still a share.

use super::*;
use crate::types::{ArchivePassword, CompressEncryption};
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;

/// The person's yes has to reach the engine that runs, or the same question comes back forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_on_anyway_lets_every_move_run() {
    if skip_without_symlinks() {
        return;
    }
    let unknown = |name: &str| Rig::new(name, Ok(Reached::DirectlyOnAnOldServer));

    let rig = Rig::new("go-disk", Err(LinkDoubt::SignInNeeded));
    rig.transfer(
        true,
        (SHARE, rig.at("picked/sub")),
        ("root", rig.disk.to_path_buf()),
        true,
    )
    .await
    .expect("to another disk");
    assert!(rig.disk.join("sub").join("more.txt").exists() && !rig.at("picked/sub").exists());

    let rig = unknown("go-disk-old");
    rig.transfer(
        true,
        (SHARE, rig.at("picked/sub")),
        ("root", rig.disk.to_path_buf()),
        true,
    )
    .await
    .expect("to another disk off an old server");
    assert!(rig.disk.join("sub").join("more.txt").exists() && !rig.at("picked/sub").exists());

    let rig = Rig::new("go-merge", Err(LinkDoubt::SignInNeeded));
    std::fs::create_dir_all(rig.at("target/sub")).expect("mkdir");
    rig.transfer(true, (SHARE, rig.at("picked/sub")), (SHARE, rig.at("target")), true)
        .await
        .expect("a merge on the share");
    assert!(rig.at("target/sub/more.txt").exists() && !rig.at("picked/sub").exists());

    let rig = Rig::new("go-overwrite", Err(LinkDoubt::SignInNeeded));
    let file = rig.disk.join("sub");
    std::fs::write(&file, b"a file now").expect("write");
    for is_move in [false, true] {
        rig.transfer(is_move, ("root", file.clone()), (SHARE, rig.at("picked")), true)
            .await
            .expect("a file over a folder");
        assert_eq!(std::fs::read(rig.at("picked/sub")).expect("landed"), b"a file now");
        rig.assert_target_kept("a folder with no link in it");
    }

    #[cfg(unix)]
    {
        let rig = Rig::new("go-zip", Err(LinkDoubt::SignInNeeded));
        std::fs::remove_file(rig.at("picked/link")).expect("clear");
        rig.move_into_a_zip(true).await.expect("into a zip");
        assert!(!rig.at("picked/own.txt").exists());
    }
}

/// A move ONTO the share takes nothing off it, so it's no more a question than a copy is, also
/// where its folder is there already and the two merge.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_onto_the_share_that_merges_asks_nobody() {
    if skip_without_symlinks() {
        return;
    }
    for why in [LinkDoubt::SwitchedOffForShare, LinkDoubt::ServerTooOld] {
        let rig = Rig::new("onto", Err(why));
        std::fs::create_dir_all(rig.disk.join("picked").join("sub")).expect("mkdir");
        std::fs::write(rig.disk.join("picked").join("sub").join("new.txt"), b"new").expect("write");
        rig.transfer(
            true,
            ("root", rig.disk.join("picked")),
            (SHARE, rig.share.to_path_buf()),
            false,
        )
        .await
        .expect("a move onto the share goes as today");
        assert!(rig.at("picked/sub/new.txt").exists() && rig.at("picked/sub/more.txt").exists());
        assert!(!rig.disk.join("picked").exists(), "{why:?}");
        rig.assert_nothing_moved("onto the share");
    }
}

/// `~/nas -> /Volumes/pub`: the pane's path names no share, and the delete still lands on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_reached_through_a_link_on_the_disk_is_still_a_share() {
    if skip_without_symlinks() {
        return;
    }
    let off = LinkDoubt::SwitchedOffForShare;
    let rig = Rig::new("shortcut", Err(off));
    symlink(&rig.share, rig.disk.join("nas")).expect("symlink");
    let events = Arc::new(CollectorEventSink::new());
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            vec![app_path_of(&rig.disk.join("nas").join("picked"))],
            WriteOperationConfig::default(),
            Some(root_volume_id()),
            Initiator::User,
            None,
        )
        .await;
    assert_eq!(doubt_of(Rig::outcome(&events, started).await, "delete"), off);
    rig.assert_nothing_moved("a delete through a link to the share");

    let away = rig.disk.join("away");
    std::fs::create_dir(&away).expect("mkdir");
    let source = rig.disk.join("nas").join("picked");
    let moved = rig.transfer(true, ("root", source), ("root", away), false).await;
    assert_eq!(doubt_of(moved, "move"), off);
    rig.assert_nothing_moved("a move through a link to the share");
}

/// Where nothing merges, a move within the share is one rename, however the share was reached.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_move_through_a_link_to_the_share_asks_nobody() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("shortcut-rename", Err(LinkDoubt::SwitchedOffForShare));
    symlink(&rig.share, rig.disk.join("nas")).expect("symlink");
    std::fs::create_dir(rig.at("target")).expect("mkdir");
    let nas = rig.disk.join("nas");
    rig.transfer(true, ("root", nas.join("picked")), ("root", nas.join("target")), false)
        .await
        .expect("the move finishes");
    assert!(is_link(&rig.at("target/picked/link")));
    rig.assert_target_kept("rename");
    assert_eq!(rig.engine.volumes().times_share_was_asked(&test_volume_id(SHARE)), 0);
}

/// Over the connection it goes by the share's own name, so the link goes and its target stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_delete_through_a_link_to_the_share_runs_over_its_connection() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("shortcut-direct");
    symlink(&rig.share, rig.disk.join("nas")).expect("symlink");
    let events = Arc::new(CollectorEventSink::new());
    let picked = app_path_of(&rig.disk.join("nas").join("picked"));
    let config = WriteOperationConfig::default();
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            vec![picked],
            config,
            None,
            Initiator::User,
            None,
        )
        .await;
    Rig::outcome(&events, started).await.expect("the delete finishes");
    rig.assert_target_kept("a delete through a link to the share");
    assert!(!rig.at("picked").exists());
    // This disk removes a link as one, whoever asks; only the question shows it was seen as a share.
    assert!(rig.engine.volumes().times_share_was_asked(&test_volume_id(SHARE)) > 0);
}

/// The share is mounted, and no volume serves it here yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_nobody_registered_yet_is_a_doubt() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("unregistered");
    rig.engine.volumes().only_mounted(&test_volume_id(SHARE), "pub");
    let outcome = rig.delete(&root_volume_id(), "picked", false).await;
    assert_eq!(doubt_of(outcome, "delete"), LinkDoubt::NotReachable);
    rig.assert_nothing_moved("a share no volume serves");
}

/// The server lists two folders that are one and won't say which is the link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_the_server_cant_settle_waits_for_the_persons_word() {
    let rig = Rig::connectable("undecided");
    std::fs::create_dir(rig.at("undecided")).expect("mkdir");
    // Picked behind another folder, and still the one that's named, with the one it's the same as.
    let picked = ["picked/sub", "undecided"].map(|rel| app_path_of(&rig.at(rel)));
    let guarded = rig.engine.hidden_links_guard(&test_volume_id(SHARE), &picked).await;
    match guarded {
        Some(WriteOperationError::FoldersMayBeLinks { path, same_as, why, .. }) => {
            assert_eq!(path, picked[1].wire());
            assert_eq!(same_as.as_deref(), Some("undecided link"));
            assert_eq!(why, LinkDoubt::SameFolder);
        }
        other => panic!("{other:?}"),
    }
    let outcome = rig.delete(&test_volume_id(SHARE), "undecided", false).await;
    assert_eq!(doubt_of(outcome, "delete"), LinkDoubt::SameFolder);
    assert!(rig.at("undecided").exists() && rig.at("picked/sub").exists());
    assert!(
        rig.engine
            .hidden_links_guard(&test_volume_id(SHARE), &picked[..1])
            .await
            .is_none(),
        "a plain one"
    );
    rig.delete(&test_volume_id(SHARE), "undecided", true)
        .await
        .expect("the person said go on");
    assert!(!rig.at("undecided").exists());
}

/// The delete stands still between its walk and its removals, as a dropped connection or a pause
/// makes it, and `sub` is a link by the time it carries on: to a folder with the same names in it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_became_a_link_during_a_wait_stops_the_delete() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("waited");
    for folder in ["picked/sub", "elsewhere/deep"] {
        for name in ["one.txt", "two.txt", "three.txt"] {
            std::fs::write(rig.at(folder).join(name), b"same").expect("write");
        }
    }
    let (sub, deep) = (rig.at("picked/sub"), rig.at("elsewhere/deep"));
    let hook: Hook = Box::new(move || {
        std::fs::remove_dir_all(&sub).expect("clear"); // allowed: a plain test folder
        symlink(&deep, &sub).expect("symlink");
    });
    let direct = Rig::volume_with(&rig.share, Reached::Directly, &rig.questions, Some(hook));
    let volumes = rig.engine.volumes();
    volumes.play_share(&test_volume_id(SHARE), &app_path_of(&rig.share), Ok(direct));
    let outcome = rig.delete(&test_volume_id(SHARE), "picked/sub", false).await;
    let WriteOperationError::ChangedWhileDisconnected { path, .. } = outcome.expect_err("stopped") else {
        panic!("expected the folder that changed");
    };
    assert_eq!(path, app_path_of(&rig.at("picked/sub")).wire());
    let kept = cmdr_fs::dir_read::read_dir(rig.at("elsewhere/deep"))
        .expect("list")
        .count();
    assert_eq!(kept, 4, "what the link leads to is whole");
}

/// A rename that lands on a folder merges into it, so it's asked about like a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_that_turns_into_a_merge_leaves_the_links_target() {
    if skip_without_symlinks() {
        return;
    }
    for off in [None, Some(LinkDoubt::SwitchedOffForShare)] {
        let rig = Rig::new("rename-merge", off.map_or(Ok(Reached::Directly), Err));
        std::fs::create_dir_all(rig.at("renamed/link")).expect("mkdir");
        let events = Arc::new(CollectorEventSink::new());
        let started = rig
            .engine
            .start_rename_by_move(
                Arc::clone(&events) as _,
                test_volume_id(SHARE),
                vec![(app_path_of(&rig.at("picked")), "renamed".to_string())],
                app_path_of(&rig.share).wire().into_owned(),
                VolumeCopyConfig::default(),
                Initiator::User,
            )
            .await;
        if let Ok(started) = &started {
            rig.answer_overwrite(&events, &started.operation_id).await;
        }
        let outcome = Rig::outcome(&events, started).await;
        match off {
            None => {
                outcome.expect("the rename finishes");
                rig.assert_target_kept("a rename that merges");
                assert!(rig.at("renamed/own.txt").exists(), "the rest moved");
            }
            Some(why) => {
                assert_eq!(doubt_of(outcome, "a rename that merges"), why);
                rig.assert_nothing_moved("a rename that merges");
            }
        }
    }
}

/// The merge showed up after the start's question: the move meets a folder that wasn't there, and
/// one of the two ends is a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_nobody_foresaw_never_runs_through_a_link() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("late-merge");
    std::fs::create_dir_all(rig.at("target/link")).expect("mkdir");
    let state = Arc::new(rig.engine.new_operation_state(Duration::ZERO));
    let (link, real, sub) = (rig.at("picked/link"), rig.at("target/link"), rig.at("picked/sub"));
    // On a thread of its own, as every local move runs.
    tokio::task::spawn_blocking(move || {
        for (source, dest) in [(&link, &real), (&sub, &link)] {
            let told = crate::share_links::FolderRemoval::for_a_merge(&state, source, dest);
            assert!(
                matches!(told.err(), Some(WriteOperationError::DestinationExists { .. })),
                "{source:?} into {dest:?}"
            );
        }
        let two_folders = crate::share_links::FolderRemoval::for_a_merge(&state, &sub, &real);
        assert!(two_folders.is_ok(), "two real folders merge");
    })
    .await
    .expect("asked");
    rig.assert_nothing_moved("the questions");
}

/// The share is on its direct connection already, to a server that can't say: a folder a file
/// replaces, and one that merges, are asked about there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_direct_connection_to_an_old_server_asks_like_a_mount_does() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("direct-old", Ok(Reached::DirectlyOnAnOldServer));
    let direct = Rig::volume(&rig.share, Reached::DirectlyOnAnOldServer, &rig.questions);
    rig.engine.volumes().register(&test_volume_id(SHARE), direct);
    let file = rig.disk.join("picked");
    std::fs::write(&file, b"a file now").expect("write");
    let target = rig.make_room_for_a_merge();
    let outcomes = [
        ("delete", rig.delete(&test_volume_id(SHARE), "picked", false).await),
        (
            "overwrite",
            rig.transfer(false, ("root", file), (SHARE, rig.share.to_path_buf()), false)
                .await,
        ),
        (
            "merge",
            rig.transfer(true, (SHARE, rig.at("picked")), (SHARE, target), false)
                .await,
        ),
    ];
    for (what, outcome) in outcomes {
        assert_eq!(doubt_of(outcome, what), LinkDoubt::ServerTooOld);
    }
    rig.assert_nothing_moved("an old server, directly");
}

/// The person's yes to an old server isn't a reason to stop asking it: what it does give away still
/// keeps its files, in an overwrite and a merge too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn going_on_anyway_still_takes_an_old_servers_hints() {
    if skip_without_symlinks() {
        return;
    }
    let hinting = |name: &str| Rig::new(name, Ok(Reached::DirectlyOnAServerWithHints));

    let rig = hinting("hint-overwrite");
    let file = rig.disk.join("picked");
    std::fs::write(&file, b"a file now").expect("write");
    rig.transfer(false, ("root", file), (SHARE, rig.share.to_path_buf()), true)
        .await
        .expect("a file over a folder");
    assert_eq!(std::fs::read(rig.at("picked")).expect("landed"), b"a file now");
    rig.assert_target_kept("an overwrite");

    let rig = hinting("hint-merge");
    let target = rig.make_room_for_a_merge();
    rig.transfer(true, (SHARE, rig.at("picked")), (SHARE, target), true)
        .await
        .expect("a merge");
    rig.assert_target_kept("a merge");

    let rig = hinting("hint-delete");
    rig.delete(&root_volume_id(), "picked", true).await.expect("a delete");
    rig.assert_target_kept("a delete");
}

/// Switched off between the connection and the question: the person's own switch, so they're
/// refused, ❌ never asked to go on, and a yes from before doesn't count either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_flipped_before_the_question_refuses_whoever_agreed_to_go_on() {
    if skip_without_symlinks() {
        return;
    }
    for already_direct in [false, true] {
        let rig = Rig::new("off-just-now", Ok(Reached::DirectlyUntilSwitchedOff));
        if already_direct {
            let direct = Rig::volume(&rig.share, Reached::DirectlyUntilSwitchedOff, &rig.questions);
            rig.engine.volumes().register(&test_volume_id(SHARE), direct);
        }
        for accept in [false, true] {
            let what = format!("already direct: {already_direct}, agreed: {accept}");
            let refused = rig.delete(&test_volume_id(SHARE), "picked", accept).await;
            assert_eq!(doubt_of(refused, &what), LinkDoubt::SwitchedOffForShare);
            rig.assert_nothing_moved(&what);
        }
    }
}

impl Rig {
    /// Packs `picked` into a new zip on the disk, as "Move into the archive" does before it
    /// deletes. Answers the compress's id.
    async fn pack_to_move(&self, protected: bool) -> Result<String, WriteOperationError> {
        // A file from the very second the compress reads it could still be changing, so it would stay.
        for file in ["picked/own.txt", "picked/sub/more.txt"] {
            let opened = std::fs::File::options().write(true).open(self.at(file)).expect("open");
            let long_ago = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
            opened.set_modified(long_ago).expect("date it");
        }
        let events = Arc::new(CollectorEventSink::new());
        let config = VolumeCopyConfig {
            remember_originals: true,
            ..VolumeCopyConfig::default()
        };
        let encryption = protected.then(|| CompressEncryption {
            password: ArchivePassword::new("test-password-1".to_string()).expect("not empty"),
            encrypt_filenames: false,
        });
        let started = self
            .engine
            .start_volume_compress(
                Arc::clone(&events) as _,
                test_volume_id(SHARE),
                vec![app_path_of(&self.at("picked"))],
                root_volume_id(),
                app_path_of(&self.disk.join("out.zip")).wire().into_owned(),
                config,
                encryption,
                Initiator::User,
            )
            .await;
        let id = started
            .as_ref()
            .map(|started| started.operation_id.clone())
            .unwrap_or_default();
        Self::outcome(&events, started).await.map(|()| id)
    }

    async fn delete_packed(&self, packed_by: &str, accept: bool) -> Result<(), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let config = WriteOperationConfig {
            packed_by: Some(packed_by.to_string()),
            accept_hidden_links: accept,
            ..WriteOperationConfig::default()
        };
        let picked = vec![app_path_of(&self.at("picked"))];
        let started = self
            .engine
            .delete_files_start(
                Arc::clone(&events) as _,
                picked,
                config,
                Some(test_volume_id(SHARE)),
                Initiator::User,
                None,
            )
            .await;
        Self::outcome(&events, started).await
    }
}

/// Packing removes nothing, and no connection gets more out of an old server, so only the delete
/// after it asks. Asked twice, a protected zip could never go on: its password isn't kept for a
/// second start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_new_archive_off_an_old_server_asks_at_its_delete() {
    if skip_without_symlinks() {
        return;
    }
    for direct in [Ok(Reached::DirectlyOnAnOldServer), Err(LinkDoubt::ServerTooOld)] {
        for protected in [false, true] {
            let rig = Rig::new("pack-old", direct);
            let packed_by = rig.pack_to_move(protected).await.expect("the compress runs");
            rig.assert_nothing_moved("packing");

            let refused = rig.delete_packed(&packed_by, false).await;
            assert_eq!(doubt_of(refused, "its delete"), LinkDoubt::ServerTooOld);
            rig.assert_nothing_moved("a refused delete");

            rig.delete_packed(&packed_by, true).await.expect("the person's yes");
            assert!(!rig.at("picked/own.txt").exists(), "what was packed goes");
        }
    }
}

/// Where a connection could still settle it, it's asked for before anything is packed: one made
/// only for the delete would leave every original behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_into_a_new_archive_off_a_switched_off_share_packs_nothing() {
    if skip_without_symlinks() {
        return;
    }
    for why in [LinkDoubt::SwitchedOffForShare, LinkDoubt::SignInNeeded] {
        let rig = Rig::new("pack-off", Err(why));
        let refused = rig.pack_to_move(false).await.map(|_| ());
        assert_eq!(doubt_of(refused, "packing"), why);
        assert!(!rig.disk.join("out.zip").exists(), "nothing was packed");
        rig.assert_nothing_moved("packing");
    }
}

/// Two names of one folder: a delete that takes both takes the folder either way, and nobody is
/// asked. A synchronize deletes by path, so what goes under one name is gone under the other, where
/// it was meant to stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_out_of_both_names_of_one_folder_waits_for_the_persons_word() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("twins-sync");
    let real = rig.at("picked/undecided");
    std::fs::create_dir_all(real.join("deep")).expect("mkdir");
    for name in ["stays.txt", "goes.txt"] {
        std::fs::write(real.join("deep").join(name), b"x").expect("write");
    }
    symlink(&real, rig.at("picked/undecided link")).expect("symlink");
    let both = ["picked/undecided", "picked/undecided link"].map(|rel| app_path_of(&rig.at(rel)));
    assert!(
        rig.engine
            .hidden_links_guard(&test_volume_id(SHARE), &both)
            .await
            .is_none(),
        "a delete of both"
    );

    // 40 folders come first, as in a mirror of any size.
    let mut gone: Vec<String> = Vec::new();
    for index in 0..40 {
        let folder = rig.at("picked").join(format!("old {index}"));
        std::fs::create_dir(&folder).expect("mkdir");
        std::fs::write(folder.join("a.txt"), b"a").expect("write");
        gone.push(format!("picked/old {index}/a.txt"));
    }
    gone.push("picked/undecided/deep/goes.txt".to_string());
    gone.push("picked/undecided link/deep/stays.txt".to_string());
    let (_, outcome) = rig.sync_all_away(&gone, false).await;
    match outcome {
        Err(WriteOperationError::FoldersMayBeLinks { why, same_as, .. }) => {
            assert_eq!(
                (why, same_as.as_deref()),
                (LinkDoubt::SameFolder, Some("undecided link"))
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(real.join("deep").join("stays.txt").exists());
}
