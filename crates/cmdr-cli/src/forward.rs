//! Talks to Cmdr over the agent socket the way any MCP client does: `initialize`, then `tools/call`s. The
//! same door as `cmdr mcp`, so the app's own gate, questions, and grants decide.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use cmdr_cli::answer_code::{CAPABILITY, LEAVES_WITH_ITS_INPUT, META_KEY, SIZE_UNITS, WAIT_KEY};
use serde_json::{Value, json};

use crate::sizes::Units;

/// The MCP version `cmdr` speaks.
const PROTOCOL: &str = "2025-06-18";

/// How long Cmdr gets to answer `initialize`, which waits for no person and no disk. Past it Cmdr hangs.
pub(crate) const HELLO_LIMIT: Duration = Duration::from_secs(10);

const HELLO_ID: u64 = 1;

/// What reaches a command while it waits. One channel carries all of it, so a wait can end on time or on
/// Ctrl-C, which a read of a socket or a pipe can't.
#[derive(Debug, PartialEq)]
pub(crate) enum Heard {
    /// A message from Cmdr.
    Said(Value),
    /// The connection ended.
    Gone,
    /// Somebody wants the command to stop.
    CtrlC,
}

/// What came back.
#[derive(Debug, PartialEq)]
pub(crate) enum Reply {
    /// The tool answered.
    Answer {
        /// Its text.
        text: String,
        /// The exit code Cmdr reads it as.
        exit: Option<u8>,
        /// The jobs it left going, which a verb waits for.
        jobs: Option<Jobs>,
    },
    /// A refusal, or something broke.
    Refusal { code: i64, message: String, data: Value },
}

/// Jobs that go on after an answer (`answer_code::WAIT_KEY`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Jobs {
    pub(crate) ids: Vec<String>,
    /// What the command ends with once they're all over and nothing about them says otherwise. `None`: with
    /// the job's own code.
    pub(crate) exit: Option<u8>,
    /// What the call left out before the job began, as Cmdr says it.
    pub(crate) left_out: Option<String>,
}

/// Why nothing was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotAsked {
    /// The connection broke on the way in.
    Gone,
    /// Cmdr took the connection and never answered `initialize`.
    Silent,
    /// This Cmdr can't say how a verb ended.
    TooOld,
}

/// What a wait for an answer ended with.
#[derive(Debug, PartialEq)]
pub(crate) enum Next {
    /// The answer to the call with this number.
    Reply(u64, Reply),
    /// Cmdr read what [`Talk::take_back`] told it.
    TakenBack,
    /// The connection ended, so nobody knows what became of the calls still out.
    Gone,
    CtrlC,
    /// The time was up.
    Late,
}

/// Hands what Cmdr says on `connection` to `heard`, until the connection ends. On a thread of its own.
pub(crate) fn listen(connection: impl Read + Send + 'static, heard: Sender<Heard>) {
    std::thread::spawn(move || {
        let mut connection = BufReader::new(connection);
        loop {
            let mut line = Vec::new();
            // A last line with no newline was cut off.
            let read = connection.read_until(b'\n', &mut line);
            if read.unwrap_or(0) == 0 || line.last() != Some(&b'\n') {
                break;
            }
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if heard.send(Heard::Said(message)).is_err() {
                return;
            }
        }
        let _ = heard.send(Heard::Gone);
    });
}

/// A session with Cmdr, past its `initialize`.
pub(crate) struct Talk<W> {
    to_cmdr: W,
    heard: Receiver<Heard>,
    last_id: u64,
    /// The `ping` of a [`Self::take_back`].
    ping: Option<u64>,
    /// How the person's window writes a size.
    pub(crate) units: Units,
}

impl<W: Write> Talk<W> {
    /// Says hello. Cmdr gets `limit` to answer.
    pub(crate) fn begin(mut to_cmdr: W, heard: Receiver<Heard>, limit: Duration) -> Result<Self, NotAsked> {
        let hello = json!({
            "jsonrpc": "2.0", "id": HELLO_ID, "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL,
                "capabilities": { "experimental": { LEAVES_WITH_ITS_INPUT: {} } },
                "clientInfo": { "name": "cmdr", "version": env!("CARGO_PKG_VERSION") },
            },
        });
        send(&mut to_cmdr, &hello).map_err(|_| NotAsked::Gone)?;
        let mut talk = Self {
            to_cmdr,
            heard,
            last_id: HELLO_ID,
            ping: None,
            units: Units::default(),
        };
        // The limit is for all of it, so a Cmdr that keeps saying other things doesn't stretch it.
        let until = Instant::now() + limit;
        let welcome = loop {
            match talk.hear(Some(until)) {
                Ok(Heard::Said(message)) if answers(&message) == Some(HELLO_ID) => break message,
                // Ctrl-C ends the process by itself until something was asked for.
                Ok(Heard::Said(_) | Heard::CtrlC) => {}
                Ok(Heard::Gone) | Err(RecvTimeoutError::Disconnected) => return Err(NotAsked::Gone),
                Err(RecvTimeoutError::Timeout) => return Err(NotAsked::Silent),
            }
        };
        let info = welcome.get("result").ok_or(NotAsked::Gone)?;
        let Some(says) = info["capabilities"]["experimental"].get(CAPABILITY) else {
            return Err(NotAsked::TooOld);
        };
        talk.units = Units::from_setting(says[SIZE_UNITS].as_str());
        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        send(&mut talk.to_cmdr, &ready).map_err(|_| NotAsked::Gone)?;
        Ok(talk)
    }

    /// Asks for `tool` with `params`, and answers the call's number. An error says nothing about whether it
    /// ran, since part of the call may have arrived.
    pub(crate) fn ask(&mut self, tool: &str, params: &Value) -> std::io::Result<u64> {
        self.last_id += 1;
        let ask = json!({
            "jsonrpc": "2.0", "id": self.last_id, "method": "tools/call",
            "params": { "name": tool, "arguments": params },
        });
        send(&mut self.to_cmdr, &ask)?;
        Ok(self.last_id)
    }

    /// Tells Cmdr that nobody waits for call `asked` any more, which takes its question down. The end of the
    /// connection alone does that seconds later, and a yes in between would run what was stopped.
    ///
    /// ❗ Stay until [`Next::TakenBack`]: Cmdr looks at who sent a message as it reads it, and drops the
    /// message of a process that has ended by then. Cmdr reads in order, so its answer to a `ping` sent after
    /// the news says that the news was read.
    pub(crate) fn take_back(&mut self, asked: u64) -> std::io::Result<()> {
        let cancelled = json!({
            "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": asked },
        });
        send(&mut self.to_cmdr, &cancelled)?;
        self.last_id += 1;
        self.ping = Some(self.last_id);
        send(
            &mut self.to_cmdr,
            &json!({ "jsonrpc": "2.0", "id": self.last_id, "method": "ping" }),
        )
    }

    /// The next answer to any call, past Cmdr's own notifications and requests. ❗ With no `until` it waits as
    /// long as it takes, as it has to while a person may be deciding.
    pub(crate) fn next(&mut self, until: Option<Instant>) -> Next {
        loop {
            match self.hear(until) {
                Ok(Heard::Said(mut message)) => {
                    if let Some(id) = answers(&message) {
                        if self.ping == Some(id) {
                            return Next::TakenBack;
                        }
                        // An answer that isn't one is as good as none.
                        return reply_in(&mut message).map_or(Next::Gone, |reply| Next::Reply(id, reply));
                    }
                }
                Ok(Heard::CtrlC) => return Next::CtrlC,
                Ok(Heard::Gone) | Err(RecvTimeoutError::Disconnected) => return Next::Gone,
                Err(RecvTimeoutError::Timeout) => return Next::Late,
            }
        }
    }

    fn hear(&self, until: Option<Instant>) -> Result<Heard, RecvTimeoutError> {
        match until {
            Some(until) => self.heard.recv_timeout(until.saturating_duration_since(Instant::now())),
            None => self.heard.recv().map_err(|_| RecvTimeoutError::Disconnected),
        }
    }
}

/// MCP's stdio framing: one message a line. In one write, so it never leaves in halves.
fn send(to_cmdr: &mut impl Write, message: &Value) -> std::io::Result<()> {
    let line = format!("{message}\n");
    to_cmdr.write_all(line.as_bytes())?;
    to_cmdr.flush()
}

/// The number of the request `message` answers, if it answers one.
fn answers(message: &Value) -> Option<u64> {
    let is_an_answer = message.get("result").is_some() || message.get("error").is_some();
    message["id"].as_u64().filter(|_| is_an_answer)
}

fn reply_in(answer: &mut Value) -> Option<Reply> {
    if let Some(error) = answer.get_mut("error") {
        return Some(Reply::Refusal {
            code: error["code"].as_i64().unwrap_or_default(),
            message: error["message"].as_str().unwrap_or_default().to_string(),
            data: error["data"].take(),
        });
    }
    let result = &answer["result"];
    let code = |value: &Value| value.as_u64().and_then(|code| u8::try_from(code).ok());
    let jobs = &result["_meta"][WAIT_KEY];
    let ids = jobs["operationIds"].as_array().map(|ids| {
        let ids = ids.iter().filter_map(Value::as_str);
        ids.map(str::to_string).collect::<Vec<_>>()
    });
    Some(Reply::Answer {
        text: result["content"][0]["text"].as_str()?.to_string(),
        exit: code(&result["_meta"][META_KEY]),
        jobs: ids.filter(|ids| !ids.is_empty()).map(|ids| Jobs {
            ids,
            exit: code(&jobs["exit"]),
            left_out: jobs["leftOut"].as_str().map(str::to_string),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};
    use std::sync::mpsc;

    const CALL_ID: u64 = HELLO_ID + 1;

    /// A Cmdr that has its lines ready, and keeps what it was sent. With no lines left the connection ends.
    struct Scripted {
        says: Vec<u8>,
        heard: Vec<u8>,
        /// How many messages it takes before the connection breaks.
        takes: usize,
    }

    impl Scripted {
        fn new(says: &[String]) -> Self {
            Self {
                says: says.concat().into_bytes(),
                heard: Vec::new(),
                takes: usize::MAX,
            }
        }

        fn methods(&self) -> Vec<String> {
            String::from_utf8_lossy(&self.heard)
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).expect("JSON")["method"].to_string())
                .collect()
        }
    }

    impl Write for &mut Scripted {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.takes == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.takes -= 1;
            self.heard.extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn line(message: &Value) -> String {
        format!("{message}\n")
    }

    fn welcome() -> String {
        line(&json!({ "jsonrpc": "2.0", "id": HELLO_ID, "result": {
            "capabilities": { "experimental": { CAPABILITY: {} } },
        }}))
    }

    /// What one call ended with.
    #[derive(Debug, PartialEq)]
    enum Ended {
        NotAsked(NotAsked),
        /// The call went out and nothing came back.
        Unknown,
        Replied(Reply),
    }

    fn trash(cmdr: &mut Scripted) -> Ended {
        let (say, heard) = mpsc::channel();
        listen(Cursor::new(std::mem::take(&mut cmdr.says)), say);
        let mut talk = match Talk::begin(cmdr, heard, Duration::from_secs(60)) {
            Ok(talk) => talk,
            Err(why) => return Ended::NotAsked(why),
        };
        if talk.ask("trash", &json!({ "paths": ["/x"] })).is_err() {
            return Ended::Unknown;
        }
        match talk.next(None) {
            Next::Reply(CALL_ID, reply) => Ended::Replied(reply),
            Next::Gone => Ended::Unknown,
            other => panic!("{other:?}"),
        }
    }

    /// Cmdr's listener is up and nothing behind it answers. What else it says doesn't buy it time.
    #[test]
    fn a_cmdr_that_never_answers_the_hello_is_given_up_on_and_asked_for_nothing() {
        let (say, heard) = mpsc::channel();
        let other = json!({ "jsonrpc": "2.0", "method": "notifications/message" });
        say.send(Heard::Said(other)).expect("the other end is here");
        let mut cmdr = Scripted::new(&[]);
        let talk = Talk::begin(&mut cmdr, heard, Duration::ZERO);
        assert_eq!(talk.err(), Some(NotAsked::Silent));
        assert_eq!(cmdr.methods(), [r#""initialize""#]);
        // Up to here the connection was open.
        drop(say);
    }

    /// ❗ A person may take five minutes with a question, so an answer to the call is waited for past any
    /// limit the hello has.
    #[test]
    fn the_limit_ends_with_the_hello() {
        let (say, heard) = mpsc::channel();
        let welcome = serde_json::from_str(&welcome()).expect("JSON");
        say.send(Heard::Said(welcome)).expect("the other end is here");
        let mut cmdr = Scripted::new(&[]);
        let limit = Duration::from_millis(500);
        let begun = Instant::now();
        let mut talk = Talk::begin(&mut cmdr, heard, limit).expect("Cmdr answers the hello");
        let id = talk.ask("trash", &json!({})).expect("it's asked");
        std::thread::spawn(move || {
            // allowed-test-sleep: the answer has to come after the hello's limit
            std::thread::sleep(limit);
            let late = json!({ "id": CALL_ID, "result": { "content": [{ "text": "{}" }] } });
            let _ = say.send(Heard::Said(late));
        });
        assert!(matches!(talk.next(None), Next::Reply(replied, _) if replied == id));
        assert!(begun.elapsed() >= limit);
    }

    #[test]
    fn an_answer_comes_back_with_its_code() {
        let mut cmdr = Scripted::new(&[
            welcome(),
            line(&json!({ "jsonrpc": "2.0", "method": "notifications/message" })),
            line(&json!({ "jsonrpc": "2.0", "id": CALL_ID, "method": "ping" })),
            line(&json!({ "jsonrpc": "2.0", "id": CALL_ID, "result": {
                "content": [{ "type": "text", "text": "{}" }],
                "_meta": { META_KEY: 10, WAIT_KEY: { "operationIds": ["op-1"], "exit": null } },
            }})),
        ]);
        let reply = trash(&mut cmdr);
        assert_eq!(
            reply,
            Ended::Replied(Reply::Answer {
                text: "{}".to_string(),
                exit: Some(10),
                jobs: Some(Jobs {
                    ids: vec!["op-1".to_string()],
                    exit: None,
                    left_out: None,
                }),
            })
        );
        assert_eq!(
            cmdr.methods(),
            [r#""initialize""#, r#""notifications/initialized""#, r#""tools/call""#]
        );
    }

    /// An older Cmdr can't say whether a change was done, so it's never asked to make one.
    #[test]
    fn a_cmdr_that_sends_no_codes_is_never_asked() {
        let old = line(&json!({ "jsonrpc": "2.0", "id": HELLO_ID, "result": { "capabilities": { "tools": {} } } }));
        let mut cmdr = Scripted::new(&[old]);
        assert_eq!(trash(&mut cmdr), Ended::NotAsked(NotAsked::TooOld));
        assert_eq!(cmdr.methods(), [r#""initialize""#]);
    }

    #[test]
    fn a_connection_that_breaks_before_the_call_did_nothing_and_after_it_nobody_knows() {
        assert_eq!(trash(&mut Scripted::new(&[])), Ended::NotAsked(NotAsked::Gone));

        let half = r#"{"jsonrpc":"2.0","id":2,"result":{"content":[]}}"#.to_string();
        assert_eq!(trash(&mut Scripted::new(&[welcome(), half])), Ended::Unknown);

        for (takes, expected) in [
            (0, Ended::NotAsked(NotAsked::Gone)),
            (1, Ended::NotAsked(NotAsked::Gone)),
            (2, Ended::Unknown),
        ] {
            let mut cmdr = Scripted::new(&[welcome()]);
            cmdr.takes = takes;
            assert_eq!(trash(&mut cmdr), expected, "sent before the break: {takes}");
        }
    }
}
