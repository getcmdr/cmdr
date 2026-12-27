//! A one-frame write the server takes only PART of, and what stays at the
//! user's filename afterwards (requires Docker SMB containers).
//!
//! A cut-short WRITE is `smb2::Error::ShortWrite`. When the write had to make a
//! new file, smb2 takes it back through its own open handle and says how that went
//! (`smb2::Leftover`), and Cmdr deletes by name only when it was kept
//! (`small_write.rs::settle_frame`). A write that may replace says nothing about
//! whose file is left, so its short file stays. A reply that makes no sense
//! (`InvalidData`) proves nothing either, so somebody else's file survives it.
//!
//! No fixture is such a server, so [`FrameProxy`] sits in front of the guest
//! one and rewrites the messages in between.

use super::frame_proxy::{Direction, FrameProxy, HEADER_LEN, u32_at};
use super::test_support::*;
use super::*;
use cmdr_fs::volume::{StreamLength, StreamWritten, WriteMode};

const STATUS_AT: usize = 8;
const COMMAND_AT: usize = 12;
const CREATE: u8 = 5;
const WRITE: u8 = 9;
/// `Length` in a WRITE request (MS-SMB2 § 2.2.21): how many bytes to store.
const WRITE_LENGTH_AT: usize = HEADER_LEN + 4;

async fn volume_through(proxy: &FrameProxy) -> SmbVolume {
    connect_smb_volume(
        "public",
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &cmdr_fs::volume::smb_volume_id("127.0.0.1", proxy.port(), "public"),
        SmbConnectionParams::new("127.0.0.1", "public", proxy.port(), None, None),
        VolumeHost::detached(),
    )
    .await
    .expect("connecting through the frame proxy")
}

/// Writes `data` to the real name `path` in one frame, as a caller that doesn't
/// stage does.
async fn write_in_one_frame(
    vol: &SmbVolume,
    path: &str,
    mode: WriteMode,
    data: &[u8],
) -> Result<StreamWritten, VolumeError> {
    let length = StreamLength::Known(data.len() as u64);
    assert!(
        vol.write_is_single_shot(length).await,
        "the write under test must be the one-frame one"
    );
    vol.write_from_stream(
        &app_at(vol.root(), path),
        mode,
        length,
        inline_read_stream(data.to_vec()),
        &|_| std::ops::ControlFlow::Continue(()),
    )
    .await
}

/// The server stores half of the bytes and says so. That must fail the write,
/// so the copy reports the file and a move keeps its source, ❌ never count as
/// done. A new file goes; one that may have replaced somebody's stays.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_small_write_the_server_cuts_short_takes_only_a_new_file_away() {
    // The WRITE asks for half of what it carries, so Samba stores half and
    // answers with that count: a server taking only part, played for real.
    let proxy = FrameProxy::start(guest_port(), || {
        |direction, message: &mut [u8]| {
            if direction == Direction::Requests && message[COMMAND_AT] == WRITE {
                let half = u32_at(message, WRITE_LENGTH_AT) / 2;
                message[WRITE_LENGTH_AT..WRITE_LENGTH_AT + 4].copy_from_slice(&half.to_le_bytes());
            }
        }
    })
    .await;
    let vol = volume_through(&proxy).await;
    let direct = make_docker_volume().await;
    let dir = test_dir_name();
    ensure_clean(&direct, &dir).await;
    direct.create_directory(&app_at(direct.root(), &dir)).await.unwrap();
    let data: Vec<u8> = (0..=250u8).cycle().take(4096).collect();

    let half = &data[..data.len() / 2];
    for (name, mode, left) in [
        ("new.bin", WriteMode::CreateNew, None),
        ("claimed.bin", WriteMode::CreateOrReplace, Some(half)),
    ] {
        let path = format!("{dir}/{name}");
        let result = write_in_one_frame(&vol, &path, mode, &data).await;

        assert!(
            matches!(result, Err(VolumeError::IoError { .. })),
            "{mode:?}: half a file is not a written file, got {result:?}"
        );
        let there = match direct.open_read_stream(&app_at(direct.root(), &path)).await {
            Ok(stream) => Some(drain(stream).await),
            Err(VolumeError::NotFound(_)) => None,
            Err(other) => panic!("{mode:?}: {other:?}"),
        };
        assert_eq!(there.as_deref(), left, "{mode:?}");
        assert_eq!(
            vol.session_state(),
            ConnectionState::Direct,
            "{mode:?}: a cut-short write is not a dead connection"
        );
    }

    ensure_clean(&direct, &dir).await;
}

/// The server REFUSED the CREATE because another writer has the name, and the
/// answer arrives unreadable. Nothing says whose file is there, so a delete would
/// take theirs.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_an_unreadable_refusal_never_deletes_another_writers_file() {
    // A refused CREATE's reply relabeled a success: its body isn't one, so it
    // doesn't parse. The write under test is the only one to meet a taken name.
    let proxy = FrameProxy::start(guest_port(), || {
        |direction, message: &mut [u8]| {
            if direction == Direction::Responses
                && message[COMMAND_AT] == CREATE
                && u32_at(message, STATUS_AT) == smb2::types::status::NtStatus::OBJECT_NAME_COLLISION.0
            {
                message[STATUS_AT..STATUS_AT + 4].fill(0);
            }
        }
    })
    .await;
    let vol = volume_through(&proxy).await;
    let direct = make_docker_volume().await;
    let dir = test_dir_name();
    ensure_clean(&direct, &dir).await;
    direct.create_directory(&app_at(direct.root(), &dir)).await.unwrap();
    let theirs = b"another writer's file";
    let path = format!("{dir}/taken.bin");
    direct.create_file(&app_at(direct.root(), &path), theirs).await.unwrap();

    let result = write_in_one_frame(&vol, &path, WriteMode::CreateNew, &[0xA5; 4096]).await;

    assert!(
        matches!(result, Err(VolumeError::IoError { .. })),
        "the relabeled refusal must reach us unreadable, ❌ not as `AlreadyExists`: {result:?}"
    );
    assert_eq!(
        drain(direct.open_read_stream(&app_at(direct.root(), &path)).await.unwrap()).await,
        theirs,
        "the other writer's file must survive"
    );

    ensure_clean(&direct, &dir).await;
}
