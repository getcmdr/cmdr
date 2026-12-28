//! What an app starts to reach Cmdr, and what to run so Claude Code adds it.

use std::fmt;
use std::path::Path;

use cmdr_fs::log_private::LogPrivate;
use serde_json::json;

/// The name of Cmdr's entry in every app.
pub(crate) const ENTRY_NAME: &str = "cmdr";

/// The `cmdr` program an app starts, by a full path every app reads as written: a desktop app
/// doesn't have the shell's `PATH`.
#[derive(Clone, PartialEq, Eq)]
pub struct CmdrCommand(String);

/// Why a path can't go into a config as the program to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CommandPathProblem {
    /// It isn't absolute, so it would mean something else in another app.
    #[error("the command path is not absolute")]
    NotAbsolute,
    /// It isn't Unicode, which JSON and TOML can't hold.
    #[error("the command path is not Unicode")]
    NotUnicode,
    /// It holds a `$`. Copilot, Cursor, and Claude Code read `$NAME` or `${NAME}` in a command as
    /// a variable, and none documents a way to write the character itself.
    #[error("the command path holds a `$`, which apps expand")]
    HoldsDollar,
}

impl CmdrCommand {
    /// What `cmdr` is started with, to speak MCP.
    pub(crate) const ARGS: [&'static str; 1] = ["mcp"];

    /// The `cmdr` program at `path`.
    pub fn new(path: &Path) -> Result<Self, CommandPathProblem> {
        let text = path.to_str().ok_or(CommandPathProblem::NotUnicode)?;
        if !path.is_absolute() {
            Err(CommandPathProblem::NotAbsolute)
        } else if text.contains('$') {
            Err(CommandPathProblem::HoldsDollar)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for CmdrCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("CmdrCommand")
            .field(&LogPrivate::file_path(&self.0))
            .finish()
    }
}

/// A run of Claude Code's own command line that edits its user-wide config. ❗ Data only: the
/// caller finds `claude`, runs it, and reads its exit code. `DETAILS.md` § "Claude Code" has what
/// that takes, Windows' `claude.cmd` included.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaudeCodeCommand {
    /// The program, by the name its installers give it.
    pub program: &'static str,
    /// Its arguments, each one whole: no shell is meant to read them.
    pub args: Vec<String>,
}

impl ClaudeCodeCommand {
    /// Adds Cmdr for every project of this person.
    pub fn add(command: &CmdrCommand) -> Self {
        let entry = json!({ "type": "stdio", "command": command.as_str(), "args": CmdrCommand::ARGS });
        Self::with(&["mcp", "add-json", "--scope", "user", ENTRY_NAME, &entry.to_string()])
    }

    /// Removes it again, whatever the entry holds.
    pub fn remove() -> Self {
        Self::with(&["mcp", "remove", ENTRY_NAME, "--scope", "user"])
    }

    fn with(args: &[&str]) -> Self {
        Self {
            program: "claude",
            args: args.iter().map(ToString::to_string).collect(),
        }
    }
}

impl fmt::Debug for ClaudeCodeCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The JSON argument holds a path.
        f.debug_struct("ClaudeCodeCommand")
            .field("program", &self.program)
            .field("args", &self.args.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::testing::scratch_root;

    use super::*;

    #[test]
    fn claude_code_gets_the_entry_as_one_json_argument() {
        let path = scratch_root().join("a \"b\" 'c' folder").join("cmdr");
        let command = ClaudeCodeCommand::add(&CmdrCommand::new(&path).unwrap());
        assert_eq!(command.program, "claude");
        assert_eq!(command.args[..5], ["mcp", "add-json", "--scope", "user", "cmdr"]);
        assert_eq!(command.args.len(), 6);
        let entry: serde_json::Value = serde_json::from_str(&command.args[5]).unwrap();
        assert_eq!(
            entry,
            json!({ "type": "stdio", "command": path.to_str().unwrap(), "args": ["mcp"] })
        );
    }

    #[test]
    fn claude_code_removes_it_from_the_same_scope() {
        let command = ClaudeCodeCommand::remove();
        assert_eq!(command.program, "claude");
        assert_eq!(command.args, ["mcp", "remove", "cmdr", "--scope", "user"]);
    }

    #[test]
    fn a_path_an_app_would_read_differently_is_refused() {
        let new = |path: &Path| CmdrCommand::new(path).unwrap_err();
        assert_eq!(new(Path::new("cmdr")), CommandPathProblem::NotAbsolute);
        let dollar = scratch_root().join("$HOME").join("cmdr");
        assert_eq!(new(&dollar), CommandPathProblem::HoldsDollar);
    }

    #[test]
    fn debug_text_marks_the_path_as_private() {
        let command = CmdrCommand::new(&scratch_root().join("cmdr")).unwrap();
        assert!(format!("{command:?}").contains(&LogPrivate::file_path(&command.0).to_string()));
        assert!(!format!("{:?}", ClaudeCodeCommand::add(&command)).contains("command"));
    }
}
