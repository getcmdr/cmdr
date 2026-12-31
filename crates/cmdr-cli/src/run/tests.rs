use serde_json::{Value, json};

use super::*;
use crate::forward::Heard;

/// What came out of one command.
#[derive(Debug, PartialEq)]
struct Printed {
    out: Option<String>,
    err: Vec<String>,
    code: u8,
}

fn end(verb: &str, reply: Reply, as_json: bool) -> Printed {
    let verbs = Verbs::read().expect("the embedded file reads");
    let verb = verbs.find(verb).expect("a verb");
    let end = end_of(&verbs, verb, &json!({}), reply, Units::Si);
    let format = if as_json { Format::Json } else { Format::Plain };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut voice = Voice {
        out: &mut out,
        err: &mut err,
        format,
        live: false,
        on_screen: 0,
        units: Units::Si,
    };
    let _ = finish(&end, &mut voice);
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).expect("UTF-8");
    let out = text(out);
    Printed {
        out: out.strip_suffix('\n').map(str::to_string),
        err: text(err)
            .lines()
            .map(|line| line.strip_prefix("cmdr: ").expect("our name first").to_string())
            .collect(),
        code: end.code,
    }
}

fn answer(text: &str, exit: Option<u8>) -> Reply {
    Reply::Answer {
        text: text.to_string(),
        exit,
        jobs: None,
    }
}

fn refusal(code: i64, data: Value) -> Reply {
    Reply::Refusal {
        code,
        message: "No.".to_string(),
        data,
    }
}

#[test]
fn an_answer_ends_with_the_code_cmdr_sent() {
    for code in [0, 6, 9, 10] {
        assert_eq!(end("list", answer("{}", Some(code)), true).code, code);
    }
}

/// ❗ Whatever Cmdr leaves out, a 0 never comes of it.
#[test]
fn an_answer_with_no_code_is_never_done() {
    for exit in [None, Some(64), Some(130)] {
        assert_eq!(end("trash", answer(r#"{"started":"trash"}"#, exit), true).code, 11);
    }
}

#[test]
fn a_change_that_only_started_says_so_and_isnt_a_zero() {
    let started = end(
        "copy",
        answer(r#"{"started":"copy","operationId":"op-1"}"#, Some(10)),
        false,
    );
    assert_eq!(started.code, 10);
    assert!(started.err.iter().any(|err| err.contains("not done yet")));
    assert!(started.out.is_some_and(|out| out.contains("op-1")));
}

/// `cmdr list nope`: the sentence alone, on stderr. The same object as ever with `--json`.
#[test]
fn a_place_that_isnt_there_is_a_sentence_for_a_person() {
    let nothing_there = || {
        answer(
            r#"{"miss":"notFound","location":{"path":"/nope"},"detail":"Nothing is at this path."}"#,
            Some(6),
        )
    };
    let plain = end("list", nothing_there(), false);
    assert_eq!((plain.code, plain.out), (6, None));
    assert_eq!(plain.err, ["Nothing is at this path."]);
    let json = end("list", nothing_there(), true);
    assert_eq!(json.code, 6);
    assert!(json.out.is_some_and(|out| out.contains("notFound")));
    assert_eq!(json.err, Vec::<String>::new());

    // A sentence that names a tool names the verb here, and is no less in the object.
    let unknown_volume = || {
        answer(
            r#"{"miss":"unknownVolume","location":{"path":"/"},"detail":"Call list_volumes for the ids."}"#,
            Some(6),
        )
    };
    let plain = end("list", unknown_volume(), false).err;
    assert!(plain.len() == 1 && !plain[0].contains("list_volumes"), "{plain:?}");
    assert_eq!(end("list", unknown_volume(), true).err, Vec::<String>::new());
}

#[test]
fn a_refusal_ends_with_its_tokens_code() {
    for (token, code) in [
        ("pathRelative", 2),
        ("alreadyExists", 3),
        ("a token from a newer Cmdr", 3),
        ("needsGrant", 4),
        ("declined", 5),
        ("sourceUnavailable", 6),
        ("unknownTool", 7),
        ("toolRenamed", 7),
    ] {
        assert_eq!(
            end("copy", refusal(-32602, json!({ "refusal": token })), true).code,
            code,
            "{token}"
        );
    }
    assert_eq!(end("copy", refusal(-32602, Value::Null), true).code, 2);
    assert_eq!(end("copy", refusal(-32603, Value::Null), true).code, 1);
    assert_eq!(
        end("copy", refusal(-32603, json!({ "outcome": "unknown" })), true).code,
        11
    );
}

#[test]
fn json_is_one_object_on_one_line_whatever_happened() {
    let object = |end: Printed| -> Value {
        let out = end.out.expect("an object");
        assert!(!out.contains('\n'), "{out}");
        serde_json::from_str(&out).expect("JSON")
    };
    assert_eq!(
        object(end("list", answer("{\n  \"a\": 1\n}", Some(0)), true)),
        json!({ "a": 1 })
    );
    assert_eq!(
        object(end(
            "trash",
            refusal(-32602, json!({ "refusal": "protected", "path": "/x" })),
            true
        )),
        json!({ "refusal": "protected", "message": "No.", "path": "/x" })
    );
    assert_eq!(
        object(end("trash", refusal(-32603, Value::Null), true)),
        json!({ "refusal": null, "message": "No." })
    );
}

#[test]
fn without_json_a_refusal_is_a_sentence_on_stderr_and_nothing_on_stdout() {
    assert_eq!(
        end("trash", refusal(-32602, json!({ "refusal": "protected" })), false),
        Printed {
            out: None,
            err: vec!["No.".to_string()],
            code: 3
        }
    );
}

/// ❗ A refusal names what was typed, in the sentence of `--json` too, and a name in it stays one line.
#[test]
fn a_refusal_names_the_verb_and_the_flag_that_were_typed() {
    let refused = || Reply::Refusal {
        code: -32602,
        message: "'onConflict' takes 'skip'; got \"a\nb\u{1b}[2J\". Try list_dir again, or `trash`.".to_string(),
        data: json!({ "refusal": "invalidParams", "field": "onConflict" }),
    };
    let sentence = "`--on-conflict` takes 'skip'; got \"a\nb\u{1b}[2J\". Try cmdr list again, or `cmdr trash`.";
    let as_json = end("copy", refused(), true).out.expect("an object");
    let said: Value = serde_json::from_str(&as_json).expect("JSON");
    assert_eq!(said["message"], sentence);
    assert_eq!(
        said["field"], "onConflict",
        "a script reads the facts as Cmdr sent them"
    );
    assert_eq!(
        end("copy", refused(), false).err,
        [r#"`--on-conflict` takes 'skip'; got "a\nb\u{1b}[2J". Try cmdr list again, or `cmdr trash`."#]
    );
}

/// ❗ A script reads `message`, and a person goes by it: it has to have the name that's on the disk.
#[test]
fn a_refusal_never_changes_the_name_of_a_file() {
    let said = |message: &str, data: Value| {
        let reply = Reply::Refusal {
            code: -32602,
            message: message.to_string(),
            data,
        };
        let out = end("mkdir", reply, true).out.expect("an object");
        serde_json::from_str::<Value>(&out).expect("JSON")["message"].clone()
    };
    for name in ["list_dir", "name", "old list_volumes", "queue cancel"] {
        let taken = format!("Something named '{name}' already exists there, or two renames would land on it.");
        assert_eq!(said(&taken, json!({ "refusal": "alreadyExists", "name": name })), taken);
        let path = format!("/Users/test_user_1/{name}");
        let gone = format!("{path} isn't there. Nothing happened.");
        assert_eq!(
            said(&gone, json!({ "refusal": "sourceUnavailable", "path": path })),
            gone
        );
    }
    // The field a refusal is about is a word of Cmdr's.
    assert_eq!(
        said(
            "'name' is empty.",
            json!({ "refusal": "invalidParams", "field": "name" })
        ),
        "`<path>` is empty."
    );
}

#[test]
fn plain_output_is_a_table_and_an_empty_one_says_so_on_stderr() {
    let listed = end(
        "list",
        answer(r#"{"children":[{"name":"a"}],"total":1,"returned":1}"#, Some(0)),
        false,
    );
    assert_eq!(listed.out.as_deref(), Some("NAME  SIZE  MODIFIED\na     -     -"));
    assert_eq!(listed.err, Vec::<String>::new());
    let empty = end(
        "list",
        answer(r#"{"children":[],"total":0,"returned":0}"#, Some(0)),
        false,
    );
    assert_eq!((empty.out, empty.code), (None, 0));
    assert_eq!(empty.err, ["Nothing to show."]);
}

// ── The wait, against a Cmdr that answers by a script ────────────────────────

/// What a `tools/call` of `tool` with `arguments` gets, or nothing yet.
type Script = Box<dyn FnMut(&str, &Value) -> Vec<Heard>>;

/// The other end of a [`Talk`]: writes down each call and answers it.
struct Fake {
    say: mpsc::Sender<Heard>,
    script: Script,
    calls: Vec<(String, Value)>,
    /// The calls it was told nobody waits for any more.
    taken_back: Vec<Value>,
    /// Whether it was asked if it had read that.
    pinged: bool,
}

impl Write for &mut Fake {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let message: Value = serde_json::from_slice(bytes).expect("a whole message at a time");
        let id = &message["id"];
        let answers = match message["method"].as_str() {
            Some("initialize") => {
                let capability = cmdr_cli::answer_code::CAPABILITY;
                vec![Heard::Said(json!({ "id": id, "result": {
                    "capabilities": { "experimental": { capability: {} } },
                }}))]
            }
            Some("tools/call") => {
                let (tool, arguments) = (&message["params"]["name"], &message["params"]["arguments"]);
                let tool = tool.as_str().expect("a tool");
                self.calls.push((tool.to_string(), arguments.clone()));
                (self.script)(tool, arguments)
            }
            Some("notifications/cancelled") => {
                self.taken_back.push(message["params"]["requestId"].clone());
                vec![]
            }
            // What came in the meantime goes out ahead of the answer.
            Some("ping") => {
                self.pinged = true;
                let mut answers = (self.script)("ping", &Value::Null);
                answers.push(Heard::Said(json!({ "id": id, "result": {} })));
                answers
            }
            _ => vec![],
        };
        for mut answer in answers {
            if let Heard::Said(answer) = &mut answer
                && answer.get("id").is_none()
            {
                answer["id"] = id.clone();
            }
            let _ = self.say.send(answer);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A tool's answer with its code, as the app sends it.
fn answered(answer: &Value, exit: u8, wait_for: Option<Value>) -> Heard {
    let mut meta = json!({ cmdr_cli::answer_code::META_KEY: exit });
    if let Some(jobs) = wait_for {
        meta[cmdr_cli::answer_code::WAIT_KEY] = jobs;
    }
    let content = json!([{ "type": "text", "text": answer.to_string() }]);
    Heard::Said(json!({ "result": { "content": content, "_meta": meta } }))
}

fn started() -> Heard {
    answered(
        &json!({ "started": "copy", "operationId": "op-1" }),
        10,
        Some(json!({ "operationIds": ["op-1"], "exit": null })),
    )
}

fn step(bytes: u64) -> Heard {
    let progress = json!({ "filesDone": 0, "filesTotal": 1, "bytesDone": bytes, "bytesTotal": 9 });
    let status = json!({ "operationId": "op-1", "state": "running", "progress": progress, "waited": "progress" });
    answered(&status, 10, None)
}

fn settled(ending: &str, exit: u8) -> Heard {
    let status = json!({ "operationId": "op-1", "state": "settled", "outcome": { "ending": ending } });
    answered(&status, exit, None)
}

/// `answer` as the one to call `id`, where another message is being answered.
fn with_id(answer: Heard, id: u64) -> Heard {
    match answer {
        Heard::Said(mut answer) => {
            answer["id"] = id.into();
            Heard::Said(answer)
        }
        other => other,
    }
}

/// What a whole command did.
struct Ran {
    end: End,
    out: String,
    err: String,
    calls: Vec<(String, Value)>,
    taken_back: Vec<Value>,
    pinged: bool,
}

impl Ran {
    fn events(&self) -> Vec<Value> {
        self.out
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect()
    }

    fn asked_for(&self, tool: &str) -> usize {
        self.calls.iter().filter(|(called, _)| called == tool).count()
    }
}

fn ran(words: &[&str], live: bool, script: impl FnMut(&str, &Value) -> Vec<Heard> + 'static) -> Ran {
    ran_with(words, live, |_| Box::new(script))
}

/// [`ran`], for a script that also says things later.
fn ran_with(words: &[&str], live: bool, script: impl FnOnce(mpsc::Sender<Heard>) -> Script) -> Ran {
    ran_under(&CtrlC::unheard(), words, live, script)
}

fn ran_under(ctrl_c: &CtrlC, words: &[&str], live: bool, script: impl FnOnce(mpsc::Sender<Heard>) -> Script) -> Ran {
    let verbs = Verbs::read().expect("the embedded file reads");
    let (name, words) = words.split_first().expect("a verb");
    let verb = verbs.find(name).expect("a verb");
    let words: Vec<OsString> = words.iter().map(|word| word.into()).collect();
    let line = command_line::read(verb, &words, Shell::here()).expect("a good line");
    let (say, heard) = mpsc::channel();
    let mut fake = Fake {
        script: script(say.clone()),
        say,
        calls: Vec::new(),
        taken_back: Vec::new(),
        pinged: false,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut voice = Voice {
        out: &mut out,
        err: &mut err,
        format: command_line::format(&words),
        live,
        on_screen: 0,
        units: Units::Si,
    };
    let talk = Talk::begin(&mut fake, heard, Duration::from_secs(60)).unwrap_or_else(|why| panic!("{why:?}"));
    let end = Command {
        verbs: &verbs,
        verb,
        line: &line,
        talk,
        voice: &mut voice,
        ctrl_c,
    }
    .run();
    // The process ends by the signal there, and this one runs the tests.
    if end.code != CTRL_C {
        let _ = finish(&end, &mut voice);
    }
    Ran {
        end,
        out: String::from_utf8(out).expect("UTF-8"),
        err: String::from_utf8(err).expect("UTF-8"),
        calls: fake.calls,
        taken_back: fake.taken_back,
        pinged: fake.pinged,
    }
}

const COPY: [&str; 4] = ["copy", "/a", "/b", "--json"];

/// A Cmdr whose copy starts and then answers each wait with the next of `statuses`.
fn copying(statuses: Vec<Vec<Heard>>) -> impl FnMut(&str, &Value) -> Vec<Heard> {
    let mut statuses = statuses.into_iter();
    move |tool, _| match tool {
        "copy" => vec![started()],
        "operation_status" => statuses.next().expect("asked once more than there's an answer"),
        other => panic!("nobody asked for {other}"),
    }
}

/// ❗ `cmdr copy a b && rm a`. The one way to a 0 is Cmdr calling the job done.
#[test]
fn a_change_ends_when_its_job_does_and_with_the_jobs_code() {
    for (ending, code) in [
        ("completed", 0),
        ("completed", 9),
        ("cancelled", 9),
        ("failed", 9),
        ("completed", 11),
    ] {
        let ran = ran(
            &COPY,
            false,
            copying(vec![vec![step(1)], vec![step(2)], vec![settled(ending, code)]]),
        );
        assert_eq!(ran.end.code, code, "{ending}");
        assert_eq!(ran.asked_for("operation_status"), 3);
        let printed: Value = serde_json::from_str(&ran.out).expect("one object");
        assert_eq!(printed["state"], "settled", "the job's end, as `cmdr job` answers it");
        assert!(ran.err.starts_with("cmdr: started job op-1\n"), "{}", ran.err);
    }
}

/// ❗ Whatever a wait can end with short of the job being over, it's never a 0.
#[test]
fn a_wait_that_ends_before_the_job_is_never_a_zero() {
    let status = |more: Value, exit| {
        let mut status = json!({ "operationId": "op-1", "state": "running" });
        for (key, value) in more.as_object().expect("fields") {
            status[key] = value.clone();
        }
        vec![answered(&status, exit, None)]
    };
    let refusal = json!({ "code": -32602, "message": "No.", "data": { "refusal": "needsGrant" } });
    for (what, last, code) in [
        ("a question", status(json!({ "pendingQuestion": "conflict" }), 10), 10),
        ("a pause", status(json!({ "state": "paused" }), 10), 10),
        // Taken out of the queue by a person, or a Cmdr that crashed and came back.
        ("forgotten", status(json!({ "state": "unknown" }), 6), 11),
        (
            "no code",
            vec![Heard::Said(json!({ "result": { "content": [{ "text": "{}" }] } }))],
            11,
        ),
        ("a code no contract has", vec![settled("completed", 200)], 11),
        (
            "not JSON",
            vec![Heard::Said(
                json!({ "result": { "content": [{ "text": "done" }], "_meta": { cmdr_cli::answer_code::META_KEY: 10 } } }),
            )],
            11,
        ),
        ("gone", vec![Heard::Gone], 11),
        ("a refusal", vec![Heard::Said(json!({ "error": refusal }))], 11),
    ] {
        let ran = ran(&COPY, false, copying(vec![vec![step(1)], last]));
        assert_eq!(ran.end.code, code, "{what}");
        assert_eq!(ran.out.lines().count(), 1, "{what}: one object all the same");
        let printed: Value = serde_json::from_str(&ran.out).expect("JSON");
        assert!(
            ran.err.lines().count() >= 2 || printed["message"].is_string(),
            "{what}: somebody hears why: {}",
            ran.err
        );
    }
}

#[test]
fn no_wait_ends_with_begun_and_asks_for_nothing_more() {
    let ran = ran(&["copy", "/a", "/b", "--json", "--no-wait"], false, copying(vec![]));
    assert_eq!(ran.end.code, 0);
    let printed: Value = serde_json::from_str(&ran.out).expect("one object");
    assert_eq!(printed, json!({ "started": "copy", "operationId": "op-1" }));
    assert!(
        ran.err.contains("not done yet") && ran.err.contains("cmdr job op-1 --wait"),
        "{}",
        ran.err
    );
}

#[test]
fn a_timeout_ends_the_wait_and_leaves_the_job() {
    let words = ["copy", "/a", "/b", "--json", "--timeout", "0"];
    let still = answered(&json!({ "operationId": "op-1", "state": "running" }), 10, None);
    let ran = ran(&words, false, copying(vec![vec![still]]));
    assert_eq!(ran.end.code, 10);
    assert_eq!(ran.calls[1].1["waitSeconds"], 0);
    assert_eq!(ran.asked_for("queue"), 0, "nothing is cancelled");
    assert!(ran.err.contains("cmdr cancel op-1"), "{}", ran.err);
}

/// David's choice: Ctrl-C stops a command as it stops `cp`. What arrived stays, so nothing is rolled back.
#[test]
fn ctrl_c_cancels_the_job_and_waits_until_it_has_stopped() {
    let mut waits = 0;
    let ran = ran(&COPY, false, move |tool, arguments| match tool {
        "copy" => vec![started()],
        "operation_status" => {
            waits += 1;
            // Its answer comes once the job has stopped.
            if waits == 1 {
                vec![Heard::CtrlC]
            } else {
                panic!("one wait is out already")
            }
        }
        "queue" => {
            assert_eq!(*arguments, json!({ "action": "cancel", "operationIds": ["op-1"] }));
            let Heard::Said(mut stopped) = settled("cancelled", 9) else {
                unreachable!()
            };
            stopped["id"] = json!(3);
            let cancelled = json!({ "action": "cancel", "operationIds": ["op-1"], "changed": ["op-1"] });
            vec![answered(&cancelled, 10, None), Heard::Said(stopped)]
        }
        other => panic!("nobody asked for {other}"),
    });
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.end.answer.expect("the job's end")["outcome"]["ending"], "cancelled");
    assert!(
        ran.end.err.iter().any(|line| line.contains("nothing was rolled back")),
        "{:?}",
        ran.end.err
    );
    assert_eq!(ran.calls.len(), 3);
}

/// ❗ A copy that got done before the cancel reached it, and one that nobody knows about, are no 0 and no 9:
/// somebody pressed Ctrl-C, so nothing that follows may run.
#[test]
fn after_ctrl_c_no_ending_is_anything_but_130() {
    for (exit, says) in [(0, "done before"), (11, "can't say")] {
        let ran = ran(&COPY, false, move |tool, _| match tool {
            "copy" => vec![started()],
            "operation_status" => vec![Heard::CtrlC, settled("completed", exit)],
            _ => vec![],
        });
        assert_eq!(ran.end.code, 130);
        assert!(ran.end.err.last().expect("a line").contains(says), "{:?}", ran.end.err);
    }
}

/// The call was out, and it had started a job by then.
#[test]
fn ctrl_c_before_the_answer_still_cancels_what_it_started() {
    let ran = ran(&COPY, false, |tool, _| match tool {
        "copy" => vec![Heard::CtrlC, started()],
        "queue" => vec![],
        _ => vec![settled("cancelled", 9)],
    });
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.asked_for("queue"), 1);
}

#[test]
fn ctrl_c_with_a_question_up_ends_at_once_with_nothing_started() {
    let ran = ran(&COPY, false, |tool, _| match tool {
        "ping" => vec![],
        _ => vec![Heard::CtrlC],
    });
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.end.answer, None);
    assert_eq!(ran.calls.len(), 1, "nothing to cancel");
    // ❗ Cmdr keeps a call going for seconds after its connection ended, so a yes to the question then would
    // still run what was stopped.
    assert_eq!(ran.taken_back, [json!(2)]);
    // ❗ Cmdr reads nothing more from a process that has ended, so this one stays until Cmdr read that.
    assert!(ran.pinged);
    assert!(ran.end.err[0].contains("cmdr jobs"), "{:?}", ran.end.err);
}

/// A yes that came as the call was taken back.
#[test]
fn ctrl_c_cancels_a_job_that_began_as_its_question_was_taken_down() {
    let ran = ran(&COPY, false, |tool, _| match tool {
        "copy" => vec![Heard::CtrlC],
        "ping" => vec![with_id(started(), 2)],
        "queue" => vec![answered(&json!({ "action": "cancel" }), 0, None)],
        "operation_status" => vec![settled("cancelled", 9)],
        other => panic!("nobody asked for {other}"),
    });
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.asked_for("queue"), 1);
}

/// ❗ `cmdr mkdir a && rm -r b`, with Ctrl-C as the answer comes in: nobody waits for a Ctrl-C any more, and
/// a 0 would go on to the `rm`.
#[test]
fn a_ctrl_c_that_came_with_the_answer_is_no_zero() {
    let made = || answered(&json!({ "created": "folder" }), 0, None);
    for (words, last) in [(&["mkdir", "/a"][..], made()), (&COPY[..], settled("completed", 0))] {
        let ctrl_c = CtrlC::unheard();
        let pressed = ctrl_c.clone();
        let mut last = Some(last);
        let ran = ran_under(&ctrl_c, words, false, |_| {
            Box::new(move |tool, _| match tool {
                "copy" => vec![started()],
                _ => {
                    pressed.press();
                    vec![last.take().expect("asked once"), Heard::CtrlC]
                }
            })
        });
        assert_eq!(ran.end.code, 130, "{words:?}");
        assert!(ran.end.answer.is_some(), "what came in is still printed");
    }
}

/// Cmdr forgets a job that's taken out of the queue, so this is what Ctrl-C on a waiting one comes to.
#[test]
fn ctrl_c_on_a_job_still_in_the_queue_says_that_it_never_began() {
    let ran = ran(&COPY, false, |tool, _| match tool {
        "copy" => vec![started()],
        "operation_status" => vec![Heard::CtrlC, answered(&json!({ "state": "unknown" }), 6, None)],
        _ => vec![],
    });
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.end.err, ["Canceled before its turn came, so nothing happened."]);
}

/// `--timeout` ends a wait for the job's end. After Ctrl-C the command stays until the job has stopped.
#[test]
fn a_timeout_doesnt_cut_the_cancel_short() {
    let mut waits = 0;
    let ran = ran(
        &["copy", "/a", "/b", "--timeout", "0"],
        false,
        move |tool, _| match tool {
            "copy" => vec![started()],
            "operation_status" => {
                waits += 1;
                match waits {
                    1 => vec![
                        Heard::CtrlC,
                        answered(&json!({ "operationId": "op-1", "state": "running" }), 10, None),
                    ],
                    _ => vec![settled("cancelled", 9)],
                }
            }
            _ => vec![],
        },
    );
    assert_eq!(ran.asked_for("operation_status"), 2);
    assert_eq!(ran.end.answer.expect("the job's end")["state"], "settled");
    assert!(
        !ran.end.err.iter().any(|line| line.contains("goes on")),
        "{:?}",
        ran.end.err
    );
}

/// ❗ `cmdr extract a.zip b && rm a.zip`: the job knows nothing of what was left out before it began.
#[test]
fn a_job_that_began_without_all_of_it_never_ends_with_a_zero() {
    for (exit, code) in [(0, 9), (9, 9), (11, 11)] {
        let ran = ran(&["extract", "/a.zip", "/b"], false, move |tool, _| match tool {
            "extract_archive" => vec![answered(
                &json!({ "started": "extract", "operationId": "op-1", "archiveLinksLeftOut": 1 }),
                10,
                Some(json!({ "operationIds": ["op-1"], "exit": 9, "leftOut": "1 link wasn't extracted." })),
            )],
            _ => vec![settled("completed", exit)],
        });
        assert_eq!(ran.end.code, code);
        assert!(ran.err.contains("1 link wasn't extracted."), "{}", ran.err);
    }
}

/// Nothing is left to wait for: it stands still, and this command may not stop it.
#[test]
fn ctrl_c_that_cmdr_refuses_says_so_and_ends() {
    let mut waits = 0;
    let ran = ran(&COPY, false, move |tool, _| match tool {
        "copy" => vec![started()],
        "queue" => vec![Heard::Said(
            json!({ "error": { "code": -32602, "message": "Not from here." } }),
        )],
        _ => {
            waits += 1;
            let asks = json!({ "state": "running", "pendingQuestion": "conflict" });
            match waits {
                1 => vec![Heard::CtrlC, step(1)],
                _ => vec![answered(&asks, 10, None)],
            }
        }
    });
    assert_eq!(ran.end.code, 130);
    assert!(ran.err.contains("Not from here."), "{}", ran.err);
    assert!(ran.end.err[0].contains("goes on"), "{:?}", ran.end.err);
}

/// Somebody else's job, maybe a person's in the window: watching it is no reason to stop it.
#[test]
fn ctrl_c_on_a_job_this_command_only_watches_leaves_it_going() {
    let ran = ran(&["job", "op-1", "--wait"], false, |_, _| vec![Heard::CtrlC]);
    assert_eq!(ran.end.code, 130);
    assert_eq!(ran.asked_for("queue"), 0);
    assert!(ran.end.err[0].contains("goes on"), "{:?}", ran.end.err);
}

#[test]
fn a_watched_job_ends_with_its_own_code_and_an_unknown_one_isnt_there() {
    let forgotten = answered(&json!({ "operationId": "op-1", "state": "unknown" }), 6, None);
    let mut answers = vec![forgotten].into_iter();
    let plain = ran(&["job", "op-1", "--wait"], false, move |_, _| {
        vec![answers.next().expect("an answer")]
    });
    assert_eq!((plain.end.code, plain.end.plain), (6, None));
    assert!(plain.end.err[0].contains("no job op-1"), "{:?}", plain.end.err);

    let unknown = answered(&json!({ "operationId": "op-1", "state": "unknown" }), 6, None);
    for (last, code) in [(settled("completed", 0), 0), (settled("failed", 9), 9), (unknown, 6)] {
        let mut answers = vec![step(1), last].into_iter();
        let ran = ran(&["job", "op-1", "--wait", "--json"], false, move |tool, _| {
            assert_eq!(tool, "operation_status");
            vec![answers.next().expect("an answer")]
        });
        assert_eq!(ran.end.code, code);
    }
}

/// `cmdr cancel <id> && rm …`: its files are free only once it has stopped.
#[test]
fn cancel_waits_until_every_job_has_stopped() {
    let answer = json!({ "action": "cancel", "operationIds": ["op-1", "op-2"], "changed": ["op-1", "op-2"] });
    for (exit, code) in [(0, 0), (9, 9)] {
        let jobs = json!({ "operationIds": ["op-1", "op-2"], "exit": exit });
        let says = answer.clone();
        let mut paused_once = false;
        let ran = ran(&["cancel", "op-1", "op-2", "--json"], false, move |tool, arguments| {
            match (tool, arguments["operationId"].as_str()) {
                ("queue", _) => vec![answered(&says, 10, Some(jobs.clone()))],
                // It was paused, and says so until it has stopped.
                (_, Some("op-1")) if !paused_once => {
                    paused_once = true;
                    vec![answered(&json!({ "state": "paused" }), 10, None)]
                }
                (_, Some("op-1")) => vec![settled("cancelled", 9)],
                // It never began, so Cmdr has forgotten it.
                _ => vec![answered(&json!({ "state": "unknown" }), 6, None)],
            }
        });
        assert_eq!(ran.end.code, code);
        assert_eq!(ran.end.answer.as_ref(), Some(&answer), "its own answer, not a job's");
        assert_eq!(ran.asked_for("operation_status"), 3);
    }
    let jobs = json!({ "operationIds": ["op-1", "op-2"], "exit": 0 });
    let ran = ran(&["cancel", "op-1", "op-2"], false, move |tool, _| match tool {
        "queue" => vec![answered(&answer, 10, Some(jobs.clone()))],
        _ => vec![Heard::Gone],
    });
    assert_eq!(ran.end.code, 11, "one that may still write");
}

#[test]
fn json_lines_say_what_happens_as_it_happens() {
    let words = ["copy", "/a", "/b", "--jsonl"];
    let ran = ran(
        &words,
        true,
        copying(vec![vec![step(1)], vec![settled("completed", 0)]]),
    );
    let events = ran.events();
    let names: Vec<&str> = events.iter().filter_map(|event| event["event"].as_str()).collect();
    assert_eq!(names, ["started", "progress", "end"]);
    assert_eq!(events[0]["answer"]["operationId"], "op-1");
    assert_eq!(events[1]["operationId"], "op-1");
    assert_eq!(events[1]["state"], "running");
    assert_eq!(events[1]["progress"]["bytesDone"], 1);
    assert_eq!(events[2]["exit"], 0);
    assert_eq!(events[2]["answer"]["state"], "settled");
}

/// Only a terminal gets a line that changes, and what follows starts on an empty one.
#[test]
fn progress_is_one_live_line_on_a_terminal_and_nothing_elsewhere() {
    let steps = || copying(vec![vec![step(10)], vec![step(9)], vec![settled("failed", 9)]]);
    let piped = ran(&COPY, false, steps());
    assert!(
        !piped.err.contains("of 9 bytes") && !piped.err.contains('\r'),
        "{:?}",
        piped.err
    );
    let live = ran(&COPY, true, steps());
    let first = "cmdr: 0 of 1 file, 10 bytes of 9 bytes";
    let gone = " ".repeat(first.len());
    assert!(
        live.err.contains(&format!(
            "\r{first}\rcmdr: 0 of 1 file, 9 bytes of 9 bytes \r{gone}\rcmdr: Not all"
        )),
        "{:?}",
        live.err
    );
    // A person reads it in the answer, and once is enough.
    let plain = ran(&COPY[..3], false, steps());
    assert_eq!(plain.end.plain.as_deref(), Some("It couldn't finish."));
    assert!(!plain.err.contains("Not all"), "{:?}", plain.err);
}

/// A create asks nobody and answers at once; one outside a grant may take a person five minutes.
#[test]
fn stderr_says_that_a_person_may_be_deciding_only_while_no_answer_is_in() {
    let made = || answered(&json!({ "created": "folder" }), 0, None);
    let quick = ran(&["mkdir", "/a"], false, move |_, _| vec![made()]);
    assert_eq!((quick.err.as_str(), quick.end.code), ("", 0));

    let slow = ran_with(&["mkdir", "/a"], false, |say| {
        Box::new(move |_, _| {
            let say = say.clone();
            std::thread::spawn(move || {
                // allowed-test-sleep: the answer has to come after the quiet has been too long
                std::thread::sleep(Duration::from_millis(100));
                let Heard::Said(mut late) = made() else { unreachable!() };
                late["id"] = json!(2);
                let _ = say.send(Heard::Said(late));
            });
            vec![]
        })
    });
    assert_eq!(slow.end.code, 0);
    assert!(
        slow.err.starts_with("cmdr: still waiting. Cmdr may be asking"),
        "{}",
        slow.err
    );
}
