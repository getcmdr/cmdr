use super::{LinkSense, LinkSenseCell, NameSays, name_says, sense_of};
use crate::volume::state::SessionGeneration;
use smb2::types::status::NtStatus;

/// Each row measured on real servers (`DETAILS.md` § "Which servers name a link").
#[test]
fn a_sambas_age_is_read_off_two_requests_that_change_nothing() {
    let (ok, denied) = (NtStatus::SUCCESS, NtStatus::ACCESS_DENIED);
    let not_a_reparse_point = NtStatus(0xC000_0275);
    assert_eq!(sense_of(&[ok, denied, denied]), LinkSense::Stat, "4.22 and 4.23");
    assert_eq!(
        sense_of(&[ok, denied, not_a_reparse_point]),
        LinkSense::StatAndName,
        "4.21"
    );
    for about_the_buffer in [NtStatus(0xC000_0206), NtStatus(0xC000_0278)] {
        assert_eq!(
            sense_of(&[ok, about_the_buffer, not_a_reparse_point]),
            LinkSense::PerhapsName,
            "4.18 to 4.20"
        );
    }
    assert_eq!(
        sense_of(&[ok, not_a_reparse_point, not_a_reparse_point]),
        LinkSense::Place,
        "4.15 and 4.16"
    );
    let no_such_request = NtStatus(0xC000_0010);
    assert_eq!(
        sense_of(&[ok, not_a_reparse_point, no_such_request]),
        LinkSense::Place,
        "4.12"
    );
    assert_eq!(
        sense_of(&[ok, no_such_request, no_such_request]),
        LinkSense::Nothing,
        "not a Samba"
    );
    assert_eq!(
        sense_of(&[denied, denied, denied]),
        LinkSense::Nothing,
        "nothing opened"
    );
    assert_eq!(sense_of(&[]), LinkSense::Nothing);
}

/// Only the servers whose every link is given away, but for one to a folder beside it: ❌ never one
/// where a wrong guess costs files.
#[test]
fn a_server_nobody_measured_is_never_said_to_tell() {
    for tells in [
        LinkSense::Windows,
        LinkSense::Stat,
        LinkSense::StatAndName,
        LinkSense::PerhapsName,
    ] {
        assert!(tells.tells(), "{tells:?}");
    }
    for silent in [LinkSense::Place, LinkSense::Nothing] {
        assert!(!silent.tells(), "{silent:?}");
    }
}

/// A server can come back from a restart as another Samba: what was learned of the last one says
/// nothing about it, and an operation that set out on the old answer has to hear so.
#[test]
fn a_new_session_is_asked_anew_and_an_old_promise_is_noticed() {
    let (before, after) = (
        SessionGeneration::FIRST,
        SessionGeneration::after(SessionGeneration::FIRST),
    );
    let cell = LinkSenseCell::default();
    cell.learned(before, LinkSense::Stat);
    assert!(cell.answer(LinkSense::Stat));
    cell.keep_id("album", 7);
    assert_eq!(cell.get(before), Some(LinkSense::Stat));
    assert_eq!(cell.get(after), None, "nobody asked this server yet");

    cell.learned(after, LinkSense::Place);
    assert_eq!(cell.id_of("album"), None, "nor about this folder");
    assert!(cell.broke_its_word(LinkSense::Place));
    assert!(!cell.answer(LinkSense::Place), "whoever asks now hears it can't");
    assert!(!cell.broke_its_word(LinkSense::Place), "and set out knowing it");
}

/// A picked link to the folder beside it goes unasked where the server names it. One that comes back
/// as a Samba that names fewer may still tell, and yet not that link.
#[test]
fn a_server_that_comes_back_naming_fewer_links_broke_its_word() {
    let cell = LinkSenseCell::default();
    assert!(cell.answer(LinkSense::StatAndName));
    assert!(cell.broke_its_word(LinkSense::PerhapsName));
    assert!(!cell.broke_its_word(LinkSense::StatAndName), "the same one again");
    assert!(!cell.broke_its_word(LinkSense::Stat), "nor a newer one");
    assert!(cell.answer(LinkSense::PerhapsName), "asked anew, it tells what it can");
    assert!(!cell.broke_its_word(LinkSense::PerhapsName));
}

#[test]
fn a_link_the_server_would_act_through_is_forgotten_once_a_folder_stands_there() {
    let cell = LinkSenseCell::default();
    cell.note("album/link", true);
    assert!(cell.was_told_apart("album/link") && !cell.was_told_apart("album"));
    cell.note("album/link", false);
    assert!(!cell.was_told_apart("album/link"));
}

#[test]
fn a_folder_is_called_by_its_own_name_and_a_link_by_another() {
    assert_eq!(name_says("album/2024", "album/2024"), NameSays::Itself);
    assert_eq!(name_says("album/link", "beside"), NameSays::Another);
    assert_eq!(name_says("album/current", "album/2024"), NameSays::Another);
}

#[test]
fn a_folder_asked_for_in_another_spelling_is_still_itself() {
    assert_eq!(name_says("Album/caf\u{e9}", "album/cafe\u{301}"), NameSays::Itself);
}

/// A link to a namesake reads like a folder reached through a link further up, so the two folders
/// are compared: ❌ never a guess.
#[test]
fn its_own_name_in_another_folder_settles_nothing() {
    assert_eq!(name_says("album/raw", "beside/raw"), NameSays::ItsNameIn("beside"));
    assert_eq!(
        name_says("current/2024", "releases/five/2024"),
        NameSays::ItsNameIn("releases/five")
    );
    assert_eq!(name_says("current/2024", "2024"), NameSays::ItsNameIn(""));
}
