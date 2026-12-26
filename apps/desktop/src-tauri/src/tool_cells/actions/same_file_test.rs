//! The rule as a table: what each pairing of volumes, spellings, and nodes says. The listing half
//! runs over a volume whose names are their exact bytes. Real disks: `find_copies_test.rs`.

use crate::sync::test_support::{Disk, app};
use cmdr_agent_tools::place::VolumeFacts;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::location::Location;
use cmdr_fs::volume::Volume;
use cmdr_tools::testing::actions::same_file::*;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

const LOCAL: Ids = Ids {
    comparable: true,
    direct: false,
};
const TWO_SESSIONS: Ids = Ids {
    comparable: false,
    direct: true,
};
const A_MOUNT_AND_A_SESSION: Ids = Ids {
    comparable: false,
    direct: false,
};

fn node(device: u64, number: u128) -> Node {
    Node::Known(FileId::from_stored(device, number))
}

#[test]
fn on_one_volume_the_node_beats_the_spelling() {
    for (spelled, a, b, expected) in [
        (Spelling::Folded, node(1, 7), node(1, 7), Sameness::Itself),
        (Spelling::Folded, node(1, 7), node(1, 8), Sameness::Distinct),
        (Spelling::Different, node(1, 7), node(1, 7), Sameness::SameFile),
        (Spelling::Different, node(1, 7), node(1, 8), Sameness::Distinct),
        (Spelling::Different, Node::Untold, Node::Untold, Sameness::Distinct),
        (Spelling::Different, node(1, 7), Node::Silent, Sameness::Silent),
    ] {
        assert_eq!(
            judge(Kin::SameVolume(spelled), a, b, LOCAL),
            Judged::Settled(expected),
            "{spelled:?} {a:?} {b:?}"
        );
    }
    assert_eq!(
        judge(Kin::SameVolume(Spelling::Folded), Node::Untold, Node::Untold, LOCAL),
        Judged::AskTheListing
    );
}

#[test]
fn across_two_addresses_a_doubt_is_never_a_copy() {
    use Spelling::{Different, Exact, Folded};
    // The device half is each route's own, so only the numbers carry over.
    let (seven, seven_there, eight_there) = (node(1, 7), node(2, 7), node(2, 8));
    for (kin, b, ids, expected) in [
        (Kin::SameShare(Different), seven_there, TWO_SESSIONS, Sameness::SameFile),
        (Kin::SameShare(Exact), eight_there, TWO_SESSIONS, Sameness::Distinct),
        (
            Kin::SameShare(Exact),
            eight_there,
            A_MOUNT_AND_A_SESSION,
            Sameness::SameFile,
        ),
        (Kin::SameShare(Folded), Node::Untold, TWO_SESSIONS, Sameness::Maybe),
        (
            Kin::MaybeSameServer(Different),
            seven_there,
            TWO_SESSIONS,
            Sameness::Maybe,
        ),
        (
            Kin::MaybeSameServer(Exact),
            eight_there,
            TWO_SESSIONS,
            Sameness::Distinct,
        ),
        (
            Kin::MaybeSameServer(Exact),
            eight_there,
            A_MOUNT_AND_A_SESSION,
            Sameness::Maybe,
        ),
        (
            Kin::MaybeSameServer(Folded),
            Node::Untold,
            TWO_SESSIONS,
            Sameness::Maybe,
        ),
        (
            Kin::MaybeSameServer(Different),
            eight_there,
            A_MOUNT_AND_A_SESSION,
            Sameness::Distinct,
        ),
        (Kin::Unrelated, seven_there, LOCAL, Sameness::Distinct),
    ] {
        assert_eq!(
            judge(kin, seven, b, ids),
            Judged::Settled(expected),
            "{kin:?} {b:?} {ids:?}"
        );
    }
}

/// A server that matches names loosely opens either spelling but lists one, and names no nodes.
#[tokio::test]
async fn one_listed_name_is_one_file_and_two_are_two() {
    let disk = Disk::new("listed");
    let volume = Arc::clone(&disk.volume) as Arc<dyn Volume>;
    let at = |path: &str| {
        let location = Location {
            volume_id: disk.id.clone(),
            path: path.to_string(),
        };
        Place::new(location, Arc::clone(&volume), app(path))
    };
    let (facts, stop) = (VolumeFacts::default(), CancellationToken::new());
    let (composed, decomposed) = (at("/a/caf\u{e9}.jpg"), at("/a/cafe\u{301}.jpg"));
    disk.file(&decomposed.location.path, b"x", 1).await;

    assert_eq!(sameness(&facts, &composed, &decomposed, &stop).await, Sameness::Itself);

    disk.file(&composed.location.path, b"x", 1).await;
    assert_eq!(
        sameness(&facts, &composed, &decomposed, &stop).await,
        Sameness::Distinct
    );

    // No listing, no verdict.
    let (gone, gone_too) = (at("/gone/A.jpg"), at("/gone/a.jpg"));
    assert_eq!(sameness(&facts, &gone, &gone_too, &stop).await, Sameness::Silent);

    stop.cancel();
    assert_eq!(sameness(&facts, &composed, &decomposed, &stop).await, Sameness::Silent);
}
