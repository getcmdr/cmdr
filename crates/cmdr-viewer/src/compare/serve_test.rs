//! Serving rows: a `Modified` row's marks and the rule the window relies on (empty marks
//! mean only the line ending differs), pairing inside a block, and marks on long lines.

use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;

use super::layout_test::{WRITE_LEFT, WRITE_RIGHT, lay, view};
use super::serve::MarksCache;
use super::{CompareSegmentKind, CompareSide, CompareView, InlineRange, SEGMENT_UTF16};

fn range(start: u32, len: u32) -> InlineRange {
    InlineRange { start, len }
}

/// Each `Modified` row of `side` as `(text, marked texts)`.
fn marked(left: &str, right: &str, view: CompareView, side: CompareSide) -> Vec<(String, Vec<String>)> {
    let laid = lay(left, right, view);
    laid.lines(side)
        .into_iter()
        .filter(|row| row.kind == CompareSegmentKind::Modified)
        .map(|row| {
            let units: Vec<u16> = row.text.encode_utf16().collect();
            let spans = row
                .inline
                .iter()
                .map(|r| String::from_utf16_lossy(&units[r.start as usize..(r.start + r.len) as usize]))
                .collect();
            (row.text, spans)
        })
        .collect()
}

#[test]
fn a_pair_differing_only_in_its_line_ending_has_no_marks() {
    let laid = lay("a\r\nb\n", "a\nb\n", view());
    let rows = laid.lines(CompareSide::Left);
    assert_eq!(rows[0].kind, CompareSegmentKind::Modified);
    assert!(rows[0].inline.is_empty());
    assert!(laid.lines(CompareSide::Right)[0].inline.is_empty());
}

#[test]
fn a_changed_word_is_marked_and_shared_characters_of_a_renamed_word_are_not() {
    let left = marked("let value1 = old;\n", "let value2 = new;\n", view(), CompareSide::Left);
    assert_eq!(
        left,
        [(
            "let value1 = old;".to_string(),
            vec!["1".to_string(), "old".to_string()]
        )]
    );
}

#[test]
fn reindenting_a_changed_line_marks_its_words_not_its_whitespace() {
    let right = marked("    call(a);\n", "        call(b);\n", view(), CompareSide::Right);
    assert_eq!(right[0].1, ["b"]);
}

#[test]
fn a_pair_differing_only_in_whitespace_marks_the_whitespace_when_it_isnt_ignored() {
    let left = marked("a b\n", "a   b\n", view(), CompareSide::Left);
    assert_eq!(left[0].1, [" "]);
    let right = marked("a b\n", "a   b\n", view(), CompareSide::Right);
    assert_eq!(right[0].1, ["   "]);
}

#[test]
fn a_line_with_nothing_of_its_own_to_mark_still_carries_an_empty_range() {
    // The right adds a word; the left line has nothing to mark but isn't equal to it.
    let laid = lay("foo\n", "foo bar\n", view());
    assert_eq!(laid.lines(CompareSide::Left)[0].inline, [range(0, 0)]);
    assert_eq!(laid.lines(CompareSide::Right)[0].inline, [range(4, 3)]);
}

#[test]
fn an_unpaired_line_is_marked_whole_and_an_empty_one_carries_an_empty_range() {
    let laid = lay(
        "keep\nalpha beta\nz\n",
        "keep\nalpha beta!\n\nzzz completely different\nz\n",
        view(),
    );
    let right = laid.lines(CompareSide::Right);
    let modified: Vec<_> = right
        .iter()
        .filter(|r| r.kind == CompareSegmentKind::Modified)
        .collect();
    assert_eq!(modified.len(), 3);
    assert_eq!(modified[0].inline, [range(10, 1)], "paired by similarity: only the `!`");
    assert_eq!(modified[1].inline, [range(0, 0)], "an empty unpaired line");
    assert_eq!(modified[2].inline, [range(0, 24)], "an unpaired line, whole");
}

#[test]
fn lines_pair_by_similarity_not_by_index() {
    // A line inserted at the top of a modified block: the old lines pair with their edits below it.
    let left = "x\nfn compute_total(items) {\nreturn sum;\ny\n";
    let right = "x\n// a brand new comment here\nfn compute_totals(items) {\nreturn sums;\ny\n";
    let rows = marked(left, right, view(), CompareSide::Right);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].1, ["// a brand new comment here"]);
    assert_eq!(rows[1].1, ["s"]);
    assert_eq!(rows[2].1, ["s"]);
}

#[test]
fn marks_on_a_long_line_are_clipped_to_each_row_and_a_row_without_one_carries_an_empty_range() {
    let head = "a".repeat(SEGMENT_UTF16 - 2);
    let left = format!("{head} old {}\n", "b".repeat(SEGMENT_UTF16));
    let right = format!("{head} new {}\n", "b".repeat(SEGMENT_UTF16));
    let laid = lay(&left, &right, view());
    let rows = laid.lines(CompareSide::Left);
    assert_eq!(rows.len(), 3);
    // ` old ` straddles rows 0 and 1: `o` ends row 0, `ld` starts row 1.
    assert_eq!(rows[0].inline, [range(SEGMENT_UTF16 as u32 - 1, 1)]);
    assert_eq!(rows[1].inline, [range(0, 2)]);
    assert_eq!(rows[2].inline, [range(0, 0)], "no mark here, but the line differs");
}

#[test]
fn equal_rows_carry_no_marks_even_when_whitespace_differs_under_ignore_whitespace() {
    let ignoring = CompareView {
        ignore_whitespace: true,
        ..view()
    };
    let laid = lay("a  b\n", "a b\n", ignoring);
    let row = &laid.lines(CompareSide::Left)[0];
    assert_eq!(row.kind, CompareSegmentKind::Equal);
    assert!(row.inline.is_empty());
}

#[test]
fn a_spent_mark_budget_answers_short_but_always_with_one_row() {
    let left = "same\nalpha one\nbeta two\ngamma three\nsame again\n";
    let right = "same\nalpha 1\nbeta 2\ngamma 3\nsame again\n";
    let laid = lay(left, right, view());
    // The equal row costs no marks; the first modified row spends the (empty) budget.
    let first = laid.window_with_budget(CompareSide::Left, 0, 5, Duration::ZERO);
    assert_eq!(
        first.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        ["same", "alpha one"]
    );
    let next = laid.window_with_budget(CompareSide::Left, 2, 5, Duration::ZERO);
    assert_eq!(next.len(), 1, "always at least one row");
    // Walking on from each short answer, as the window does, still reaches every row.
    assert_eq!(laid.lines(CompareSide::Left).len(), 5);
}

#[test]
fn a_blocks_two_sides_agree_on_their_pairs_when_the_marks_cache_starts_over_between_them() {
    // 80 lines a side (two pairing chunks), each edited, one line inserted at the top on the right.
    let left: String = (0..80)
        .map(|i| format!("let value_{i} = compute(alpha, {i});\n"))
        .collect();
    let right: String = std::iter::once("// a new first line\n".to_string())
        .chain((0..79).map(|i| format!("let value_{i} = compute(beta, {i});\n")))
        .collect();
    let laid = lay(&left, &right, view());
    let together = (laid.lines(CompareSide::Left), laid.lines(CompareSide::Right));

    let apart = lay(&left, &right, view());
    let left_rows = apart.lines(CompareSide::Left);
    *apart.marks.lock_ignore_poison() = MarksCache::default();
    let right_rows = apart.lines(CompareSide::Right);

    assert_eq!((left_rows, right_rows), together);
}

#[test]
fn marks_follow_the_pairs_the_layout_holds_and_both_sides_agree() {
    let laid = lay(WRITE_LEFT, WRITE_RIGHT, view());
    let left = marked(WRITE_LEFT, WRITE_RIGHT, view(), CompareSide::Left);
    let right = marked(WRITE_LEFT, WRITE_RIGHT, view(), CompareSide::Right);
    // The left line faces its partner, the last new line: only the argument that changed is marked.
    assert_eq!(
        left,
        [(
            "      await writeFile(job.target, out)".to_string(),
            vec!["out".to_string()]
        )]
    );
    assert_eq!(right[3].1, ["payload"]);
    // The three lines before it face nothing: each is marked whole.
    for (text, spans) in &right[..3] {
        assert_eq!(spans, std::slice::from_ref(text));
    }
    // Rows served from the right first, with the cache starting over between, mark the same.
    *laid.marks.lock_ignore_poison() = MarksCache::default();
    let right_first = laid.lines(CompareSide::Right);
    *laid.marks.lock_ignore_poison() = MarksCache::default();
    let left_after = laid.lines(CompareSide::Left);
    let fresh = lay(WRITE_LEFT, WRITE_RIGHT, view());
    assert_eq!(
        (left_after, right_first),
        (fresh.lines(CompareSide::Left), fresh.lines(CompareSide::Right))
    );
}
