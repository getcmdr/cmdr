//! A move between two shares of one SMB server, through the real engine (#1550,
//! require Docker SMB containers, the `smb-consumer-50shares` one).
//!
//! SMB can't rename across shares, so the engine copies then deletes, and the
//! copy rides `Volume::copy_on_server`: the bytes stay on the server, and the
//! client's wire carries control frames only. The backend's own cells (which
//! pairs qualify, the fallback, cancel) are
//! `crates/cmdr-smb/src/volume/copy_across_shares_test.rs`.
//!
//! A `#[path]` child of `smb_transfer_semantics_test.rs`, so it shares that
//! suite's platform gate.

use crate::operations_host::app_engine;
use crate::operations_host::backend_suites::smb_test_support::*;
use cmdr_operations::VolumeCopyConfig;
use cmdr_operations::testing::{
    CollectorEventSink, app_path_of, app_paths_of, move_volumes_with_progress, new_operation_state,
};

/// Big enough that streaming it (down and back up) would dwarf every control
/// frame the move costs.
const CLIP_BYTES: usize = 24 * 1024 * 1024;

/// What the whole move may cost on the client's wire, both ways and on both
/// volumes: the listings, stats, opens, and deletes, never the file.
const CONTROL_FRAMES_BUDGET: u64 = 2 * 1024 * 1024;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_move_between_two_shares_stays_on_the_server() {
    let host = crate::volume_host::host();
    let source = Arc::new(make_docker_share_volume_with_host("share_03", host.clone()).await);
    let dest = Arc::new(make_docker_share_volume_with_host("share_04", host).await);
    let dir = test_dir_name();
    for vol in [&source, &dest] {
        ensure_clean(vol, &dir).await;
        vol.create_directory(&app_at(vol.root(), &dir)).await.unwrap();
    }
    let clip: Vec<u8> = (0..CLIP_BYTES).map(|i| (i % 251) as u8).collect();
    source
        .create_directory(&app_at(source.root(), &format!("{dir}/album")))
        .await
        .unwrap();
    source
        .create_file(&app_at(source.root(), &format!("{dir}/album/clip.bin")), &clip)
        .await
        .unwrap();
    source
        .create_file(&app_at(source.root(), &format!("{dir}/album/notes.txt")), b"notes")
        .await
        .unwrap();
    let before = wire_bytes(&source) + wire_bytes(&dest);

    let source_vol: Arc<dyn Volume> = source.clone();
    let dest_vol: Arc<dyn Volume> = dest.clone();
    let state = Arc::new(new_operation_state(app_engine(), Duration::from_millis(200)));
    let result = move_volumes_with_progress(
        Arc::new(CollectorEventSink::new()),
        "test-op-smb-cross-share-move",
        &state,
        source_vol,
        &app_paths_of(&[PathBuf::from(share_path_on(&source, &format!("{dir}/album")))]),
        dest_vol,
        &app_path_of(Path::new(&share_path_on(&dest, &dir))),
        &VolumeCopyConfig::default(),
    )
    .await;
    assert!(result.is_ok(), "a move between two shares should succeed: {result:?}");

    let spent = wire_bytes(&source) + wire_bytes(&dest) - before;
    assert!(
        spent < CONTROL_FRAMES_BUDGET,
        "a move between two shares put too much on the client's wire (file {CLIP_BYTES}, wire {spent})"
    );
    assert_eq!(
        hash_volume_file(&*dest, &app_at(dest.root(), &format!("{dir}/album/clip.bin"))).await,
        hash_bytes(&clip),
        "the moved file holds exactly the source's bytes"
    );
    assert_eq!(
        dest.read_range(&app_at(dest.root(), &format!("{dir}/album/notes.txt")), 0, 64)
            .await
            .unwrap(),
        b"notes"
    );
    assert!(
        !source.exists(&app_at(source.root(), &format!("{dir}/album"))).await,
        "a completed move leaves no source behind"
    );
    ensure_clean(&source, &dir).await;
    ensure_clean(&dest, &dir).await;
}

/// `relative` as an absolute path under `vol`'s mount, the way a pane spells it
/// (`make_docker_share_volume` mounts `share` at `{TEST_MOUNT_ROOT}-{share}`).
fn share_path_on(vol: &cmdr_smb::volume::SmbVolume, relative: &str) -> String {
    format!("{TEST_MOUNT_ROOT}-{}/{relative}", vol.name())
}
