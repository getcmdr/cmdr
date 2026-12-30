//! `cmdr <verb>`, end to end: check the words, reach Cmdr, ask, print, and end with the code the contract
//! says (`docs/specs/cli-output-contract.md` § Exit codes).
//!
//! stdout has the answer, and stderr has what's said to a person. With `--json` stdout always holds
//! exactly one object, whatever went wrong.

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::command_line;
use crate::forward::{self, HELLO_LIMIT, NoReply, Reply};
use crate::help;
use crate::locate::Place;
use crate::notes;
use crate::plain::{self, json_line, shown};
use crate::reach::{self, Unreachable};
use crate::said::said;
use crate::shell_path::Shell;
use crate::verbs::{Does, Verb, Verbs};

/// Something broke inside Cmdr.
const BROKE: u8 = 1;
const WRONG_COMMAND_LINE: u8 = 2;
/// Every refusal whose token names no other code, one this copy doesn't know too.
const REFUSED: u8 = 3;
const UNREACHABLE: u8 = 7;
const NOT_OVER: u8 = 10;
const NOBODY_KNOWS: u8 = 11;

/// The highest code Cmdr may send: the shell keeps 126 and up, and the contract stays far below.
const HIGHEST: u8 = 63;

/// The app's answer to params a tool doesn't take, with no token.
const INVALID_PARAMS: i64 = -32602;

/// How long a change may take to answer before stderr says that a person may be deciding.
const QUIET_FOR: Duration = Duration::from_secs(2);

/// What a command ends with: what goes to stdout, to stderr, and the code.
#[derive(Debug, PartialEq)]
struct End {
    out: Option<String>,
    /// A line each.
    err: Vec<String>,
    code: u8,
}

pub(crate) fn verb(verbs: &Verbs, verb: &Verb, words: &[OsString]) -> ExitCode {
    let as_json = command_line::asks_for_json(words);
    if command_line::asks_for_help(words) {
        let help = help::of(verbs, verb);
        return finish(&End {
            out: Some(if as_json {
                json_line(&json!({ "help": help }))
            } else {
                help
            }),
            err: Vec::new(),
            code: 0,
        });
    }
    let end = match command_line::params(verb, words, Shell::here()) {
        Ok(params) => ask(verbs, verb, &params, as_json),
        Err(wrong) => refused(as_json, Map::new(), None, &wrong, WRONG_COMMAND_LINE),
    };
    finish(&end)
}

/// Prints `end`, and ends with its code.
fn finish(end: &End) -> ExitCode {
    for line in &end.err {
        let _ = writeln!(std::io::stderr(), "cmdr: {line}");
    }
    let mut stdout = std::io::stdout().lock();
    let printed = match &end.out {
        Some(out) => writeln!(stdout, "{out}").and_then(|()| stdout.flush()),
        None => Ok(()),
    };
    match printed {
        Err(err) if end.code == 0 => {
            let _ = writeln!(
                std::io::stderr(),
                "cmdr: it's done, but the answer couldn't be printed: {err}"
            );
            ExitCode::from(BROKE)
        }
        _ => ExitCode::from(end.code),
    }
}

fn ask(verbs: &Verbs, verb: &Verb, params: &Value, as_json: bool) -> End {
    let place = Place::from_environment();
    let unreachable = |why: Unreachable| {
        refused(
            as_json,
            Map::new(),
            Some(why.token()),
            &why.message(&place),
            UNREACHABLE,
        )
    };
    let connection = match reach::connect_or_start(&place) {
        Ok(connection) => connection,
        Err(why) => return unreachable(why),
    };
    let Ok(from_cmdr) = connection.try_clone() else {
        return unreachable(Unreachable::CouldNotConnect);
    };
    let said = forward::listen(from_cmdr);
    // Dropped with the answer in, which ends the wait below.
    let (answered, waiting) = mpsc::channel::<()>();
    let reply = forward::call(&said, connection, HELLO_LIMIT, &verb.tool, params, || {
        if verb.does == Does::Changes {
            std::thread::spawn(move || {
                if still_quiet_after(QUIET_FOR, &waiting) {
                    let _ = writeln!(
                        std::io::stderr(),
                        "cmdr: still waiting. Cmdr may be asking about this in its window. Ctrl-C takes the question down."
                    );
                }
            });
        }
    });
    drop(answered);
    match reply {
        Ok(reply) => end_of(verbs, verb, params, reply, as_json),
        Err(NoReply::NotAsked) => unreachable(Unreachable::CouldNotConnect),
        Err(NoReply::Silent) => unreachable(Unreachable::NotResponding),
        Err(NoReply::TooOld) => unreachable(Unreachable::TooOld),
        Err(NoReply::Unknown) => refused(
            as_json,
            Map::new(),
            Some("outcomeUnknown"),
            "The connection to Cmdr broke before the answer came, so it may have happened or not. Look before you try again.",
            NOBODY_KNOWS,
        ),
    }
}

/// Whether `quiet_for` passed with the other end of `waiting` still open.
fn still_quiet_after(quiet_for: Duration, waiting: &mpsc::Receiver<()>) -> bool {
    waiting.recv_timeout(quiet_for) == Err(RecvTimeoutError::Timeout)
}

/// What Cmdr said, as this command's end.
fn end_of(verbs: &Verbs, verb: &Verb, params: &Value, reply: Reply, as_json: bool) -> End {
    match reply {
        Reply::Answer { text, exit } => {
            // No code, or one no contract has: ❌ never read as done.
            let code = exit.filter(|code| *code <= HIGHEST).unwrap_or(NOBODY_KNOWS);
            let answer = as_an_object(&text);
            let mut err = notes::of(verbs, verb, params, &answer);
            if verb.does == Does::Changes && code == NOT_OVER {
                err.push("It's started, and not done yet. `cmdr job <operation-id>` says how it's going.".to_string());
            }
            // With the counts alone, there are no rows to show.
            let rows = verb.rows.as_ref().filter(|_| params["countOnly"] != json!(true));
            let out = match as_json {
                true => json_line(&answer),
                false => plain::rendered(rows, &answer),
            };
            if out.is_empty() {
                err.push("Nothing to show.".to_string());
            }
            End {
                out: Some(out).filter(|out| !out.is_empty()),
                err,
                code,
            }
        }
        Reply::Refusal { code, message, data } => {
            let mut facts = match data {
                Value::Object(facts) => facts,
                _ => Map::new(),
            };
            let token = match facts.remove("refusal") {
                Some(Value::String(token)) => Some(token),
                _ => None,
            };
            let exit = match &token {
                Some(token) => verbs.exit_codes.get(token).copied().unwrap_or(REFUSED),
                None if facts.get("outcome").and_then(Value::as_str) == Some("unknown") => NOBODY_KNOWS,
                None if code == INVALID_PARAMS => WRONG_COMMAND_LINE,
                None => BROKE,
            };
            let message = match token.as_deref() {
                // Cmdr's own sentence names the tool, which is nothing the person typed.
                Some("unknownTool") => format!(
                    "The Cmdr that's running has no `cmdr {}`: it's too old for it, or this system doesn't offer it.",
                    verb.name
                ),
                _ => said(verbs, verb, &message),
            };
            refused(as_json, facts, token.as_deref(), &message, exit)
        }
    }
}

/// A refusal: with `--json` one object on stdout, otherwise a sentence on stderr and nothing on stdout.
fn refused(as_json: bool, mut facts: Map<String, Value>, token: Option<&str>, message: &str, code: u8) -> End {
    if !as_json {
        return End {
            out: None,
            err: vec![shown(message)],
            code,
        };
    }
    facts.insert("refusal".into(), json!(token));
    facts.insert("message".into(), json!(message));
    End {
        out: Some(json_line(&Value::Object(facts))),
        err: Vec::new(),
        code,
    }
}

/// A tool's answer. Every tool with a verb answers an object; text from one that doesn't is wrapped, so
/// `--json` keeps its word.
fn as_an_object(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(answer @ Value::Object(_)) => answer,
        _ => json!({ "message": text }),
    }
}

#[cfg(test)]
mod tests;
