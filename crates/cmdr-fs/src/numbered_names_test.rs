//! What counts as a trailing ` (N)` sequence, what is ordinary text that happens to hold
//! parentheses, and where the number goes.

use super::{numbered_file_names, split_sequence};

#[test]
fn a_bare_stem_starts_at_one() {
    assert_eq!(split_sequence("photo"), ("photo", 1));
}

#[test]
fn a_trailing_number_continues_from_itself() {
    assert_eq!(split_sequence("photo (4)"), ("photo", 5));
    assert_eq!(split_sequence("photo (0)"), ("photo", 1));
    assert_eq!(split_sequence("photo (007)"), ("photo", 8));
}

#[test]
fn only_the_last_parenthetical_counts() {
    assert_eq!(split_sequence("photo (2) (3)"), ("photo (2)", 4));
    assert_eq!(split_sequence("photo (2) (draft)"), ("photo (2) (draft)", 1));
}

#[test]
fn text_in_parentheses_is_not_a_sequence() {
    assert_eq!(split_sequence("Report (final)"), ("Report (final)", 1));
    assert_eq!(split_sequence("photo ()"), ("photo ()", 1));
    assert_eq!(split_sequence("photo (12a)"), ("photo (12a)", 1));
    // `u32::from_str` accepts a leading `+`; the convention never writes one.
    assert_eq!(split_sequence("photo (+1)"), ("photo (+1)", 1));
    // Non-ASCII digits parse in no locale we generate.
    assert_eq!(split_sequence("photo (١)"), ("photo (١)", 1));
}

#[test]
fn the_separating_space_is_required() {
    assert_eq!(split_sequence("photo(1)"), ("photo(1)", 1));
    assert_eq!(split_sequence("(1)"), ("(1)", 1));
}

#[test]
fn a_number_that_cannot_advance_is_literal_text() {
    // Doesn't fit `u32` at all.
    assert_eq!(split_sequence("photo (99999999999)"), ("photo (99999999999)", 1));
    // Fits, but has no successor, so continuing the sequence is impossible.
    let at_max = format!("photo ({})", u32::MAX);
    assert_eq!(split_sequence(&at_max), (at_max.as_str(), 1));
}

/// The Compress dialog's suggestion numbers as every other write path does.
#[test]
fn a_new_files_names_number_before_the_extension_and_continue_a_series() {
    let first = |leaf| numbered_file_names(leaf).take(2).collect::<Vec<_>>();
    assert_eq!(first("w.zip"), ["w (1).zip", "w (2).zip"]);
    assert_eq!(first("my.photos.7z"), ["my.photos (1).7z", "my.photos (2).7z"]);
    assert_eq!(first("photos (1).zip"), ["photos (2).zip", "photos (3).zip"]);
    assert_eq!(first("archive"), ["archive (1)", "archive (2)"]);
}
