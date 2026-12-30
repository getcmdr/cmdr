//! When `cmdr mcp` can't reach Cmdr, it still speaks MCP: each request gets a JSON-RPC error
//! with the same shape a tool refusal has, a sentence plus a typed `data.refusal` to branch on, so
//! the agent can tell its person what to do. An exit with only a stderr line reads as "the server
//! crashed" in most clients.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::locate::Place;
use crate::reach::Unreachable;

/// JSON-RPC's internal error, the code a tool's `outcome`-style failures carry too.
const INTERNAL_ERROR: i64 = -32603;

/// Answer every request on `input` (newline-delimited JSON-RPC, MCP's stdio framing) until it
/// closes. Notifications and lines that aren't JSON get no answer, as JSON-RPC says.
pub(crate) fn answer_every_request(why: Unreachable, place: &Place, input: impl BufRead, mut output: impl Write) {
    for line in input.lines() {
        let Ok(line) = line else {
            return;
        };
        let Some(answer) = answer_for(why, place, &line) else {
            continue;
        };
        if writeln!(output, "{answer}").and_then(|()| output.flush()).is_err() {
            return;
        }
    }
}

/// The error for one line, or `None` for a notification or anything that isn't a request.
fn answer_for(why: Unreachable, place: &Place, line: &str) -> Option<Value> {
    let request: Value = serde_json::from_str(line).ok()?;
    let id = request
        .get("id")
        .filter(|id| id.is_string() || id.is_i64() || id.is_u64())?;
    request.get("method")?.as_str()?;
    Some(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": INTERNAL_ERROR,
            "message": why.message(place),
            "data": { "refusal": why.token() },
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nowhere() -> Place {
        Place {
            bundle: None,
            bundle_id_override: None,
            data_dir: None,
        }
    }

    #[test]
    fn each_request_gets_a_typed_error_and_nothing_else_does() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            "not json\n",
            r#"{"jsonrpc":"2.0","id":"two","method":"tools/list"}"#,
            "\n",
        );
        let mut output = Vec::new();
        answer_every_request(Unreachable::NotAccepting, &nowhere(), input.as_bytes(), &mut output);

        let answers: Vec<Value> = String::from_utf8(output)
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON"))
            .collect();
        assert_eq!(answers.len(), 2);
        assert_eq!(answers[0]["id"], json!(1));
        assert_eq!(answers[1]["id"], json!("two"));
        assert_eq!(answers[0]["error"]["code"], json!(INTERNAL_ERROR));
        assert_eq!(answers[0]["error"]["data"], json!({"refusal": "notAcceptingAgents"}));
    }

    #[test]
    fn a_null_or_float_id_isnt_a_request_to_answer() {
        assert_eq!(
            answer_for(Unreachable::DidNotStart, &nowhere(), r#"{"id":null,"method":"ping"}"#),
            None
        );
        assert_eq!(
            answer_for(Unreachable::DidNotStart, &nowhere(), r#"{"id":1.5,"method":"ping"}"#),
            None
        );
        assert_eq!(answer_for(Unreachable::DidNotStart, &nowhere(), r#"{"id":3}"#), None);
    }
}
