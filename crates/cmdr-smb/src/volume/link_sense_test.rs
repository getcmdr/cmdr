use super::{LinkSense, LinkSenseCell, is_the_folder_itself, sense_of};
use smb2::types::status::NtStatus;

/// Each row measured on real servers (`DETAILS.md` § "Which servers name a link").
#[test]
fn a_sambas_age_is_read_off_two_requests_that_change_nothing() {
    let (ok, denied) = (NtStatus::SUCCESS, NtStatus::ACCESS_DENIED);
    let not_a_reparse_point = NtStatus(0xC000_0275);
    assert_eq!(sense_of(&[ok, denied, denied]), LinkSense::Stat, "4.23");
    assert_eq!(
        sense_of(&[ok, denied, not_a_reparse_point]),
        LinkSense::StatAndName,
        "4.21 and 4.22"
    );
    for about_the_buffer in [NtStatus(0xC000_0206), NtStatus(0xC000_0278), not_a_reparse_point] {
        assert_eq!(
            sense_of(&[ok, about_the_buffer, not_a_reparse_point]),
            LinkSense::Blind,
            "older"
        );
    }
    assert_eq!(sense_of(&[denied, denied, denied]), LinkSense::Blind, "nothing opened");
    assert_eq!(sense_of(&[]), LinkSense::Blind);
}

#[test]
fn a_link_told_by_its_name_is_forgotten_once_a_folder_stands_there() {
    let cell = LinkSenseCell::default();
    cell.note_told_by_name("album/link", true);
    assert!(cell.was_told_by_name("album/link") && !cell.was_told_by_name("album"));
    cell.note_told_by_name("album/link", false);
    assert!(!cell.was_told_by_name("album/link"));
}

#[test]
fn a_folder_resolves_to_its_own_name_and_a_link_to_another() {
    assert!(is_the_folder_itself("album/2024", "album/2024", None));
    assert!(!is_the_folder_itself("album/link", "beside", Some("album")));
    // A link to a folder of its own name, elsewhere.
    assert!(!is_the_folder_itself("album/raw", "beside/raw", Some("album")));
}

#[test]
fn a_folder_asked_for_in_another_spelling_is_still_itself() {
    assert!(is_the_folder_itself("Album/caf\u{e9}", "album/cafe\u{301}", None));
}

/// Everything below a link further up resolves under the link's target, real folders too.
#[test]
fn a_folder_below_a_link_is_told_by_the_folder_above_it() {
    assert!(is_the_folder_itself(
        "current/2024",
        "releases/five/2024",
        Some("releases/five")
    ));
    assert!(!is_the_folder_itself("current/link", "beside", Some("releases/five")));
    assert!(is_the_folder_itself("current/2024", "2024", Some("")));
}

/// Without the folder above, a name that differs is no folder: ❌ never a guess.
#[test]
fn a_name_nobody_can_place_is_not_the_folder() {
    assert!(!is_the_folder_itself("current/2024", "releases/five/2024", None));
}
