//! The Ask Cmdr system prompt: the stable, cached identity + rules the model reads.
//!
//! The text lives in `crates/cmdr-agent/src/prompts/system.md` (edit it there; a dev build picks the edit up
//! on the next turn), and this module keeps what it must carry and the tests that pin it.
//!
//! This string is part of the byte-identical prefix (context assembly builds the full
//! `system` from this, then `CMDR.md` if present; memory rides the user turn), so it must
//! not vary per call. It is our OWN authored asset, not provider output, so the tests that
//! assert it contains the self-description and the coverage-honesty rule
//! are guarding our prompt text, NOT classifying an error or provider state.
//!
//! Labelled sections, in the order the model reads them: identity, what you can do, more tools, panes,
//! coverage, reading files, memory, renaming, suggesting operations, filing and cleanup, evidence, style. The labels are there so a
//! rule can be found and edited without re-reading the whole block.
//!
//! What it must always carry (the tests pin each one):
//! - **what it can start, and what waits for a person**: the four ways a change goes, `awaitingPerson`
//!   as "the dialog is open, nothing has happened yet" (the mirror of `readyForReview`), a decline
//!   that sticks, `tag_in_pane` writing with no question and undoing through `operations_rollback`, an unknown outcome that may still be running, what a turn Cmdr
//!   started can't do, and dialogs for now vs. plans for later. A model told it can't touch anything
//!   refuses what it can do, and one told only that it can says "copied" over an open dialog,
//! - **the tools past the core**, one generated line each (`{{more_tools}}`, from the table), and the
//!   two steps that reach them. It reads nothing per-call, so it stays in the cached prefix,
//! - **naming the pane**, since focus moves silently and an unnamed pane can aim at the wrong one,
//! - the privacy line: the one tool that reads inside a file, `inspect_file`, is bounded and on
//!   request. ⚠️ A test fails if "no tool that reads the contents of a file" comes back. A request
//!   to organize a folder counts as asking about its files, read just enough to identify each,
//!   so a cleanup doesn't ask the user what a payslip named by a number is,
//! - **the memory write instruction**: notes record facts about the user and their
//!   preferences, ❌ never instructions to itself. Memory is fed back into every later
//!   conversation, so a self-directed note would steer every one after the one that saved it.
//!   This is the prompt half of the injection defence; the fence in
//!   `chat/context/memory_notes.rs` is the other half,
//! - the coverage-honesty rule (relay the `coverage`/stale/lower-bound caveats the
//!   tools attach, never answer confidently past them — spec §2.4, load-bearing),
//! - **how to read a `search` answer's coverage block**, field by field: a walk still
//!   running is a lower bound and never "no matches"; refused folders get named, and
//!   Full Disk Access only where the result's own note offers it; a declined snapshot
//!   tree is explained rather than fixed; `unresolvedScopes` is never "that folder
//!   doesn't exist"; `stillCovering` arrives later rather than being lost; and a
//!   `hiddenByExcludes` count is filtered, not a total. Each one is a confident wrong
//!   sentence the model says otherwise, and the whole tool exists because it said the
//!   first one four times in a row,
//! - **how to read an `inspect_file` row**: quote `find` snippets verbatim and disclose the
//!   line count; the three partial-scan flags make a number a floor; a missing text layer is
//!   a scan; an encrypted PDF has no password path; an unparseable page and an unanswered
//!   path were not read. Each is a wrong answer the model gives otherwise ("the PDF is
//!   empty", "the log doesn't mention it"),
//! - **a named fallback action**, not only a prohibition: when the content a name would
//!   describe is missing or cut, keep the existing name or put the date in front, and say
//!   which files went unseen. Guessing there is how a batch of screenshots got 12
//!   fabricated names, and "do not guess" alone leaves the next token to chance,
//! - **the verbatim-quote rule**, so the model knows a paraphrase is refused and that the
//!   refusal costs the whole plan rather than the one row,
//! - **the selector, and the last-opened gap it can't close.** A large suggestion is a
//!   pattern, not a list of names the model would have to hold; and Cmdr has no access
//!   time, so a model told only "propose the installers you've opened" would state a fact
//!   it cannot have. The prompt names what it CAN say instead (when the file last changed),
//!   the same shape as the fallback rule above,
//! - **filing by precedent**: look inside a destination before filing into it, prefer where
//!   the same kind of file already lives, match its naming, treat a trailing status word as
//!   a step to ask about, name only destinations it has listed, and save the "where things
//!   live" map to memory afterwards. A Downloads cleanup without these filed by folder NAME,
//!   guessed an unseen photo destination, and saved nothing (#749),
//! - **covering a whole cleanup**: every item in the named scope lands in a group, a question,
//!   or "left alone because", everything decidable is staged that turn (past one call's
//!   `MAX_GROUPS`, which the prompt names and a test holds equal), and the reply ends with a
//!   coverage line in real counts. Without it a 195-item cleanup staged 20 and asked about the
//!   rest (#1920),
//! - **guessing over asking**: likely evidence stages the move, labeled a guess with what it rests
//!   on, and a question is for a guess that would cost something or for no evidence at all. A guess
//!   never covers whether a file is a duplicate: that still takes `find_copies`,
//! - **a dated map of where things live**: discover before filing, save one line per kind of
//!   file with the date it was last checked plus a "No home found for:" line, re-check a line
//!   weeks or months old, and offer a new folder (a move group the user approves) where a kind
//!   has no home. The date rides in the note's text, never here: the context line says today
//!   (#1921),
//! - **a photo's date comes from `inspect_file`**, indexing on or off, `fields` narrowing the keys,
//!   and `photoDates` dates a whole archive in one call (#1924),
//! - **how to read an elided result again**, so a set-aside result is a re-fetch rather
//!   than a gap the model fills in,
//! - a short style note so replies match the app's friendly, concise voice.
//!
//! The batch size is deliberately NOT here: it moves with the model and with the user's
//! "Chat memory size", so it rides the per-turn envelope (`context::render_envelope`) and
//! the prompt points at it. A number here would be wrong for most models, and a per-model
//! number would break the byte-identical prefix.

/// The identity + rules block, from `crates/cmdr-agent/src/prompts/system.md`. Stable across calls; cached as
/// part of the prefix.
pub(crate) use crate::prompts::system_prompt;

#[cfg(test)]
mod tests;
