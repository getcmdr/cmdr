//! One tool call over the agent socket, the way any MCP client makes one: `initialize`, then
//! `tools/call`. The same door as `cmdr mcp`, so the app's own gate, questions, and grants decide.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use cmdr_cli::answer_code::{CAPABILITY, META_KEY};
use serde_json::{Value, json};

/// The MCP version `cmdr` speaks.
const PROTOCOL: &str = "2025-06-18";

/// How long Cmdr gets to answer `initialize`, which waits for no person and no disk. Past it Cmdr hangs.
pub(crate) const HELLO_LIMIT: Duration = Duration::from_secs(10);

const HELLO_ID: u64 = 1;
const CALL_ID: u64 = 2;

/// What came back.
#[derive(Debug, PartialEq)]
pub(crate) enum Reply {
    /// The tool answered: its text, and the exit code Cmdr reads it as.
    Answer { text: String, exit: Option<u8> },
    /// A refusal, or something broke.
    Refusal { code: i64, message: String, data: Value },
}

/// Why nothing did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoReply {
    /// The connection broke before the call went out, so nothing happened.
    NotAsked,
    /// Cmdr took the connection and never answered `initialize`, so it wasn't asked for anything.
    Silent,
    /// This Cmdr can't say how a verb ended, so it wasn't asked.
    TooOld,
    /// The call went out and no answer came, so nobody knows whether it ran.
    Unknown,
}

/// What Cmdr says on `connection`, a message each, until the connection ends. A thread of its own reads it,
/// since a wait on a channel can end on time and a read of a socket or a pipe can't.
pub(crate) fn listen(connection: impl Read + Send + 'static) -> Receiver<Value> {
    let (say, said) = mpsc::channel();
    std::thread::spawn(move || {
        let mut connection = BufReader::new(connection);
        loop {
            let mut line = Vec::new();
            // A last line with no newline was cut off.
            let read = connection.read_until(b'\n', &mut line);
            if read.unwrap_or(0) == 0 || line.last() != Some(&b'\n') {
                return;
            }
            let Ok(message) = serde_json::from_slice::<Value>(&line) else {
                continue;
            };
            if say.send(message).is_err() {
                return;
            }
        }
    });
    said
}

/// Runs `tool` with `params`: `said` is what Cmdr says ([`listen`]), and `to_cmdr` is where to write. Cmdr
/// gets `hello_limit` to answer `initialize`. ❗ The call itself has no limit, however long a person takes
/// with a question in Cmdr. `asked` runs as it goes out.
pub(crate) fn call(
    said: &Receiver<Value>,
    mut to_cmdr: impl Write,
    hello_limit: Duration,
    tool: &str,
    params: &Value,
    asked: impl FnOnce(),
) -> Result<Reply, NoReply> {
    let hello = json!({
        "jsonrpc": "2.0", "id": HELLO_ID, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "cmdr", "version": env!("CARGO_PKG_VERSION") },
        },
    });
    send(&mut to_cmdr, &hello).map_err(|_| NoReply::NotAsked)?;
    let welcome = answer_to(said, HELLO_ID, Some(hello_limit)).map_err(|why| match why {
        RecvTimeoutError::Timeout => NoReply::Silent,
        RecvTimeoutError::Disconnected => NoReply::NotAsked,
    })?;
    let info = welcome.get("result").ok_or(NoReply::NotAsked)?;
    if info["capabilities"]["experimental"].get(CAPABILITY).is_none() {
        return Err(NoReply::TooOld);
    }
    send(
        &mut to_cmdr,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .map_err(|_| NoReply::NotAsked)?;

    let ask = json!({
        "jsonrpc": "2.0", "id": CALL_ID, "method": "tools/call",
        "params": { "name": tool, "arguments": params },
    });
    asked();
    // Past here part of it may have arrived, so a broken connection says nothing about what ran.
    send(&mut to_cmdr, &ask).map_err(|_| NoReply::Unknown)?;
    let mut answer = answer_to(said, CALL_ID, None).map_err(|_| NoReply::Unknown)?;
    if let Some(error) = answer.get_mut("error") {
        return Ok(Reply::Refusal {
            code: error["code"].as_i64().unwrap_or_default(),
            message: error["message"].as_str().unwrap_or_default().to_string(),
            data: error["data"].take(),
        });
    }
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().ok_or(NoReply::Unknown)?;
    Ok(Reply::Answer {
        text: text.to_string(),
        exit: result["_meta"][META_KEY]
            .as_u64()
            .and_then(|code| u8::try_from(code).ok()),
    })
}

/// MCP's stdio framing: one message a line. In one write, so it never leaves in halves.
fn send(to_cmdr: &mut impl Write, message: &Value) -> std::io::Result<()> {
    let line = format!("{message}\n");
    to_cmdr.write_all(line.as_bytes())?;
    to_cmdr.flush()
}

/// The answer to request `id`, past any notification or request of Cmdr's own. The limit is for all of it,
/// so a Cmdr that keeps saying other things doesn't stretch it.
fn answer_to(said: &Receiver<Value>, id: u64, limit: Option<Duration>) -> Result<Value, RecvTimeoutError> {
    let until = limit.map(|limit| Instant::now() + limit);
    loop {
        let message = match until {
            Some(until) => said.recv_timeout(until.saturating_duration_since(Instant::now()))?,
            None => said.recv().map_err(|_| RecvTimeoutError::Disconnected)?,
        };
        let is_an_answer = message.get("result").is_some() || message.get("error").is_some();
        if is_an_answer && message["id"].as_u64() == Some(id) {
            return Ok(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};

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

    fn trash(cmdr: &mut Scripted) -> Result<Reply, NoReply> {
        let said = listen(Cursor::new(std::mem::take(&mut cmdr.says)));
        let params = json!({ "paths": ["/x"] });
        call(&said, cmdr, Duration::from_secs(60), "trash_items", &params, || {})
    }

    /// Cmdr's listener is up and nothing behind it answers. What else it says doesn't buy it time.
    #[test]
    fn a_cmdr_that_never_answers_the_hello_is_given_up_on_and_asked_for_nothing() {
        let (say, said) = mpsc::channel();
        say.send(json!({ "jsonrpc": "2.0", "method": "notifications/message" }))
            .expect("the other end is here");
        let mut cmdr = Scripted::new(&[]);
        let reply = call(&said, &mut cmdr, Duration::ZERO, "trash_items", &json!({}), || {
            panic!("it's never asked");
        });
        assert_eq!(reply, Err(NoReply::Silent));
        assert_eq!(cmdr.methods(), [r#""initialize""#]);
        // Up to here the connection was open.
        drop(say);
    }

    /// ❗ A person may take five minutes with a question, so an answer to the call is waited for past any
    /// limit the hello has.
    #[test]
    fn the_limit_ends_with_the_hello() {
        let (say, said) = mpsc::channel();
        let welcome = serde_json::from_str(&welcome()).expect("JSON");
        say.send(welcome).expect("the other end is here");
        let mut cmdr = Scripted::new(&[]);
        let limit = Duration::from_millis(500);
        let begun = Instant::now();
        let reply = call(&said, &mut cmdr, limit, "trash_items", &json!({}), || {
            std::thread::spawn(move || {
                // allowed-test-sleep: the answer has to come after the hello's limit
                std::thread::sleep(limit);
                let _ = say.send(json!({ "id": CALL_ID, "result": { "content": [{ "text": "{}" }] } }));
            });
        });
        assert!(matches!(reply, Ok(Reply::Answer { .. })), "{reply:?}");
        assert!(begun.elapsed() >= limit);
    }

    #[test]
    fn an_answer_comes_back_with_its_code() {
        let mut cmdr = Scripted::new(&[
            welcome(),
            line(&json!({ "jsonrpc": "2.0", "method": "notifications/message" })),
            line(&json!({ "jsonrpc": "2.0", "id": CALL_ID, "method": "ping" })),
            line(&json!({ "jsonrpc": "2.0", "id": CALL_ID, "result": {
                "content": [{ "type": "text", "text": "{}" }], "_meta": { META_KEY: 10 },
            }})),
        ]);
        let reply = trash(&mut cmdr);
        assert_eq!(
            reply,
            Ok(Reply::Answer {
                text: "{}".to_string(),
                exit: Some(10)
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
        assert_eq!(trash(&mut cmdr), Err(NoReply::TooOld));
        assert_eq!(cmdr.methods(), [r#""initialize""#]);
    }

    #[test]
    fn a_connection_that_breaks_before_the_call_did_nothing_and_after_it_nobody_knows() {
        assert_eq!(trash(&mut Scripted::new(&[])), Err(NoReply::NotAsked));

        let half = r#"{"jsonrpc":"2.0","id":2,"result":{"content":[]}}"#.to_string();
        assert_eq!(trash(&mut Scripted::new(&[welcome(), half])), Err(NoReply::Unknown));

        for (takes, expected) in [(0, NoReply::NotAsked), (1, NoReply::NotAsked), (2, NoReply::Unknown)] {
            let mut cmdr = Scripted::new(&[welcome()]);
            cmdr.takes = takes;
            assert_eq!(trash(&mut cmdr), Err(expected), "sent before the break: {takes}");
        }
    }
}
