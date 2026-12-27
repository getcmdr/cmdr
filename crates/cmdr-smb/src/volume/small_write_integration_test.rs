//! What a real server makes of a small upload on its way to a free name
//! (`small_write.rs::write_and_land_impl`): the frames it costs, the date that
//! stays on, a name somebody took, and a connection lost inside it (requires
//! Docker SMB containers). `small_write_test.rs` and
//! `crates/cmdr-operations/tests/backend_suites/smb_small_upload_test.rs` play the
//! same moments, and the rarer servers, in memory.
//!
//! Same gating as every SMB cell: start the containers with
//! `apps/desktop/test/smb-servers/start.sh`, then run
//! `cargo nextest run smb_integration --run-ignored all`.

use super::frame_proxy::{Direction, FrameProxy, Then};
use super::read_stream::InlineReadStream;
use super::test_support::*;
use super::*;
use cmdr_fs::volume::{LandedWrite, StreamLength};
use std::time::SystemTime;

const COMMAND_AT: usize = 12;
const WRITE: u8 = 9;
/// The rename's request. `write_and_land` sends no other before its file landed.
const SET_INFO: u8 = 17;

fn data() -> Vec<u8> {
    (0..=250u8).cycle().take(4096).collect()
}

fn temp_beside(path: &str) -> String {
    format!("{path}{}small-write", cmdr_fs::staging::STAGING_TEMP_MARKER)
}

/// Writes [`data`] to `path` as the transfer engine does: to a temp beside it, and
/// on to its name.
async fn write_and_land(vol: &SmbVolume, path: &str, modified: Option<SystemTime>) -> Result<LandedWrite, VolumeError> {
    let data = data();
    let length = StreamLength::Known(data.len() as u64);
    assert!(vol.write_is_single_shot(length).await, "one frame carries it");
    vol.write_and_land(
        &app_at(vol.root(), &temp_beside(path)),
        &app_at(vol.root(), path),
        length,
        Box::new(InlineReadStream::new(data, modified)),
        &|_| std::ops::ControlFlow::Continue(()),
    )
    .await
}

/// The bytes at `path`, once the session that was cut off let go of it: Samba takes a moment to
/// notice, and the handle that wrote it shares nothing.
async fn content_once_let_go(vol: &SmbVolume, path: &str) -> Vec<u8> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match vol.open_read_stream(&app_at(vol.root(), path)).await {
            Err(VolumeError::FileInUse(_)) if tokio::time::Instant::now() < deadline => {
                // allowed-test-sleep: Samba lets go of a lost session's open on its own schedule, and only an open can tell
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            opened => return drain(opened.expect("the file opens")).await,
        }
    }
}

async fn names_in(vol: &SmbVolume, dir: &str) -> Vec<String> {
    let listed = vol.list_directory(&app_at(vol.root(), dir), None).await.unwrap();
    listed.into_iter().map(|entry| entry.name.wire().into_owned()).collect()
}

async fn fresh_dir(vol: &SmbVolume) -> String {
    let dir = test_dir_name();
    ensure_clean(vol, &dir).await;
    vol.create_directory(&app_at(vol.root(), &dir)).await.unwrap();
    dir
}

/// Two round trips and the stat every SMB write ends with: CREATE+WRITE+FLUSH on the
/// temp, then the rename and the CLOSE. A date costs one frame more, by path, since the
/// CLOSE stamps the server's.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_small_upload_lands_in_two_frames_with_its_date() {
    let vol = make_counting_volume().await;
    let dir = fresh_dir(&vol).await;
    let date_secs = cmdr_fs::volume::conformance::SOURCE_DATE_SECS;
    let date = std::time::UNIX_EPOCH + Duration::from_secs(date_secs);

    for (name, date, cost) in [("plain.bin", None, (3, 10)), ("dated.bin", Some(date), (4, 13))] {
        let path = format!("{dir}/{name}");
        let (requests, compounds) = request_counts(&vol).await;
        let landed = write_and_land(&vol, &path, date).await;
        let (requests_after, compounds_after) = request_counts(&vol).await;

        assert!(matches!(landed, Ok(LandedWrite::Landed(_))), "{name}: {landed:?}");
        assert_eq!((compounds_after - compounds, requests_after - requests), cost, "{name}");
        let path = app_at(vol.root(), &path);
        assert_eq!(
            drain(vol.open_read_stream(&path).await.unwrap()).await,
            data(),
            "{name}"
        );
        if date.is_some() {
            assert_eq!(vol.get_metadata(&path).await.unwrap().modified_at, Some(date_secs));
        }
    }
    let mut names = names_in(&vol, &dir).await;
    names.sort();
    assert_eq!(names, ["dated.bin", "plain.bin"], "no temp is left");

    ensure_clean(&vol, &dir).await;
}

/// Somebody has the name by the time the rename gets there. Theirs stays, byte for byte.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_small_uploads_rename_never_replaces() {
    let vol = make_docker_volume().await;
    let dir = fresh_dir(&vol).await;
    let path = format!("{dir}/taken.bin");
    let theirs = b"another writer's file";
    vol.create_file(&app_at(vol.root(), &path), theirs).await.unwrap();

    let landed = write_and_land(&vol, &path, None).await;

    assert!(
        matches!(landed, Ok(LandedWrite::RenameRefused(VolumeError::AlreadyExists(_)))),
        "{landed:?}"
    );
    assert_eq!(
        drain(vol.open_read_stream(&app_at(vol.root(), &path)).await.unwrap()).await,
        theirs
    );

    ensure_clean(&vol, &dir).await;
}

/// The connection goes as the bytes leave, and as the rename leaves with the temp whole
/// on the server. Neither puts anything at the file's name.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_small_upload_cut_off_leaves_nothing_at_its_name() {
    let direct = make_docker_volume().await;
    for cut_at in [WRITE, SET_INFO] {
        let proxy = FrameProxy::start(guest_port(), move || {
            move |direction, message: &mut [u8]| match direction == Direction::Requests && message[COMMAND_AT] == cut_at
            {
                true => Then::Cut,
                false => Then::Forward,
            }
        })
        .await;
        let vol = connect_smb_volume(
            "public",
            MountAnchor::at_share_root(TEST_MOUNT_ROOT),
            &cmdr_fs::volume::smb_volume_id("127.0.0.1", proxy.port(), "public"),
            SmbConnectionParams::new("127.0.0.1", "public", proxy.port(), None, None),
            VolumeHost::detached(),
        )
        .await
        .expect("connecting through the frame proxy");
        let dir = fresh_dir(&direct).await;
        let path = format!("{dir}/cut.bin");

        let landed = write_and_land(&vol, &path, None).await;

        if cut_at == WRITE {
            let error = landed.expect_err("nothing arrived");
            assert!(error.transport_fault().is_some(), "{error:?}");
            assert_eq!(names_in(&direct, &dir).await, Vec::<String>::new());
        } else {
            assert!(
                matches!(&landed, Ok(LandedWrite::CutOff(error)) if error.transport_fault().is_some()),
                "{landed:?}"
            );
            assert_eq!(content_once_let_go(&direct, &temp_beside(&path)).await, data());
            assert!(
                !direct.exists(&app_at(direct.root(), &path)).await,
                "nothing at its name"
            );
        }

        ensure_clean(&direct, &dir).await;
    }
}
