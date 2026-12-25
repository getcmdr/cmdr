//! The decision table of `admit` over call facts: every standing × access × reach × judgement, pure over constructed
//! facts. `Ungranted` and `NotAllowed` refuse everything but `request_access`; the built-in agent and the person's own
//! paths read only `access`, so they answer what they always did.

use super::*;
use crate::tools::registry::Reach;

const EVERY_ACCESS: [Access; 12] = [
    Access::Read,
    Access::ReadContents,
    Access::Propose,
    Access::Memory,
    Access::Session,
    Access::AppState,
    Access::Initiate,
    Access::LightWrite,
    Access::Sensitive,
    Access::DevOnly("a reason"),
    Access::AskCmdrOnly("a reason"),
    Access::GrantRequest,
];
const EVERY_REACH: [Reach; 5] = [
    Reach::Nothing,
    Reach::Inputs,
    Reach::Pane,
    Reach::Filters,
    Reach::Unscoped("a reason"),
];
const PANES: [Option<bool>; 3] = [None, Some(false), Some(true)];
const GRANTED: Standing = Standing::Granted { contents: false };
const GRANTED_WITH_CONTENTS: Standing = Standing::Granted { contents: true };

/// A judgement with everything fine; each cell flips one thing.
const CLEAN: WriteJudgement = WriteJudgement {
    never: None,
    outside: false,
    can_queue: true,
    reversibility: Reversibility::FullyRollbackable,
    leaves_lent_place: false,
    holds_protected: false,
    history_on: true,
    queue_only: false,
};

fn judgements() -> Vec<Option<WriteJudgement>> {
    vec![
        None,
        Some(CLEAN),
        Some(WriteJudgement {
            never: Some("credentials"),
            ..CLEAN
        }),
        Some(WriteJudgement { outside: true, ..CLEAN }),
        Some(WriteJudgement {
            outside: true,
            can_queue: false,
            ..CLEAN
        }),
        Some(WriteJudgement {
            leaves_lent_place: true,
            ..CLEAN
        }),
        Some(WriteJudgement {
            holds_protected: true,
            ..CLEAN
        }),
        Some(WriteJudgement {
            reversibility: Reversibility::NotRollbackable,
            ..CLEAN
        }),
        Some(WriteJudgement {
            reversibility: Reversibility::Unknown,
            ..CLEAN
        }),
        Some(WriteJudgement {
            history_on: false,
            ..CLEAN
        }),
        Some(WriteJudgement {
            queue_only: true,
            ..CLEAN
        }),
        Some(WriteJudgement {
            leaves_lent_place: true,
            can_queue: false,
            ..CLEAN
        }),
    ]
}

fn facts(access: Access, reach: Reach, pane_inside: Option<bool>, write: Option<WriteJudgement>) -> CallFacts {
    CallFacts {
        access,
        reach,
        pane_inside,
        write,
    }
}

fn plain(access: Access, reach: Reach) -> CallFacts {
    facts(access, reach, Some(true), None)
}

fn refused(refusal: Refusal) -> Verdict {
    Verdict::Refuse(refusal)
}

/// The decision the table made before call facts existed, kept as the oracle for the callers that read only `access`.
fn legacy(caller: Caller, access: Access) -> Verdict {
    match (caller, access) {
        (Caller::Agent { .. }, Access::DevOnly(reason)) => refused(Refusal::DevOnly(reason)),
        (Caller::Agent { origin }, Access::Sensitive) if origin.user_started() => Verdict::Ask,
        (Caller::Agent { origin }, Access::Session | Access::AppState | Access::Initiate | Access::LightWrite)
            if origin.user_started() =>
        {
            Verdict::Allow
        }
        (Caller::Agent { .. }, Access::Read | Access::ReadContents | Access::Propose | Access::Memory) => {
            Verdict::Allow
        }
        (
            Caller::Agent { .. },
            Access::Session | Access::AppState | Access::Initiate | Access::LightWrite | Access::Sensitive,
        ) => refused(Refusal::InBackground),
        (Caller::External { direct: true }, Access::AskCmdrOnly(_)) => refused(Refusal::AskCmdrOnly),
        (Caller::External { direct: true }, _) => Verdict::Allow,
        (Caller::External { direct: false }, Access::Sensitive) => Verdict::Ask,
        (Caller::External { direct: false }, Access::ReadContents | Access::Memory | Access::DevOnly(_)) => {
            refused(Refusal::DirectModeOff)
        }
        (
            Caller::External { direct: false },
            Access::Read | Access::Propose | Access::Session | Access::AppState | Access::Initiate | Access::LightWrite,
        ) => Verdict::Allow,
        // Newer than the oracle: `ask_cmdr_only_refuses_every_outside_caller` below and the matrix pin it.
        (Caller::Agent { origin }, Access::AskCmdrOnly(_)) if origin.user_started() => Verdict::Allow,
        (Caller::Agent { .. }, Access::AskCmdrOnly(_)) => refused(Refusal::InBackground),
        (Caller::External { direct: false }, Access::AskCmdrOnly(_)) => refused(Refusal::AskCmdrOnly),
        (_, Access::GrantRequest) | (Caller::Socket { .. }, _) => unreachable!("not an oracle row"),
    }
}

#[test]
fn rule_0_a_grant_request_is_allowed_for_every_socket_standing_and_refused_for_everyone_else() {
    for standing in [
        Standing::Ungranted,
        Standing::NotAllowed,
        GRANTED,
        GRANTED_WITH_CONTENTS,
    ] {
        for reach in EVERY_REACH {
            for pane in PANES {
                assert_eq!(
                    admit_socket(standing, &facts(Access::GrantRequest, reach, pane, None)),
                    Verdict::Allow,
                    "{standing:?} {reach:?}"
                );
                // And through `admit` itself: no routing to the outside-client arm can swallow it.
                assert_eq!(
                    admit(
                        Caller::Socket { standing },
                        &facts(Access::GrantRequest, reach, pane, None)
                    ),
                    Verdict::Allow
                );
            }
        }
    }
    let want = refused(Refusal::SocketOnly);
    for origin in ALL_ORIGINS {
        assert_eq!(
            admit(Caller::Agent { origin }, &CallFacts::access_only(Access::GrantRequest)),
            want
        );
    }
    for direct in [false, true] {
        assert_eq!(
            admit(
                Caller::External { direct },
                &CallFacts::access_only(Access::GrantRequest)
            ),
            want
        );
    }
}

const ALL_ORIGINS: [TurnOrigin; 4] = [
    TurnOrigin::Text,
    TurnOrigin::Resume,
    TurnOrigin::Wake,
    TurnOrigin::Outcomes,
];

#[test]
fn rule_1_not_allowed_refuses_agent_not_allowed_for_everything_but_a_grant_request() {
    for access in EVERY_ACCESS.into_iter().filter(|a| *a != Access::GrantRequest) {
        for reach in EVERY_REACH {
            for pane in PANES {
                for write in judgements() {
                    assert_eq!(
                        admit_socket(Standing::NotAllowed, &facts(access, reach, pane, write)),
                        refused(Refusal::AgentNotAllowed),
                        "{access:?} {reach:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn rule_2_ungranted_refuses_needs_grant_for_everything_but_a_grant_request() {
    for access in EVERY_ACCESS.into_iter().filter(|a| *a != Access::GrantRequest) {
        for reach in EVERY_REACH {
            for pane in PANES {
                for write in judgements() {
                    assert_eq!(
                        admit_socket(Standing::Ungranted, &facts(access, reach, pane, write)),
                        refused(Refusal::NeedsGrant),
                        "{access:?} {reach:?}"
                    );
                }
            }
        }
    }
}

/// The property that matters most: whatever the facts say, a caller nobody allowed is admitted to `request_access` and
/// nothing else, so there's no cell where a default arm lets one through.
#[test]
fn no_un_granted_socket_caller_is_admitted_to_anything_but_a_grant_request() {
    for standing in [Standing::Ungranted, Standing::NotAllowed] {
        for access in EVERY_ACCESS {
            for reach in EVERY_REACH {
                for pane in PANES {
                    for write in judgements() {
                        let verdict = admit_socket(standing, &facts(access, reach, pane, write));
                        let admitted = !matches!(verdict, Verdict::Refuse(_));
                        assert_eq!(
                            admitted,
                            access == Access::GrantRequest,
                            "{standing:?} {access:?} {reach:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn rule_3_dev_only_and_memory_refuse_direct_mode_off_for_a_granted_caller() {
    for access in [Access::DevOnly("a reason"), Access::Memory] {
        for reach in EVERY_REACH {
            assert_eq!(
                admit_socket(GRANTED_WITH_CONTENTS, &plain(access, reach)),
                refused(Refusal::DirectModeOff)
            );
        }
    }
}

/// Whatever the grant and whatever the reach: the class is Ask Cmdr's alone.
#[test]
fn ask_cmdr_only_refuses_every_outside_caller() {
    let access = Access::AskCmdrOnly("a reason");
    for reach in EVERY_REACH {
        for pane in PANES {
            for write in judgements() {
                let facts = facts(access, reach, pane, write);
                for standing in [GRANTED, GRANTED_WITH_CONTENTS] {
                    assert_eq!(admit_socket(standing, &facts), refused(Refusal::AskCmdrOnly));
                }
                for caller in [
                    Caller::External { direct: true },
                    Caller::External { direct: false },
                    Caller::Socket {
                        standing: GRANTED_WITH_CONTENTS,
                    },
                    Caller::Socket {
                        standing: Standing::Ungranted,
                    },
                ] {
                    assert_eq!(admit(caller, &facts), refused(Refusal::AskCmdrOnly), "{caller:?}");
                }
            }
        }
    }
}

#[test]
fn rule_4_an_unscoped_tool_refuses_every_granted_caller() {
    for access in EVERY_ACCESS {
        if matches!(access, Access::DevOnly(_) | Access::Memory | Access::AskCmdrOnly(_)) {
            continue;
        }
        assert_eq!(
            admit_socket(
                GRANTED_WITH_CONTENTS,
                &facts(access, Reach::Unscoped("a reason"), Some(true), None)
            ),
            if access == Access::GrantRequest {
                Verdict::Allow
            } else {
                refused(Refusal::UnscopedTool)
            },
            "{access:?}"
        );
    }
}

#[test]
fn rule_5_a_pane_tool_needs_its_pane_inside() {
    for access in [
        Access::Read,
        Access::AppState,
        Access::Initiate,
        Access::Propose,
        Access::Session,
        Access::Sensitive,
        Access::LightWrite,
        Access::ReadContents,
    ] {
        assert_eq!(
            admit_socket(GRANTED_WITH_CONTENTS, &facts(access, Reach::Pane, Some(false), None)),
            refused(Refusal::PaneOutsideGrant),
            "{access:?}"
        );
        assert_eq!(
            admit_socket(GRANTED_WITH_CONTENTS, &facts(access, Reach::Pane, None, None)),
            refused(Refusal::PaneUnknown),
            "{access:?}"
        );
    }
    // Only a `Pane` tool reads `pane_inside`.
    for reach in [Reach::Nothing, Reach::Inputs, Reach::Filters] {
        assert_eq!(
            admit_socket(GRANTED, &facts(Access::Read, reach, None, None)),
            Verdict::Allow
        );
        assert_eq!(
            admit_socket(GRANTED, &facts(Access::Read, reach, Some(false), None)),
            Verdict::Allow
        );
    }
}

#[test]
fn rule_6_contents_need_a_grant_with_contents() {
    for reach in [Reach::Nothing, Reach::Inputs, Reach::Filters] {
        assert_eq!(
            admit_socket(GRANTED, &plain(Access::ReadContents, reach)),
            refused(Refusal::ContentsNotGranted)
        );
        assert_eq!(
            admit_socket(GRANTED_WITH_CONTENTS, &plain(Access::ReadContents, reach)),
            Verdict::Allow
        );
    }
    // A pane tool reading contents (`multi_rename`) clears rule 5 first, then this one.
    assert_eq!(
        admit_socket(GRANTED, &plain(Access::ReadContents, Reach::Pane)),
        refused(Refusal::ContentsNotGranted)
    );
    assert_eq!(
        admit_socket(GRANTED_WITH_CONTENTS, &plain(Access::ReadContents, Reach::Pane)),
        Verdict::Allow
    );
}

#[test]
fn rule_7_a_pane_write_runs_only_when_undo_can_reverse_it() {
    // Nothing to judge: a create with no name, which opens a dialog.
    assert_eq!(
        admit_socket(GRANTED, &plain(Access::LightWrite, Reach::Pane)),
        Verdict::Allow
    );
    let on = |access, write| admit_socket(GRANTED, &facts(access, Reach::Pane, Some(true), Some(write)));
    assert_eq!(on(Access::LightWrite, CLEAN), Verdict::Allow);
    // `tag`: its own plan says whether this one asks.
    assert_eq!(on(Access::Sensitive, CLEAN), Verdict::Ask);
    for access in [Access::LightWrite, Access::Sensitive] {
        for short in [
            WriteJudgement {
                history_on: false,
                ..CLEAN
            },
            WriteJudgement {
                reversibility: Reversibility::NotRollbackable,
                ..CLEAN
            },
            WriteJudgement {
                reversibility: Reversibility::Unknown,
                ..CLEAN
            },
            WriteJudgement { outside: true, ..CLEAN },
        ] {
            assert_eq!(on(access, short), refused(Refusal::NeedsPerson), "{access:?} {short:?}");
        }
        assert_eq!(
            on(
                access,
                WriteJudgement {
                    never: Some("credentials"),
                    ..CLEAN
                }
            ),
            refused(Refusal::Protected("credentials"))
        );
    }
}

#[test]
fn rule_8_a_write_over_inputs_plans_first_then_follows_its_judgement() {
    for access in [Access::LightWrite, Access::Sensitive] {
        let on = |write| admit_socket(GRANTED, &facts(access, Reach::Inputs, None, write));
        assert_eq!(on(None), Verdict::PlanFirst, "{access:?}");
        assert_eq!(on(Some(CLEAN)), Verdict::Allow);
        assert_eq!(
            on(Some(WriteJudgement {
                never: Some("credentials"),
                ..CLEAN
            })),
            refused(Refusal::Protected("credentials"))
        );
        // A never place wins over an outside one, and over a verb that can't queue.
        assert_eq!(
            on(Some(WriteJudgement {
                never: Some("browserData"),
                outside: true,
                can_queue: false,
                ..CLEAN
            })),
            refused(Refusal::Protected("browserData"))
        );
        assert_eq!(
            on(Some(WriteJudgement { outside: true, ..CLEAN })),
            Verdict::Queue(QueueWhy::OutsideGrant)
        );
        assert_eq!(
            on(Some(WriteJudgement {
                outside: true,
                can_queue: false,
                ..CLEAN
            })),
            Verdict::Ask
        );
        let queues = |why, judgement| assert_eq!(on(Some(judgement)), Verdict::Queue(why), "{access:?} {why:?}");
        queues(
            QueueWhy::LeavesLentPlace,
            WriteJudgement {
                leaves_lent_place: true,
                ..CLEAN
            },
        );
        queues(
            QueueWhy::HoldsProtected,
            WriteJudgement {
                holds_protected: true,
                ..CLEAN
            },
        );
        queues(
            QueueWhy::NotRollbackable,
            WriteJudgement {
                reversibility: Reversibility::NotRollbackable,
                ..CLEAN
            },
        );
        queues(
            QueueWhy::Unknown,
            WriteJudgement {
                reversibility: Reversibility::Unknown,
                ..CLEAN
            },
        );
        queues(
            QueueWhy::HistoryOff,
            WriteJudgement {
                history_on: false,
                ..CLEAN
            },
        );
        queues(
            QueueWhy::QueueOnly,
            WriteJudgement {
                queue_only: true,
                ..CLEAN
            },
        );
        // A verb that can't queue (a create, a tag) asks instead.
        assert_eq!(
            on(Some(WriteJudgement {
                leaves_lent_place: true,
                can_queue: false,
                ..CLEAN
            })),
            Verdict::Ask
        );
        assert_eq!(
            on(Some(WriteJudgement {
                history_on: false,
                can_queue: false,
                ..CLEAN
            })),
            Verdict::Ask
        );
    }
}

#[test]
fn rule_8_names_the_first_failed_condition() {
    let worst = WriteJudgement {
        leaves_lent_place: true,
        holds_protected: true,
        reversibility: Reversibility::NotRollbackable,
        history_on: false,
        queue_only: true,
        ..CLEAN
    };
    let on = |j: WriteJudgement| admit_socket(GRANTED, &facts(Access::Sensitive, Reach::Inputs, None, Some(j)));
    assert_eq!(on(worst), Verdict::Queue(QueueWhy::LeavesLentPlace));
    let worst = WriteJudgement {
        leaves_lent_place: false,
        ..worst
    };
    assert_eq!(on(worst), Verdict::Queue(QueueWhy::HoldsProtected));
    let worst = WriteJudgement {
        holds_protected: false,
        ..worst
    };
    assert_eq!(on(worst), Verdict::Queue(QueueWhy::NotRollbackable));
    let worst = WriteJudgement {
        reversibility: Reversibility::FullyRollbackable,
        ..worst
    };
    assert_eq!(on(worst), Verdict::Queue(QueueWhy::HistoryOff));
    let worst = WriteJudgement {
        history_on: true,
        ..worst
    };
    assert_eq!(on(worst), Verdict::Queue(QueueWhy::QueueOnly));
}

#[test]
fn rule_9_a_sensitive_tool_without_a_write_to_judge_asks() {
    for reach in [Reach::Nothing, Reach::Filters] {
        assert_eq!(admit_socket(GRANTED, &plain(Access::Sensitive, reach)), Verdict::Ask);
    }
    assert_eq!(
        admit_socket(GRANTED, &plain(Access::Sensitive, Reach::Pane)),
        Verdict::Ask
    );
    // A light write that names no place and isn't a pane write has no rule that allows it, so it asks.
    for reach in [Reach::Nothing, Reach::Filters] {
        assert_eq!(admit_socket(GRANTED, &plain(Access::LightWrite, reach)), Verdict::Ask);
    }
}

#[test]
fn rule_10_everything_else_is_allowed_inside_the_door() {
    for access in [
        Access::Read,
        Access::AppState,
        Access::Initiate,
        Access::Propose,
        Access::Session,
    ] {
        for reach in [Reach::Nothing, Reach::Inputs, Reach::Filters] {
            assert_eq!(
                admit_socket(GRANTED, &plain(access, reach)),
                Verdict::Allow,
                "{access:?} {reach:?}"
            );
        }
        assert_eq!(
            admit_socket(GRANTED, &plain(access, Reach::Pane)),
            Verdict::Allow,
            "{access:?} pane"
        );
    }
}

/// An agent without a grant is still the outside client it was, whatever the facts say: G6a flips this once a person
/// can give it one.
#[test]
fn admit_still_answers_an_agent_without_a_grant_as_an_outside_client_off_direct_mode() {
    for standing in [Standing::Ungranted, Standing::NotAllowed] {
        for access in EVERY_ACCESS.into_iter().filter(|a| *a != Access::GrantRequest) {
            for reach in EVERY_REACH {
                for pane in PANES {
                    assert_eq!(
                        admit(Caller::Socket { standing }, &facts(access, reach, pane, None)),
                        legacy(Caller::External { direct: false }, access),
                        "{standing:?} {access:?} {reach:?}"
                    );
                }
            }
        }
    }
}

/// And one with a grant gets the whole grant table, never the outside client's arm.
#[test]
fn admit_answers_a_granted_agent_from_the_grant_table() {
    for standing in [GRANTED, GRANTED_WITH_CONTENTS] {
        for access in EVERY_ACCESS {
            for reach in EVERY_REACH {
                for pane in PANES {
                    for write in judgements() {
                        let facts = facts(access, reach, pane, write);
                        assert_eq!(
                            admit(Caller::Socket { standing }, &facts),
                            admit_socket(standing, &facts),
                            "{standing:?} {facts:?}"
                        );
                    }
                }
            }
        }
    }
}

/// Every tool that can't keep to a scope refuses a granted agent, by its own table entry.
#[test]
fn an_unscoped_tool_refuses_every_granted_agent() {
    use crate::tools::{every_listed_tool, tool_access, tool_reach};
    let mut unscoped = 0;
    for tool in every_listed_tool() {
        let (access, reach) = (
            tool_access(&tool.name).expect("listed"),
            tool_reach(&tool.name).expect("listed"),
        );
        if !matches!(reach, Reach::Unscoped(_)) {
            continue;
        }
        unscoped += 1;
        for standing in [GRANTED, GRANTED_WITH_CONTENTS] {
            let verdict = admit(Caller::Socket { standing }, &plain(access, reach));
            let want = match access {
                Access::DevOnly(_) | Access::Memory => Refusal::DirectModeOff,
                _ => Refusal::UnscopedTool,
            };
            assert_eq!(verdict, refused(want), "{}", tool.name);
        }
    }
    assert!(unscoped > 0, "the table names some");
}

/// The built-in agent and the person's own door read only `access`: every fact is ignored, and the answer is what it
/// was before call facts existed, and is never `PlanFirst` or `Queue` (Ask Cmdr's `tool_gate` never sees those).
#[test]
fn the_agent_and_the_outside_client_read_only_access() {
    let callers = ALL_ORIGINS
        .into_iter()
        .map(|origin| Caller::Agent { origin })
        .chain([Caller::External { direct: false }, Caller::External { direct: true }]);
    for caller in callers {
        for access in EVERY_ACCESS.into_iter().filter(|a| *a != Access::GrantRequest) {
            let want = legacy(caller, access);
            assert_eq!(
                admit(caller, &CallFacts::access_only(access)),
                want,
                "{caller:?} {access:?}"
            );
            for reach in EVERY_REACH {
                for pane in PANES {
                    for write in judgements() {
                        assert_eq!(
                            admit(caller, &facts(access, reach, pane, write)),
                            want,
                            "{caller:?} {access:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_new_refusals_name_their_tokens() {
    for (refusal, token) in [
        (Refusal::NeedsGrant, "needsGrant"),
        (Refusal::SocketOnly, "socketOnly"),
        (Refusal::PaneOutsideGrant, "paneOutsideGrant"),
        (Refusal::PaneUnknown, "paneUnknown"),
        (Refusal::ContentsNotGranted, "contentsNotGranted"),
        (Refusal::UnscopedTool, "unscopedTool"),
        (Refusal::AgentNotAllowed, "agentNotAllowed"),
        (Refusal::Protected("credentials"), "protected"),
    ] {
        assert_eq!(refusal.token().as_str(), token);
        assert!(!refusal.message("a_tool").is_empty());
    }
}

#[test]
fn an_ask_with_no_plan_to_ask_with_never_runs() {
    assert_eq!(ask_without_plan(Verdict::Ask, false), Some(Refusal::NeedsPerson));
    assert_eq!(ask_without_plan(Verdict::Ask, true), None);
    for verdict in [Verdict::Allow, Verdict::PlanFirst, Verdict::Queue(QueueWhy::HistoryOff)] {
        assert_eq!(ask_without_plan(verdict, false), None);
    }
    assert_eq!(Refusal::NeedsPerson.token().as_str(), "needsPerson");
}

/// Whether `Ask` without a plan is reachable: for no tool and no caller, before a write is judged. A tool with no
/// `ask:` plan is never `Sensitive`, and a judged create's or tag's `Ask` is put by the grant's own question
/// (`granted.rs`), which hands the dispatch an `Allow`.
#[test]
fn no_caller_gets_an_ask_on_a_tool_with_no_plan_today() {
    use crate::tools::{every_listed_tool, table::tool_has_ask_plan, tool_access, tool_reach};
    let callers = ALL_ORIGINS
        .into_iter()
        .map(|origin| Caller::Agent { origin })
        .chain([Caller::External { direct: false }, Caller::External { direct: true }])
        .chain(
            [
                Standing::Ungranted,
                Standing::NotAllowed,
                GRANTED,
                GRANTED_WITH_CONTENTS,
            ]
            .map(|standing| Caller::Socket { standing }),
        );
    for caller in callers {
        for tool in every_listed_tool() {
            let access = tool_access(&tool.name).expect("listed");
            let reach = tool_reach(&tool.name).expect("listed");
            let facts = CallFacts {
                access,
                reach,
                pane_inside: Some(true),
                write: None,
            };
            if admit(caller, &facts) == Verdict::Ask {
                assert!(
                    tool_has_ask_plan(&tool.name),
                    "{caller:?} gets an Ask on {} with no plan",
                    tool.name
                );
            }
        }
    }
}
