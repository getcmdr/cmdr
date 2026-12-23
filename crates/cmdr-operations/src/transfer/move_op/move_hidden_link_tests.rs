//! A move to another disk off a share the OS mounted, whose listings call a link a folder
//! (#2298): the copy-then-remove goes file by file through the local engine, so it would copy the
//! files behind the link and then remove them there.

use std::sync::Arc;

use cmdr_fs::testing::{FolderIds, TestDir, hide_links_under, skip_without_symlinks, symlink};

use super::cross_fs::move_with_staging;
use super::test_support::make_state;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{LinkDoubt, WriteOperationConfig, WriteOperationError};

const SHARE: &str = "smb://testnas.local/pub";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_another_disk_never_removes_through_a_hidden_link() {
    if skip_without_symlinks() {
        return;
    }
    for why in [
        LinkDoubt::SwitchedOffForShare,
        LinkDoubt::ServerTooOld,
        LinkDoubt::NotReachable,
    ] {
        let share = TestDir::new("move-hidden-link-share");
        let disk = TestDir::new("move-hidden-link-disk");
        std::fs::create_dir_all(share.join("elsewhere")).expect("mkdir");
        std::fs::write(share.join("elsewhere").join("keep.txt"), b"keep").expect("write");
        std::fs::create_dir_all(share.join("picked")).expect("mkdir");
        std::fs::write(share.join("picked").join("own.txt"), b"own").expect("write");
        symlink(share.join("elsewhere"), share.join("picked").join("link")).expect("symlink");
        let _hidden = hide_links_under(&share, FolderIds::Kept);

        let engine = TestOperations::new();
        engine.register_local_root();
        let mounted = Arc::new(cmdr_local::LocalVolume::local_folder(
            "pub",
            share.to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        engine.volumes().register(SHARE, mounted);
        engine.volumes().play_share(SHARE, &app_path_of(&share), Err(why));

        let (picked, landing) = (share.join("picked"), disk.to_path_buf());
        let state = make_state(&engine, 0);
        // On a thread of its own, as every local move runs.
        let result = tokio::task::spawn_blocking(move || {
            move_with_staging(
                &CollectorEventSink::new(),
                "move-hidden-link",
                &state,
                &[picked],
                &landing,
                &WriteOperationConfig::default(),
                0,
            )
        })
        .await
        .expect("the move doesn't panic");

        assert!(
            matches!(&result, Err(WriteOperationError::FoldersMayBeLinks { why: said, .. }) if *said == why),
            "{result:?}"
        );
        assert_eq!(
            std::fs::read(share.join("elsewhere").join("keep.txt")).unwrap_or_default(),
            b"keep",
            "{why:?}: the link's target keeps its file"
        );
        assert!(share.join("picked").join("own.txt").exists(), "{why:?}: nothing moved");
    }
}
