use super::*;

const DEVICE: u64 = 7;

fn node(device: u64, node: u128) -> Option<FileId> {
    Some(FileId::from_stored(device, node))
}

fn asked_nothing() -> Option<u64> {
    panic!("no read of the file is needed here")
}

/// A file read on its own, with its link count.
fn read(node_id: Option<FileId>, links: Option<u64>) -> SizedNode {
    SizedNode {
        links,
        ..SizedNode::listed(10, node_id)
    }
}

#[test]
fn a_second_name_of_a_listed_file_doesnt_count_and_only_it_is_asked_for_its_links() {
    let mut seen = SeenNodes::default();
    let (a, b) = (
        SizedNode::listed(10, node(DEVICE, 1)),
        SizedNode::listed(10, node(DEVICE, 2)),
    );
    assert!(seen.first_sighting(&a, asked_nothing));
    assert!(seen.first_sighting(&b, asked_nothing));
    assert!(!seen.first_sighting(&a, || Some(2)), "its second name");
    assert!(!seen.first_sighting(&a, || Some(3)), "its third");
}

/// Two ReFS ids may differ in the high 64 bits alone, and a wide id is still one node.
#[test]
fn ids_wider_than_64_bits_are_told_apart_and_counted_once() {
    let mut seen = SeenNodes::default();
    let (low, wide, wider) = (
        SizedNode::listed(1, node(DEVICE, 5)),
        SizedNode::listed(1, node(DEVICE, (1 << 64) | 5)),
        SizedNode::listed(1, node(DEVICE, (2 << 64) | 5)),
    );
    for file in [&low, &wide, &wider] {
        assert!(seen.first_sighting(file, asked_nothing));
    }
    assert!(!seen.first_sighting(&wide, || Some(2)));
}

/// Some servers hand one id to many files. A repeated id whose file has one name is another
/// file, and one that can't say is counted: over-counting a total beats losing bytes.
#[test]
fn a_repeated_id_on_a_file_with_one_name_or_no_answer_still_counts() {
    let mut seen = SeenNodes::default();
    let file = SizedNode::listed(10, node(DEVICE, 1));
    assert!(seen.first_sighting(&file, asked_nothing));
    assert!(seen.first_sighting(&file, || Some(1)));
    assert!(seen.first_sighting(&file, || None));
}

#[test]
fn one_number_on_two_devices_is_two_files() {
    let mut seen = SeenNodes::default();
    assert!(seen.first_sighting(&SizedNode::listed(1, node(1, 9)), asked_nothing));
    assert!(seen.first_sighting(&SizedNode::listed(1, node(2, 9)), asked_nothing));
}

#[test]
fn a_file_with_no_id_always_counts() {
    let mut seen = SeenNodes::default();
    for _ in 0..2 {
        assert!(seen.first_sighting(&SizedNode::listed(1, None), asked_nothing));
        assert!(seen.first_sighting(&read(None, Some(2)), asked_nothing));
    }
}

/// A file read on its own brings its link count, so nothing is asked, and a file with one name
/// never enters the set: every macOS and Linux walk keeps no id but a hard link's.
#[test]
fn a_file_that_brings_its_link_count_is_never_asked_for_it() {
    let mut seen = SeenNodes::default();
    let single = read(node(DEVICE, 1), Some(1));
    assert!(seen.first_sighting(&single, asked_nothing));
    assert!(seen.first_sighting(&single, asked_nothing));
    assert!(seen.devices.is_empty(), "nothing kept for a file with one name");

    let linked = read(node(DEVICE, 2), Some(2));
    assert!(seen.first_sighting(&linked, asked_nothing));
    assert!(!seen.first_sighting(&linked, asked_nothing));
}

/// One walk may list one folder in bulk and read another's files one by one (a folder whose bulk
/// listing failed), so the two kinds of facts share the set.
#[test]
fn a_listed_file_and_one_read_on_its_own_are_one_node() {
    let mut seen = SeenNodes::default();
    assert!(seen.first_sighting(&SizedNode::listed(10, node(DEVICE, 1)), asked_nothing));
    assert!(!seen.first_sighting(&read(node(DEVICE, 1), Some(2)), asked_nothing));
}

#[test]
fn a_listing_id_of_zero_or_all_ones_is_no_id() {
    let device = DeviceId::from_raw(DEVICE);
    assert_eq!(FileId::from_listing(device, 0), None);
    assert_eq!(FileId::from_listing(device, u128::MAX), None);
    assert_eq!(FileId::from_listing(device, u128::from(u64::MAX)), None);
    assert_eq!(FileId::from_listing(device, 42), node(DEVICE, 42));
}
