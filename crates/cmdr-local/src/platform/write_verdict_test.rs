use super::{LeadsTo, Probed, may_be_on_a_share, write_verdict};
use cmdr_fs::volume::{UnwritableReason, WriteAccess};

const READ_ONLY: WriteAccess = WriteAccess::Unwritable {
    reason: UnwritableReason::ReadOnlyFilesystem,
};

fn local(read_only_volume: bool, may_add_file: Option<bool>) -> Probed {
    Probed {
        read_only_volume,
        may_add_file,
        on_a_share: false,
    }
}

#[test]
fn a_read_only_volume_wins_over_whatever_the_dacl_says() {
    for dacl in [Some(true), Some(false), None] {
        assert_eq!(write_verdict(local(true, dacl)), READ_ONLY, "{dacl:?}");
        let shared = Probed {
            on_a_share: true,
            ..local(true, dacl)
        };
        assert_eq!(write_verdict(shared), READ_ONLY, "{dacl:?} on a share");
    }
}

#[test]
fn the_dacl_decides_on_a_writable_local_volume() {
    assert_eq!(write_verdict(local(false, Some(true))), WriteAccess::Writable);
    assert_eq!(
        write_verdict(local(false, Some(false))),
        WriteAccess::Unwritable {
            reason: UnwritableReason::NoPermission
        }
    );
}

#[test]
fn a_dacl_nobody_could_read_is_unknown_never_a_guess() {
    assert_eq!(write_verdict(local(false, None)), WriteAccess::Unknown);
}

/// A share's DACL names the server's accounts, so a local `AccessCheck` refusal there must
/// never block a copy the server would take; its grant still counts.
#[test]
fn a_share_dacl_refusal_is_unknown_and_its_grant_is_writable() {
    let on_share = |may_add_file| Probed {
        on_a_share: true,
        ..local(false, may_add_file)
    };
    assert_eq!(write_verdict(on_share(Some(false))), WriteAccess::Unknown);
    assert_eq!(write_verdict(on_share(None)), WriteAccess::Unknown);
    assert_eq!(write_verdict(on_share(Some(true))), WriteAccess::Writable);
}

/// `C:\nas` is a link to a share and the folders below it can't be asked where they are (a server
/// refuses that below a folder this user can't list), so the link has to answer for them. Without
/// it the path reads as `C:`, and the server's DACL would block a copy the server takes.
#[test]
fn a_folder_that_cant_say_where_it_is_sits_where_the_nearest_one_above_it_does() {
    use LeadsTo::{LocalDisk, Share, WhereItsParentIs};
    assert!(may_be_on_a_share([
        WhereItsParentIs,
        WhereItsParentIs,
        Share,
        LocalDisk
    ]));
    assert!(!may_be_on_a_share([WhereItsParentIs, LocalDisk, Share]));
}

#[test]
fn a_link_nobody_can_follow_may_lead_to_a_share() {
    use LeadsTo::{Anywhere, LocalDisk, WhereItsParentIs};
    assert!(may_be_on_a_share([WhereItsParentIs, Anywhere, LocalDisk]));
}

/// A drive that can't name any of its folders (some RAM disks): the path's own drive letter
/// already said it's no share.
#[test]
fn a_path_no_level_of_which_can_say_is_taken_as_local() {
    assert!(!may_be_on_a_share([LeadsTo::WhereItsParentIs; 3]));
}
