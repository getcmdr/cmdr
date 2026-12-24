//! A picked or replaced link on a mounted share without a direct connection, where the mount gives
//! it away: macOS does, on some Samba shares (#2438). Everything done to it there lands on what it
//! leads to, so the link and its target are both left alone, and the person hears why.

use super::*;

const NO_CONNECTION: [LinkDoubt; 4] = [
    LinkDoubt::SwitchedOffForShare,
    LinkDoubt::SwitchedOffForAll,
    LinkDoubt::SignInNeeded,
    LinkDoubt::NotReachable,
];

/// A share without a direct connection that gives its links away, `picked/file.txt ->
/// elsewhere/keep.txt` among them.
fn rig(name: &str, why: LinkDoubt) -> Rig {
    let rig = Rig::new(name, Err(why));
    symlink(rig.at("elsewhere/keep.txt"), rig.at("picked/file.txt")).expect("symlink");
    rig.give_links_away();
    rig
}

fn assert_named(outcome: Result<(), WriteOperationError>, link: &Path, kept_off_by: LinkDoubt, what: &str) {
    match outcome {
        Err(WriteOperationError::LinkOnMount {
            path,
            volume_id,
            share,
            why,
        }) => {
            assert_eq!(path, app_path_of(link).wire(), "{what}");
            assert_eq!((&*volume_id, &*share, why), (SHARE, "pub", kept_off_by), "{what}");
        }
        other => panic!("{what}: expected the link by name, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_a_link_leaves_it_and_its_file() {
    if skip_without_symlinks() {
        return;
    }
    for why in NO_CONNECTION {
        for volume_id in [SHARE, "root"] {
            let what = format!("{why:?} through {volume_id}");
            let rig = rig("given-delete", why);
            let outcome = rig.delete(volume_id, "picked/file.txt", false).await;
            assert_named(outcome, &rig.at("picked/file.txt"), why, &what);
            rig.assert_nothing_moved(&what);
            assert!(is_link(&rig.at("picked/file.txt")), "{what}");
            rig.delete(volume_id, "picked/own.txt", false)
                .await
                .expect("a plain file goes as ever");
            assert!(!rig.at("picked/own.txt").exists(), "{what}");
        }
    }
}

/// Asked before the first item goes, so a link further down the list keeps everything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_among_picked_files_stops_the_delete_before_anything_goes() {
    if skip_without_symlinks() {
        return;
    }
    for volume_id in [SHARE, "root"] {
        let rig = rig("given-several", LinkDoubt::SwitchedOffForShare);
        let events = Arc::new(CollectorEventSink::new());
        let picked = ["picked/own.txt", "picked/file.txt"].map(|rel| app_path_of(&rig.at(rel)));
        let started = rig
            .engine
            .delete_files_start(
                Arc::clone(&events) as _,
                picked.to_vec(),
                WriteOperationConfig::default(),
                Some(volume_id.to_string()),
                Initiator::User,
                None,
            )
            .await;
        let outcome = Rig::outcome(&events, started).await;
        let link = rig.at("picked/file.txt");
        assert_named(outcome, &link, LinkDoubt::SwitchedOffForShare, volume_id);
        rig.assert_nothing_moved(volume_id);
    }
}

/// `~/nas/picked/file.txt`, with `nas` a link to the share.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_picked_through_a_link_to_the_share_is_left_alone() {
    if skip_without_symlinks() {
        return;
    }
    let rig = rig("given-shortcut", LinkDoubt::SignInNeeded);
    symlink(&rig.share, rig.disk.join("nas")).expect("symlink");
    let events = Arc::new(CollectorEventSink::new());
    let picked = rig.disk.join("nas").join("picked").join("file.txt");
    let started = rig
        .engine
        .delete_files_start(
            Arc::clone(&events) as _,
            vec![app_path_of(&picked)],
            WriteOperationConfig::default(),
            None,
            Initiator::User,
            None,
        )
        .await;
    let outcome = Rig::outcome(&events, started).await;
    assert_named(outcome, &picked, LinkDoubt::SignInNeeded, "through a shortcut");
    rig.assert_nothing_moved("through a shortcut");
}

/// On the share a rename carried the target away, and off it the target went after the copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_a_link_leaves_it_and_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    // A folder that would be taken apart is asked about first, so "go on" comes before this.
    for (name, on_the_share, accept) in [
        ("file.txt", true, false),
        ("link", true, false),
        ("file.txt", false, false),
        ("link", false, true),
    ] {
        for from in [SHARE, "root"] {
            let what = format!("{name} from {from}, on the share: {on_the_share}");
            let rig = rig("given-move", LinkDoubt::NotReachable);
            std::fs::create_dir(rig.at("target")).expect("mkdir");
            let picked = rig.at("picked").join(name);
            let to = match on_the_share {
                true => (from, rig.at("target")),
                false => ("root", rig.disk.to_path_buf()),
            };
            let outcome = rig.transfer(true, (from, picked.clone()), to, accept).await;
            assert_named(outcome, &picked, LinkDoubt::NotReachable, &what);
            rig.assert_nothing_moved(&what);
            assert!(
                !rig.at("target").join(name).exists() && !rig.disk.join(name).exists(),
                "{what}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_a_link_leaves_it_and_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    for volume_id in [SHARE, "root"] {
        let rig = rig("given-rename", LinkDoubt::SwitchedOffForAll);
        for name in ["file.txt", "link"] {
            let from = rig.at("picked").join(name);
            let renamed = rig
                .engine
                .rename_managed(
                    app_path_of(&from),
                    crate::RenameTarget::edited_name("new"),
                    false,
                    volume_id.to_string(),
                    Initiator::User,
                )
                .await;
            match renamed {
                Err(crate::MutationError::LinkOnMount { path, share, why }) => {
                    assert_eq!(path, app_path_of(&from).wire(), "{volume_id}: {name}");
                    assert_eq!((&*share, why), ("pub", LinkDoubt::SwitchedOffForAll));
                }
                other => panic!("{volume_id}: {name}: {other:?}"),
            }
            rig.assert_nothing_moved(name);

            let row = crate::BulkRenameRow {
                row_id: "0".to_string(),
                source: app_path_of(&from),
                destination: app_path_of(&rig.at("picked/new")),
                expected_fingerprint: crate::SourceFingerprint::capture_local(&from).expect("a fingerprint"),
            };
            let events = Arc::new(CollectorEventSink::new());
            let batch = rig
                .engine
                .start_renames(events, volume_id.to_string(), vec![row], Initiator::User, None)
                .await;
            assert!(
                matches!(
                    &batch,
                    Err(crate::RenameStartError::Engine {
                        error: WriteOperationError::LinkOnMount { .. }
                    })
                ),
                "{volume_id}: {name}: {:?}",
                batch.err()
            );
            rig.assert_nothing_moved(name);
        }
    }
}

/// The loss this is about: through the mount, the old file and the new one both went.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overwriting_a_link_leaves_both_files() {
    if skip_without_symlinks() {
        return;
    }
    for is_move in [false, true] {
        for (from_the_share, to) in [(false, SHARE), (true, SHARE), (false, "root"), (true, "root")] {
            for name in ["file.txt", "link"] {
                let what = format!("{name}, move: {is_move}, from the share: {from_the_share}, into {to}");
                let rig = rig("given-over", LinkDoubt::NotReachable);
                let source = match from_the_share {
                    true => rig.at(name),
                    false => rig.disk.join(name),
                };
                let from = if from_the_share { to } else { "root" };
                std::fs::write(&source, b"new").expect("write");
                let outcome = rig
                    .transfer(is_move, (from, source.clone()), (to, rig.at("picked")), true)
                    .await;
                assert_named(outcome, &rig.at("picked").join(name), LinkDoubt::NotReachable, &what);
                rig.assert_nothing_moved(&what);
                assert!(is_link(&rig.at("picked").join(name)), "{what}");
                assert_eq!(std::fs::read(&source).expect("the new file stays"), b"new", "{what}");
                assert_no_scratch(&rig.at("picked"), &what);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_synchronize_keeps_a_link_it_would_remove() {
    if skip_without_symlinks() {
        return;
    }
    let rig = rig("given-sync", LinkDoubt::SwitchedOffForShare);
    symlink(rig.at("elsewhere/keep.txt"), rig.at("extra.txt")).expect("symlink");
    let (_, outcome) = rig.sync_away("extra.txt", false).await;
    outcome.expect("the run finishes");
    rig.assert_nothing_moved("a synchronize");
    assert!(is_link(&rig.at("extra.txt")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compress_over_a_link_leaves_the_archive_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    let rig = rig("given-zip", LinkDoubt::SignInNeeded);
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
    let outcome = Rig::outcome(&events, started).await;
    assert_named(outcome, &rig.at("old.zip"), LinkDoubt::SignInNeeded, "a compress");
    rig.assert_nothing_moved("a compress");
    assert!(is_link(&rig.at("old.zip")));
    assert_no_scratch(&rig.share, "a compress");
}

/// Over a connection that's allowed the link goes as itself, so nobody hears a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_goes_as_itself_where_the_share_connects() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::connectable("given-direct");
    symlink(rig.at("elsewhere/keep.txt"), rig.at("picked/file.txt")).expect("symlink");
    rig.give_links_away();
    rig.delete(SHARE, "picked/file.txt", false).await.expect("the delete");
    rig.assert_nothing_moved("connected");
    assert!(!is_link(&rig.at("picked/file.txt")));
}

fn assert_no_scratch(folder: &Path, what: &str) {
    let left: Vec<_> = cmdr_fs::dir_read::read_dir(folder)
        .expect("list")
        .filter_map(|entry| entry.expect("an entry").file_name().into_string().ok())
        .filter(|name| name.contains(".cmdr-"))
        .collect();
    assert!(left.is_empty(), "{what}: {left:?}");
}
