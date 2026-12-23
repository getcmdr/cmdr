//! A one-frame write the server takes only PART of, and what stays at the
//! user's filename afterwards (requires Docker SMB containers).
//!
//! smb2 reports a cut-short WRITE as `Error::InvalidData`, the same error a
//! reply it can't make sense of gives. One proves our CREATE emptied the name,
//! the other proves nothing, and only the message says which. So the backend
//! cleans up after neither (`write_stream.rs::create_succeeded_but_write_failed`),
//! and these cells hold both halves: the short file is reported and left, and
//! somebody else's file survives the look-alike error.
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

/// Writes `data` to the real name `path` the way the transfer layer does on a
/// single-shot promise: unstaged, in one frame.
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
/// done. What was stored stays: `InvalidData` can't prove the file is ours.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_small_upload_the_server_cuts_short_fails_and_stays_put() {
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

    for (name, mode) in [
        ("new.bin", WriteMode::CreateNew),
        ("claimed.bin", WriteMode::CreateOrReplace),
    ] {
        let path = format!("{dir}/{name}");
        let result = write_in_one_frame(&vol, &path, mode, &data).await;

        assert!(
            matches!(result, Err(VolumeError::IoError { .. })),
            "{mode:?}: half a file is not a written file, got {result:?}"
        );
        assert_eq!(
            drain(direct.open_read_stream(&app_at(direct.root(), &path)).await.unwrap()).await,
            data[..data.len() / 2],
            "{mode:?}: an error that proves nothing deletes nothing"
        );
        assert_eq!(
            vol.session_state(),
            ConnectionState::Direct,
            "{mode:?}: a cut-short write is not a dead connection"
        );
    }

    ensure_clean(&direct, &dir).await;
}

/// The reason nobody may match `InvalidData` in the cleanup: here the server
/// REFUSED the CREATE because another writer has the name, the answer arrives
/// unreadable, and smb2 reports the very same variant. A delete on it would
/// take their file.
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
        "the relabeled refusal must reach us as the look-alike error, ❌ not as `AlreadyExists`: {result:?}"
    );
    assert_eq!(
        drain(direct.open_read_stream(&app_at(direct.root(), &path)).await.unwrap()).await,
        theirs,
        "the other writer's file must survive"
    );

    ensure_clean(&direct, &dir).await;
}
