//! One tool call over the agent socket, the way any MCP client makes one: `initialize`, then
//! `tools/call`. The same door as `cmdr mcp`, so the app's own gate, questions, and grants decide.

use std::io::{BufRead, BufReader, Read, Write};

use cmdr_cli::answer_code::{CAPABILITY, META_KEY};
use serde_json::{Value, json};

/// The MCP version `cmdr` speaks.
const PROTOCOL: &str = "2025-06-18";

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
    /// This Cmdr can't say how a verb ended, so it wasn't asked.
    TooOld,
    /// The call went out and no answer came, so nobody knows whether it ran.
    Unknown,
}

/// Runs `tool` with `params` over `connection`, and waits for its answer however long a person takes with
/// a question in Cmdr. `asked` runs as the call goes out.
pub(crate) fn call(
    connection: impl Read + Write,
    tool: &str,
    params: &Value,
    asked: impl FnOnce(),
) -> Result<Reply, NoReply> {
    let mut connection = BufReader::new(connection);
    let hello = json!({
        "jsonrpc": "2.0", "id": HELLO_ID, "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL,
            "capabilities": {},
            "clientInfo": { "name": "cmdr", "version": env!("CARGO_PKG_VERSION") },
        },
    });
    send(&mut connection, &hello).map_err(|_| NoReply::NotAsked)?;
    let welcome = answer_to(&mut connection, HELLO_ID).ok_or(NoReply::NotAsked)?;
    let info = welcome.get("result").ok_or(NoReply::NotAsked)?;
    if info["capabilities"]["experimental"].get(CAPABILITY).is_none() {
        return Err(NoReply::TooOld);
    }
    send(
        &mut connection,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .map_err(|_| NoReply::NotAsked)?;

    let ask = json!({
        "jsonrpc": "2.0", "id": CALL_ID, "method": "tools/call",
        "params": { "name": tool, "arguments": params },
    });
    asked();
    // Past here part of it may have arrived, so a broken connection says nothing about what ran.
    send(&mut connection, &ask).map_err(|_| NoReply::Unknown)?;
    let mut answer = answer_to(&mut connection, CALL_ID).ok_or(NoReply::Unknown)?;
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
fn send(connection: &mut BufReader<impl Read + Write>, message: &Value) -> std::io::Result<()> {
    let line = format!("{message}\n");
    let connection = connection.get_mut();
    connection.write_all(line.as_bytes())?;
    connection.flush()
}

/// The answer to request `id`, past any notification or request of Cmdr's own. `None` when the connection
/// ends first.
fn answer_to(connection: &mut BufReader<impl Read>, id: u64) -> Option<Value> {
    loop {
        let mut line = Vec::new();
        // A last line with no newline was cut off.
        if connection.read_until(b'\n', &mut line).ok()? == 0 || line.last() != Some(&b'\n') {
            return None;
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let is_an_answer = message.get("result").is_some() || message.get("error").is_some();
        if is_an_answer && message["id"].as_u64() == Some(id) {
            return Some(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Cursor};

    /// A Cmdr that has its lines ready, and keeps what it was sent. With no lines left the connection ends.
    struct Scripted {
        says: Cursor<Vec<u8>>,
        heard: Vec<u8>,
        /// How many messages it takes before the connection breaks.
        takes: usize,
    }

    impl Scripted {
        fn new(says: &[String]) -> Self {
            Self {
                says: Cursor::new(says.concat().into_bytes()),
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

    impl Read for &mut Scripted {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.says.read(buffer)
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
        call(cmdr, "trash_items", &json!({ "paths": ["/x"] }), || {})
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
