//! The Change attributes start's wire request becomes exactly the change the dialog confirmed.

use crate::AttributesInside;
use cmdr_fs::metadata::{BitChange, DosAttributes, UserFlags};

use super::{AttributeChangeRequest, AttributeDos, AttributeFlag, AttributesInsideChoice};

fn request() -> AttributeChangeRequest {
    AttributeChangeRequest {
        mode_on: 0,
        mode_off: 0,
        flags_on: vec![],
        flags_off: vec![],
        dos_on: vec![],
        dos_off: vec![],
        smart_execute: false,
        inside: None,
    }
}

#[test]
fn mode_bits_turn_on_and_off_and_the_rest_keep() {
    let change = AttributeChangeRequest {
        mode_on: 0o100,
        mode_off: 0o022,
        ..request()
    }
    .change();

    assert_eq!(change.mode_bit(0o100), BitChange::On);
    assert_eq!(change.mode_bit(0o020), BitChange::Off);
    assert_eq!(change.mode_bit(0o002), BitChange::Off);
    assert_eq!(change.mode_bit(0o400), BitChange::Keep);
    assert!(!change.smart_execute());
}

#[test]
fn flags_and_dos_attributes_map_by_name() {
    let change = AttributeChangeRequest {
        flags_on: vec![AttributeFlag::Locked],
        flags_off: vec![AttributeFlag::Hidden],
        dos_on: vec![AttributeDos::ReadOnly, AttributeDos::Archive],
        dos_off: vec![AttributeDos::System],
        smart_execute: true,
        ..request()
    }
    .change();

    assert_eq!(change.flag(UserFlags::LOCKED), BitChange::On);
    assert_eq!(change.flag(UserFlags::HIDDEN), BitChange::Off);
    assert_eq!(change.dos_attribute(DosAttributes::READ_ONLY), BitChange::On);
    assert_eq!(change.dos_attribute(DosAttributes::ARCHIVE), BitChange::On);
    assert_eq!(change.dos_attribute(DosAttributes::SYSTEM), BitChange::Off);
    assert_eq!(change.dos_attribute(DosAttributes::HIDDEN), BitChange::Keep);
    assert!(change.smart_execute());
}

#[test]
fn an_untouched_request_changes_nothing() {
    assert!(request().change().is_empty());
}

#[test]
fn inside_maps_each_choice() {
    assert_eq!(request().inside(), None);
    let cases = [
        (AttributesInsideChoice::Files, AttributesInside::Files),
        (AttributesInsideChoice::Folders, AttributesInside::Folders),
        (AttributesInsideChoice::Both, AttributesInside::Both),
    ];
    for (choice, inside) in cases {
        let req = AttributeChangeRequest {
            inside: Some(choice),
            ..request()
        };
        assert_eq!(req.inside(), Some(inside));
    }
}
