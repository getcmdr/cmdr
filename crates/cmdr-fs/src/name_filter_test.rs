use super::{NameFilter, NamePatterns};

fn patterns(include: &[&str], exclude: &[&str]) -> NamePatterns {
    NamePatterns::of(&NameFilter {
        include: include.iter().map(|p| p.to_string()).collect(),
        exclude: exclude.iter().map(|p| p.to_string()).collect(),
    })
}

#[test]
fn a_pattern_has_to_match_the_whole_name() {
    let jpg = patterns(&["*.jpg"], &[]);
    assert!(jpg.takes("beach.jpg"));
    assert!(!jpg.takes("beach.jpg.part"));
    assert!(!patterns(&["beach"], &[]).takes("beach.jpg"));
}

#[test]
fn case_and_unicode_form_are_ignored() {
    assert!(patterns(&["*.jpg"], &[]).takes("BEACH.JPG"));
    assert!(patterns(&["caf\u{e9}*"], &[]).takes("Cafe\u{301}.txt"));
}

#[test]
fn a_question_mark_is_exactly_one_character() {
    let one = patterns(&["img?.jpg"], &[]);
    assert!(one.takes("img1.jpg"));
    assert!(!one.takes("img.jpg"));
    assert!(!one.takes("img12.jpg"));
}

#[test]
fn leaving_out_wins_over_taking() {
    let filter = patterns(&["*.jpg"], &["draft*"]);
    assert!(filter.takes("beach.jpg"));
    assert!(!filter.takes("draft-beach.jpg"));
}

#[test]
fn only_leave_out_patterns_take_everything_else() {
    let filter = patterns(&[], &["*.tmp"]);
    assert!(filter.takes("notes"));
    assert!(!filter.takes("notes.tmp"));
}

#[test]
fn star_dot_star_takes_names_without_a_dot() {
    assert!(patterns(&["*.*"], &[]).takes("Makefile"));
}

#[test]
fn blank_patterns_are_no_filter() {
    let filter = patterns(&[" ", ""], &["  "]);
    assert!(filter.is_empty());
    assert!(filter.takes("anything"));
}
