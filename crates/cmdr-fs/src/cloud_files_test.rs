//! The Cloud Files rule over hand-built attributes and tags, the fake attribute source: only a
//! sync engine's filter can set a recall bit or a cloud tag, so no test can make a real
//! placeholder. The Windows cells read real, ordinary files.

use super::*;

const DIRECTORY: u32 = 0x10;
const ARCHIVE: u32 = 0x20;
const OFFLINE: u32 = 0x1000;
const UNPINNED: u32 = 0x0010_0000;
/// `IO_REPARSE_TAG_CLOUD_6`, the tag OneDrive's placeholders carry (provider nibble 6).
const ONEDRIVE_TAG: u32 = 0x9000_601A;
const SYMLINK_TAG: u32 = 0xA000_000C;

#[test]
fn an_ordinary_file_is_not_a_cloud_item() {
    assert_eq!(placeholder_state(ARCHIVE, 0), PlaceholderState::NotCloud);
    assert_eq!(placeholder_state(DIRECTORY, 0), PlaceholderState::NotCloud);
}

#[test]
fn a_file_whose_bytes_are_on_the_server_is_online_only() {
    // OneDrive's dehydrated file: the cloud tag, recall on data access, and often OFFLINE too.
    let attributes = ARCHIVE | REPARSE_POINT | RECALL_ON_DATA_ACCESS | OFFLINE | UNPINNED;
    assert_eq!(
        placeholder_state(attributes, ONEDRIVE_TAG),
        PlaceholderState::OnlineOnly
    );
}

#[test]
fn a_folder_not_yet_filled_in_is_online_only() {
    let attributes = DIRECTORY | REPARSE_POINT | RECALL_ON_OPEN;
    assert_eq!(
        placeholder_state(attributes, ONEDRIVE_TAG),
        PlaceholderState::OnlineOnly
    );
}

/// A recall bit is the kernel's word that a provider owns the item, tag or no tag.
#[test]
fn a_recall_bit_alone_is_enough() {
    assert_eq!(
        placeholder_state(ARCHIVE | RECALL_ON_DATA_ACCESS, 0),
        PlaceholderState::OnlineOnly
    );
}

#[test]
fn a_hydrated_placeholder_is_locally_available() {
    assert_eq!(
        placeholder_state(ARCHIVE | REPARSE_POINT, ONEDRIVE_TAG),
        PlaceholderState::LocallyAvailable
    );
    assert_eq!(
        placeholder_state(ARCHIVE | REPARSE_POINT | UNPINNED, ONEDRIVE_TAG),
        PlaceholderState::LocallyAvailable,
        "unpinned: the provider may free it, but its bytes are here now"
    );
    assert_eq!(
        placeholder_state(DIRECTORY | REPARSE_POINT, 0x9000_001A),
        PlaceholderState::LocallyAvailable,
        "the bare `IO_REPARSE_TAG_CLOUD` is the same tag"
    );
}

#[test]
fn a_pinned_placeholder_is_always_kept() {
    assert_eq!(
        placeholder_state(ARCHIVE | REPARSE_POINT | PINNED, ONEDRIVE_TAG),
        PlaceholderState::AlwaysKept
    );
}

/// Pinned but not downloaded yet: the bytes still aren't here, which is what every caller acts on.
#[test]
fn pinned_but_still_on_the_server_is_online_only() {
    let attributes = ARCHIVE | REPARSE_POINT | PINNED | RECALL_ON_DATA_ACCESS;
    assert_eq!(
        placeholder_state(attributes, ONEDRIVE_TAG),
        PlaceholderState::OnlineOnly
    );
}

/// `attrib +P` pins any file, and a symlink is a reparse point too: neither is a cloud item.
#[test]
fn pin_bits_and_other_reparse_points_outside_a_sync_root_mean_nothing() {
    assert_eq!(placeholder_state(ARCHIVE | PINNED, 0), PlaceholderState::NotCloud);
    assert_eq!(placeholder_state(ARCHIVE | UNPINNED, 0), PlaceholderState::NotCloud);
    assert_eq!(
        placeholder_state(ARCHIVE | REPARSE_POINT | PINNED, SYMLINK_TAG),
        PlaceholderState::NotCloud
    );
    assert_eq!(
        placeholder_state(ARCHIVE, ONEDRIVE_TAG),
        PlaceholderState::NotCloud,
        "the tag field means nothing without the reparse-point attribute"
    );
}

#[test]
fn only_a_recall_bit_means_the_bytes_are_elsewhere() {
    assert!(holds_no_local_bytes(RECALL_ON_DATA_ACCESS));
    assert!(holds_no_local_bytes(DIRECTORY | RECALL_ON_OPEN));
    assert!(!holds_no_local_bytes(ARCHIVE | REPARSE_POINT | PINNED));
    assert!(!holds_no_local_bytes(OFFLINE), "an HSM's offline bit isn't Cloud Files");
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;

    #[test]
    fn a_real_ordinary_file_and_folder_read_as_not_cloud() {
        let dir = tempfile::tempdir().expect("a scratch dir");
        let file = dir.path().join("plain.txt");
        std::fs::write(&file, b"x").expect("a plain file");
        assert_eq!(placeholder_state_at(&file), Some(PlaceholderState::NotCloud));
        assert_eq!(placeholder_state_at(dir.path()), Some(PlaceholderState::NotCloud));
    }

    #[test]
    fn a_missing_item_has_no_state() {
        let dir = tempfile::tempdir().expect("a scratch dir");
        assert_eq!(placeholder_state_at(&dir.path().join("gone.txt")), None);
    }
}

/// Only a cloud provider can make a stub (`SF_DATALESS`, a recall bit), so no test can make one:
/// what's pinned here is that an ordinary file, and one that isn't there, never read as online-only,
/// so no caller trusts a name or waits on a download for a file that's on the disk.
#[test]
fn an_ordinary_file_and_a_missing_one_are_not_online_only() {
    let dir = tempfile::tempdir().expect("a scratch dir");
    let file = dir.path().join("photos.zip");
    std::fs::write(&file, b"PK\x03\x04").expect("a plain file");
    assert!(!is_online_only_at(&file));
    assert!(!is_online_only_at(dir.path()));
    assert!(!is_online_only_at(&dir.path().join("gone.zip")));
}
