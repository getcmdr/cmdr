//! The symbol file, written and read back, and every way a damaged one could go wrong.

use proptest::prelude::*;

use super::{HEAD_LEN, encode, file_len, file_uuid, names_at};

const UUID: [u8; 16] = [7; 16];

fn sample() -> Vec<u8> {
    let functions = [
        (0x1000, "cmdr_lib::run"),
        (0x1400, "core::ptr::drop_in_place::<cmdr_lib::Pane>"),
        (0x1500, "core::ptr::drop_in_place::<cmdr_lib::Pane>"),
        (0x1600, "cmdr_index::scan::{closure#0}"),
        (0x9000, "cmdr_lib::run"),
    ]
    .map(|(start, name)| (start, name.to_string()));
    encode(UUID, 0xa000, &functions).expect("encodes")
}

fn names(offsets: &[u64]) -> Vec<Option<(String, u32)>> {
    names_at(&sample(), UUID, offsets)
        .expect("an intact file")
        .into_iter()
        .map(|name| name.map(|name| (name.name, name.start)))
        .collect()
}

#[test]
fn an_address_gets_the_function_it_falls_in() {
    let run = |start| Some(("cmdr_lib::run".to_string(), start));
    // Out of order and repeated, as a backtrace is.
    assert_eq!(
        names(&[0x9abc, 0x1000, 0x13ff, 0x1600, 0x9abc]),
        [
            run(0x9000),
            run(0x1000),
            run(0x1000),
            Some(("cmdr_index::scan::{closure#0}".to_string(), 0x1600)),
            run(0x9000),
        ]
    );
}

#[test]
fn neighbors_with_one_name_read_as_one_function() {
    let drop = Some(("core::ptr::drop_in_place::<cmdr_lib::Pane>".to_string(), 0x1400));
    assert_eq!(names(&[0x1410, 0x1510]), [drop.clone(), drop]);
}

#[test]
fn an_address_outside_every_function_has_no_name() {
    assert_eq!(names(&[0, 0xfff, 0xa000, u64::MAX]), [None, None, None, None]);
}

#[test]
fn another_builds_file_names_nothing() {
    assert_eq!(names_at(&sample(), [8; 16], &[0x1000]), None);
}

#[test]
fn the_head_says_whose_file_it_is_and_how_long() {
    let file = sample();
    assert_eq!(file_uuid(&file[..HEAD_LEN]), Some(UUID));
    assert_eq!(file_len(&file[..HEAD_LEN]), Some(file.len() as u64));
    assert_eq!(file_uuid(b"#!/bin/sh\n"), None);
    assert_eq!(file_len(&[]), None);
}

#[test]
fn a_cut_or_padded_file_names_nothing() {
    let file = sample();
    for len in 0..file.len() {
        assert_eq!(names_at(&file[..len], UUID, &[0x1000]), None, "cut at {len}");
    }
    let mut padded = file;
    padded.push(0);
    assert_eq!(names_at(&padded, UUID, &[0x1000]), None);
}

#[test]
fn one_flipped_byte_anywhere_names_nothing() {
    let file = sample();
    for at in 0..file.len() {
        let mut damaged = file.clone();
        damaged[at] ^= 0x40;
        assert_eq!(names_at(&damaged, UUID, &[0x1000]), None, "flipped at {at}");
    }
}

#[test]
fn unsorted_functions_are_refused() {
    let functions = [(0x2000, "b".to_string()), (0x1000, "a".to_string())];
    assert!(encode(UUID, 0x3000, &functions).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn what_was_written_reads_back(
        entries in proptest::collection::btree_map(0u32..0x100_0000, "[a-z:<>]{1,12}", 1..200),
    ) {
        let functions: Vec<(u32, String)> = entries.into_iter().collect();
        let file = encode(UUID, 0x100_0000, &functions).expect("encodes");
        let offsets: Vec<u64> = functions.iter().map(|&(start, _)| u64::from(start)).collect();
        let read = names_at(&file, UUID, &offsets).expect("an intact file");
        for ((_, name), found) in functions.iter().zip(read) {
            prop_assert_eq!(Some(name), found.as_ref().map(|found| &found.name));
        }
    }

    #[test]
    fn random_bytes_never_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        let _ = names_at(&bytes, UUID, &[0x1000]);
    }
}
