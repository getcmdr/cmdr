//! The line diff: keys, the deadline, and a cross-check against GNU diff.

use std::collections::BTreeSet;
use std::time::Duration;

use proptest::prelude::*;

use super::diff::{Interner, LineKeyOptions, Op, Side, diff_lines, diff_lines_within, longest_increasing};
use super::layout_test::side;
use super::text::TextSide;

/// Checks `ops` is a complete, ordered edit script of `left` into `right` whose equal
/// stretches really are equal.
pub(super) fn assert_valid_script(left: &TextSide, right: &TextSide, ops: &[Op]) {
    let (mut l, mut r) = (0usize, 0usize);
    for op in ops {
        match *op {
            Op::Equal {
                left: ol,
                right: or,
                len,
            } => {
                assert_eq!((ol, or), (l, r), "ops are contiguous");
                for i in 0..len {
                    assert_eq!(left.line(l + i), right.line(r + i));
                }
                l += len;
                r += len;
            }
            Op::Removed { left: ol, len } => {
                assert_eq!(ol, l);
                l += len;
            }
            Op::Added { right: or, len } => {
                assert_eq!(or, r);
                r += len;
            }
            Op::Replaced {
                left: ol,
                left_len,
                right: or,
                right_len,
            } => {
                assert_eq!((ol, or), (l, r));
                l += left_len;
                r += right_len;
            }
        }
    }
    assert_eq!((l, r), (left.len(), right.len()), "ops cover both sides");
}

#[test]
fn a_changed_line_diffs_as_one_replace_between_equal_runs() {
    let (left, right) = (side("a\nb\nc\n"), side("a\nB\nc\n"));
    let ops = diff_lines(&left, &right, LineKeyOptions::default());
    assert_eq!(
        ops,
        vec![
            Op::Equal {
                left: 0,
                right: 0,
                len: 1
            },
            Op::Replaced {
                left: 1,
                left_len: 1,
                right: 1,
                right_len: 1
            },
            Op::Equal {
                left: 2,
                right: 2,
                len: 1
            },
        ]
    );
}

/// A diff that runs out of time settles for a coarser script that is still complete
/// and correct, rather than failing or hanging.
#[test]
fn a_pathological_diff_past_its_deadline_still_yields_a_valid_script() {
    // Two long files of the same few lines in different orders: the worst case for the
    // search, which has no unique lines to anchor on.
    let make = |seed: u64| -> String {
        let mut state = seed;
        (0..20_000)
            .map(|_| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                format!("{}\n", (state >> 60) % 4)
            })
            .collect()
    };
    let (left, right) = (side(&make(1)), side(&make(2)));
    let ops = diff_lines_within(&left, &right, LineKeyOptions::default(), Duration::ZERO);
    assert_valid_script(&left, &right, &ops);
    let ops = diff_lines_within(&left, &right, LineKeyOptions::default(), Duration::from_millis(50));
    assert_valid_script(&left, &right, &ops);
}

/// The lines `diff` (GNU diffutils) reports as changed on each side, parsed from its
/// normal output (`3c3`, `5,6d4`, `7a8,9`).
fn gnu_changed_lines(left: &str, right: &str) -> Option<(BTreeSet<usize>, BTreeSet<usize>)> {
    let dir = cmdr_fs::testing::TestDir::new("compare_gnu_diff");
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
    std::fs::write(&a, left).expect("writes a");
    std::fs::write(&b, right).expect("writes b");
    let output = std::process::Command::new("diff").arg(&a).arg(&b).output().ok()?;
    let text = String::from_utf8(output.stdout).expect("diff speaks UTF-8 here");
    let range = |spec: &str| -> Vec<usize> {
        let mut parts = spec.split(',').map(|n| n.parse::<usize>().expect("a line number"));
        let start = parts.next().expect("a start");
        let end = parts.next().unwrap_or(start);
        (start - 1..end).collect()
    };
    let (mut l, mut r) = (BTreeSet::new(), BTreeSet::new());
    for line in text
        .lines()
        .filter(|line| line.starts_with(|c: char| c.is_ascii_digit()))
    {
        let op = line.find(['a', 'c', 'd']).expect("an op letter");
        let (lhs, rhs) = (&line[..op], &line[op + 1..]);
        match &line[op..=op] {
            "a" => r.extend(range(rhs)),
            "d" => l.extend(range(lhs)),
            _ => {
                l.extend(range(lhs));
                r.extend(range(rhs));
            }
        }
    }
    Some((l, r))
}

fn our_changed_lines(ops: &[Op]) -> (BTreeSet<usize>, BTreeSet<usize>) {
    let (mut l, mut r) = (BTreeSet::new(), BTreeSet::new());
    for op in ops {
        match *op {
            Op::Equal { .. } => {}
            Op::Removed { left, len } => l.extend(left..left + len),
            Op::Added { right, len } => r.extend(right..right + len),
            Op::Replaced {
                left,
                left_len,
                right,
                right_len,
            } => {
                l.extend(left..left + left_len);
                r.extend(right..right + right_len);
            }
        }
    }
    (l, r)
}

#[test]
fn changed_lines_match_gnu_diff_on_fixture_pairs() {
    let fixtures = [
        (
            "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
            "fn main() {\n    let x = 2;\n    let y = 3;\n    println!(\"{x}\");\n}\n",
        ),
        (
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\n",
            "zero\none\nthree\nfour\nFIVE\nsix\nseven\neight\n",
        ),
        ("alpha\nbeta\ngamma\n", "alpha\ngamma\n"),
    ];
    for (left_text, right_text) in fixtures {
        let Some(expected) = gnu_changed_lines(left_text, right_text) else {
            return; // no `diff` on this machine
        };
        let (left, right) = (side(left_text), side(right_text));
        let ops = diff_lines(&left, &right, LineKeyOptions::default());
        assert_valid_script(&left, &right, &ops);
        assert_eq!(our_changed_lines(&ops), expected, "for {left_text:?}");
    }
}

fn changed_count(ops: &[Op]) -> usize {
    let (left, right) = our_changed_lines(ops);
    left.len() + right.len()
}

/// Patience's anchors are the longest chain of unique lines in order on both sides, so a
/// block moved past a longer one reads as the shorter block moving, never the longer.
#[test]
fn a_moved_block_diffs_as_the_shorter_block_moving() {
    let lines: Vec<String> = (0..30).map(|i| format!("line {i}\n")).collect();
    let left: String = lines.concat();
    // Lines 5..10 moved past 10..25.
    let order = (0..5).chain(10..25).chain(5..10).chain(25..30);
    let right: String = order.map(|i| lines[i].as_str()).collect();
    let (left, right) = (side(&left), side(&right));
    let ops = diff_lines(&left, &right, LineKeyOptions::default());
    assert_valid_script(&left, &right, &ops);
    assert_eq!(changed_count(&ops), 10, "five lines out, five in: {ops:?}");
}

/// The common head and tail are matched key by key, so lines that differ only in their
/// spaces count as equal there under "ignore whitespace", as they do in the middle.
#[test]
fn ignored_whitespace_at_the_edges_still_matches() {
    let (left, right) = (side("a b\nmid\nc\td\n"), side("ab\nMID\n  c d\n"));
    let ignoring = LineKeyOptions {
        ignore_whitespace: true,
        ignore_line_endings: false,
    };
    let ops = diff_lines(&left, &right, ignoring);
    assert_eq!(
        ops,
        vec![
            Op::Equal {
                left: 0,
                right: 0,
                len: 1
            },
            Op::Replaced {
                left: 1,
                left_len: 1,
                right: 1,
                right_len: 1
            },
            Op::Equal {
                left: 2,
                right: 2,
                len: 1
            },
        ]
    );
    assert_eq!(changed_count(&diff_lines(&left, &right, LineKeyOptions::default())), 6);
}

/// Two keys sharing a hash (forced here; with 64 random bits it's vanishingly rare) still
/// get ids of their own, and a repeat of either finds its own.
#[test]
fn keys_that_share_a_hash_keep_their_own_ids() {
    let (left, right) = (side("one\ntwo\n"), side("two\none\nthree\n"));
    let mut interner = Interner::new([&left, &right], LineKeyOptions::default(), 4);
    let ids = [
        interner.id(Side::Left, 0, 7),
        interner.id(Side::Left, 1, 7),
        interner.id(Side::Right, 0, 7),
        interner.id(Side::Right, 1, 7),
        interner.id(Side::Right, 2, 7),
    ];
    assert_eq!(ids, [0, 1, 1, 0, 2]);
}

#[test]
fn the_longest_increasing_chain_is_found() {
    let pairs = [(0, 3), (1, 1), (2, 4), (3, 2), (4, 5), (5, 0), (6, 6)];
    let chain = longest_increasing(&pairs);
    assert_eq!(chain.len(), 4);
    assert!(
        chain
            .windows(2)
            .all(|pair| pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1)
    );
    assert!(longest_increasing(&[]).is_empty());
}

proptest! {
    /// Whatever the lines (repeats, uniques, shared head and tail), the diff is a complete
    /// edit script whose equal stretches really are equal.
    #[test]
    fn any_pair_diffs_to_a_valid_script(
        left in prop::collection::vec(0u8..12, 0..60),
        right in prop::collection::vec(0u8..12, 0..60),
    ) {
        // Lines 0..6 repeat freely; 6.. are rarer, so some are unique anchors.
        let text = |lines: &[u8]| -> String { lines.iter().map(|n| format!("l{n}\n")).collect() };
        let (left, right) = (side(&text(&left)), side(&text(&right)));
        let ops = diff_lines(&left, &right, LineKeyOptions::default());
        assert_valid_script(&left, &right, &ops);
    }
}
