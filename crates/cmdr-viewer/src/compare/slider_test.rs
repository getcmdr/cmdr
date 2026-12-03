//! The slider: git's indent heuristic places an ambiguous block at its natural edges, and
//! sliding never breaks the script or changes how many lines changed.

use proptest::prelude::*;

use super::diff::{LineKeyOptions, Op, diff_lines};
use super::diff_test::assert_valid_script;
use super::layout_test::side;
use super::slider::slide;

const BEFORE: &str = "fn a() {\n    one();\n}\n\nfn c() {\n    three();\n}\n";
const AFTER: &str = "fn a() {\n    one();\n}\n\nfn b() {\n    two();\n}\n\nfn c() {\n    three();\n}\n";

/// The inserted function, placed where a plain Myers often puts it: from the previous
/// function's closing brace to the new function's body.
fn mid_brace_insert() -> Vec<Op> {
    vec![
        Op::Equal {
            left: 0,
            right: 0,
            len: 2,
        },
        Op::Added { right: 2, len: 4 },
        Op::Equal {
            left: 2,
            right: 6,
            len: 5,
        },
    ]
}

#[test]
fn a_function_inserted_between_two_starts_at_its_header_and_ends_at_the_blank_line() {
    let (left, right) = (side(BEFORE), side(AFTER));
    let slid = slide(mid_brace_insert(), &left, &right, LineKeyOptions::default());
    assert_eq!(
        slid,
        [
            Op::Equal {
                left: 0,
                right: 0,
                len: 4
            },
            Op::Added { right: 4, len: 4 },
            Op::Equal {
                left: 4,
                right: 8,
                len: 3
            },
        ]
    );
    // The whole pipeline lands there too.
    let ops = diff_lines(&left, &right, LineKeyOptions::default());
    assert!(ops.contains(&Op::Added { right: 4, len: 4 }), "{ops:?}");
}

#[test]
fn a_deleted_function_slides_the_same_way() {
    let (left, right) = (side(AFTER), side(BEFORE));
    let ops = vec![
        Op::Equal {
            left: 0,
            right: 0,
            len: 2,
        },
        Op::Removed { left: 2, len: 4 },
        Op::Equal {
            left: 6,
            right: 2,
            len: 5,
        },
    ];
    let slid = slide(ops, &left, &right, LineKeyOptions::default());
    assert!(slid.contains(&Op::Removed { left: 4, len: 4 }), "{slid:?}");
}

#[test]
fn a_block_inside_an_indented_body_ends_before_the_closing_brace() {
    // Two statements added at the end of a block: the `}` stays unchanged below them.
    let left = side("if x {\n    a();\n}\n");
    let right = side("if x {\n    a();\n}\nif x {\n    a();\n}\n");
    let ops = diff_lines(&left, &right, LineKeyOptions::default());
    assert_valid_script(&left, &right, &ops);
    assert!(ops.contains(&Op::Added { right: 3, len: 3 }), "{ops:?}");
}

#[test]
fn a_block_that_can_face_a_change_on_the_other_side_moves_there() {
    // Left drops one `x` and changes `b`: the deletion lines up with the change.
    let left = side("x\nx\nb\n");
    let right = side("x\nB\n");
    let ops = vec![
        Op::Removed { left: 0, len: 1 },
        Op::Equal {
            left: 1,
            right: 0,
            len: 1,
        },
        Op::Replaced {
            left: 2,
            left_len: 1,
            right: 1,
            right_len: 1,
        },
    ];
    let slid = slide(ops, &left, &right, LineKeyOptions::default());
    assert_valid_script(&left, &right, &slid);
    assert_eq!(
        slid,
        [
            Op::Equal {
                left: 0,
                right: 0,
                len: 1
            },
            Op::Replaced {
                left: 1,
                left_len: 2,
                right: 1,
                right_len: 1
            },
        ]
    );
}

#[test]
fn ops_that_dont_describe_the_sides_come_back_unchanged() {
    let (left, right) = (side("a\n"), side("b\n"));
    let bogus = vec![Op::Equal {
        left: 0,
        right: 0,
        len: 3,
    }];
    assert_eq!(slide(bogus.clone(), &left, &right, LineKeyOptions::default()), bogus);
}

fn changed(ops: &[Op]) -> (usize, usize) {
    ops.iter().fold((0, 0), |(l, r), op| match *op {
        Op::Equal { .. } => (l, r),
        Op::Removed { len, .. } => (l + len, r),
        Op::Added { len, .. } => (l, r + len),
        Op::Replaced {
            left_len, right_len, ..
        } => (l + left_len, r + right_len),
    })
}

proptest! {
    /// Sliding keeps a valid script with as many changed lines on each side.
    #[test]
    fn sliding_keeps_a_valid_script_and_the_change_counts(
        left in prop::collection::vec(prop_oneof![Just(""), Just("}"), Just("  x"), Just("y"), Just("\tz")], 0..30),
        right in prop::collection::vec(prop_oneof![Just(""), Just("}"), Just("  x"), Just("y"), Just("\tz")], 0..30),
        ignore_whitespace in any::<bool>(),
    ) {
        let text = |lines: &[&str]| -> String { lines.iter().map(|l| format!("{l}\n")).collect() };
        let (left, right) = (side(&text(&left)), side(&text(&right)));
        let options = LineKeyOptions { ignore_whitespace, ignore_line_endings: false };
        let raw = super::diff::diff_ids(&super::diff::line_ids(&left, &right, options), std::time::Duration::from_secs(5));
        let slid = slide(raw.clone(), &left, &right, options);
        if !ignore_whitespace {
            assert_valid_script(&left, &right, &slid);
        }
        prop_assert_eq!(changed(&slid), changed(&raw));
    }
}
