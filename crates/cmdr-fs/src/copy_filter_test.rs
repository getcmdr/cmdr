use std::ffi::{OsStr, OsString};

use super::CopyFilter;
use crate::name_filter::NameFilter;
use crate::volume::ScanConflict;

fn filter(include: &[&str], exclude: &[&str]) -> CopyFilter {
    CopyFilter::of(&NameFilter {
        include: include.iter().map(|p| p.to_string()).collect(),
        exclude: exclude.iter().map(|p| p.to_string()).collect(),
    })
}

#[test]
fn no_pattern_takes_everything() {
    for blank in [CopyFilter::default(), filter(&[], &[]), filter(&["  "], &[""])] {
        assert!(blank.takes_everything());
        assert!(!blank.leaves_out_str("anything.txt", false));
        assert!(!blank.leaves_out(OsStr::new("anything.txt"), false));
    }
}

#[test]
fn a_folder_always_goes() {
    let jpg = filter(&["*.jpg"], &["trip"]);
    assert!(!jpg.leaves_out_str("trip", true));
    assert!(!jpg.leaves_out(OsStr::new("trip"), true));
    assert!(jpg.leaves_out_str("trip", false));
}

#[test]
fn a_sidecar_goes_along_with_its_file() {
    let jpg = filter(&["*.jpg"], &[]);
    assert!(!jpg.leaves_out_str("._photo.jpg", false));
    assert!(jpg.leaves_out_str("._notes.txt", false));
    // By a pattern only the file's own name matches, both ways.
    let photo = filter(&["photo*"], &[]);
    assert!(!photo.leaves_out_str("._photo.jpg", false));
    let not_photo = filter(&[], &["photo*"]);
    assert!(not_photo.leaves_out_str("._photo.jpg", false));
    assert!(!not_photo.leaves_out_str("._beach.jpg", false));
}

#[test]
fn sidecars_can_be_named_on_their_own() {
    let without = filter(&["*.jpg"], &["._*"]);
    assert!(without.leaves_out_str("._photo.jpg", false));
    assert!(!without.leaves_out_str("photo.jpg", false));
    let only = filter(&["._*"], &[]);
    assert!(!only.leaves_out_str("._photo.jpg", false));
    assert!(only.leaves_out_str("photo.jpg", false));
    // `._` alone is no sidecar of anything.
    assert!(filter(&["*.jpg"], &[]).leaves_out_str("._", false));
}

#[test]
fn a_native_name_is_judged_as_its_row_is() {
    let jpg = filter(&["*.JPG"], &[]);
    // allowed-native-text: plain names, standing in for what the disk hands a walk.
    for native in ["photo.jpg", "._photo.jpg", "notes.txt", "a b.Jpg"].map(OsString::from) {
        let row = native.to_str().expect("plain text");
        assert_eq!(jpg.leaves_out(&native, false), jpg.leaves_out_str(row, false), "{row}");
    }
}

#[test]
fn two_filters_are_equal_when_they_take_the_same_names() {
    assert_eq!(filter(&["*.JPG"], &[]), filter(&[" *.jpg "], &[]));
    assert_ne!(filter(&["*.jpg"], &[]), filter(&["*.png"], &[]));
    assert_ne!(filter(&["*.jpg"], &[]), CopyFilter::default());
}

/// Nobody is asked about a file the copy leaves out (#707), and still about a folder and a file
/// that goes.
#[test]
fn a_file_left_out_is_no_conflict() {
    let clash = |name: &str, source_is_directory: bool| ScanConflict {
        source_path: name.to_owned(),
        dest_path: name.to_owned(),
        source_size: 1,
        dest_size: 2,
        source_modified: None,
        dest_modified: None,
        source_is_directory,
        dest_is_directory: false,
    };
    let all = vec![clash("a.jpg", false), clash("b.txt", false), clash("notes", true)];
    let left = |filter: CopyFilter| {
        let met = filter.conflicts_it_meets(all.clone());
        met.into_iter().map(|conflict| conflict.source_path).collect::<Vec<_>>()
    };
    assert_eq!(left(filter(&["*.jpg"], &[])), ["a.jpg", "notes"]);
    assert_eq!(left(CopyFilter::default()).len(), 3);
}
