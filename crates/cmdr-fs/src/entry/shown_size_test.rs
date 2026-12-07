use super::{ShownSizes, ShownSums, on_disk_differs};
use proptest::prelude::*;

#[test]
fn smart_picks_the_smaller_size() {
    // Compressed or sparse: on disk is smaller.
    assert_eq!(ShownSizes::of(Some(10_000), Some(4_096)).smart, Some(4_096));
    // A tiny file in a 4 KiB block: content is smaller.
    assert_eq!(ShownSizes::of(Some(10), Some(4_096)).smart, Some(10));
}

#[test]
fn a_dataless_cloud_file_shows_its_content_size() {
    let sizes = ShownSizes::of(Some(1_000_000), Some(0));
    assert_eq!(sizes.smart, Some(1_000_000));
    assert_eq!(sizes.physical, Some(0));
    assert_eq!(sizes.logical, Some(1_000_000));
}

#[test]
fn no_on_disk_size_falls_back_to_the_content_size() {
    assert_eq!(
        ShownSizes::of(Some(7), None),
        ShownSizes {
            logical: Some(7),
            physical: Some(7),
            smart: Some(7),
            on_disk_differs: false,
        }
    );
}

#[test]
fn no_content_size_shows_the_on_disk_one_where_it_can() {
    assert_eq!(
        ShownSizes::of(None, Some(4_096)),
        ShownSizes {
            logical: None,
            physical: Some(4_096),
            smart: Some(4_096),
            on_disk_differs: false,
        }
    );
    assert_eq!(ShownSizes::of(None, None), ShownSizes::default());
}

#[test]
fn on_disk_differs_needs_both_a_half_and_200_mb() {
    // Both thresholds, either direction.
    assert!(on_disk_differs(Some(600_000_000), Some(300_000_000)));
    assert!(on_disk_differs(Some(300_000_000), Some(600_000_000)));
    // Exactly at both boundaries: 200 MB apart, 50% of the smaller.
    assert!(on_disk_differs(Some(600_000_000), Some(400_000_000)));
    // Just under the absolute one.
    assert!(!on_disk_differs(Some(599_999_999), Some(400_000_000)));
    // Relative only (50 MB apart), absolute only (25%).
    assert!(!on_disk_differs(Some(100_000_000), Some(50_000_000)));
    assert!(!on_disk_differs(Some(1_000_000_000), Some(800_000_000)));
    // Equal, a zero side (a dataless placeholder), or a missing side.
    assert!(!on_disk_differs(Some(1_000_000_000), Some(1_000_000_000)));
    assert!(!on_disk_differs(Some(500_000_000), Some(0)));
    assert!(!on_disk_differs(Some(0), Some(500_000_000)));
    assert!(!on_disk_differs(None, Some(500_000_000)));
    assert!(!on_disk_differs(Some(500_000_000), None));
    // And it rides on the row's shown sizes.
    assert!(ShownSizes::of(Some(600_000_000), Some(300_000_000)).on_disk_differs);
}

#[test]
fn an_empty_file_shows_zero() {
    assert_eq!(ShownSizes::of(Some(0), Some(0)).smart, Some(0));
}

#[test]
fn a_serialized_entry_carries_its_shown_sizes_and_reads_back() {
    use crate::entry::FileEntry;
    let mut file = FileEntry::new("a.mov".into(), "/a.mov".into(), false, false);
    file.size = Some(600_000);
    file.physical_size = Some(0);
    let json = serde_json::to_value(&file).expect("serializes");
    assert_eq!(json["shownSize"]["smart"], 600_000);
    assert_eq!(json["shownSize"]["physical"], 0);
    assert!(json.get("nodeId").is_none());
    let mut without = json.clone();
    let back: FileEntry = serde_json::from_value(json).expect("reads back, ignoring shownSize");
    assert_eq!(back.size, Some(600_000));
    without.as_object_mut().expect("an object").remove("shownSize");
    let back: FileEntry = serde_json::from_value(without).expect("reads back without shownSize too");
    assert_eq!(back.size, Some(600_000));

    let mut folder = FileEntry::new("dir".into(), "/dir".into(), true, false);
    folder.recursive_size = Some(10);
    folder.recursive_physical_size = Some(4_096);
    assert_eq!(
        serde_json::to_value(&folder).expect("serializes")["shownSize"]["smart"],
        10
    );
}

fn any_size() -> impl Strategy<Value = Option<u64>> {
    prop_oneof![Just(None), Just(Some(0)), (0u64..1_000_000_000_000).prop_map(Some),]
}

proptest! {
    /// #1357: a selection's size never passes its folder's total, under any setting,
    /// whatever mix of dataless, sizeless, and normal rows the folder holds.
    #[test]
    fn a_subsets_sums_never_pass_the_wholes(
        rows in proptest::collection::vec((any_size(), any_size(), any::<bool>()), 0..64),
    ) {
        let mut total = ShownSums::default();
        let mut selected = ShownSums::default();
        for (logical, physical, is_selected) in rows {
            let sizes = ShownSizes::of(logical, physical);
            total.add(sizes);
            if is_selected {
                selected.add(sizes);
            }
        }
        prop_assert!(selected.logical <= total.logical);
        prop_assert!(selected.physical <= total.physical);
        prop_assert!(selected.smart <= total.smart);
    }

    /// The smart size is always one of the two sizes the row has.
    #[test]
    fn smart_is_one_of_the_rows_own_sizes(logical in any_size(), physical in any_size()) {
        let smart = ShownSizes::of(logical, physical).smart;
        prop_assert!(smart.is_none() || smart == logical || smart == physical);
    }
}
