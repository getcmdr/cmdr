//! The diff laid out as segments over three row axes: kinds, insertion points, folds,
//! continuation rows, windows, change navigation, the rulers, and the summary.

use std::sync::Mutex;
use std::time::Duration;

use proptest::prelude::*;

use super::diff::{LineKeyOptions, diff_lines};
use super::layout::{Diff, Layout};
use super::serve::{MarksCache, Serve};
use super::text::TextSide;
use super::{
    CompareAxis, CompareLine, CompareSegment, CompareSegmentKind, CompareSide, CompareView, MARKS_BUDGET,
    ROWS_PER_CALL, ROWS_TEXT_BUDGET, RowRange, SEGMENT_UTF16,
};
use crate::encoding::FileEncoding;

pub(super) fn side(text: &str) -> TextSide {
    TextSide::from_text(text.to_string(), FileEncoding::Utf8)
}

pub(super) fn view() -> CompareView {
    CompareView {
        ignore_whitespace: false,
        ignore_line_endings: false,
        show_all: false,
        expanded_folds: Vec::new(),
    }
}

pub(super) struct Laid {
    pub left: TextSide,
    pub right: TextSide,
    pub layout: Layout,
    pub view: CompareView,
    pub marks: Mutex<MarksCache>,
}

impl Laid {
    fn serve(&self, marks_budget: Duration) -> Serve<'_> {
        Serve {
            sides: [&self.left, &self.right],
            layout: &self.layout,
            marks: &self.marks,
            ignore_whitespace: self.view.ignore_whitespace,
            marks_budget,
        }
    }

    pub fn window(&self, side: CompareSide, from: u32, count: u32) -> Vec<CompareLine> {
        self.serve(MARKS_BUDGET).lines(side, from, count)
    }

    /// Like `window`, with `budget` of mark work before the answer stops short.
    pub fn window_with_budget(&self, side: CompareSide, from: u32, count: u32, budget: Duration) -> Vec<CompareLine> {
        self.serve(budget).lines(side, from, count)
    }

    /// Every row of `side`, asking again from where each call stopped, as the window does.
    pub fn lines(&self, side: CompareSide) -> Vec<CompareLine> {
        let mut all = Vec::new();
        loop {
            let chunk = self.window(side, all.len() as u32, u32::MAX);
            if chunk.is_empty() {
                return all;
            }
            all.extend(chunk);
        }
    }

    pub fn segments(&self) -> Vec<CompareSegment> {
        (0..self.layout.segment_count())
            .map(|i| self.layout.segment(i))
            .collect()
    }

    /// Each segment as `kind L[a,b) R[c,d) A[e,f)`, with `#n` for a change and the fold.
    fn described(&self) -> Vec<String> {
        self.segments().iter().map(describe).collect()
    }
}

pub(super) fn lay(left: &str, right: &str, view: CompareView) -> Laid {
    let (left, right) = (side(left), side(right));
    let keys = LineKeyOptions {
        ignore_whitespace: view.ignore_whitespace,
        ignore_line_endings: view.ignore_line_endings,
    };
    let diff = Diff::new(&left, &right, diff_lines(&left, &right, keys));
    let layout = Layout::build(&left, &right, &diff, &view);
    Laid {
        left,
        right,
        layout,
        view,
        marks: Mutex::new(MarksCache::default()),
    }
}

/// `lay`, with every block paired by index (as past the pairing budget).
fn lay_by_index(left: &str, right: &str, view: CompareView) -> Laid {
    let (left, right) = (side(left), side(right));
    let keys = LineKeyOptions {
        ignore_whitespace: view.ignore_whitespace,
        ignore_line_endings: view.ignore_line_endings,
    };
    let diff = Diff::paired_by_index(diff_lines(&left, &right, keys));
    let layout = Layout::build(&left, &right, &diff, &view);
    Laid {
        left,
        right,
        layout,
        view,
        marks: Mutex::new(MarksCache::default()),
    }
}

/// One line rewritten as four: the old line's partner is the last new one.
pub(super) const WRITE_LEFT: &str =
    "    try {\n      const out = transform(data)\n      await writeFile(job.target, out)\n      return true\n";
pub(super) const WRITE_RIGHT: &str = "    try {\n      const out = transform(data)\n      const stamp = new Date().toISOString()\n      const header = `# synced ${stamp}`\n      const payload = header + '\\n' + out\n      await writeFile(job.target, payload)\n      return true\n";

fn range(r: RowRange) -> String {
    format!("[{},{})", r.start, r.end)
}

fn describe(segment: &CompareSegment) -> String {
    let kind = match segment.kind {
        CompareSegmentKind::Equal => "equal",
        CompareSegmentKind::Fold => "fold",
        CompareSegmentKind::Inserted => "inserted",
        CompareSegmentKind::Deleted => "deleted",
        CompareSegmentKind::Modified => "modified",
    };
    let mut out = format!(
        "{kind} L{} R{} A{}",
        range(segment.left),
        range(segment.right),
        range(segment.aligned)
    );
    if let Some(change) = segment.change {
        out += &format!(" #{change}");
    }
    if let Some(fold) = segment.fold {
        out += &format!(" id{} hides{}", fold.fold_id, fold.hidden_lines);
    }
    out
}

fn numbered(count: usize) -> String {
    (0..count).map(|n| format!("line {n}\n")).collect()
}

#[test]
fn identical_files_are_one_equal_segment_with_no_changes() {
    let laid = lay("a\nb\nc\n", "a\nb\nc\n", view());
    assert_eq!(laid.described(), ["equal L[0,3) R[0,3) A[0,3)"]);
    let summary = laid.layout.summary();
    assert!(summary.identical);
    assert_eq!((summary.changes, summary.left_rows, summary.right_rows), (0, 3, 3));
    assert!(summary.ruler_left.iter().all(Option::is_none));
}

#[test]
fn two_empty_files_are_identical_with_no_rows_or_segments() {
    let laid = lay("", "", view());
    assert!(laid.segments().is_empty());
    let summary = laid.layout.summary();
    assert!(summary.identical);
    assert_eq!((summary.left_rows, summary.aligned_rows), (0, 0));
    assert!(summary.ruler_aligned.is_empty());
    assert!(laid.window(CompareSide::Left, 0, 10).is_empty());
    assert_eq!(laid.layout.find_change(CompareAxis::Left, 0, true), None);
}

#[test]
fn a_changed_line_is_one_modified_block_between_equal_stretches() {
    let laid = lay("a\nb\nc\n", "a\nB\nc\n", view());
    assert_eq!(
        laid.described(),
        [
            "equal L[0,1) R[0,1) A[0,1)",
            "modified L[1,2) R[1,2) A[1,2) #1",
            "equal L[2,3) R[2,3) A[2,3)",
        ]
    );
    let summary = laid.layout.summary();
    assert_eq!((summary.changes, summary.modified_lines), (1, 1));
}

#[test]
fn an_insertion_has_an_empty_left_range_at_its_insertion_point() {
    let laid = lay("a\nb\n", "a\nnew 1\nnew 2\nb\n", view());
    assert_eq!(
        laid.described(),
        [
            "equal L[0,1) R[0,1) A[0,1)",
            "inserted L[1,1) R[1,3) A[1,3) #1",
            "equal L[1,2) R[3,4) A[3,4)",
        ]
    );
    assert_eq!(laid.layout.summary().inserted_lines, 2);
}

#[test]
fn a_deletion_has_an_empty_right_range_and_keeps_its_line_numbers() {
    let laid = lay("a\ngone\nb\n", "a\nb\n", view());
    assert_eq!(
        laid.described(),
        [
            "equal L[0,1) R[0,1) A[0,1)",
            "deleted L[1,2) R[1,1) A[1,2) #1",
            "equal L[2,3) R[1,2) A[2,3)",
        ]
    );
    let rows = laid.lines(CompareSide::Left);
    assert_eq!(rows[1].line_number, Some(2), "1-based");
    assert_eq!(rows[1].kind, CompareSegmentKind::Deleted);
    assert_eq!(laid.layout.summary().deleted_lines, 1);
}

#[test]
fn a_block_replacing_one_line_by_three_takes_three_aligned_rows() {
    let laid = lay("a\nold\nz\n", "a\nx\ny\nw\nz\n", view());
    assert_eq!(laid.described()[1], "modified L[1,2) R[1,4) A[1,4) #1");
    assert_eq!(laid.layout.summary().aligned_rows, 5);
}

#[test]
fn a_modified_block_splits_into_a_gap_and_a_pair_so_the_paired_line_faces_its_partner() {
    let laid = lay(WRITE_LEFT, WRITE_RIGHT, view());
    assert_eq!(
        laid.described(),
        [
            "equal L[0,2) R[0,2) A[0,2)",
            "modified L[2,2) R[2,5) A[2,5) #1",
            "modified L[2,3) R[5,6) A[5,6) #1",
            "equal L[3,4) R[6,7) A[6,7)",
        ]
    );
    // Still one block: one change, counted once, its lines all modified.
    let summary = laid.layout.summary();
    assert_eq!(
        (summary.changes, summary.modified_lines, summary.aligned_rows),
        (1, 1, 7)
    );
    let target = laid
        .layout
        .find_change(CompareAxis::Aligned, 0, true)
        .expect("the block");
    assert_eq!(
        (target.change, target.left_row, target.right_row, target.aligned_row),
        (1, 2, 2, 2)
    );
    assert_eq!(laid.layout.find_change(CompareAxis::Aligned, 2, true), None);
}

#[test]
fn pairs_and_the_gaps_between_them_take_the_longer_sides_rows_and_empty_gaps_are_left_out() {
    // Two left lines pair with right lines 1 and 3; right line 2 is new between them. The first
    // pair's left line is long (two rows), so that pair takes two aligned rows.
    let left = format!(
        "ctx\nalpha beta gamma {}\ndelta epsilon zeta\nend\n",
        "x".repeat(SEGMENT_UTF16)
    );
    let right = format!(
        "ctx\nalpha beta gamma {}\nsomething else entirely 123\ndelta epsilon zeta!\nend\n",
        "x".repeat(500)
    );
    let laid = lay(&left, &right, view());
    assert_eq!(
        laid.described(),
        [
            "equal L[0,1) R[0,1) A[0,1)",
            "modified L[1,3) R[1,2) A[1,3) #1",
            "modified L[3,3) R[2,3) A[3,4) #1",
            "modified L[3,4) R[3,4) A[4,5) #1",
            "equal L[4,5) R[4,5) A[5,6)",
        ]
    );
}

#[test]
fn a_block_paired_by_index_is_one_segment_as_before() {
    let laid = lay_by_index(WRITE_LEFT, WRITE_RIGHT, view());
    assert_eq!(laid.described()[1], "modified L[2,3) R[2,6) A[2,6) #1");
    assert_eq!(laid.segments().len(), 3);
}

#[test]
fn a_block_whose_lines_dont_pair_is_one_segment() {
    let laid = lay("a\nqqqq\nz\n", "a\n1234\n5678\nz\n", view());
    assert_eq!(laid.described()[1], "modified L[1,2) R[1,3) A[1,3) #1");
}

#[test]
fn a_run_of_removed_then_added_lines_counts_as_one_block() {
    let laid = lay("a\nx\ny\nb\n", "a\np\nq\nr\nb\n", view());
    assert_eq!(laid.layout.summary().changes, 1);
}

#[test]
fn ignoring_whitespace_makes_lines_that_differ_in_spaces_and_tabs_equal() {
    let (left, right) = ("fn  main() {\n\tx\n}\n", "fn main() {\n  x\n}\n");
    assert_eq!(lay(left, right, view()).layout.summary().changes, 1);
    let laid = lay(
        left,
        right,
        CompareView {
            ignore_whitespace: true,
            ..view()
        },
    );
    assert!(laid.layout.summary().identical);
    // Each side still shows its own text.
    assert_eq!(laid.lines(CompareSide::Right)[0].text, "fn main() {");
}

#[test]
fn ignoring_line_endings_makes_crlf_and_lf_equal_and_each_side_keeps_its_ending() {
    let ignoring = CompareView {
        ignore_line_endings: true,
        ..view()
    };
    let laid = lay("a\r\nb\r\n", "a\nb\n", ignoring);
    assert!(laid.layout.summary().identical);
    assert_eq!(laid.lines(CompareSide::Left)[0].eol, Some(super::LineEnding::CrLf));
    assert_eq!(laid.lines(CompareSide::Right)[0].eol, Some(super::LineEnding::Lf));
}

#[test]
fn a_missing_final_line_break_stays_a_difference_even_ignoring_line_endings() {
    let ignoring = CompareView {
        ignore_line_endings: true,
        ..view()
    };
    let laid = lay("a\nb", "a\nb\n", ignoring);
    assert_eq!(laid.layout.summary().changes, 1);
    let left = laid.lines(CompareSide::Left);
    assert_eq!(left[1].eol, Some(super::LineEnding::None));
    assert!(left[1].inline.is_empty(), "only the ending differs");
}

#[test]
fn long_unchanged_runs_fold_keeping_three_lines_of_context_and_expand_by_id() {
    let left = numbered(20);
    let right = left.replace("line 10\n", "line ten\n");
    let laid = lay(&left, &right, view());
    assert_eq!(
        laid.described(),
        [
            "fold L[0,1) R[0,1) A[0,1) id0 hides7",
            "equal L[1,4) R[1,4) A[1,4)",
            "modified L[4,5) R[4,5) A[4,5) #1",
            "equal L[5,8) R[5,8) A[5,8)",
            "fold L[8,9) R[8,9) A[8,9) id14 hides6",
        ]
    );
    let fold_row = &laid.lines(CompareSide::Left)[0];
    assert_eq!(fold_row.kind, CompareSegmentKind::Fold);
    assert_eq!((fold_row.line_number, fold_row.eol), (None, None));
    assert_eq!(
        laid.lines(CompareSide::Left)[1].line_number,
        Some(8),
        "the first context line"
    );

    let expanded = lay(
        &left,
        &right,
        CompareView {
            expanded_folds: vec![14],
            ..view()
        },
    );
    assert_eq!(
        expanded.described().last().map(String::as_str),
        Some("equal L[5,14) R[5,14) A[5,14)")
    );
    let all = lay(
        &left,
        &right,
        CompareView {
            show_all: true,
            ..view()
        },
    );
    assert_eq!(all.layout.summary().left_rows, 20);
}

#[test]
fn a_middle_run_folds_between_two_changes_and_a_short_one_doesnt() {
    let left = numbered(30);
    let right = left.replace("line 2\n", "two\n").replace("line 25\n", "x\n");
    let laid = lay(&left, &right, view());
    assert!(
        laid.described()
            .contains(&"fold L[6,7) R[6,7) A[6,7) id6 hides16".to_string())
    );
    // Six unchanged lines between two changes stay shown (only the file's tail folds).
    let near = left.replace("line 2\n", "two\n").replace("line 9\n", "x\n");
    let folds: Vec<u32> = lay(&left, &near, view())
        .segments()
        .iter()
        .filter_map(|s| s.fold.map(|f| f.fold_id))
        .collect();
    assert_eq!(folds, [13]);
}

#[test]
fn an_identical_long_file_folds_to_one_row_on_every_axis() {
    let body = numbered(50);
    let laid = lay(&body, &body, view());
    assert_eq!(laid.described(), ["fold L[0,1) R[0,1) A[0,1) id0 hides50"]);
}

#[test]
fn a_long_line_continues_over_rows_and_its_block_takes_the_longer_sides_rows() {
    let long = "x".repeat(SEGMENT_UTF16 * 2 + 5);
    let laid = lay(&format!("a\n{long}\nz\n"), "a\nshort\nz\n", view());
    assert_eq!(laid.described()[1], "modified L[1,4) R[1,2) A[1,4) #1");
    let left = laid.lines(CompareSide::Left);
    assert_eq!(left.len(), 5);
    let pieces: Vec<_> = left[1..4]
        .iter()
        .map(|row| (row.line_number, row.text.len(), row.continues, row.eol))
        .collect();
    assert_eq!(
        pieces,
        [
            (Some(2), SEGMENT_UTF16, true, None),
            (None, SEGMENT_UTF16, true, None),
            (None, 5, false, Some(super::LineEnding::Lf)),
        ]
    );
    assert_eq!(left[4].line_number, Some(3));
}

#[test]
fn an_equal_line_whose_sides_take_different_rows_is_a_segment_of_its_own() {
    let left = "a".repeat(SEGMENT_UTF16 + 1);
    let right = format!("{}{}{}", "a".repeat(10_000), " ".repeat(25_000), "a".repeat(10_001));
    let ignoring = CompareView {
        ignore_whitespace: true,
        ..view()
    };
    let laid = lay(&format!("p\n{left}\nq\n"), &format!("p\n{right}\nq\n"), ignoring);
    assert!(laid.layout.summary().identical);
    assert_eq!(
        laid.described(),
        [
            "equal L[0,1) R[0,1) A[0,1)",
            "equal L[1,3) R[1,4) A[1,4)",
            "equal L[3,4) R[4,5) A[4,5)",
        ]
    );
    // Equal multi-row lines on both sides keep a run whole.
    let long = "y".repeat(SEGMENT_UTF16 + 1);
    let same = format!("p\n{long}\nq\n");
    assert_eq!(lay(&same, &same, view()).described(), ["equal L[0,4) R[0,4) A[0,4)"]);
}

#[test]
fn a_long_line_never_splits_a_surrogate_pair() {
    let line = format!("{}😀tail", "a".repeat(SEGMENT_UTF16 - 1));
    let laid = lay(&format!("{line}\n"), "other\n", view());
    let rows = laid.lines(CompareSide::Left);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].text.encode_utf16().count(), SEGMENT_UTF16 - 1);
    assert!(rows[1].text.starts_with('😀'));
}

#[test]
fn find_change_steps_between_blocks_on_each_axis_and_stops_at_both_ends() {
    // Blocks: modified at left 1 / right 1, inserted at left 3 (right 3..5), deleted left 5.
    let laid = lay("a\nb\nc\nd\ne\nf\ng\n", "a\nB\nc\nn1\nn2\nd\ne\ng\n", view());
    // Every block's number and start on `axis`, stepping forward from row 0 (no block starts there).
    let starts = |axis| {
        let mut out = Vec::new();
        let mut row = 0;
        while let Some(target) = laid.layout.find_change(axis, row, true) {
            row = match axis {
                CompareAxis::Left => target.left_row,
                CompareAxis::Right => target.right_row,
                CompareAxis::Aligned => target.aligned_row,
            };
            out.push((target.change, row));
        }
        out
    };
    assert_eq!(starts(CompareAxis::Left), [(1, 1), (2, 3), (3, 5)]);
    assert_eq!(starts(CompareAxis::Right), [(1, 1), (2, 3), (3, 7)]);
    assert_eq!(starts(CompareAxis::Aligned), [(1, 1), (2, 3), (3, 7)]);
    let back = laid
        .layout
        .find_change(CompareAxis::Left, 5, false)
        .expect("one before");
    assert_eq!((back.change, back.left_row, back.right_row), (2, 3, 3));
    assert_eq!(
        laid.layout.find_change(CompareAxis::Left, 1, false),
        None,
        "none before the first"
    );
    assert_eq!(
        laid.layout.find_change(CompareAxis::Left, 5, true),
        None,
        "none after the last"
    );
    // An insertion's start on the left is its insertion point: from row 2 forward finds it.
    assert_eq!(
        laid.layout.find_change(CompareAxis::Left, 2, true).map(|t| t.change),
        Some(2)
    );
}

#[test]
fn each_ruler_has_at_most_512_buckets_with_the_strongest_kind_in_each() {
    let left = numbered(2000);
    let right = left
        .replace("line 100\n", "changed\n")
        .replace("line 1500\n", "line 1500\nextra\n");
    let laid = lay(
        &left,
        &right,
        CompareView {
            show_all: true,
            ..view()
        },
    );
    let summary = laid.layout.summary();
    for ruler in [&summary.ruler_left, &summary.ruler_right, &summary.ruler_aligned] {
        assert_eq!(ruler.len(), 512);
        assert!(ruler.contains(&Some(CompareSegmentKind::Modified)));
        assert!(
            ruler.contains(&Some(CompareSegmentKind::Inserted)),
            "an insertion point marks the left too"
        );
    }
    let small = lay("a\nb\n", "a\nc\n", view());
    assert_eq!(
        small.layout.summary().ruler_left,
        [None, Some(CompareSegmentKind::Modified)]
    );
}

#[test]
fn one_lines_call_answers_a_bounded_page_and_the_rest_comes_from_where_it_stopped() {
    let body = numbered(2500);
    let all = lay(
        &body,
        &body,
        CompareView {
            show_all: true,
            ..view()
        },
    );
    assert_eq!(all.window(CompareSide::Left, 0, 5000).len() as u32, ROWS_PER_CALL);
    assert_eq!(all.window(CompareSide::Left, 2499, 10).len(), 1);
    assert!(
        all.window(CompareSide::Left, 2500, 10).is_empty(),
        "nothing past the end"
    );

    let long: String = (0..300).map(|_| format!("{}\n", "z".repeat(SEGMENT_UTF16))).collect();
    let laid = lay(
        &long,
        &long,
        CompareView {
            show_all: true,
            ..view()
        },
    );
    let page = laid.window(CompareSide::Right, 0, 1000);
    let bytes: usize = page.iter().map(|row| row.text.len()).sum();
    assert!(page.len() < 300 && bytes >= ROWS_TEXT_BUDGET);
    assert_eq!(laid.lines(CompareSide::Right).len(), 300);
}

/// Lines drawn from a tiny alphabet, so diffs have plenty of equal runs and changes, with
/// the odd long line (and a long line with spaces) to exercise continuation rows.
fn file() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just("a"),
            Just("b"),
            Just("c"),
            Just("d"),
            Just("a b"),
            Just("LONG"),
            Just("SPACED")
        ],
        0..40,
    )
    .prop_map(|lines| {
        lines
            .iter()
            .map(|line| match *line {
                "LONG" => format!("{}\n", "x".repeat(SEGMENT_UTF16 + 3)),
                "SPACED" => format!("{} {}\n", "x".repeat(SEGMENT_UTF16), "x".repeat(SEGMENT_UTF16)),
                _ => format!("{line}\n"),
            })
            .collect()
    })
}

fn any_view() -> impl Strategy<Value = CompareView> {
    (any::<bool>(), any::<bool>(), any::<bool>()).prop_map(|(ignore_whitespace, ignore_line_endings, show_all)| {
        CompareView {
            ignore_whitespace,
            ignore_line_endings,
            show_all,
            expanded_folds: Vec::new(),
        }
    })
}

/// What `Layout::segments` must answer, worked out from the whole list.
fn expected_window(all: &[CompareSegment], axis: CompareAxis, from: u32, to: u32) -> Vec<CompareSegment> {
    let to = to.min(from.saturating_add(super::SEGMENTS_WINDOW_MAX));
    let overlaps: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let r = all[i].on(axis);
            (r.start < to && r.end > from) || (r.start == r.end && r.start >= from && r.start < to)
        })
        .collect();
    let (first, past) = match (overlaps.first(), overlaps.last()) {
        (Some(&first), Some(&last)) => (first, last + 1),
        _ => {
            // Nothing inside: the window sits between segments (or past the end).
            let past = (0..all.len())
                .find(|&i| all[i].on(axis).start >= from)
                .unwrap_or(all.len());
            (past, past)
        }
    };
    let begin = first.saturating_sub(1);
    let end = (past + 1).min(all.len());
    all[begin..end]
        .iter()
        .take(2 * to.saturating_sub(from) as usize + 3)
        .copied()
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    /// Segments partition each axis in order; every row of each side lies in exactly one,
    /// kinds match their ranges, folds are one row on every axis and hide as many lines on
    /// each side, an aligned range is the longer side's, and changes number 1, 2, ….
    #[test]
    fn segments_partition_all_three_axes_in_order(left in file(), right in file(), view in any_view()) {
        let laid = lay(&left, &right, view);
        let segments = laid.segments();
        let summary = laid.layout.summary();
        for (axis, total) in [
            (CompareAxis::Left, summary.left_rows),
            (CompareAxis::Right, summary.right_rows),
            (CompareAxis::Aligned, summary.aligned_rows),
        ] {
            let mut at = 0;
            for segment in &segments {
                prop_assert_eq!(segment.on(axis).start, at);
                at = segment.on(axis).end;
            }
            prop_assert_eq!(at, total);
        }
        let mut change = 0;
        for (index, segment) in segments.iter().enumerate() {
            let (l, r, a) = (segment.left.len(), segment.right.len(), segment.aligned.len());
            match segment.kind {
                CompareSegmentKind::Fold => {
                    prop_assert_eq!((l, r, a), (1, 1, 1));
                    let hidden = |side| laid.layout.lines_of(index, side).len() as u32;
                    prop_assert_eq!(hidden(CompareSide::Left), hidden(CompareSide::Right));
                    prop_assert_eq!(Some(hidden(CompareSide::Left)), segment.fold.map(|f| f.hidden_lines));
                }
                kind => {
                    prop_assert_eq!(a, l.max(r));
                    prop_assert_eq!(segment.fold, None);
                    match kind {
                        CompareSegmentKind::Equal => prop_assert!(l > 0 && r > 0),
                        CompareSegmentKind::Inserted => prop_assert!(l == 0 && r > 0),
                        CompareSegmentKind::Deleted => prop_assert!(l > 0 && r == 0),
                        // A modified block's gap segment may be empty on one side, never on both.
                        _ => prop_assert!(l > 0 || r > 0),
                    }
                }
            }
            // Two blocks always have an unchanged segment between them, so a modified segment right
            // after another is the same block's: it shares the number, and the next block counts on.
            let continues_block = index > 0
                && segment.kind == CompareSegmentKind::Modified
                && segments[index - 1].kind == CompareSegmentKind::Modified;
            if segment.kind.is_change() {
                if !continues_block {
                    change += 1;
                }
                prop_assert_eq!(segment.change, Some(change));
            } else {
                prop_assert_eq!(segment.change, None);
            }
        }
        // Every modified block has at least one segment with rows on both sides.
        for block in 1..=change {
            let parts: Vec<_> = segments.iter().filter(|s| s.change == Some(block)).collect();
            if parts[0].kind == CompareSegmentKind::Modified {
                prop_assert!(parts.iter().any(|s| !s.left.is_empty()) && parts.iter().any(|s| !s.right.is_empty()));
            }
        }
        prop_assert_eq!(change, summary.changes);
        prop_assert_eq!(summary.identical, change == 0);
    }

    /// Any window of segments, on any axis, equals what the whole list says it must be.
    #[test]
    fn any_segments_window_equals_that_slice_of_the_whole_list(
        left in file(),
        right in file(),
        show_all in any::<bool>(),
        axis in prop_oneof![Just(CompareAxis::Left), Just(CompareAxis::Right), Just(CompareAxis::Aligned)],
        from in 0u32..60,
        len in 0u32..30,
    ) {
        let laid = lay(&left, &right, CompareView { show_all, ..view() });
        let all = laid.segments();
        prop_assert_eq!(laid.layout.segments(axis, from, from + len), expected_window(&all, axis, from, from + len));
    }

    /// Any window of one side's rows equals the same slice of all of them, and the rows
    /// count matches the summary.
    #[test]
    fn any_lines_window_equals_that_slice_of_all_rows(
        left in file(),
        right in file(),
        show_all in any::<bool>(),
        right_side in any::<bool>(),
        from in 0u32..60,
        count in 0u32..60,
    ) {
        let laid = lay(&left, &right, CompareView { show_all, ..view() });
        let side = if right_side { CompareSide::Right } else { CompareSide::Left };
        let all = laid.lines(side);
        let total = if right_side { laid.layout.summary().right_rows } else { laid.layout.summary().left_rows };
        prop_assert_eq!(all.len() as u32, total);
        let start = (from as usize).min(all.len());
        let end = (from as usize + count as usize).min(all.len());
        prop_assert_eq!(laid.window(side, from, count), all[start..end].to_vec());
    }

    /// Every line of each side shows once, in order, on the row that starts it, or inside
    /// a fold that hides it; each row's kind is its segment's.
    #[test]
    fn every_line_shows_once_in_order_or_inside_a_fold(left in file(), right in file(), view in any_view()) {
        let laid = lay(&left, &right, view);
        for (side, text) in [(CompareSide::Left, &laid.left), (CompareSide::Right, &laid.right)] {
            let mut next = 1u32;
            for row in laid.lines(side) {
                if let Some(fold) = row.fold {
                    next += fold.hidden_lines;
                } else if let Some(number) = row.line_number {
                    prop_assert_eq!(number, next);
                    next += 1;
                }
            }
            prop_assert_eq!(next - 1, text.len() as u32);
        }
    }
}
