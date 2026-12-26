//! Which destinations a group may be built with.
//!
//! The executor fences an archive-changeset route against a bound transfer, which is the
//! right backstop and the wrong layer on its own: it fires AFTER the user approved, so a
//! user-started copy-into-zip would work while an approved one refused. The constraint
//! belongs here, where a refusal costs the agent a retry and costs the user nothing.

use super::super::*;
use cmdr_fs::location::Location;

fn at(path: &str) -> Location {
    Location {
        volume_id: "root".to_string(),
        path: path.to_string(),
    }
}

/// The host's word is final, whatever the path looks like. What the app answers for an archive, a
/// repo's history, and the ordinary places beside them: `crates/cmdr-tools/src/suggestions/tests/destination.rs`.
#[test]
fn a_place_a_route_serves_cannot_be_a_destination() {
    let place = "/Users/someone/Desktop/backup.zip/invoices";
    let asked = std::cell::RefCell::new(String::new());
    let refused = WritableDestination::new(at(place), |path| {
        *asked.borrow_mut() = path.wire().into_owned();
        true
    });
    assert_eq!(refused, Err(UnwritableDestination::Routed));
    assert_eq!(*asked.borrow(), place);
}

/// A stored destination is its app path's own text, and reads back typed: a trailing `/`
/// goes, so the folder a review names is the one the write lands in.
#[test]
fn a_destination_is_stored_as_its_app_path() {
    let destination = WritableDestination::new(at("/Users/someone/Documents/Invoices/"), |_| false).expect("writable");
    assert_eq!(destination.location().path, "/Users/someone/Documents/Invoices");
    assert!(
        WritableDestination::new(at("Documents/Invoices"), |_| false) == Err(UnwritableDestination::NotAPath),
        "a relative path names no place"
    );
    assert!(
        WritableDestination::new(at("/Users/someone/x/../Invoices"), |_| false) == Err(UnwritableDestination::NotAPath),
        "a `..` is the MCP path door's to answer, before a group is built"
    );
}

/// A destination whose name holds an escape (a folder whose name isn't Unicode text) is a
/// place like any other: its escaped spelling reaches the starts, which decode it at
/// `to_native`.
#[test]
fn an_escape_range_destination_is_a_place_like_any_other() {
    let escape = char::from_u32(0x10_FEC3).expect("a private-use code point");
    assert!(WritableDestination::new(at(&format!("/Users/someone/caf{escape}")), |_| false).is_ok());
}

/// A row an older build stored with a `..` names no place without its volume's answer: it
/// reads as no destination, so its approval refuses (`TargetMissing`), never a lexical guess.
#[test]
fn a_legacy_destination_holding_a_dot_dot_reads_as_none() {
    let conn = super::migrated_conn();
    let group_id = super::group_with_ops(&conn, 1);
    conn.execute(
        "UPDATE proposals SET destination = '/Users/someone/x/../Invoices' WHERE id = ?1",
        [group_id],
    )
    .expect("an older build's row");
    let group = get_group(&conn, group_id).expect("read").expect("exists");
    assert_eq!(group.destination, None);
}
