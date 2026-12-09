//! The Tauri-shaped `invoke` plumbing every command family shares: camelCase args into a
//! typed request, and an answer or a rejection back as JSON. A leaf, so `commands.rs`
//! (which dispatches to every family) and the families it dispatches to (`viewer.rs`,
//! `operations_host/commands/`) all lean on it without leaning back on `commands.rs`.

use cmdr_fs::app_path::{AppPathBuf, NotAnAppPath, PathFlavor};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// `args` as `T`, or the string Tauri rejects with when they don't parse.
pub(crate) fn parse<T: DeserializeOwned>(command: &str, args: Value) -> Result<T, Value> {
    serde_json::from_value(args).map_err(|e| Value::String(format!("invalid args for command `{command}`: {e}")))
}

/// A command's answer as JSON.
pub(crate) fn ok(answer: impl Serialize) -> Result<Value, Value> {
    serde_json::to_value(answer).map_err(|e| Value::String(e.to_string()))
}

/// A fallible command's result: its answer, or its serialized error as the rejection.
pub(crate) fn answer<T: Serialize, E: Serialize>(result: Result<T, E>) -> Result<Value, Value> {
    match result {
        Ok(answer) => ok(answer),
        Err(error) => Err(ok(error)?),
    }
}

/// `text`, a path the page or the volume spells (an arg, a `FileEntry.path`), as the app path it
/// names. The demo's volume is POSIX on every host, so it parses as POSIX even where the tests
/// run on Windows (where `from_wire` reads only drives). Normalized, as `Path`'s own compare read
/// it (`//`, `.`, a trailing `/`); a `..` or relative text is refused, which no pane spells.
/// An escape in the text is the address the volume's row spelled, read as is: the desktop's
/// `app_text::parse`, POSIX.
pub(crate) fn demo_path(text: &str) -> Result<AppPathBuf, NotAnAppPath> {
    AppPathBuf::parse(text, PathFlavor::Posix)
}

/// The runtime the engines' background work runs on (the viewer, the folder-size gather, Multi-Rename's media
/// reads, an operation log tree backfill): the page's event loop in the browser, the caller's tokio runtime in
/// native tests.
pub(crate) fn page_runtime() -> cmdr_fs::rt::Runtime {
    #[cfg(target_family = "wasm")]
    return cmdr_fs::rt::Runtime::default();
    #[cfg(not(target_family = "wasm"))]
    cmdr_fs::rt::Runtime::current()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With escapes live, an escape in the page's text is the address the volume's row spelled
    /// (here the byte `E9`), read as is, as the desktop's door reads it.
    #[test]
    fn an_escape_in_the_page_text_is_read_as_its_own_spelling() {
        let text = "/docs/caf\u{10FEE9}.txt";
        let path = demo_path(text).expect("a POSIX path");
        assert_eq!(
            path,
            AppPathBuf::parse(text, PathFlavor::Posix).expect("the escape reading")
        );
        assert_eq!(path.wire(), text);
    }
}
