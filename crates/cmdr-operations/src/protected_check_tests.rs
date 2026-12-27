//! What one entry's verdict is made of: the known kinds first, no answer after them.

use cmdr_fs::app_path;

use super::*;

const PRIVATE: Grounds = Grounds {
    private: true,
    ..Grounds::NONE
};

/// Answers the same for every entry.
struct Says {
    lands: Grounds,
    sits: Grounds,
}

impl ProtectedEntries for Says {
    fn sits_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        self.sits
    }
    fn lands_in(&self, _path: &AppPath, _is_directory: bool) -> Grounds {
        self.lands
    }
}

fn verdict(lands: Grounds, sits: Grounds) -> Verdict {
    let landing = app_path!("/new/x");
    judge(
        &Says { lands, sits },
        app_path!("/old/x"),
        false,
        Some(landing),
        |_, grounds| grounds.any(),
    )
}

#[test]
fn an_entry_goes_only_when_both_places_were_looked_at() {
    let no_answer = Grounds::NO_ANSWER;
    assert_eq!(verdict(Grounds::NONE, Grounds::NONE), Verdict::Goes);
    assert_eq!(
        verdict(no_answer, Grounds::NONE),
        Verdict::CantTell {
            end: End::Destination,
            at: app_path!("/new/x").to_owned(),
            why: Unchecked::NoAnswer
        }
    );
    assert_eq!(
        verdict(Grounds::NONE, Grounds::REFUSED),
        Verdict::CantTell {
            end: End::Source,
            at: app_path!("/old/x").to_owned(),
            why: Unchecked::Refused
        }
    );
}

#[test]
fn what_the_name_says_keeps_an_entry_out_without_an_answer() {
    let no_answer = Grounds::NO_ANSWER;
    assert_eq!(verdict(PRIVATE.with(no_answer), no_answer), Verdict::StaysOut);
    assert_eq!(verdict(no_answer, PRIVATE.with(no_answer)), Verdict::StaysOut);
}

#[test]
fn a_name_the_destination_cannot_hold_stays_out() {
    let says = Says {
        lands: Grounds::NONE,
        sits: Grounds::NONE,
    };
    assert_eq!(
        judge(&says, app_path!("/old/x"), false, None, |_, _| false),
        Verdict::StaysOut
    );
}

#[test]
fn no_yes_covers_a_place_nobody_could_look_at() {
    let everything = Grounds {
        private: true,
        autostart: true,
        ..Grounds::NONE
    };
    assert!(!Grounds::NO_ANSWER.within(everything));
    assert!(Grounds::NO_ANSWER.any());
}
