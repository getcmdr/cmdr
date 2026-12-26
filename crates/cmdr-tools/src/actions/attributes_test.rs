use serde_json::json;

use super::*;

fn bits(on: u32, off: u32) -> ModeBits {
    ModeBits {
        on,
        off,
        smart_execute: false,
    }
}

#[test]
fn three_octal_digits_set_the_nine_rwx_bits_and_leave_the_specials_alone() {
    assert_eq!(parse_octal("644"), Ok(bits(0o644, 0o133)));
}

#[test]
fn four_octal_digits_set_all_twelve_bits() {
    assert_eq!(parse_octal("4755"), Ok(bits(0o4755, 0o3022)));
    assert_eq!(parse_octal("0000"), Ok(bits(0, 0o7777)));
}

#[test]
fn an_octal_mode_that_isnt_three_or_four_octal_digits_is_refused() {
    // A sign: `from_str_radix` reads `+64` as 0o64, so a mode with one would land.
    for text in ["", "7", "75", "75555", "648", "rwx", "+64", "+755"] {
        assert!(parse_octal(text).is_err(), "{text:?} should be refused");
    }
}

#[test]
fn plus_and_minus_touch_only_the_named_bits() {
    assert_eq!(parse_symbolic("u+x,g-w"), Ok(bits(0o100, 0o020)));
    assert_eq!(parse_symbolic("go-rwx"), Ok(bits(0, 0o077)));
}

#[test]
fn no_who_means_everyone() {
    assert_eq!(parse_symbolic("+r"), Ok(bits(0o444, 0)));
    assert_eq!(parse_symbolic("a-w"), Ok(bits(0, 0o222)));
}

#[test]
fn equals_turns_the_rest_of_the_named_classes_off_specials_included() {
    // `u=rw`: owner read and write on; owner execute and setuid off.
    assert_eq!(parse_symbolic("u=rw"), Ok(bits(0o600, 0o4100)));
    // `o=`: everything others hold, sticky included, off.
    assert_eq!(parse_symbolic("o="), Ok(bits(0, 0o1007)));
}

#[test]
fn several_actions_in_one_clause_and_later_clauses_win() {
    assert_eq!(parse_symbolic("u+x-w"), Ok(bits(0o100, 0o200)));
    assert_eq!(parse_symbolic("u+x,u-x"), Ok(bits(0, 0o100)));
}

#[test]
fn s_and_t_reach_the_special_bit_of_each_named_class() {
    assert_eq!(parse_symbolic("u+s"), Ok(bits(0o4000, 0)));
    assert_eq!(parse_symbolic("g+s"), Ok(bits(0o2000, 0)));
    assert_eq!(parse_symbolic("+t"), Ok(bits(0o1000, 0)));
    // The owner has no sticky bit and others have no setuid: nothing to turn on.
    assert_eq!(parse_symbolic("u+t,o+s"), Ok(bits(0, 0)));
}

#[test]
fn capital_x_turns_execute_on_the_smart_way() {
    assert_eq!(
        parse_symbolic("a+rX"),
        Ok(ModeBits {
            on: 0o555,
            off: 0,
            smart_execute: true
        })
    );
}

#[test]
fn capital_x_never_takes_execute_away_or_mixes_with_a_plain_x() {
    assert!(parse_symbolic("a-X").is_err());
    assert!(parse_symbolic("u+x,g+X").is_err());
    // Taking a plain x away beside a smart X is fine: only turning on is smart.
    assert!(parse_symbolic("o-x,u+X").is_ok());
}

#[test]
fn malformed_clauses_are_refused() {
    for text in ["", "u", "ux", "q+x", "u+z", "u+x,", "u+x,,g-w"] {
        assert!(parse_symbolic(text).is_err(), "{text:?} should be refused");
    }
}

#[test]
fn the_params_become_the_dialogs_request() {
    let request = request_from_params(&json!({
        "pane": "left",
        "symbolic": "g-w",
        "flagsOn": ["locked"],
        "dosOff": ["hidden", "archive"],
        "inside": "both",
        "smartExecute": true,
    }))
    .expect("a request");
    assert_eq!(
        request,
        AttributeChangeRequest {
            mode_on: 0,
            mode_off: 0o020,
            flags_on: vec![AttributeFlag::Locked],
            flags_off: vec![],
            dos_on: vec![],
            dos_off: vec![AttributeDos::Hidden, AttributeDos::Archive],
            smart_execute: true,
            inside: Some(AttributesInsideChoice::Both),
        }
    );
}

#[test]
fn no_change_named_is_an_untouched_request() {
    let request = request_from_params(&json!({ "pane": "left" })).expect("a request");
    assert_eq!(request.mode_on | request.mode_off, 0);
    assert!(request.flags_on.is_empty() && request.dos_off.is_empty() && request.inside.is_none());
}

#[test]
fn contradictory_params_are_refused() {
    for params in [
        json!({ "pane": "left", "mode": "644", "symbolic": "u+x" }),
        json!({ "pane": "left", "flagsOn": ["hidden"], "flagsOff": ["hidden"] }),
        json!({ "pane": "left", "dosOn": ["system"], "dosOff": ["system"] }),
        json!({ "pane": "left", "inside": "everything" }),
        json!({ "pane": "left", "flagsOn": ["immutable"] }),
    ] {
        assert!(request_from_params(&params).is_err(), "{params} should be refused");
    }
}

#[test]
fn the_request_crosses_to_the_dialog_in_its_wire_shape() {
    let request = request_from_params(&json!({ "pane": "left", "mode": "750", "inside": "files" })).expect("a request");
    assert_eq!(
        serde_json::to_value(request).expect("encodes"),
        json!({
            "modeOn": 0o750,
            "modeOff": 0o027,
            "flagsOn": [],
            "flagsOff": [],
            "dosOn": [],
            "dosOff": [],
            "smartExecute": false,
            "inside": "files",
        })
    );
}

/// Properties of the two mode parsers over generated text. The params come from an agent, so
/// anything may arrive: an answer, never a panic, and only what the grammar names reads.
mod properties {
    use proptest::prelude::*;

    use super::super::{ModeBits, parse_octal, parse_symbolic};

    const SETUID: u32 = 0o4000;
    const SETGID: u32 = 0o2000;
    const STICKY: u32 = 0o1000;

    /// One clause: who (`ugoa`, maybe none), then actions of an operator and its letters.
    #[derive(Debug, Clone)]
    struct Clause {
        who: String,
        actions: Vec<(char, String)>,
    }

    fn clause() -> impl Strategy<Value = Clause> {
        (
            "[ugoa]{0,3}",
            proptest::collection::vec((prop_oneof![Just('+'), Just('-'), Just('=')], "[rwxst]{0,4}"), 1..4),
        )
            .prop_map(|(who, actions)| Clause { who, actions })
    }

    fn spell(clauses: &[Clause]) -> String {
        clauses
            .iter()
            .map(|clause| {
                let actions: String = clause
                    .actions
                    .iter()
                    .map(|(op, perms)| format!("{op}{perms}"))
                    .collect();
                format!("{}{actions}", clause.who)
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The `(rwx shift, special bit)` of each class a `who` names; none or `a` is all three.
    fn classes(who: &str) -> Vec<(u32, u32, u32)> {
        let all = [(6, SETUID, 0), (3, SETGID, 0), (0, 0, STICKY)];
        let mut named = [false; 3];
        for c in who.chars() {
            match c {
                'u' => named[0] = true,
                'g' => named[1] = true,
                'o' => named[2] = true,
                _ => named = [true; 3],
            }
        }
        if who.is_empty() {
            named = [true; 3];
        }
        all.iter()
            .zip(named)
            .filter(|(_, on)| *on)
            .map(|(class, _)| *class)
            .collect()
    }

    /// `chmod`'s reading, bit by bit, applied clause after clause: `Some(true)` on,
    /// `Some(false)` off, `None` untouched.
    fn reference(clauses: &[Clause]) -> ModeBits {
        let mut bits: [Option<bool>; 12] = [None; 12];
        let mut put = |mask: u32, value: bool| {
            for (at, slot) in bits.iter_mut().enumerate() {
                if mask & (1 << at) != 0 {
                    *slot = Some(value);
                }
            }
        };
        for clause in clauses {
            for (op, perms) in &clause.actions {
                let mut wanted = 0;
                let mut reach = 0;
                for (shift, setid, sticky) in classes(&clause.who) {
                    reach |= 0o7 << shift | setid | sticky;
                    for p in perms.chars() {
                        wanted |= match p {
                            'r' => 0o4 << shift,
                            'w' => 0o2 << shift,
                            'x' => 0o1 << shift,
                            's' => setid,
                            _ => sticky,
                        };
                    }
                }
                match op {
                    '+' => put(wanted, true),
                    '-' => put(wanted, false),
                    _ => {
                        put(reach & !wanted, false);
                        put(wanted, true);
                    }
                }
            }
        }
        let fold = |value: bool| {
            bits.iter()
                .enumerate()
                .filter(|(_, bit)| **bit == Some(value))
                .fold(0, |mask, (at, _)| mask | 1 << at)
        };
        ModeBits {
            on: fold(true),
            off: fold(false),
            smart_execute: false,
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(4096))]

        #[test]
        fn symbolic_clauses_read_as_chmod_applies_them(clauses in proptest::collection::vec(clause(), 1..4)) {
            let text = spell(&clauses);
            prop_assert_eq!(parse_symbolic(&text), Ok(reference(&clauses)), "{}", text);
        }

        /// Any text: an answer, never a panic, and an accepted one never turns a bit both on
        /// and off or reaches past the twelve mode bits.
        #[test]
        fn any_symbolic_text_reads_or_refuses(text in "[ugoa+=,rwxXst -]{0,24}|\\PC{0,12}") {
            if let Ok(bits) = parse_symbolic(&text) {
                prop_assert_eq!(bits.on & bits.off, 0, "{}", text);
                prop_assert_eq!((bits.on | bits.off) & !0o7777, 0, "{}", text);
            }
        }

        /// Only three or four octal digits read as a mode (the dialog's octal field reads no
        /// sign, no space inside, no other base).
        #[test]
        fn an_accepted_octal_mode_is_three_or_four_octal_digits(text in "[+0-9 -]{0,6}|\\PC{0,6}") {
            if parse_octal(&text).is_ok() {
                let digits = text.trim();
                prop_assert!(
                    (3..=4).contains(&digits.len()) && digits.chars().all(|c| ('0'..='7').contains(&c)),
                    "{:?} was accepted",
                    text
                );
            }
        }

        #[test]
        fn every_octal_mode_round_trips(mode in 0u32..=0o7777, four in any::<bool>()) {
            let (text, covered) = if four || mode > 0o777 {
                (format!("{mode:04o}"), 0o7777)
            } else {
                (format!("{mode:03o}"), 0o777)
            };
            prop_assert_eq!(parse_octal(&text), Ok(ModeBits { on: mode & covered, off: !mode & covered, smart_execute: false }));
        }
    }
}
