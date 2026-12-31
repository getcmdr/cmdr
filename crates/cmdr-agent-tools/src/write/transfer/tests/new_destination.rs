//! A destination that isn't there yet.

use super::*;

/// `cmdr copy one.txt nowhere` makes a folder `nowhere`, so the question has to know that it's new.
#[tokio::test(flavor = "multi_thread")]
async fn a_plan_says_whether_the_destination_has_to_be_made() {
    let rig = rig();
    rig.make("docs/one.txt", "x");
    rig.dir("out");
    for kind in [TransferKind::Copy, TransferKind::Move] {
        for (into, is_new) in [("out", false), ("nowhere", true), ("nowhere/deep", true)] {
            let intent = planned(&rig, kind, &rig.params(&["docs/one.txt"], into)).await;
            assert_eq!(intent.destination_is_new, is_new, "{kind:?} into {into}");
        }
    }
    assert!(!rig.root.join("nowhere").exists(), "a plan makes nothing");
}
