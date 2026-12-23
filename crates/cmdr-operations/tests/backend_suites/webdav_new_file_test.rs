//! New file and New folder against a live WebDAV server, through the engine calls
//! the app and an agent make, plus the copy that can't land with a `MOVE`. A new
//! file must never replace one (`cmdr-webdav` `new_file.rs`, whose own cells have the
//! two pastes).
//!
//! ❗ What these prove depends on the server: Apache refuses a taken name by itself,
//! nginx and rclone replaced it. Aim them at one of those with
//! `CMDR_WEBDAV_TEST_URL` (`apps/desktop/test/webdav-servers/README.md` § "Against a
//! server of your own").

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;
use cmdr_operation_log::types::Initiator;
use cmdr_operations::testing::app_path_of;
use cmdr_operations::{ConflictResolution, MutationError, VolumeCopyConfig, WriteOperationError};
use cmdr_webdav::volume::testing::{not_for_your_own_server, scratch_dir_at};

use super::super::network_gated_source_test_support::gated_upload;
use super::super::network_safety_test_support::STAGED_ON_EVERY_BACKEND;
use super::super::network_semantics_test_support::{names_in, seed, try_read};
use super::super::network_transfer_test_support::{clean_deep, self_describing_bytes, start_copy};
use super::super::webdav_refusing_proxy_test_support::{Answer, PathRule, Refusal, through_a_refusing_proxy};
use super::super::webdav_test_support::{WebdavFixture, connect, fixture};
use crate::file_system::volume::manager::get_volume_manager;
use crate::operations_host::app_engine;

/// A live server in the app's registry, and a scratch folder on it.
async fn registered(tag: &str) -> (String, Arc<dyn Volume>, PathBuf) {
    let (remote, dir) = fixture().await;
    let id = cmdr_fs::testing::unique_test_id(tag);
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(&id), Arc::clone(&remote));
    (id, remote, dir)
}

/// The person's New file and an agent's `create_file` are one engine call, told apart
/// by who asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_new_file_lands_and_a_taken_name_keeps_its_file() {
    let (id, remote, dir) = registered("webdav-new-file").await;
    seed(remote.as_ref(), &dir, &[("notes.txt", b"the user's notes")]).await;

    for (who, name) in [(Initiator::User, "by-hand.txt"), (Initiator::Agent, "by-agent.txt")] {
        let create =
            |name: &str| app_engine().create_file_managed(Some(id.clone()), app_path_of(&dir), name.to_string(), who);
        create(name).await.expect("a new empty file lands");
        let taken = create("notes.txt").await;
        assert!(
            matches!(taken, Err(MutationError::AlreadyExists { .. })),
            "{who:?}: got {taken:?}"
        );
        assert_eq!(
            try_read(remote.as_ref(), &dir.join(name)).await.as_deref(),
            Some(b"".as_slice())
        );
    }

    assert_eq!(
        try_read(remote.as_ref(), &dir.join("notes.txt")).await.as_deref(),
        Some(b"the user's notes".as_slice())
    );
    assert_eq!(
        names_in(remote.as_ref(), &dir).await,
        ["by-agent.txt", "by-hand.txt", "notes.txt"]
    );
    clean_deep(remote.as_ref(), &dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_new_folder_on_a_taken_name_changes_nothing() {
    let (id, remote, dir) = registered("webdav-new-folder").await;
    seed(remote.as_ref(), &dir, &[("notes.txt", b"the user's notes")]).await;
    seed(remote.as_ref(), &dir.join("album"), &[("a.jpg", b"theirs")]).await;

    for name in ["notes.txt", "album"] {
        let taken = app_engine()
            .create_directory_managed(Some(id.clone()), app_path_of(&dir), name.to_string(), Initiator::User)
            .await;
        assert!(
            matches!(taken, Err(MutationError::AlreadyExists { .. })),
            "{name}: got {taken:?}"
        );
    }

    assert_eq!(
        try_read(remote.as_ref(), &dir.join("notes.txt")).await.as_deref(),
        Some(b"the user's notes".as_slice())
    );
    assert_eq!(
        try_read(remote.as_ref(), &dir.join("album/a.jpg")).await.as_deref(),
        Some(b"theirs".as_slice())
    );
    clean_deep(remote.as_ref(), &dir).await;
}

/// A server that won't let this account move anything still takes a new file, once it
/// has shown that `If-None-Match` keeps a taken name safe.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_new_file_lands_where_moving_is_forbidden() {
    if not_for_your_own_server("a server that honors `If-None-Match` on a PUT") {
        return;
    }
    let (proxy, remote) = through_a_refusing_proxy(Refusal {
        method: "MOVE",
        path: PathRule::Contains(".cmdr-tmp-"),
        status: 403,
        answer: Answer::AfterTheBody,
    })
    .await;
    let dir = cmdr_operations::testing::std_view(&scratch_dir_at(&remote).await);
    let at = |name: &str| app_path_of(&dir.join(name));

    remote.create_file(&at("a.txt"), b"ours").await.expect("it lands");
    let taken = remote.create_file(&at("a.txt"), b"again").await;
    remote.create_file(&at("b.txt"), b"").await.expect("an empty one");

    assert!(
        matches!(taken, Err(cmdr_fs::volume::VolumeError::AlreadyExists(_))),
        "got {taken:?}"
    );
    assert_eq!(
        try_read(&remote, &dir.join("a.txt")).await.as_deref(),
        Some(b"ours".as_slice())
    );
    assert_eq!(names_in(&remote, &dir).await, ["a.txt", "b.txt"], "and no scratch file");
    assert_eq!(proxy.refused(), 1, "the premise, asked once");
    clean_deep(&remote, &dir).await;
}

/// ❗ A server that answers the landing `MOVE` with 501, and someone else saving a file
/// at the name meanwhile: the copy used to go again straight onto that name, and
/// replace it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_a_copy_that_cant_move_never_replaces_a_file_saved_meanwhile() {
    let (proxy, remote) = through_a_refusing_proxy(Refusal {
        method: "MOVE",
        path: PathRule::Contains(".cmdr-tmp-"),
        status: 501,
        answer: Answer::AfterTheBody,
    })
    .await;
    let dir = cmdr_operations::testing::std_view(&scratch_dir_at(&remote).await);
    let remote: Arc<dyn Volume> = Arc::new(remote);
    // The other writer has a connection of their own, past the proxy.
    let direct = connect(WebdavFixture::Stock).await;
    let theirs_at = cmdr_operations::testing::std_view(direct.root()).join(dir.file_name().expect("a name"));

    // ❗ In this order: the premise below reads the proxy's running count.
    for someone_saves in [true, false] {
        let source = gated_upload(self_describing_bytes(STAGED_ON_EVERY_BACKEND, "ours")).await;
        let running = start_copy(
            "copy-without-move",
            Arc::clone(&source.volume),
            vec![PathBuf::from("/big.bin")],
            Arc::clone(&remote),
            dir.clone(),
            VolumeCopyConfig {
                conflict_resolution: ConflictResolution::Skip,
                ..VolumeCopyConfig::default()
            },
        )
        .await;
        source.gate.add_permits(2);
        crate::test_support::wait_until_async(Duration::from_secs(6), "the upload to get two chunks in", || {
            source.handed_out.load(std::sync::atomic::Ordering::SeqCst) >= 2
        })
        .await;
        if someone_saves {
            seed(&direct, &theirs_at, &[("big.bin", b"theirs")]).await;
        }
        source.gate.add_permits(10_000);
        running.settle().await;

        // A name taken by then stops the landing before its `MOVE`; the race after the
        // 501 is `copy_landing_race_tests.rs`'s, where it can be timed.
        assert_eq!(
            proxy.refused() >= 1,
            !someone_saves,
            "the premise: the landing was refused"
        );
        {
            let errors = running.events.errors.lock_ignore_poison();
            let error = &errors.first().expect("the copy says it couldn't place the file").error;
            let as_expected = match error {
                WriteOperationError::DestinationExists { .. } => someone_saves,
                WriteOperationError::NoOverwriteGuard { .. } => !someone_saves,
                _ => false,
            };
            assert!(as_expected, "someone_saves={someone_saves}: got {error:?}");
        }
        let expected: &[&str] = if someone_saves { &["big.bin"] } else { &[] };
        assert_eq!(
            names_in(&direct, &theirs_at).await,
            expected,
            "their file alone, and no temp"
        );
        if someone_saves {
            assert_eq!(
                try_read(&direct, &theirs_at.join("big.bin")).await.as_deref(),
                Some(b"theirs".as_slice())
            );
            clean_deep(&direct, &theirs_at.join("big.bin")).await;
        }
    }
    clean_deep(&direct, &theirs_at).await;
}
