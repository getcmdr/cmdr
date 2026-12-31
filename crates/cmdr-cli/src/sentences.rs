//! What a person reads once a change is done, or while a job goes on: one sentence, and below it what was left
//! out and why, if anything was. Made from the answer's fields, so `--json` has all of it.
//!
//! ❗ Wording alone: the exit code is Cmdr's. A kind, a reason, or a field this doesn't know still shows, as
//! the words of its own name, ❌ never as nothing.

use serde_json::Value;

use crate::plain::{grouped, shown};
use crate::sizes::Units;
use crate::verbs::Verb;

/// How many items a list below a sentence names.
const NAMED: usize = 10;

/// `answer` in words, or `None` for one that shows as a table or its fields (a read, a dry run, or something
/// newer than this).
pub(crate) fn of(verb: &Verb, answer: &Value, units: Units) -> Option<String> {
    if answer.get("dryRun") == Some(&Value::Bool(true)) || answer.get("miss").is_some() {
        return None;
    }
    let lines = if answer["state"].is_string() && answer["operationId"].is_string() {
        about_a_job(verb, answer, units)?
    } else if answer["started"].is_string() {
        vec![format!("Started job {}.", shown(text(answer, "operationId")?))]
    } else if answer["created"].is_string() {
        let what = match text(answer, "created")? {
            "folder" => "folder",
            _ => "file",
        };
        vec![format!("Created the {what} {}.", path(&answer["location"])?)]
    } else if answer["renamed"].is_u64() {
        let to = path(&answer["to"])?;
        let name = to.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(&to);
        vec![format!("Renamed {} to {name}.", path(&answer["from"])?)]
    } else if answer["tagged"].is_u64() {
        about_tags(verb, answer)
    } else if answer["action"].is_string() && answer["changed"].is_array() {
        vec![about_the_queue(verb, answer)]
    } else if verb.tool == "connect_volume" {
        vec![connected(answer)?]
    } else if verb.tool == "eject" {
        vec![shown(text(answer, "message")?)]
    } else {
        return None;
    };
    Some(lines.join("\n"))
}

/// How far a job is: "3 of 4 files, 2.9 MB of 12 MB".
pub(crate) fn how_far(progress: &Value, units: Units) -> Option<String> {
    let files = progress["filesDone"].as_u64()?;
    let files = match progress["filesTotal"].as_u64() {
        Some(total) => format!("{} of {}", grouped(files), count(total, "file")),
        None => format!("{} so far", count(files, "file")),
    };
    let bytes = units.live_size(progress["bytesDone"].as_u64()?);
    Some(match progress["bytesTotal"].as_u64() {
        Some(total) => format!("{files}, {bytes} of {}", units.live_size(total)),
        None => format!("{files}, {bytes} so far"),
    })
}

fn about_a_job(verb: &Verb, answer: &Value, units: Units) -> Option<Vec<String>> {
    let so_far = how_far(&answer["progress"], units).map_or_else(String::new, |far| format!(": {far}"));
    let id = shown(text(answer, "operationId")?);
    Some(match text(answer, "state")? {
        "settled" => ended(&Did::of(verb, answer), answer, units),
        "queued" => vec!["It waits for its turn.".to_string()],
        "running" => match text(answer, "pendingQuestion") {
            Some(_) => vec![format!("It waits for an answer in Cmdr's window{so_far}.")],
            None => vec![format!("It's still going{so_far}.")],
        },
        "paused" => vec![format!("It's paused{so_far}.")],
        "unknown" => vec![format!("Cmdr knows no job {id}.")],
        _ => return None,
    })
}

/// What a kind of job does, in the words its sentence needs.
struct Did {
    /// "Copied", at the start of a sentence.
    verb: &'static str,
    /// What it counts.
    noun: &'static str,
    /// What comes after the count: " to the trash".
    after: &'static str,
    /// It writes bytes somewhere, so their number says something.
    writes: bool,
}

impl Did {
    fn of(verb: &Verb, answer: &Value) -> Self {
        let did = |verb, noun, after, writes| Self {
            verb,
            noun,
            after,
            writes,
        };
        // To Cmdr an extract is a copy, and only the verb that started it knows better.
        match (verb.name.as_str(), text(answer, "kind")) {
            ("extract", _) => did("Extracted", "file", "", true),
            (_, Some("copy")) => did("Copied", "file", "", true),
            (_, Some("move")) => did("Moved", "file", "", true),
            (_, Some("trash")) => did("Moved", "item", " to the trash", false),
            (_, Some("delete")) => did("Deleted", "item", "", false),
            (_, Some("rename")) => did("Renamed", "item", "", false),
            (_, Some("compress")) => did("Compressed", "file", "", true),
            (_, Some("tag")) => did("Changed the tags of", "file", "", false),
            (_, Some("attributes")) => did("Changed the attributes of", "item", "", false),
            (_, Some("create_folder" | "createFolder")) => did("Created", "folder", "", false),
            (_, Some("create_file" | "createFile")) => did("Created", "file", "", false),
            (_, Some("archive_edit" | "archiveEdit")) => did("Changed", "item", " in the archive", false),
            _ => did("Finished", "item", "", false),
        }
    }

    /// "Copied 3 files, 2.93 MB".
    fn said(&self, files: u64, bytes: Option<u64>, units: Units) -> String {
        let bytes = bytes.filter(|bytes| self.writes && *bytes > 0);
        let size = bytes.map_or_else(String::new, |bytes| format!(", {}", units.size(bytes)));
        format!("{} {}{}{size}", self.verb, count(files, self.noun), self.after)
    }
}

/// How a job ended, and what it left out.
fn ended(did: &Did, answer: &Value, units: Units) -> Vec<String> {
    let outcome = &answer["outcome"];
    let left = left_out(outcome);
    let bytes = outcome["bytesDone"].as_u64();
    let done = outcome["filesDone"].as_u64();
    let first = match (text(outcome, "ending"), done) {
        (Some("completed" | "partlyDone"), Some(0)) if left.is_empty() => format!("Done, with no {}s in it.", did.noun),
        (Some("completed" | "partlyDone"), Some(0)) => "Nothing was done.".to_string(),
        (Some("completed" | "partlyDone"), Some(done)) => format!("{}.", did.said(done, bytes, units)),
        (Some("completed" | "partlyDone"), None) => "Done.".to_string(),
        (Some("cancelled"), None | Some(0)) => "Canceled.".to_string(),
        (Some("cancelled"), Some(done)) => format!("Canceled. {} before that.", did.said(done, bytes, units)),
        (_, None | Some(0)) => "It couldn't finish.".to_string(),
        (_, Some(done)) => format!(
            "It couldn't finish. {} before it stopped.",
            did.said(done, bytes, units)
        ),
    };
    let mut lines = vec![first];
    if let Some(error) = outcome.get("error").filter(|error| error.is_object()) {
        let what = text(error, "type").map_or_else(|| "nobody knows".to_string(), stopped_by);
        let at = text(error, "path").map_or_else(String::new, |path| format!(" ({})", shown(path)));
        lines.push(format!("Why: {what}{at}."));
    }
    match text(answer, "rollbackState") {
        Some("rolledBack") => lines.push("All of it was undone since.".to_string()),
        Some("rollingBack") => lines.push("It's being undone right now.".to_string()),
        Some("partiallyRolledBack") if answer.get("nothingRolledBack") != Some(&Value::Bool(true)) => {
            lines.push("Part of it was undone since.".to_string());
        }
        _ => {}
    }
    lines.extend(left);
    lines
}

/// What stayed behind and why, a line for each. Nothing when nothing did.
fn left_out(outcome: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let mut told = 0;
    let list = &outcome["leftOut"];
    if let Some(total) = list["total"].as_u64().filter(|total| *total > 0) {
        told += total;
        lines.push(format!("Left out {}:", count(total, "item")));
        named(&mut lines, items(list), total, |item| {
            let inside = match item.get("filesInside") {
                Some(Value::Number(files)) => format!(", a folder with {}", count(files.as_u64()?, "file")),
                Some(_) => ", a whole folder".to_string(),
                None => String::new(),
            };
            let why = text(&item["reason"], "kind").map_or_else(|| "nobody knows why".to_string(), stayed_for);
            Some(format!("{}{inside}: {why}", shown(text(item, "path")?)))
        });
    }
    let missed = &outcome["notTransferred"];
    if let Some(files) = missed["files"].as_u64().filter(|files| *files > 0) {
        told += files;
        lines.push(format!("Couldn't bring over {}:", count(files, "file")));
        named(&mut lines, items(missed), files, |item| {
            let why = text(item, "reason").map_or_else(|| "nobody knows why".to_string(), stopped_by);
            Some(format!("{}: {why}", shown(text(item, "path")?)))
        });
    }
    let unsure = missed["notSure"].as_array().map_or(&[][..], Vec::as_slice);
    if !unsure.is_empty() {
        lines.push(format!(
            "Cmdr can't tell whether {} arrived:",
            count(unsure.len() as u64, "item")
        ));
        named(&mut lines, unsure, unsure.len() as u64, |item| {
            let place = shown(text(item, "mayBeAt")?);
            Some(format!("{}: look at {place}", shown(text(item, "path")?)))
        });
    }
    let skipped = outcome["filesSkipped"].as_u64().unwrap_or(0);
    if skipped > told {
        let more = if told > 0 { " more" } else { "" };
        lines.push(format!("Skipped {}{more}.", count(skipped - told, "item")));
    }
    for (key, noun, one, many) in [
        (
            "originalsKept",
            "original",
            "stays in the old place: its device gives no dates, so Cmdr can't tell whether it changed",
            "stay in the old place: their device gives no dates, so Cmdr can't tell whether they changed",
        ),
        (
            "stayedInSource",
            "item",
            "stayed in the old place: it's new there, or may hold something its copy doesn't",
            "stayed in the old place: they're new there, or may hold something their copies don't",
        ),
        (
            "archiveFilesLeftOut",
            "file",
            "stays in the archive: its name isn't safe to extract, or another entry has its place",
            "stay in the archive: their names aren't safe to extract, or other entries have their places",
        ),
        (
            "archiveLinksLeftOut",
            "link",
            "stays in the archive: Cmdr doesn't follow links there",
            "stay in the archive: Cmdr doesn't follow links there",
        ),
        (
            "swapsLeftOut",
            "item",
            "keeps its name: this drive can't swap names",
            "keep their names: this drive can't swap names",
        ),
    ] {
        if let Some(left) = outcome[key].as_u64().filter(|left| *left > 0) {
            let does = if left == 1 { one } else { many };
            lines.push(format!("{} {does}.", count(left, noun)));
        }
    }
    if outcome["notConfirmed"] == Value::Bool(true) {
        lines.push(
            "The drive didn't confirm that all of it is safely stored, so keep the originals for now.".to_string(),
        );
    }
    if outcome.get("leftOut").is_some_and(Value::is_null) {
        lines.push("Cmdr doesn't know whether it left anything out.".to_string());
    }
    lines
}

/// The first of `items`, each as `line` puts it, and how many of `total` that leaves.
fn named(lines: &mut Vec<String>, items: &[Value], total: u64, line: impl Fn(&Value) -> Option<String>) {
    let said: Vec<String> = items.iter().filter_map(line).take(NAMED).collect();
    let more = total.saturating_sub(said.len() as u64);
    lines.extend(said.into_iter().map(|line| format!("  {line}")));
    if more > 0 {
        lines.push(format!("  and {} more", grouped(more)));
    }
}

fn items(list: &Value) -> &[Value] {
    list["items"].as_array().map_or(&[][..], Vec::as_slice)
}

/// Why an item was left out on purpose (the engine's `SkipCause`).
fn stayed_for(kind: &str) -> String {
    let why = match kind {
        "conflict" => "something there has its name",
        "protected" => "it's protected, like keys, passwords, and Cmdr's own data",
        "link" => "it's a link",
        "linkToDestination" => "it's a link to what's there already",
        "linkUnverifiable" => "it's a link, and nobody can tell whether it leads to what's there already",
        "locked" => "it's locked",
        "sourceGone" => "it was gone before its turn",
        "nameRefused" => "the destination can't store its name",
        "outOfReach" => "its folder lists it, and it can't be opened",
        "nameTakenOutOfReach" => "something there that can't be opened has its name",
        "specialFile" => "it's a pipe, a socket, or a device, with nothing in it to copy",
        other => return in_words(other),
    };
    why.to_string()
}

/// What kept an item or a whole job from going on (`NotTransferredReason`, `WriteOperationError`).
fn stopped_by(token: &str) -> String {
    let words = in_words(token);
    let why = match words.as_str() {
        "source gone" | "source not found" => "it's not there anymore",
        "source damaged" | "read error" => "it can't be read",
        "write error" => "it can't be written",
        "permission denied" => "no permission",
        "locked" | "file locked" => "it's locked",
        "in use" => "another app has it open",
        "name too long" => "its name is too long for the destination",
        "name refused" | "invalid name" => "the destination can't store its name",
        "place taken" | "destination exists" => "something there has its name",
        "source changed" => "it changed while it was read",
        "insufficient space" | "destination full" | "no room on this computer" => "there isn't enough space",
        "device disconnected" => "the drive was disconnected",
        "server connection lost" => "the connection to the server was lost",
        "move not confirmed" => "the drive didn't confirm the copies, so the originals stay",
        "read only device" => "the drive is read-only",
        _ => return words,
    };
    why.to_string()
}

/// `insufficientSpace` and `insufficient_space` as "insufficient space".
fn in_words(token: &str) -> String {
    let mut words = String::new();
    for c in shown(token).chars() {
        match c {
            '_' => words.push(' '),
            c if c.is_ascii_uppercase() => {
                words.push(' ');
                words.push(c.to_ascii_lowercase());
            }
            c => words.push(c),
        }
    }
    words.trim_start().to_string()
}

fn about_tags(verb: &Verb, answer: &Value) -> Vec<String> {
    let number = |key: &str| answer[key].as_u64().unwrap_or(0);
    let (tagged, already) = (number("tagged"), number("alreadyAsAsked"));
    let did = match verb.name.as_str() {
        "untag" => "Took the tags off",
        _ => "Tagged",
    };
    let mut lines = vec![match (tagged, already) {
        (0, 0) => "No tags changed.".to_string(),
        (0, already) => format!("{} had those tags already.", count(already, "file")),
        (tagged, _) => format!("{did} {}.", count(tagged, "file")),
    }];
    let skipped = number("skippedTotal");
    if skipped > 0 {
        lines.push(format!("Left out {}:", count(skipped, "file")));
        let list = answer["skipped"].as_array().map_or(&[][..], Vec::as_slice);
        named(&mut lines, list, skipped, |item| {
            let why = match text(item, "reason") {
                Some("unreadable") => "its tags can't be read".to_string(),
                Some("undecodable") => "it has tags that Cmdr couldn't write back whole".to_string(),
                other => other.map_or_else(|| "nobody knows why".to_string(), in_words),
            };
            Some(format!("{}: {why}", shown(text(item, "path")?)))
        });
    }
    if let Some(at) = text(answer, "stoppedAt") {
        lines.push(format!(
            "{} not reached: the drive stopped answering at {}.",
            count(number("notTagged"), "file"),
            shown(at)
        ));
    }
    lines
}

fn about_the_queue(verb: &Verb, answer: &Value) -> String {
    let ids = |key: &str| answer[key].as_array().map_or(&[][..], Vec::as_slice);
    let (asked, changed) = (ids("operationIds"), ids("changed"));
    let jobs = count(changed.len() as u64, "job");
    let one = changed.len() == 1;
    let nothing = match (verb.name.as_str(), asked.is_empty()) {
        (_, false) if verb.name != "cancel" => Some("That's how it was already."),
        ("pause-all", _) => Some("No job is running, so there's nothing to pause."),
        ("resume-all", _) => Some("No job is paused, so there's nothing to resume."),
        _ => None,
    };
    if let (true, Some(nothing)) = (changed.is_empty(), nothing) {
        return nothing.to_string();
    }
    let first = match verb.name.as_str() {
        "pause" | "pause-all" => format!("Paused {jobs}."),
        "resume" | "resume-all" => format!("Resumed {jobs}."),
        "cancel" => format!("Canceled {jobs}."),
        "start-now" => format!("Started {jobs}."),
        "skip-missing" => format!("{jobs} {} on without what's gone.", if one { "goes" } else { "go" }),
        "skip-locked" => format!("{jobs} {} on without what's locked.", if one { "goes" } else { "go" }),
        _ => format!("Changed {jobs}."),
    };
    let missing: Vec<String> = (asked.iter().filter(|id| verb.name == "cancel" && !changed.contains(id)))
        .filter_map(|id| id.as_str().map(shown))
        .collect();
    match missing.is_empty() {
        true => first,
        false => format!("{first} Cmdr has none going with the id {}.", missing.join(", ")),
    }
}

fn connected(answer: &Value) -> Option<String> {
    let first = match text(answer, "outcome")? {
        "connected" => "Connected.",
        "alreadyConnected" => "It was connected already.",
        _ => return None,
    };
    let place = path(&answer["opensAt"]).or_else(|| path(&answer["location"]));
    Some(match place {
        Some(place) => format!("{first} Its files are at {place}."),
        None => first.to_string(),
    })
}

fn text<'a>(answer: &'a Value, key: &str) -> Option<&'a str> {
    answer.get(key).and_then(Value::as_str)
}

fn path(location: &Value) -> Option<String> {
    text(location, "path").map(shown)
}

/// "1 file", "1,234 files".
fn count(count: u64, noun: &str) -> String {
    match count {
        1 => format!("1 {noun}"),
        _ => format!("{} {noun}s", grouped(count)),
    }
}

#[cfg(test)]
mod tests;
