//! Tool results as the in-app model reads them: the same facts in far fewer tokens.
//!
//! A tool answers JSON whose rows repeat every key and say each size and date twice. That JSON is a
//! contract: outside MCP clients get it, and `main.db` stores it for the rail's lines, previews,
//! evidence, repeats, and elision. So nothing here changes it. `chat/context.rs` calls [`compact`]
//! while it assembles a prompt, and only the prompt carries what comes back.
//!
//! What comes back is still ONE valid JSON document, with a list of rows turned into a table:
//!
//! ```json
//! {"readRows":"…how to read the tables…","location":{…},
//!  "children":{"columns":["name","sizeHuman","modifiedHuman"],
//!   "rows":[["a.zip","332.1 MiB","2026-12-20"],["old",null,"2026-12-19",{"isDirectory":true}]]}}
//! ```
//!
//! - **Why JSON arrays**: measured on a real 1,122-row run they cost what the tightest `a|b|c` rows
//!   cost (26 tokens a row against 47 for objects), and a file name can hold any character. Inside a
//!   JSON string a pipe, a quote, a tab, or a newline can't end a cell or start a row.
//! - **Names stay exact.** A string goes out as it came, in its own Unicode form. Characters that
//!   could LOOK like a new line or reorder the text around them (line separators, control and
//!   bidirectional characters) go out as `\u` escapes, which decode to the same name.
//! - **Nothing is dropped unsaid.** `null` in a cell is a value the tool didn't give, and a field few
//!   rows carry sits by name in an object at the row's end. A raw number leaves only when its spoken
//!   twin stays and the call can ask for it back with `exact: true`.
//! - **`find_copies`' three lists never lose their names.** What's safe to trash is read from
//!   `copies`, `sameFile`, and `maybeSameFile`, so they always sit by name in the row's last object,
//!   ❌ never as cells told apart by position, and one cut to [`table::MAX_NAMED_PLACES`] says how
//!   many it left out.
//! - **Pure**, so the same stored call and result give the same bytes in every round and after a
//!   reload: that's what keeps the provider's prompt cache valid. ❌ No clock, locale, or setting.
//! - **Anything else goes out as the full JSON**: a refusal, a miss, a stub, a tool not in
//!   [`shape_of`], an older stored shape without its rows, and any result a table wouldn't shorten.

mod table;
#[cfg(test)]
mod tests;

use serde_json::{Map, Value};

use crate::agent::llm::types::AgentToolCall;
use crate::tools::ToolId;

/// What the compactor knows about one tool's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// The key holding its rows. A result without it isn't the shape this renders.
    rows: &'static str,
    /// The tool takes `exact`, so its raw numbers may leave for their spoken twins. ❌ Never true
    /// for a tool whose schema lacks the parameter: the model would have no way back to them.
    takes_exact: bool,
}

/// The tools whose results are lists of files or operations. Others stay as they are.
fn shape_of(tool: &ToolId) -> Option<Shape> {
    let (rows, takes_exact) = match tool {
        ToolId::ListDir => ("children", true),
        ToolId::Search => ("entries", true),
        ToolId::OperationsList => ("operations", true),
        ToolId::FindCopies => ("results", false),
        ToolId::InspectFile => ("files", false),
        ToolId::ImageFacts => ("facts", false),
        _ => return None,
    };
    Some(Shape { rows, takes_exact })
}

/// How the tables read, once per result. Only the sentences the result needs.
const READ_ROWS: &str = "Rows list values in columns order; null: the tool gave no value; a last {}: more fields.";
const READ_EVERY_ROW: &str = " everyRow: true of all rows.";
const READ_FOLDERS: &str = " A path is folder + / + name.";
const READ_ROUNDED: &str = "exact: true gives exact sizes and times.";

/// `content`, the result of `call`, as the prompt should carry it, or `None` to send it as it is.
pub fn compact(call: &AgentToolCall, content: &Value) -> Option<Value> {
    let shape = shape_of(&call.tool)?;
    let fields = content.as_object()?;
    fields.get(shape.rows)?.as_array()?;

    let exact = call.arguments.get("exact") == Some(&Value::Bool(true));
    let mut writer = table::Writer {
        drop_raw: shape.takes_exact && !exact,
        in_row: false,
        used: table::Used::default(),
    };
    let body = writer.object(fields);
    let used = writer.used;

    let mut note = String::new();
    if used.table {
        note.push_str(READ_ROWS);
    }
    if used.every_row {
        note.push_str(READ_EVERY_ROW);
    }
    if used.folders {
        note.push_str(READ_FOLDERS);
    }
    if used.rounded {
        if !note.is_empty() {
            note.push(' ');
        }
        note.push_str(READ_ROUNDED);
    }
    let mut out = Map::new();
    if !note.is_empty() {
        out.insert("readRows".to_string(), Value::String(note));
    }
    out.extend(body);

    let text = table::escape_lookalikes(&Value::Object(out).to_string());
    (text.len() < content.to_string().len()).then_some(Value::String(text))
}
