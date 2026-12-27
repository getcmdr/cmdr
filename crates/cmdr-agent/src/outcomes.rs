//! What the user did with a proposal, and how the agent hears about it.
//!
//! An approval or a rejection the agent never hears about is a lesson it can't learn, and there
//! are two channels here because neither one alone is enough:
//!
//! - **The user's timeline** is a typed [`ConversationEvent`](super::store::ConversationEvent).
//!   ⚠️ Those never enter the LLM transcript by design (`../store/events.rs`), so an outcome
//!   recorded only there teaches the agent nothing. Writing the row also announces it on the
//!   turn transport, which is how a rail with that thread open shows the line without
//!   re-reading the thread. An approval's
//!   line appears as "running" when its operation starts and is rewritten in place when it
//!   settles ([`record_running`]), so a slow copy doesn't leave the thread looking untouched.
//! - **The agent's lesson** is a line in the memory ring (`crates/cmdr-agent-memory/src/outcomes.rs`), written on
//!   the ALWAYS-path with no model call. That is what covers approvals, which get no follow-up
//!   turn at all. Without it, rejections would produce every lesson and approvals none, and
//!   the agent would over-correct toward proposing nothing.
//!
//! A rejection additionally asks for a follow-up turn, coalesced per SWEEP by the wake loop
//! (`../wake/followup.rs`). ⚠️ **Per sweep, ❌ never per group**: "reject all" over an
//! eight-group sweep is eight rejections, and a turn each would be eight model calls serialized
//! behind one conversation lock.
//!
//! ⚠️ **A dismissal is not a rejection.** Closing a rename review with Escape records the group
//! as `rejected` because the lifecycle needs an answer, but the user expressed no opinion about
//! the proposal's content. Teaching the agent from it, and spending a model call to ask "why
//! did you say no?" in whatever thread the user has open, is the one bug in this area that
//! would ship unnoticed. [`RejectSource`] is what keeps the two apart.

use rusqlite::Connection;

use super::chat::stream::{AskCmdrStreamEvent, emit_turn_event};
use super::private_text::{about_a_server, about_files};
use super::wake::{WakeControl, send_control};
use crate::store::thread_line::{ThreadLine, decision_of, open_running_line, rewrite_line, running_lines, settle_line};
use cmdr_agent_memory::{LessonWeight, MemoryStore};
use cmdr_main_db::AgentStoreError;
use cmdr_main_db::proposals::{ProposalGroup, ServerDraft, count_ops, get_group, get_sweep, read_server_proposal};
use cmdr_main_db::types::{OpStatus, ProposalDecision, ProposalOutcomeKind, ProposalStatus};

const LOG_TARGET: &str = "agent::outcomes";

/// Why a group left `pending` without being approved.
///
/// ⚠️ The two are the same store transition and a completely different signal. Only
/// [`RejectSource::Review`] is a judgment about the proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectSource {
    /// The user said no in the review. A judgment: worth remembering, worth asking about. With
    /// "Reject with reason…" it carries what they typed; a dismissal has no way to.
    Review { reason: Option<RejectReason> },
    /// A review dialog closed without an answer (`cancel_bulk_rename_proposal`). The group
    /// needs an answer and gets one, but there is nothing here to learn from, and the sweep's
    /// conversation is the user's ACTIVE RAIL THREAD, so a follow-up turn would land in the
    /// middle of whatever they were doing.
    DialogDismissed,
}

impl RejectSource {
    /// The reason to store with the rejection, when the user gave one.
    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            RejectSource::Review { reason } => reason.as_ref().map(RejectReason::as_str),
            RejectSource::DialogDismissed => None,
        }
    }
}

/// The longest reason a rejection keeps, in characters. The review's field stops there too
/// (`REJECT_REASON_MAX_CHARS` in `suggested-ops-copy.ts`); this is the gate, since the
/// reason rides every later prompt through the memory ring.
pub(crate) const REJECT_REASON_MAX_CHARS: usize = 200;

/// What the user typed when they turned a group down, made fit to store: whitespace runs
/// (newlines included) collapsed to one space, trimmed, and cut to [`REJECT_REASON_MAX_CHARS`].
///
/// ⚠️ User text that reaches every later prompt, so it's an injection surface
/// (`crates/cmdr-agent-memory/CLAUDE.md`). The cap bounds it here; `ProposalDecision::render` quotes it as data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectReason(String);

impl RejectReason {
    /// `None` for a reason with nothing in it, so an empty field is a plain rejection.
    pub fn new(raw: &str) -> Option<Self> {
        let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return None;
        }
        Some(Self(collapsed.chars().take(REJECT_REASON_MAX_CHARS).collect()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The reason with its private parts taken out (`private_text.rs`), and how much went. `None`
    /// when nothing worth keeping is left, so it's a plain rejection, ❌ never a lesson that only
    /// says something was left out.
    ///
    /// Taken out before anything stores it, so the row, the thread line, the follow-up turn, and
    /// the lesson all read the same cleaned words. A marker is longer than what it stands for, so
    /// the result can pass [`REJECT_REASON_MAX_CHARS`]: cutting again would cost the person's last
    /// words, or leave half a marker.
    pub(crate) fn without_private_parts(&self, about: RejectedCard<'_>) -> (Option<Self>, Option<ReasonLeftOut>) {
        let cleaned = match about {
            RejectedCard::Files => about_files(&self.0),
            RejectedCard::Server(draft) => {
                about_a_server(&self.0, &draft.map(names_of_the_address).unwrap_or_default())
            }
        };
        if cleaned.text.is_empty() {
            return (None, Some(ReasonLeftOut::All));
        }
        (
            Some(Self(cleaned.text)),
            cleaned.left_out.then_some(ReasonLeftOut::Part),
        )
    }
}

/// What kind of card a reason is about: a dotted name is a file on one and an address on the other.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RejectedCard<'a> {
    Files,
    /// The card's own draft, for an address no shape gives away; `None` when it won't read.
    Server(Option<&'a ServerDraft>),
}

/// How much of a typed reason was kept back as private, for the review to say so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ReasonLeftOut {
    /// An address or a password, and the rest of the reason is remembered.
    Part,
    /// Nothing worth remembering was left, so the rejection has no reason.
    All,
}

/// What a server card holds as its address.
fn known_addresses(draft: &ServerDraft) -> Vec<String> {
    [
        draft.host.clone(),
        draft.url.clone(),
        url_host(draft),
        draft.bucket.clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Every way a person might write a card's address: [`known_addresses`], and the short name of a
/// dotted host ("nas2" for "nas2.lan"). That one only where a digit or a hyphen says it's a name,
/// or "my photos" would lose a word to `photos.example.com`.
fn names_of_the_address(draft: &ServerDraft) -> Vec<String> {
    let mut names = known_addresses(draft);
    let short = [draft.host.clone(), url_host(draft)]
        .into_iter()
        .flatten()
        .filter(|host| host.parse::<std::net::IpAddr>().is_err())
        .filter_map(|host| host.split_once('.').map(|(first, _)| first.to_string()))
        .filter(|first| first.contains(|c: char| c.is_ascii_digit() || matches!(c, '-' | '_')));
    names.extend(short);
    names
}

/// The host a card's URL names, without the user or the port around it.
fn url_host(draft: &ServerDraft) -> Option<String> {
    let url = draft.url.as_deref()?;
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let bare = match host.strip_prefix('[') {
        Some(ipv6) => ipv6.split(']').next()?,
        None => host.split(':').next()?,
    };
    Some(bare.to_string())
}

/// Record a rejection on both channels and ask for the follow-up turn.
///
/// The group is read BEFORE the transition by the caller, because that is the group the user
/// was looking at when they said no.
pub(crate) fn record_rejection(
    conn: &Connection,
    memory: Option<&MemoryStore>,
    source: &RejectSource,
    group: &ProposalGroup,
    ops: u32,
    now: i64,
) {
    // ⚠️ The whole point of the parameter. A dismissal is the same store transition and no
    // signal at all: nothing to remember, nothing on the timeline, and above all no turn.
    if matches!(source, RejectSource::DialogDismissed) {
        return;
    }
    // The reason, like the file names, comes back off the row `reject_group` just wrote, the
    // same read the follow-up turn makes.
    let decision = decision_of(conn, group, ops, ProposalOutcomeKind::Rejected);
    record(conn, memory, group, decision, now, true);
}

/// Record what an approved group ACTUALLY did, once its operation has settled.
///
/// ⚠️ **Not at `approve`.** That call is only the claim, and a claimed group can go on to skip
/// every file behind a fingerprint mismatch. An outcome recorded there would tell the agent the
/// user wanted something they never got.
///
/// No follow-up turn: an approval is the agent being right, and there is nothing to ask about.
/// The memory line is the whole lesson, which is exactly why it has to exist.
pub(crate) fn record_completion(conn: &Connection, memory: Option<&MemoryStore>, group_id: i64, now: i64) {
    let group = match get_group(conn, group_id) {
        Ok(Some(group)) => group,
        Ok(None) => return,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "the agent did not hear how group {group_id} ended: {e}");
            return;
        }
    };
    let decision = match completed_decision(conn, &group) {
        Ok(decision) => decision,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "the agent did not hear how group {group_id} ended: {e}");
            return;
        }
    };
    record(conn, memory, &group, decision, now, false);
}

/// Put an approved group's "running" line in its thread, once its operation has started.
///
/// Thread only: ❌ nothing here reaches the memory ring, because nothing has happened yet that
/// the agent could learn from ([`record_completion`] is that). The settle rewrites this same
/// row, and a settle that got there first keeps its outcome: the store checks under one lock.
///
/// Called by the bridge, whose decorator is what settles the group: both approval paths start
/// there (`approve_and_execute`, and `start_reviewed_renames` for the rename review). ❌ Never
/// from a start without that decorator, or the line says "running" until the next launch.
pub(crate) fn record_running(conn: &Connection, group_id: i64, now: i64) {
    let group = match get_group(conn, group_id) {
        Ok(Some(group)) => group,
        Ok(None) => return,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "group {group_id} started with no line in its thread: {e}");
            return;
        }
    };
    let Some(conversation_id) = thread_of(conn, group.set_id) else {
        return;
    };
    let decision = match accepted_ops(conn, &group) {
        Ok(ops) => decision_of(conn, &group, ops, ProposalOutcomeKind::Running),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "group {group_id} started with no line in its thread: {e}");
            return;
        }
    };
    match open_running_line(conn, group_id, conversation_id, decision.clone(), now) {
        Ok(Some(line)) => announce(conversation_id, line, decision),
        Ok(None) => {}
        Err(e) => log::warn!(target: LOG_TARGET, "group {group_id} started with no line in its thread: {e}"),
    }
}

/// Give every line still saying "running" the ending it actually had. Once per launch, from
/// `cmdr_agent::start`, AFTER `recover_interrupted_groups`: nothing runs at launch, so each such line
/// outlived its operation.
///
/// A group the sweep froze reads `Interrupted`. One that settled but whose line never landed
/// gets the outcome its op rows hold. No announcement: no rail is open yet.
pub(crate) fn settle_stale_thread_lines(conn: &Connection) {
    let lines = match running_lines(conn) {
        Ok(lines) => lines,
        Err(e) => {
            log::warn!(target: LOG_TARGET, "couldn't look for thread lines left running: {e}");
            return;
        }
    };
    for line in lines {
        let settled = match line.status {
            ProposalStatus::Completed => match get_group(conn, line.group_id) {
                Ok(Some(group)) => completed_decision(conn, &group),
                Ok(None) => continue,
                Err(e) => Err(e),
            },
            _ => Ok(ProposalDecision {
                outcome: ProposalOutcomeKind::Interrupted,
                ..line.decision
            }),
        };
        if let Err(e) = settled.and_then(|decision| rewrite_line(conn, line.message_id, decision)) {
            log::warn!(target: LOG_TARGET, "group {}'s thread line still says running: {e}", line.group_id);
        }
    }
}

/// The ops the user accepted: every row minus the ones they deselected at review.
fn accepted_ops(conn: &Connection, group: &ProposalGroup) -> Result<u32, AgentStoreError> {
    let total = count_ops(conn, group.id, None)?;
    let excluded = count_ops(conn, group.id, Some(OpStatus::Excluded))?;
    Ok(total.saturating_sub(excluded) as u32)
}

/// The per-op tallies the engine wrote back, plus the accepted set they came out of.
///
/// `ops` is what the user ACCEPTED (every row minus the ones they deselected at review), so a
/// cancelled group reads honestly: the three tallies simply don't add up to it, which is the
/// truth about a run that stopped partway.
///
/// A server group has no ops to tally: it was saved, and its completion note (read here, so a
/// group whose draft won't read fails rather than claiming a whole save) says what that save
/// left undone.
fn completed_decision(conn: &Connection, group: &ProposalGroup) -> Result<ProposalDecision, AgentStoreError> {
    if let Some(proposal) = read_server_proposal(conn, group.id)? {
        return Ok(ProposalDecision {
            verb: group.verb,
            what: group.display_name.clone(),
            ops: 0,
            outcome: ProposalOutcomeKind::Saved { note: proposal.note },
            protocol: Some(proposal.draft.protocol),
            files: Vec::new(),
            reason: None,
        });
    }
    let outcome = ProposalOutcomeKind::Ran {
        done: count_ops(conn, group.id, Some(OpStatus::Done))? as u32,
        skipped: count_ops(conn, group.id, Some(OpStatus::Skipped))? as u32,
        failed: count_ops(conn, group.id, Some(OpStatus::Failed))? as u32,
    };
    Ok(decision_of(conn, group, accepted_ops(conn, group)?, outcome))
}

/// Both channels, and the follow-up ask. Every failure here is logged and swallowed: the user's
/// answer is already durable in `main.db`, and a lost lesson costs a re-proposal, never
/// correctness.
fn record(
    conn: &Connection,
    memory: Option<&MemoryStore>,
    group: &ProposalGroup,
    decision: ProposalDecision,
    now: i64,
    follow_up: bool,
) {
    if let Some(memory) = memory {
        let lesson = lesson_of(conn, group, &decision);
        let weight = LessonWeight::of(&lesson);
        memory.record_outcome(&format!("{} {}", day_of(now), lesson.render()), weight);
    }
    if let Some(conversation_id) = thread_of(conn, group.set_id) {
        record_in_thread(conn, group.id, conversation_id, decision, now);
    }
    if follow_up {
        // ⚠️ A CONTROL message, so it can never be dropped for the rollup bound. The wake loop
        // coalesces per sweep and owns every gate; nothing here decides whether a turn runs.
        send_control(WakeControl::SweepRejected { set_id: group.set_id });
    }
}

/// The decision as the memory ring keeps it: the thread's own, minus a server's address.
///
/// An unnamed card is titled by its address (`crates/cmdr-tools/src/suggestions/server_plan.rs`), and a card's
/// name is the AI's, so the lesson names the server only when nothing in that name reads as an
/// address or a password. The thread line keeps the title: it never leaves with a later chat.
/// A draft that won't read can't say what the address is, so then the name goes too.
fn lesson_of(conn: &Connection, group: &ProposalGroup, decision: &ProposalDecision) -> ProposalDecision {
    let mut lesson = decision.clone();
    if group.verb.is_server() {
        let named = read_server_proposal(conn, group.id)
            .ok()
            .flatten()
            .is_some_and(|proposal| !about_a_server(&lesson.what, &known_addresses(&proposal.draft)).left_out);
        if !named {
            lesson.what = String::new();
        }
    }
    lesson
}

/// The thread a sweep came out of. Nullable, and NULLed when a thread is deleted, so a sweep
/// whose thread is gone still teaches the agent; it just has no timeline to say so on.
fn thread_of(conn: &Connection, set_id: i64) -> Option<i64> {
    match get_sweep(conn, set_id) {
        Ok(sweep) => sweep.and_then(|sweep| sweep.conversation_id),
        Err(e) => {
            log::warn!(target: LOG_TARGET, "a decision left no line in its thread: {e}");
            None
        }
    }
}

/// Write the decision's final line into its thread (rewriting its "running" line when it has
/// one), and tell whoever has that thread open.
///
/// ⚠️ **The announcement is made HERE, where the row is written, and only once it is.** The
/// rail shows a decision by hearing about this row, so the two have to be one fact: a line
/// that failed to land announces nothing, and a dismissal or a sweep with no thread never gets
/// this far. A rewrite is announced under the row's existing id, which is how the rail knows
/// to patch the line rather than add one. ❌ Don't hang this on `suggestions-changed` instead:
/// that one says `approved` at the CLAIM, before the operation has even started.
fn record_in_thread(conn: &Connection, group_id: i64, conversation_id: i64, decision: ProposalDecision, now: i64) {
    match settle_line(conn, group_id, conversation_id, decision.clone(), now) {
        Ok(line) => announce(conversation_id, line, decision),
        Err(e) => log::warn!(target: LOG_TARGET, "a decision left no line in its thread: {e}"),
    }
}

fn announce(conversation_id: i64, line: ThreadLine, decision: ProposalDecision) {
    emit_turn_event(
        conversation_id,
        // A decision belongs to no turn.
        None,
        AskCmdrStreamEvent::ProposalDecided {
            message_id: line.message_id,
            seq: line.seq,
            decision,
        },
    );
}

/// The local day a decision happened on, `YYYY-MM-DD`, for the memory line. The same shape the
/// cost meter stamps, so two records of the same afternoon agree about which day it was.
fn day_of(now: i64) -> String {
    crate::chat::runtime::day_for(now, crate::chat::session::local_offset())
}
