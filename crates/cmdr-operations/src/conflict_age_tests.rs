//! The two-second rule, and the seconds it compares.
use super::*;
use std::time::Duration;

#[test]
fn only_more_than_two_seconds_apart_is_older() {
    assert!(!is_older(Some(100), Some(100)));
    assert!(!is_older(Some(100), Some(101)));
    assert!(
        !is_older(Some(100), Some(102)),
        "FAT's own step still reads as the same"
    );
    assert!(is_older(Some(100), Some(103)));
    assert!(!is_older(Some(103), Some(100)), "the newer of the two is never older");
}

#[test]
fn an_unknown_time_is_never_older() {
    assert!(!is_older(None, Some(100)));
    assert!(!is_older(Some(100), None));
    assert!(!is_older(None, None));
}

#[test]
fn seconds_round_down_on_both_sides_of_1970() {
    assert_eq!(unix_secs(UNIX_EPOCH + Duration::from_millis(1_900)), 1);
    assert_eq!(unix_secs(UNIX_EPOCH), 0);
    assert_eq!(unix_secs(UNIX_EPOCH - Duration::from_millis(1_900)), -2);
    assert_eq!(unix_secs(UNIX_EPOCH - Duration::from_secs(2)), -2);
}
