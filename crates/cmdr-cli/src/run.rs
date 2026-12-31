//! `cmdr <verb>`, end to end: check the words, reach Cmdr, ask, wait for the job if there is one, print, and
//! end with the code the contract says (`docs/specs/cli-output-contract.md` § Exit codes).
//!
//! stdout has the answer, and stderr has what's said to a person. With `--json` stdout always holds
//! exactly one object, whatever went wrong.

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::command_line::{self, Line, Wait};
use crate::ctrl_c::CtrlC;
use crate::forward::{self, HELLO_LIMIT, Jobs, Next, NotAsked, Reply, Talk};
use crate::help;
use crate::locate::Place;
use crate::notes;
use crate::plain::{self, json_line};
use crate::platform;
use crate::reach::{self, Unreachable};
use crate::said::{names_in, said};
use crate::sentences;
use crate::shell_path::Shell;
use crate::sizes::Units;
use crate::verbs::{Does, Verb, Verbs, Waits};
use crate::voice::{Format, Voice};
use crate::wait::{Ended, Waiting};

/// Something broke inside Cmdr.
const BROKE: u8 = 1;
const WRONG_COMMAND_LINE: u8 = 2;
/// Every refusal whose token names no other code, one this copy doesn't know too.
const REFUSED: u8 = 3;
const NOT_THERE: u8 = 6;
const UNREACHABLE: u8 = 7;
const PARTLY_DONE: u8 = 9;
const NOT_OVER: u8 = 10;
const NOBODY_KNOWS: u8 = 11;
/// What a shell reads after Ctrl-C.
const CTRL_C: u8 = 130;

/// The highest code Cmdr may send: the shell keeps 126 and up, and the contract stays far below.
const HIGHEST: u8 = 63;

/// The app's answer to params a tool doesn't take, with no token.
const INVALID_PARAMS: i64 = -32602;

/// How long a change may take to answer before stderr says that a person may be deciding.
const QUIET_FOR: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 2_000 });

/// How long a call that's still out gets to answer after Ctrl-C. One that just started a job answers by then,
/// so there's an id to cancel. One that waits for a person doesn't, and is taken back, which Cmdr gets as long
/// again to say it read.
const LAST_CALL: Duration = Duration::from_millis(if cfg!(test) { 50 } else { 1_000 });

/// What a command ends with.
#[derive(Debug, PartialEq)]
struct End {
    /// What `--json` prints, or `None` when Ctrl-C came before there was an answer.
    answer: Option<Value>,
    /// What a person reads on stdout.
    plain: Option<String>,
    /// Lines for stderr.
    err: Vec<String>,
    /// ❗ [`CTRL_C`] ends the process the way Ctrl-C does, so a script around it stops too.
    code: u8,
}

pub(crate) fn verb(verbs: &Verbs, verb: &Verb, words: &[OsString]) -> ExitCode {
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let live = err.is_terminal();
    let mut voice = Voice {
        out: &mut out,
        err: &mut err,
        format: command_line::format(words),
        live,
        on_screen: 0,
        units: Units::default(),
    };
    if command_line::asks_for_help(words) {
        let help = help::of(verbs, verb);
        let end = End {
            answer: Some(json!({ "help": help })),
            plain: Some(help),
            err: Vec::new(),
            code: 0,
        };
        return finish(&end, &mut voice);
    }
    let end = match command_line::read(verb, words, Shell::here()) {
        Ok(line) => connect_and_run(verbs, verb, &line, &mut voice),
        Err(wrong) => refused(Map::new(), None, &wrong, WRONG_COMMAND_LINE),
    };
    finish(&end, &mut voice)
}

/// Prints `end`, and ends with its code.
fn finish(end: &End, voice: &mut Voice) -> ExitCode {
    let in_the_object =
        |line: &str| (end.answer.as_ref()).is_some_and(|answer| answer["message"] == line || answer["detail"] == line);
    for line in &end.err {
        // With `--json` a refusal's sentence is in the object, and so is why nothing is there.
        if voice.format == Format::Plain || !in_the_object(line) {
            voice.say(line);
        }
    }
    voice.clear();
    let out = match (voice.format, &end.answer) {
        (Format::Plain, _) => end.plain.clone(),
        (_, None) => None,
        (Format::Json, Some(answer)) => Some(json_line(answer)),
        (Format::JsonLines, Some(answer)) => Some(json_line(
            &json!({ "event": "end", "exit": end.code, "answer": answer }),
        )),
    };
    let printed = match out {
        Some(out) => writeln!(voice.out, "{out}").and_then(|()| voice.out.flush()),
        None => Ok(()),
    };
    match printed {
        _ if end.code == CTRL_C => platform::end_as_ctrl_c_does(),
        Err(err) if end.code == 0 => {
            voice.say(&format!("it's done, but the answer couldn't be printed: {err}"));
            ExitCode::from(BROKE)
        }
        _ => ExitCode::from(end.code),
    }
}

fn connect_and_run(verbs: &Verbs, verb: &Verb, line: &Line, voice: &mut Voice) -> End {
    let place = Place::from_environment();
    let unreachable = |why: Unreachable| refused(Map::new(), Some(why.token()), &why.message(&place), UNREACHABLE);
    let (heard, hears) = mpsc::channel();
    // A read ends with Ctrl-C as any command does. A change may leave a job behind.
    let ctrl_c = match (verb.waits, line.wait) {
        (None, _) | (Some(Waits::IfAsked), Wait::No) => CtrlC::unheard(),
        (Some(_), _) => CtrlC::told_to(heard.clone()),
    };
    let connection = match reach::connect_or_start(&place) {
        Ok(connection) => connection,
        Err(why) => return unreachable(why),
    };
    let Ok(from_cmdr) = connection.try_clone() else {
        return unreachable(Unreachable::CouldNotConnect);
    };
    forward::listen(from_cmdr, heard);
    match Talk::begin(connection, hears, HELLO_LIMIT) {
        Ok(talk) => {
            voice.units = talk.units;
            Command {
                verbs,
                verb,
                line,
                talk,
                voice,
                ctrl_c: &ctrl_c,
            }
            .run()
        }
        Err(NotAsked::Gone) => unreachable(Unreachable::CouldNotConnect),
        Err(NotAsked::Silent) => unreachable(Unreachable::NotResponding),
        Err(NotAsked::TooOld) => unreachable(Unreachable::TooOld),
    }
}

/// One command, past Cmdr's hello.
struct Command<'c, 'o, W> {
    verbs: &'c Verbs,
    verb: &'c Verb,
    line: &'c Line,
    talk: Talk<W>,
    voice: &'c mut Voice<'o>,
    ctrl_c: &'c CtrlC,
}

impl<W: Write> Command<'_, '_, W> {
    /// The whole command, up to its end.
    fn run(self) -> End {
        let ctrl_c = self.ctrl_c;
        let end = self.ask_and_stay();
        // One that came with the last answer, which nobody waited for: ❗ a 0 would let a script go on.
        match ctrl_c.is_over() {
            true => End { code: CTRL_C, ..end },
            false => end,
        }
    }

    /// Asks Cmdr, and stays with the job the answer names for as long as `line` says.
    fn ask_and_stay(mut self) -> End {
        let (verbs, verb, line) = (self.verbs, self.verb, self.line);
        // `cmdr job <id> --wait` asks for nothing but the wait.
        if let (Some(Waits::IfAsked), Wait::UntilOver(limit)) = (verb.waits, line.wait) {
            let id = line.params["operationId"].as_str().unwrap_or_default().to_string();
            let jobs = Jobs {
                ids: vec![id],
                exit: None,
                left_out: None,
            };
            return self.stay(None, &jobs, limit, false);
        }
        // Ahead of the call, so a Ctrl-C while it goes out still cancels what it starts.
        self.ctrl_c.is_heard();
        let Ok(asked) = self.talk.ask(&verb.tool, &line.params) else {
            return broke_off(None);
        };
        let mut interrupted = false;
        let mut taking_back = false;
        let mut until = (verb.does == Does::Changes).then(|| Instant::now() + QUIET_FOR);
        let reply = loop {
            match self.talk.next(until) {
                Next::Reply(replied, reply) if replied == asked => break reply,
                Next::Reply(..) => {}
                // An answer that crossed it still names the job to cancel.
                Next::Late if interrupted && !taking_back && self.talk.take_back(asked).is_ok() => {
                    taking_back = true;
                    until = Some(Instant::now() + LAST_CALL);
                }
                Next::TakenBack | Next::Late | Next::Gone if interrupted => {
                    return End {
                        answer: None,
                        plain: None,
                        err: vec![
                            "Stopped before Cmdr answered. If it had begun all the same, `cmdr jobs` lists it."
                                .to_string(),
                        ],
                        code: CTRL_C,
                    };
                }
                Next::Late => {
                    self.voice.say(
                        "still waiting. Cmdr may be asking about this in its window. Ctrl-C takes the question down.",
                    );
                    until = None;
                }
                Next::CtrlC => {
                    interrupted = true;
                    until = Some(Instant::now() + LAST_CALL);
                }
                Next::Gone | Next::TakenBack => return broke_off(None),
            }
        };
        let jobs = match &reply {
            Reply::Answer { jobs: Some(jobs), .. } => jobs.clone(),
            _ => {
                let end = end_of(verbs, verb, &line.params, reply, self.voice.units);
                return if interrupted { End { code: CTRL_C, ..end } } else { end };
            }
        };
        let mut end = end_of(verbs, verb, &line.params, reply, self.voice.units);
        let started = verb.waits == Some(Waits::ForItsOwn);
        if started {
            self.voice.event(&json!({ "event": "started", "answer": end.answer }));
        }
        match line.wait {
            Wait::No if !interrupted => {
                end.err = vec![format!(
                    "Started, and not done yet. `cmdr job {} --wait` waits for its end.",
                    jobs.ids.join(" ")
                )];
                end.err.extend(jobs.left_out);
                // Begun is what `--no-wait` asks for.
                End { code: 0, ..end }
            }
            wait => {
                let limit = match wait {
                    Wait::UntilOver(limit) => limit,
                    Wait::No => None,
                };
                if started {
                    self.voice.say(&format!("started job {}", jobs.ids.join(" ")));
                    if let Some(left_out) = &jobs.left_out {
                        self.voice.say(left_out);
                    }
                }
                self.stay(Some(end), &jobs, limit, interrupted)
            }
        }
    }

    /// Waits for `jobs`, and ends the way they do. `answered` is what the verb's own call ended with.
    fn stay(mut self, answered: Option<End>, jobs: &Jobs, limit: Option<Duration>, interrupted: bool) -> End {
        let (verbs, verb, line, units) = (self.verbs, self.verb, self.line, self.voice.units);
        let plain = self.voice.format == Format::Plain;
        let waits = verb.waits.unwrap_or(Waits::IfAsked);
        // The second one, once the first came before the job was known, ends the process.
        if !interrupted {
            self.ctrl_c.is_heard();
        }
        let mut waiting = Waiting {
            verbs,
            verb,
            talk: &mut self.talk,
            voice: self.voice,
            waits,
            until: limit.map(|limit| Instant::now() + limit),
            interrupted: false,
            cancelling: None,
            goes_on: false,
        };
        let mut last = None;
        for id in &jobs.ids {
            if interrupted {
                waiting.cancel(id);
            }
            let ended = waiting.for_job(id);
            let over = matches!(ended, Ended::Over { .. })
            // Cmdr named it as one it cancelled, and forgets one that never began.
            || (waits == Waits::ForWhatItStops && matches!(ended, Ended::Unknown { .. }));
            last = Some((id, ended));
            if !over {
                break;
            }
        }
        let interrupted = waiting.interrupted;
        let Some((id, ended)) = last else {
            return broke_off(None);
        };
        let of_status = |status: &Value, code: u8, err: Vec<String>| {
            let shown = answer_end(verbs, verb, &line.params, status.clone(), code, units);
            End { err, ..shown }
        };
        let end = match ended {
            Ended::Over { .. } | Ended::Unknown { .. } if waits == Waits::ForWhatItStops => End {
                code: jobs.exit.unwrap_or(NOBODY_KNOWS),
                err: Vec::new(),
                ..answered.unwrap_or_else(|| broke_off(Some(id)))
            },
            Ended::Over { status, exit } => {
                let code = match known(exit) {
                    0 => jobs.exit.unwrap_or(0),
                    code => code,
                };
                let err = match code {
                    _ if interrupted => Vec::new(),
                    // A person reads it in the answer itself, with what stayed and why.
                    PARTLY_DONE if plain && sentences::of(verb, &status, units).is_some() => Vec::new(),
                    PARTLY_DONE => vec!["Not all of it was done, or not all of it still is.".to_string()],
                    NOBODY_KNOWS => {
                        vec!["Cmdr can't say whether all of it was done. Look before you delete anything.".to_string()]
                    }
                    _ => Vec::new(),
                };
                of_status(&status, code, err)
            }
            // Cmdr keeps how a job ended that had begun, and forgets one that's taken out of the queue.
            Ended::Unknown { status } if interrupted => {
                return End {
                    code: CTRL_C,
                    ..of_status(
                        &status,
                        NOBODY_KNOWS,
                        vec!["Canceled before its turn came, so nothing happened.".to_string()],
                    )
                };
            }
            // The job this command started is gone from Cmdr's memory, so what became of it is too.
            Ended::Unknown { status } if waits == Waits::ForItsOwn => of_status(
                &status,
                NOBODY_KNOWS,
                vec![format!(
                    "Cmdr doesn't know job {id} anymore. Somebody may have taken it out of the queue. Look before you try again."
                )],
            ),
            Ended::Unknown { status } => answer_end(verbs, verb, &line.params, status, NOT_THERE, units),
            Ended::NeedsSomeone { status } => {
                let why = match status["state"].as_str() {
                    Some("paused") => {
                        format!("The job is paused, so it isn't done. `cmdr resume {id}` goes on with it")
                    }
                    _ => "The job has a question, so it isn't done. Answer it in Cmdr's window".to_string(),
                };
                let err = vec![format!("{why}, and `cmdr job {id} --wait` waits for its end.")];
                of_status(&status, NOT_OVER, err)
            }
            Ended::TimeIsUp { status } => of_status(
                &status,
                NOT_OVER,
                vec![format!(
                    "The time is up, and the job goes on. `cmdr job {id} --wait` waits for its end, and `cmdr cancel {id}` stops it."
                )],
            ),
            Ended::LeftAlone => End {
                answer: None,
                plain: None,
                err: vec![format!(
                    "Stopped waiting. Job {id} goes on, and `cmdr cancel {id}` stops it."
                )],
                code: CTRL_C,
            },
            Ended::Refused(refusal) => {
                let end = end_of(verbs, verb, &line.params, refusal, units);
                // A refusal to say how a job is going isn't a refusal to run it, so its code would say that nothing
                // changed.
                match waits {
                    Waits::IfAsked => end,
                    _ => End {
                        code: NOBODY_KNOWS,
                        ..end
                    },
                }
            }
            Ended::Lost => broke_off(Some(id)),
        };
        match interrupted && end.answer.is_some() {
            true => {
                let stopped = match end.code {
                    0 => "It was done before it could be canceled.",
                    PARTLY_DONE => "Canceled. What had arrived stays, and nothing was rolled back.",
                    _ => "Cmdr can't say how it ended. Look at both places.",
                };
                let mut err = end.err;
                err.push(stopped.to_string());
                End {
                    err,
                    code: CTRL_C,
                    ..end
                }
            }
            false => end,
        }
    }
}

/// The connection broke with a call out. `job` is the one it was about, once there is one.
fn broke_off(job: Option<&str>) -> End {
    let mut facts = Map::new();
    let sentence = match job {
        Some(id) => {
            facts.insert("operationId".into(), json!(id));
            format!(
                "The connection to Cmdr broke while job {id} was going, so nobody knows how it ended. `cmdr job {id}` says, if Cmdr still knows. Look before you try again."
            )
        }
        None => {
            "The connection to Cmdr broke before the answer came, so it may have happened or not. Look before you try again."
                .to_string()
        }
    };
    refused(facts, Some("outcomeUnknown"), &sentence, NOBODY_KNOWS)
}

/// The code Cmdr sent. No code, or one no contract has, is ❌ never read as done.
fn known(exit: Option<u8>) -> u8 {
    exit.filter(|code| *code <= HIGHEST).unwrap_or(NOBODY_KNOWS)
}

/// What Cmdr said, as this command's end.
fn end_of(verbs: &Verbs, verb: &Verb, params: &Value, reply: Reply, units: Units) -> End {
    match reply {
        Reply::Answer { text, exit, .. } => answer_end(verbs, verb, params, as_an_object(&text), known(exit), units),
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
                _ => said(verbs, verb, &message, &named_in(&facts)),
            };
            refused(facts, token.as_deref(), &message, exit)
        }
    }
}

/// What a refusal's facts name. `field` is a word of Cmdr's own, which [`said`] puts as it's typed.
fn named_in(facts: &Map<String, Value>) -> Vec<&str> {
    let mut names = Vec::new();
    for (_, value) in facts.iter().filter(|(key, _)| *key != "field") {
        names_in(value, &mut names);
    }
    names
}

/// `answer` as this command's end.
fn answer_end(verbs: &Verbs, verb: &Verb, params: &Value, mut answer: Value, code: u8, units: Units) -> End {
    let mut err = notes::of(verbs, verb, params, &answer);
    // A job somebody has to wait for, and nobody here did: a Cmdr that names no job to wait for.
    if verb.does == Does::Changes && code == NOT_OVER {
        err.push("It's started, and not done yet. `cmdr job <operation-id>` says how it's going.".to_string());
    }
    // Nothing there, or no connection, and why: a sentence on stderr, like any refusal, and nothing on stdout for
    // a pipe to take.
    let came_to_nothing = match code {
        NOT_THERE => answer["miss"].is_string(),
        REFUSED => true,
        _ => false,
    };
    if let (true, Some(why)) = (came_to_nothing, answer["detail"].as_str()) {
        let mut named = Vec::new();
        names_in(params, &mut named);
        let why = said(verbs, verb, why, &named);
        // In the object as it's said here, like a refusal's `message`: `--json` then says it once.
        answer["detail"] = json!(why);
        err.push(why);
        return End {
            answer: Some(answer),
            plain: None,
            err,
            code,
        };
    }
    // A job Cmdr has forgotten, or never had: like a path where nothing is.
    if let (Some("unknown"), Some(id)) = (answer["state"].as_str(), answer["operationId"].as_str()) {
        err.push(format!("Cmdr knows no job {id}. `cmdr jobs` lists the ones it knows."));
        return End {
            answer: Some(answer),
            plain: None,
            err,
            code,
        };
    }
    // With the counts alone, there are no rows to show.
    let rows = verb.rows.as_ref().filter(|_| params["countOnly"] != json!(true));
    let plain = sentences::of(verb, &answer, units).unwrap_or_else(|| plain::rendered(rows, &answer, units));
    let plain = Some(plain).filter(|plain| !plain.is_empty());
    if plain.is_none() {
        err.push("Nothing to show.".to_string());
    }
    End {
        answer: Some(answer),
        plain,
        err,
        code,
    }
}

/// A refusal: with `--json` one object on stdout, otherwise a sentence on stderr and nothing on stdout.
fn refused(mut facts: Map<String, Value>, token: Option<&str>, message: &str, code: u8) -> End {
    facts.insert("refusal".into(), json!(token));
    facts.insert("message".into(), json!(message));
    End {
        answer: Some(Value::Object(facts)),
        plain: None,
        err: vec![message.to_string()],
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
