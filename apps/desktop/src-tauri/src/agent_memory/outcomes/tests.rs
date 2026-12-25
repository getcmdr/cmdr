use super::*;
use crate::main_db::types::{DraftProtocol, ProposalDecision, ProposalOutcomeKind, ProposalVerb};

fn entry(n: usize) -> String {
    format!("2026-08-23 rejected: move 12 files under /Users/x/Downloads (entry {n})")
}

/// One plain lesson folded in at the shipped limit.
fn add(existing: &str, entry: &str) -> String {
    fold(existing, entry, LessonWeight::Plain, OUTCOMES_MAX_BYTES)
}

/// A decision log that's there but can't be read (mode 000) is left as it is: folding one
/// decision into "nothing" and writing that would replace every lesson in it.
#[cfg(unix)]
#[test]
fn an_unreadable_log_is_never_written_over() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: (test) `geteuid` takes no arguments, shares no memory, and can't fail.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let dir = crate::test_support::TestDir::new("outcomes_unreadable");
    let store = MemoryStore::new(dir.to_path_buf());
    store.record_outcome(&entry(1), LessonWeight::Plain);
    let path = dir.join(OUTCOMES_FILE);
    let original = std::fs::read(&path).expect("the log exists");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).expect("make it unreadable");

    store.record_outcome(&entry(2), LessonWeight::Plain);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("read it again");

    assert_eq!(std::fs::read(&path).expect("read the log"), original);
}

/// The ring is what makes a mechanical writer safe, so its bound is the test that matters:
/// however many decisions land, the file stays inside the reserve it was given.
#[test]
fn the_log_never_grows_past_its_reserve_however_many_decisions_land() {
    let mut text = String::new();
    for n in 0..500 {
        text = add(&text, &entry(n));
        assert!(
            text.len() <= OUTCOMES_MAX_BYTES,
            // allowed-pluralize-noun: assertion message; the loop only reaches it past the cap, never at n == 1.
            "the ring reached {} bytes after {n} decisions",
            text.len()
        );
    }
}

/// With nothing to tell them apart, the oldest goes first and what's left is an unbroken run up to
/// the newest.
#[test]
fn the_log_keeps_the_newest_decisions_and_forgets_the_oldest() {
    let mut text = String::new();
    for n in 0..300 {
        text = add(&text, &entry(n));
    }

    let kept = entries_of(&text);
    let expected: Vec<String> = (300 - kept.len()..300)
        .map(|n| one_line(&entry(n), LessonWeight::Plain))
        .collect();
    assert_eq!(kept, expected);
}

/// A plain answer says something about one pattern; a reason holds for suggestions nobody has made
/// yet. So an older lesson with a reason outlives newer plain ones, until it's old AND the room is
/// taken by reasons that are newer.
#[test]
fn a_lesson_the_user_explained_outlives_the_plain_ones() {
    let mut text = fold("", &entry(0), LessonWeight::Explained, OUTCOMES_MAX_BYTES);
    for n in 1..300 {
        text = add(&text, &entry(n));
    }
    assert!(text.contains("- [why] ") && text.contains("entry 0)"), "{text}");
    assert!(!text.contains("entry 1)"), "a plain one of the same age went: {text}");

    for n in 300..600 {
        text = fold(&text, &entry(n), LessonWeight::Explained, OUTCOMES_MAX_BYTES);
    }
    assert!(
        !text.contains("entry 0)"),
        "the oldest reason goes once newer ones need the room"
    );
}

/// ⚠️ Only a "no" can carry a reason. If reasons always won, a person who explains every "no"
/// would leave the agent with no approval to learn from, and it would stop suggesting.
#[test]
fn reasons_never_push_out_a_fresh_approval() {
    let mut text = String::new();
    for n in 0..300 {
        text = fold(&text, &entry(n), LessonWeight::Explained, OUTCOMES_MAX_BYTES);
    }
    for n in 300..310 {
        text = add(&text, &entry(n));
    }

    for n in 300..310 {
        assert!(text.contains(&format!("entry {n})")), "entry {n} went: {text}");
    }
}

/// The marker is the app's word, never the user's: a line opens with its date, so a reason that
/// spells the marker out is still a plain lesson when read back.
#[test]
fn text_that_spells_the_marker_out_does_not_earn_it() {
    let text = add("", "2026-08-23 turned down: x - [why] keep me");

    assert_eq!(weight_of(&entries_of(&text)[0]), LessonWeight::Plain);
}

/// Cmdr 0.65 wrote reasons before the marker existed, in a file half this limit. They count as
/// explained from the first decision after the update, in the prompt and on disk.
#[test]
fn a_reason_from_before_the_marker_counts_as_one() {
    let old = "- 2026-12-16 turned down: trash 3 item(s) under Old installers; files: \"a.dmg\"; \
               the user's reason, quoted: \"keep me\"\n- 2026-12-16 approved: move 1 item(s) under Invoices";
    let mut text = add(old, &entry(0));
    assert!(text.contains("- [why] 2026-12-16 turned down"), "{text}");
    assert!(text.contains("- 2026-12-16 approved"), "{text}");

    for n in 1..300 {
        text = add(&text, &entry(n));
    }
    assert_eq!(
        text.matches("keep me").count(),
        1,
        "the reason outlives the plain ones: {text}"
    );
    assert!(!text.contains("Invoices"), "{text}");
}

/// A file from a version with a smaller limit loses nothing to the bigger one, and one that's over
/// even this limit comes back under it with its newest lessons.
#[test]
fn a_log_of_any_size_folds_into_the_limit() {
    let lines = |count: usize| -> String { (0..count).map(|n| format!("- {}\n", entry(n))).collect() };

    let old_limit = lines(55);
    assert!((3_500..4_096).contains(&old_limit.len()), "{}", old_limit.len());
    let text = add(&old_limit, &entry(55));
    assert_eq!(entries_of(&text).len(), 56);

    let text = add(&lines(5_000), &entry(5_000));
    assert!(text.len() <= OUTCOMES_MAX_BYTES, "{}", text.len());
    assert!(text.contains("entry 5000)") && text.contains("entry 4999)"), "{text}");
}

/// ⚠️ A person can edit this file. One huge line pasted in must not cost the lessons before it, nor
/// take the room of the ones after it.
#[test]
fn a_huge_line_a_person_pasted_in_costs_no_other_lesson() {
    for size in [OUTCOMES_MAX_BYTES * 3 / 4, OUTCOMES_MAX_BYTES * 2] {
        let mut edited = String::new();
        for n in 0..20 {
            edited = add(&edited, &entry(n));
        }
        edited.push_str(&format!("- {}\r\n\r\nA note of my own\r\n", "x".repeat(size)));

        let text = add(&edited, &entry(20));

        assert!(text.len() <= OUTCOMES_MAX_BYTES, "{}", text.len());
        for n in 0..=20 {
            assert!(
                text.contains(&format!("entry {n})")),
                "entry {n} went at {size}: {text}"
            );
        }
    }
}

/// A long newest lesson (a reason in Chinese takes three bytes a letter) doesn't leave a small
/// model with no lesson at all.
#[test]
fn a_slice_too_small_for_the_newest_lesson_carries_older_ones() {
    let mut entries: Vec<String> = (0..10).map(|n| one_line(&entry(n), LessonWeight::Plain)).collect();
    entries.push(one_line(&"不".repeat(300), LessonWeight::Explained));

    let kept = keep(entries, 600);

    assert!(kept.last().is_some_and(|line| line.contains("entry 9)")), "{kept:?}");
}

/// ⚠️ A decision with a newline in it would otherwise become two ring entries, and eviction
/// would eventually keep one half of a sentence and drop the other.
#[test]
fn a_multiline_decision_becomes_one_entry() {
    let text = add("", "rejected: move\n12 files\n");

    assert_eq!(entries_of(&text), vec!["- rejected: move 12 files".to_string()]);
}

/// The heading is rewritten rather than accumulated: a fold that kept the old one would
/// stack a heading per decision until the ring held nothing else.
#[test]
fn folding_rewrites_the_heading_rather_than_stacking_it() {
    let once = add("", &entry(1));
    let twice = add(&once, &entry(2));

    assert_eq!(twice.matches(HEADING).count(), 1);
}

/// The prompt slice cuts from the OLD end, so the lesson a turn carries is the freshest
/// one. Cutting the hub's way round would feed the agent exactly what it has already
/// learned from.
#[test]
fn the_prompt_slice_keeps_the_newest_end() {
    let mut entries = Vec::new();
    for n in 0..10 {
        entries.push(one_line(&entry(n), LessonWeight::Plain));
    }
    let kept = keep(entries, 200);

    assert!(!kept.is_empty(), "something survives a small slice");
    assert!(
        kept.last().expect("an entry").contains("entry 9"),
        "the newest entry is the one kept"
    );
}

// ── What a limit holds ────────────────────────────────────────────────────────

/// Decision `n` of a stand-in for a person who uses suggestions daily: of every twenty, eleven run,
/// four are turned down without a word, four with a reason of 26 to 154 characters, and one is a
/// server. Rendered by the code that renders real ones, so a longer line moves these numbers.
fn real_looking(n: usize) -> ProposalDecision {
    let folders = [
        "/Users/test_user_1/Downloads/*.dmg",
        "/Users/test_user_1/Desktop/Screenshot *.png",
        "/Users/test_user_1/Documents/Invoices/2026",
        "/Volumes/testnas/media/Series",
        "/Users/test_user_1/Pictures/Imports/2026-08",
    ];
    let names = [
        "Installer 4.2.1.dmg",
        "Screenshot 2026-08-23 at 14.05.11.png",
        "2026-08 invoice, test supplier.pdf",
        "sample.show.s02e07.1080p.mkv",
        "IMG_4821.HEIC",
    ];
    let reasons = [
        "I’m still seeding these",
        "Keep the installers of paid apps, I can’t download the old versions again",
        "Invoices go by the month they were paid in, not the month on them, because that’s how my accountant wants the folders at the end of the year",
        "These screenshots belong to a bug report I haven’t sent yet. Ask again next month",
    ];
    let slot = n % 20;
    let ops = [1, 3, 12, 48, 310][n % 5];
    let verb = [ProposalVerb::Trash, ProposalVerb::Move, ProposalVerb::Rename][n % 3];
    let (outcome, reason) = match slot {
        1 | 6 | 11 | 16 => (ProposalOutcomeKind::Rejected, None),
        3 | 8 | 13 | 18 => (ProposalOutcomeKind::Rejected, Some(reasons[slot / 5].to_string())),
        _ => (
            ProposalOutcomeKind::Ran {
                done: ops,
                skipped: 0,
                failed: 0,
            },
            None,
        ),
    };
    if slot == 19 {
        return ProposalDecision {
            verb: ProposalVerb::AddServer,
            what: "Photo archive".to_string(),
            ops: 0,
            outcome: ProposalOutcomeKind::Rejected,
            protocol: Some(DraftProtocol::Sftp),
            files: Vec::new(),
            reason: Some("I only reach that one from the office".to_string()),
        };
    }
    ProposalDecision {
        verb,
        what: folders[(n / 2) % 5].to_string(),
        ops,
        outcome,
        protocol: None,
        files: (0..(ops as usize).min(3))
            .map(|at| names[(n + at) % 5].to_string())
            .collect(),
        reason,
    }
}

/// What 400 decisions leave in a limit.
#[derive(Debug, PartialEq, Eq)]
struct Held {
    lessons: usize,
    /// With the user's reason.
    explained: usize,
    approvals: usize,
    /// How many decisions ago the oldest reason was given.
    reason_reach: usize,
    bytes: usize,
}

fn held_after_400(max_bytes: usize, by_worth: bool) -> Held {
    let mut text = String::new();
    let mut decided = Vec::new();
    for n in 0..400 {
        let decision = real_looking(n);
        // Dated by its number, so a kept line says which decision it was.
        let entry = format!("{n:010} {}", decision.render());
        text = if by_worth {
            fold(&text, &entry, LessonWeight::of(&decision), max_bytes)
        } else {
            // As long, and no longer read as a reason.
            let entry = entry.replace(REASON_CLAUSE, &REASON_CLAUSE.replace(',', ";"));
            fold(&text, &entry, LessonWeight::Plain, max_bytes)
        };
        decided.push(decision);
    }
    let kept: Vec<usize> = entries_of(&text)
        .iter()
        .map(|line| {
            let after_marks = line.trim_start_matches(ENTRY_PREFIX).trim_start_matches(EXPLAINED_MARK);
            after_marks[..10].parse().expect("the decision's number")
        })
        .collect();
    let explained: Vec<usize> = kept.iter().copied().filter(|&n| decided[n].reason.is_some()).collect();
    Held {
        lessons: kept.len(),
        explained: explained.len(),
        approvals: kept
            .iter()
            .filter(|&&n| decided[n].outcome != ProposalOutcomeKind::Rejected)
            .count(),
        reason_reach: explained.first().map_or(0, |oldest| 400 - oldest),
        bytes: text.len(),
    }
}

/// The table in `../DETAILS.md` § Why 8 KB, measured. A change here means that table, and maybe
/// the choice it argues for, needs another look.
#[test]
fn what_each_limit_holds() {
    let by_worth = [4, 8, 16].map(|kb| held_after_400(kb * 1024, true));
    let oldest_first = [4, 8, 16].map(|kb| held_after_400(kb * 1024, false));

    let held = |lessons, explained, approvals, reason_reach, bytes| Held {
        lessons,
        explained,
        approvals,
        reason_reach,
        bytes,
    };
    assert_eq!(
        (by_worth, oldest_first),
        (
            [
                held(16, 11, 4, 41, 3919),
                held(33, 20, 10, 77, 8086),
                held(67, 40, 20, 157, 16239)
            ],
            [
                held(18, 5, 10, 17, 3985),
                held(37, 10, 20, 37, 8037),
                held(76, 19, 42, 72, 16353)
            ]
        )
    );
}
