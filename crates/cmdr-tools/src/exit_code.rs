//! What a `cmdr <verb>` ends with (`docs/specs/cli-output-contract.md` § Exit codes), from its two
//! sources: a refusal's code stands beside its token (`refusal_tokens.rs`), and an answer's is read here,
//! from the shaped answer, and rides the MCP result's `_meta`. `cmdr` itself never guesses.
//!
//! ❗ A script goes on after a 0 (`cmdr copy a b && rm a`), so a 0 is earned: a tool that changes things
//! answers it only for a shape that says the change is done, and one nobody listed here is
//! [`ExitCode::NobodyKnows`].

use cmdr_fs::pluralize::pluralize_grouped;
use serde_json::{Value, json};

use crate::ToolId;

/// An exit code of `cmdr <verb>`. Each one's meaning is fixed from the first release with verbs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ExitCode {
    /// Done, all of it.
    Done = 0,
    /// The command line is wrong, and nothing happened.
    WrongCommandLine = 2,
    /// Cmdr refused, and nothing changed.
    Refused = 3,
    /// The grant doesn't allow it.
    OutsideTheGrant = 4,
    /// It takes a person's yes, and none came.
    NoYes = 5,
    /// It isn't there, or can't be read.
    NotThere = 6,
    /// Cmdr can't be reached, or is too old.
    Unreachable = 7,
    /// It ended, and not everything was done.
    PartlyDone = 9,
    /// It isn't over.
    NotOver = 10,
    /// Nobody knows if it happened.
    NobodyKnows = 11,
}

impl ExitCode {
    /// The number.
    pub(crate) const fn code(self) -> u8 {
        self as u8
    }
}

impl ToolId {
    /// The exit code a `cmdr <verb>` ends with after this tool gave `answer`, or `None` for a tool no verb
    /// runs. Beside it, the jobs a verb waits for before it ends, if the answer left any going:
    /// `{ operationIds, exit }`, where `exit` is the code once they're all over, or `null` for the job's own. For
    /// a job this call started it stands in for a 0 of the job's, since the call left something out itself.
    pub fn exit_code_after(&self, answer: &Value) -> Option<(u8, Option<Value>)> {
        let tool = self.as_wire_name();
        Some((of_answer(tool, answer)?.code(), jobs_behind(tool, answer)))
    }
}

/// The jobs `answer` left going.
fn jobs_behind(tool: &str, answer: &Value) -> Option<Value> {
    if of_answer(tool, answer) != Some(ExitCode::NotOver) {
        return None;
    }
    if tool == "queue" {
        let ids = |key: &str| answer.get(key).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let changed = ids("changed");
        // An id that names no job of this caller's may be a typo, so the rest being over isn't all of it.
        let exit = match ids("operationIds").iter().all(|id| changed.contains(id)) {
            true => ExitCode::Done,
            false => ExitCode::PartlyDone,
        };
        return Some(json!({ "operationIds": changed, "exit": exit.code() }));
    }
    // `operation_status` answers about a job somebody else started, or that this caller waits for by itself.
    let id = answer.get("started").and(answer.get("operationId"))?;
    let mut jobs = json!({ "operationIds": [id], "exit": null });
    if let Some(left_out) = left_out_at_the_start(answer) {
        jobs["exit"] = ExitCode::PartlyDone.code().into();
        jobs["leftOut"] = left_out.into();
    }
    Some(jobs)
}

/// What a call left out before it started its job, which the job knows nothing of.
fn left_out_at_the_start(answer: &Value) -> Option<String> {
    let sentences: Vec<String> = [
        ("archiveLinksLeftOut", "link", "in the archive won't be extracted."),
        ("archiveEntriesRejected", "file", "in the archive can't be extracted."),
        ("swapsLeftOut", "item", "to swap names won't be renamed."),
    ]
    .into_iter()
    .filter_map(|(key, noun, rest)| {
        let count = answer.get(key).and_then(Value::as_u64).filter(|count| *count > 0)?;
        Some(format!("{} {rest}", pluralize_grouped(count, noun)))
    })
    .collect();
    (!sentences.is_empty()).then(|| sentences.join(" "))
}

/// The code for `answer`, which `tool` gave, or `None` for a tool no verb runs.
pub(crate) fn of_answer(tool: &str, answer: &Value) -> Option<ExitCode> {
    use ExitCode::{Done, NobodyKnows, NotOver, NotThere, Refused};

    let has = |key: &str| answer.get(key).is_some_and(|value| !value.is_null());
    let missed = has("miss");
    Some(match tool {
        "search" | "list_dir" | "folder_importance" | "image_facts" | "list_volumes" | "operations_list"
        | "operations_get" => {
            if missed {
                NotThere
            } else {
                Done
            }
        }
        // One row per path. Only when none of them says anything is it a miss.
        "folder_sizes" => of_rows(answer, "rows", |row| row.get("miss").is_some()),
        "inspect_file" => of_rows(answer, "files", unread),
        "operation_status" => of_job(answer),
        "connect_volume" => match text(answer, "outcome") {
            Some("connected" | "alreadyConnected") => Done,
            _ => Refused,
        },
        // Every other way it goes is a refusal.
        "eject" => Done,
        "queue" => of_queue(answer),
        "create_folder" | "create_file" | "tag" | "copy" | "move" | "trash" | "rename" | "compress"
        | "extract_archive" => {
            if missed {
                NotThere
            } else if answer.get("dryRun") == Some(&Value::Bool(true)) {
                Done
            } else if has("started") && has("operationId") {
                NotOver
            } else if has("created") || has("renamed") {
                Done
            } else if has("tagged") {
                of_tags(answer)
            } else {
                NobodyKnows
            }
        }
        _ => return None,
    })
}

fn text<'a>(answer: &'a Value, key: &str) -> Option<&'a str> {
    answer.get(key).and_then(Value::as_str)
}

fn is_over_zero(answer: &Value, key: &str) -> bool {
    answer.get(key).and_then(Value::as_u64).is_some_and(|count| count > 0)
}

/// A read of several paths: a miss when `says_nothing` holds for every row, or there's no row at all.
fn of_rows(answer: &Value, key: &str, says_nothing: impl Fn(&Value) -> bool) -> ExitCode {
    let rows = answer.get(key).and_then(Value::as_array);
    match rows.is_some_and(|rows| !rows.iter().all(says_nothing)) {
        true => ExitCode::Done,
        false => ExitCode::NotThere,
    }
}

/// A row of `inspect_file` for a file nothing could be read from.
fn unread(row: &Value) -> bool {
    !matches!(text(row, "status"), Some("ok" | "folder"))
}

/// Where a job stands. Only one that ended with everything done, and still done, is a 0.
fn of_job(answer: &Value) -> ExitCode {
    let Some("settled") = text(answer, "state") else {
        return match text(answer, "state") {
            Some("queued" | "running" | "paused") => ExitCode::NotOver,
            _ => ExitCode::NotThere,
        };
    };
    let outcome = &answer["outcome"];
    let unconfirmed = outcome.get("notConfirmed") == Some(&Value::Bool(true));
    // What an outcome says when something stayed. `filesSkipped` counts a taken name, too.
    let stayed = text(outcome, "ending") != Some("completed")
        || [
            "filesSkipped",
            "filesNotDone",
            "originalsKept",
            "stayedInSource",
            "archiveFilesLeftOut",
            "archiveLinksLeftOut",
            "swapsLeftOut",
        ]
        .iter()
        .any(|key| is_over_zero(outcome, key))
        || is_over_zero(&outcome["leftOut"], "total")
        || outcome.get("notTransferred").is_some()
        || (outcome.get("next").is_some() && !unconfirmed);
    if stayed || was_undone(answer) {
        return ExitCode::PartlyDone;
    }
    // All of it was written, and the drive or the server didn't confirm that it's safe there.
    if unconfirmed {
        return ExitCode::NobodyKnows;
    }
    // ❗ `leftOut: null` says that nobody knows what stayed, whatever a count beside it says: a count lacks a
    // pipe, or what a move left behind. Nor does anything say it for a job from before Cmdr kept count.
    let forgotten = outcome.get("leftOut").is_some_and(Value::is_null);
    let counted = outcome.get("filesSkipped").is_some() || outcome["leftOut"].is_object();
    match forgotten || (answer.get("kind").is_some() && !counted) {
        true => ExitCode::NobodyKnows,
        false => ExitCode::Done,
    }
}

/// Whether a rollback took back some of what the job did, or is at it now. `outcome` stays what it was, so
/// `cmdr job <copy> && rm a` would delete the only `a` left.
fn was_undone(answer: &Value) -> bool {
    match text(answer, "rollbackState") {
        Some("rolledBack" | "rollingBack") => true,
        Some("partiallyRolledBack") => answer.get("nothingRolledBack") != Some(&Value::Bool(true)),
        _ => false,
    }
}

/// A `queue` answer means that what was asked for holds, except for `cancel`: what it cancels is still
/// stopping, and it names the ids nobody has instead of refusing them.
fn of_queue(answer: &Value) -> ExitCode {
    let changed = answer.get("changed").and_then(Value::as_array);
    match (text(answer, "action"), changed.is_some_and(|ids| !ids.is_empty())) {
        (Some("cancel"), true) => ExitCode::NotOver,
        (Some("cancel"), false) => ExitCode::NotThere,
        (Some(_), _) => ExitCode::Done,
        (None, _) => ExitCode::NobodyKnows,
    }
}

/// Tags land before the answer comes. A file left alone, or a volume that stopped answering, leaves some
/// undone.
fn of_tags(answer: &Value) -> ExitCode {
    match is_over_zero(answer, "skippedTotal") || answer.get("stoppedAt").is_some() {
        true => ExitCode::PartlyDone,
        false => ExitCode::Done,
    }
}

#[cfg(test)]
mod tests;
