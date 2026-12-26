//! Which places the app says a route serves, asked the way a proposal asks: a group can't be built to
//! write there. That a stored destination is its app path's own text is `cmdr-main-db`'s to hold.

use super::super::input::{GroupProblem, writable};
use cmdr_fs::location::Location;

fn at(path: &str) -> Location {
    Location {
        volume_id: "root".to_string(),
        path: path.to_string(),
    }
}

#[test]
fn an_ordinary_folder_is_a_writable_destination() {
    assert!(writable(at("/Users/someone/Documents/Invoices")).is_ok());
}

/// The compress target IS an archive, and that is the point of compress. Only a path that
/// continues INSIDE one is refused.
#[test]
fn the_archive_file_itself_is_a_writable_destination() {
    assert!(writable(at("/Users/someone/Desktop/backup.zip")).is_ok());
}

#[test]
fn a_path_inside_an_archive_cannot_be_a_destination() {
    for inside in [
        "/Users/someone/Desktop/backup.zip/invoices",
        "/Users/someone/Desktop/backup.zip/nested/deeper",
        "/Users/someone/Desktop/archive.tar.gz/inside",
    ] {
        assert!(
            writable(at(inside)) == Err(GroupProblem::DestinationTakesNoWrites),
            // allowed-pluralize-noun: "continues" is the verb here, not a plural noun.
            "{inside} continues inside an archive, so no group may write there"
        );
    }
}

/// A folder that merely has an archive-ish name somewhere ABOVE it is still refused, because
/// the routing splits on the first archive component whatever follows it. The check and the
/// routing must agree, or the fence fires on a group the proposal layer allowed.
#[test]
fn the_constraint_matches_where_the_routing_splits() {
    assert!(writable(at("/Users/someone/backup.zip/a/b/c")) == Err(GroupProblem::DestinationTakesNoWrites));
}

/// A repo's virtual `.git` trees take no writes either, and for the same reason:
/// there is nothing on disk to write to. Refusing here costs the agent a retry;
/// refusing after approval costs the user a decision they made for nothing.
#[test]
fn a_path_inside_a_repos_history_cannot_be_a_destination() {
    crate::file_system::git::wiring::set_virtual_portal_enabled(true);
    for inside in [
        "/Users/someone/code/cmdr/.git/branches",
        "/Users/someone/code/cmdr/.git/branches/main/src",
        "/Users/someone/code/cmdr/.git/stash/0",
    ] {
        assert!(
            writable(at(inside)) == Err(GroupProblem::DestinationTakesNoWrites),
            "{inside} is the portal's, so no group may write there"
        );
    }

    // The real entries under `.git/` are ordinary local files and stay writable.
    assert!(writable(at("/Users/someone/code/cmdr/.git")).is_ok());
    assert!(writable(at("/Users/someone/code/cmdr/.git/hooks")).is_ok());
}
