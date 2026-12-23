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

    async fn rename_picked(&self, rel: &str, name: &str) -> Result<(), crate::MutationError> {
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
