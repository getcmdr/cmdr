//! The one file in memory the agent does not author: what the user did with its suggestions.
//!
//! Every other write here happens because a model chose to make it. This one happens
//! MECHANICALLY, once per decided proposal, with no model call in the loop
//! (`agent/outcomes.rs`). That difference is the whole reason this file exists rather than the
//! lines being appended to the hub:
//!
//! - ⚠️ **A refusal on this path has nobody to relay it to.** The hub's `DirectoryFull` reaches
//!   the model as a typed token telling it to prune; a mechanical write has no turn to answer
//!   in. So this file can never be refused: it is a fixed-size RING, rewritten whole, in a budget
//!   of its own ([`OUTCOMES_MAX_BYTES`]) that no other file here counts against.
//! - **It can never crowd the hub out of the prompt either.** `read_for_prompt` gives the ring
//!   a bounded share and the hub the rest, so a busy week of approvals cannot displace the
//!   notes the agent wrote about the person.
//!
//! It is auto-fed like the hub, which is what keeps `../DETAILS.md`'s "no read or list tool"
//! rule true with two files instead of one: nothing here has to be discovered to be read. The
//! model may still prune it with `memory_edit` like any other note, and "Forget everything"
//! takes it with the rest.

use super::store::MemoryStore;
use crate::agent::types::{ProposalDecision, REASON_CLAUSE};

const LOG_TARGET: &str = "agent::memory";

/// Where the decision log lives, beside the hub.
pub const OUTCOMES_FILE: &str = "outcomes.md";

/// The most the decision log may hold on disk, on top of what the agent's own notes may
/// ([`MEMORY_MODEL_MAX_BYTES`](super::MEMORY_MODEL_MAX_BYTES)): neither counts against the other
/// (`store.rs`'s `Budget`).
///
/// 8 KB holds about 33 lessons as they really read, names and reasons included; what 4 and 16
/// hold and cost is measured in `DETAILS.md` § Why 8 KB.
pub const OUTCOMES_MAX_BYTES: usize = 8 * 1024;

/// The heading the ring is rewritten under, so the model reads the block as a record rather
/// than as instructions. Prompt-only text: this file never reaches the UI.
const HEADING: &str = "# What the user did with the agent's suggestions";

/// The marker every entry line starts with. Anything else in the file is dropped on rewrite.
const ENTRY_PREFIX: &str = "- ";

/// What follows [`ENTRY_PREFIX`] on a lesson the user explained. Written here and read back here,
/// so eviction never has to understand the sentence after it. A line's own text starts with its
/// date, so nothing a person typed can put this there.
const EXPLAINED_MARK: &str = "[why] ";

/// How much a lesson is worth keeping once it's no longer fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LessonWeight {
    /// What the user did, and nothing about why.
    Plain,
    /// The user said why. It holds for suggestions nobody has made yet, where a plain answer says
    /// something about one pattern only, so it outlives plain ones.
    Explained,
}

impl LessonWeight {
    pub fn of(decision: &ProposalDecision) -> Self {
        match decision.reason {
            Some(_) => LessonWeight::Explained,
            None => LessonWeight::Plain,
        }
    }
}

impl MemoryStore {
    /// Fold one decision into the ring and rewrite it.
    ///
    /// ❌ **Never returns a refusal the caller has to interpret.** The ring is bounded by its own
    /// budget, so the only way this fails is the disk itself, and there is no model turn in
    /// this path to tell about it. A failure is logged and swallowed: the user's answer is
    /// already recorded in `main.db`, and a lost lesson costs a re-proposal, never correctness.
    pub fn record_outcome(&self, entry: &str, weight: LessonWeight) {
        // Unreadable is not absent: folding into "nothing" and writing it would replace every
        // lesson in a log that's only unreadable for now, so that decision goes unlearned.
        let existing = match std::fs::read_to_string(self.root().join(OUTCOMES_FILE)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                log::warn!(target: LOG_TARGET, "the agent did not get to learn from a decision, its log didn't read: {e}");
                return;
            }
        };
        let next = fold(&existing, entry, weight, OUTCOMES_MAX_BYTES);
        if let Err(e) = self.write(OUTCOMES_FILE, &next) {
            log::warn!(target: LOG_TARGET, "the agent did not get to learn from a decision: {e:?}");
        }
    }

    /// The decision log's text for a turn, cut to `max_bytes` by the same rule the disk copy is
    /// ([`keep`]).
    ///
    /// ⚠️ ❌ Not cut from the back like the hub: the hub's head is the model's own summary of the
    /// person and its tail is detail, while here the tail is the freshest lesson.
    pub(super) fn read_outcomes_for_prompt(&self, max_bytes: usize) -> Option<String> {
        let text = std::fs::read_to_string(self.root().join(OUTCOMES_FILE)).ok()?;
        let kept = keep(entries_of(&text), entry_room(max_bytes));
        if kept.is_empty() {
            return None;
        }
        Some(render(&kept))
    }
}

/// Add one entry and drop whatever no longer fits `max_bytes`. Pure, because the cap and the
/// eviction order are the whole of what this file promises.
fn fold(existing: &str, entry: &str, weight: LessonWeight, max_bytes: usize) -> String {
    let mut entries = entries_of(existing);
    entries.push(one_line(entry, weight));
    render(&keep(entries, entry_room(max_bytes)))
}

/// The entry lines a stored ring holds, oldest first. Anything that is not an entry line (the
/// heading, a blank, a note the model wrote in here) is dropped on rewrite: the file is the
/// ring's, and keeping stray prose would grow it without bound.
fn entries_of(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.starts_with(ENTRY_PREFIX))
        .map(marked)
        .collect()
}

/// The line, with [`EXPLAINED_MARK`] put in when it carries a reason and no mark. Cmdr 0.65 wrote
/// reasons before the mark existed, and those lines are still in people's files: unmarked, they'd
/// be the first to go.
fn marked(line: &str) -> String {
    match line.strip_prefix(ENTRY_PREFIX) {
        Some(text) if text.contains(REASON_CLAUSE) && weight_of(line) == LessonWeight::Plain => {
            format!("{ENTRY_PREFIX}{EXPLAINED_MARK}{text}")
        }
        _ => line.to_string(),
    }
}

/// Collapse an entry onto one line, prefixed. A newline inside it would split one decision into
/// two ring entries, and one of the halves would then be evicted on its own.
fn one_line(entry: &str, weight: LessonWeight) -> String {
    let flattened = entry.split_whitespace().collect::<Vec<_>>().join(" ");
    let mark = match weight {
        LessonWeight::Plain => "",
        LessonWeight::Explained => EXPLAINED_MARK,
    };
    format!("{ENTRY_PREFIX}{mark}{flattened}")
}

fn weight_of(line: &str) -> LessonWeight {
    let explained = line
        .strip_prefix(ENTRY_PREFIX)
        .is_some_and(|text| text.starts_with(EXPLAINED_MARK));
    if explained {
        LessonWeight::Explained
    } else {
        LessonWeight::Plain
    }
}

/// The entries worth `max_bytes`, in the order they came: the freshest lessons fill the first half
/// of the room whatever they are, then the older ones the user explained, then the older plain
/// ones. Each step takes the newest first, so within a kind the oldest goes first.
///
/// ⚠️ **The fresh half is what keeps the two answers balanced.** Only a rejection can carry a
/// reason, so with reasons ranked first alone, a person who explains a lot would push out every
/// approval, and an agent that hears nothing but "no" stops suggesting (`../../outcomes.rs`).
///
/// ⚠️ **A line too big for half the room is passed over, ❌ never where a step stops.** One the user
/// pasted in by hand would otherwise take every older lesson with it, and a long newest lesson
/// would leave a small model's slice empty.
fn keep(entries: Vec<String>, max_bytes: usize) -> Vec<String> {
    let too_big = |size: usize| size > max_bytes / 2;
    let mut kept = vec![false; entries.len()];
    let mut room = max_bytes;
    let mut fresh = 0;
    for (at, line) in entries.iter().enumerate().rev() {
        let size = line_len(line);
        if size > room || (fresh > 0 && fresh + size > max_bytes / 2) {
            if too_big(size) {
                continue;
            }
            break;
        }
        kept[at] = true;
        fresh += size;
        room -= size;
    }
    'older: for weight in [LessonWeight::Explained, LessonWeight::Plain] {
        for (at, line) in entries.iter().enumerate().rev() {
            if kept[at] || weight_of(line) != weight {
                continue;
            }
            // Stop at the first that doesn't fit: a shorter one behind it is older or worth less.
            let size = line_len(line);
            if size > room {
                if too_big(size) {
                    continue;
                }
                break 'older;
            }
            kept[at] = true;
            room -= size;
        }
    }
    entries
        .into_iter()
        .zip(kept)
        .filter_map(|(line, kept)| kept.then_some(line))
        .collect()
}

/// What `max_bytes` leaves for entries once the heading is in.
fn entry_room(max_bytes: usize) -> usize {
    max_bytes.saturating_sub(HEADING.len() + 2)
}

/// A line and its newline.
fn line_len(line: &str) -> usize {
    line.len() + 1
}

fn render(entries: &[String]) -> String {
    format!("{HEADING}\n\n{}\n", entries.join("\n"))
}

#[cfg(test)]
mod tests;
