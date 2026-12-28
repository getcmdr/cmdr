//! Which apps Cmdr can connect to, where each keeps its MCP config, and what an entry holds there.
//! Every fact here comes from the app's own docs: `DETAILS.md` § "What each app reads".

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::CmdrCommand;

/// An agent app whose config file this crate edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum App {
    /// The Claude desktop app.
    ClaudeDesktop,
    /// The ChatGPT desktop app, Codex CLI, and the Codex IDE extension, which share one file.
    ChatGptAndCodex,
    /// GitHub Copilot in VS Code and Copilot CLI, which share one file.
    GitHubCopilot,
    /// Cursor.
    Cursor,
}

/// The system a config path is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Os {
    /// macOS.
    MacOs,
    /// Windows.
    Windows,
    /// Linux.
    Linux,
}

/// The folders the config paths hang off. The caller reads them; this crate never looks at the
/// environment. An override that's empty counts as not set.
#[derive(Clone, Copy)]
pub struct Folders<'a> {
    /// The person's home folder.
    pub home: &'a Path,
    /// `XDG_CONFIG_HOME`, which moves Claude's file on Linux.
    pub xdg_config_home: Option<&'a Path>,
    /// `CODEX_HOME`, which replaces `~/.codex`.
    pub codex_home: Option<&'a Path>,
    /// `COPILOT_HOME`, which replaces `~/.copilot`.
    pub copilot_home: Option<&'a Path>,
}

/// How an app's file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    /// JSON and nothing more: the app can't be shown to read comments or trailing commas.
    PlainJson,
    /// JSON with comments and trailing commas.
    JsonWithComments,
    Toml,
}

impl App {
    /// Where `app` keeps its user-wide MCP config on `os`, or `None` where its docs don't settle
    /// it: Claude on Windows (`DETAILS.md`), and an override that isn't an absolute path, which
    /// the app would read against a folder only it knows.
    pub fn config_file(self, os: Os, folders: &Folders<'_>) -> Option<PathBuf> {
        let dir_or = |set: Option<&Path>, default: &str| match set.filter(|dir| !dir.as_os_str().is_empty()) {
            Some(dir) => dir.is_absolute().then(|| dir.to_path_buf()),
            None => Some(folders.home.join(default)),
        };
        match self {
            Self::ClaudeDesktop => {
                let config = match os {
                    Os::MacOs => folders.home.join("Library").join("Application Support"),
                    Os::Linux => dir_or(folders.xdg_config_home, ".config")?,
                    Os::Windows => return None,
                };
                Some(config.join("Claude").join("claude_desktop_config.json"))
            }
            Self::ChatGptAndCodex => Some(dir_or(folders.codex_home, ".codex")?.join("config.toml")),
            Self::GitHubCopilot => Some(dir_or(folders.copilot_home, ".copilot")?.join("mcp-config.json")),
            Self::Cursor => Some(folders.home.join(".cursor").join("mcp.json")),
        }
    }

    pub(crate) fn format(self) -> Format {
        match self {
            Self::ClaudeDesktop | Self::Cursor => Format::PlainJson,
            Self::GitHubCopilot => Format::JsonWithComments,
            Self::ChatGptAndCodex => Format::Toml,
        }
    }

    /// Cmdr's entry as this app documents one, its fields in the order they're written.
    pub(crate) fn entry(self, command: &CmdrCommand) -> Vec<(&'static str, Value)> {
        let command = ("command", json!(command.as_str()));
        let args = ("args", json!(CmdrCommand::ARGS));
        match self {
            Self::ClaudeDesktop | Self::ChatGptAndCodex => vec![command, args],
            Self::Cursor => vec![("type", json!("stdio")), command, args],
            Self::GitHubCopilot => vec![("type", json!("stdio")), command, args, ("tools", json!(["*"]))],
        }
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::testing::scratch_root;

    use super::*;

    fn absolute(name: &str) -> PathBuf {
        // `/x` has no drive, so Windows doesn't call it absolute.
        scratch_root().join(name)
    }

    #[test]
    fn each_app_has_its_documented_place() {
        let home = absolute("test_home");
        let folders = Folders {
            home: &home,
            xdg_config_home: None,
            codex_home: None,
            copilot_home: None,
        };
        for os in [Os::MacOs, Os::Windows, Os::Linux] {
            let at = |app: App| app.config_file(os, &folders);
            assert_eq!(at(App::ChatGptAndCodex), Some(home.join(".codex/config.toml")));
            assert_eq!(at(App::GitHubCopilot), Some(home.join(".copilot/mcp-config.json")));
            assert_eq!(at(App::Cursor), Some(home.join(".cursor/mcp.json")));
        }
        let claude = |os| App::ClaudeDesktop.config_file(os, &folders);
        assert_eq!(
            claude(Os::MacOs),
            Some(home.join("Library/Application Support/Claude/claude_desktop_config.json"))
        );
        assert_eq!(
            claude(Os::Linux),
            Some(home.join(".config/Claude/claude_desktop_config.json"))
        );
        assert_eq!(
            claude(Os::Windows),
            None,
            "the docs and the packaged app disagree there"
        );
    }

    #[test]
    fn an_override_replaces_its_folder_and_only_that_one() {
        let (home, other) = (absolute("test_home"), absolute("elsewhere"));
        let folders = Folders {
            home: &home,
            xdg_config_home: Some(&other),
            codex_home: Some(&other),
            copilot_home: Some(&other),
        };
        let at = |app: App, os| app.config_file(os, &folders);
        assert_eq!(at(App::ChatGptAndCodex, Os::MacOs), Some(other.join("config.toml")));
        assert_eq!(at(App::GitHubCopilot, Os::Windows), Some(other.join("mcp-config.json")));
        assert_eq!(at(App::Cursor, Os::Linux), Some(home.join(".cursor/mcp.json")));
        assert_eq!(
            at(App::ClaudeDesktop, Os::Linux),
            Some(other.join("Claude/claude_desktop_config.json"))
        );
        assert!(at(App::ClaudeDesktop, Os::MacOs).is_some_and(|path| path.starts_with(&home)));
    }

    #[test]
    fn an_empty_override_is_unset_and_a_relative_one_has_no_answer() {
        let home = absolute("test_home");
        let with = |codex_home| Folders {
            home: &home,
            xdg_config_home: None,
            codex_home: Some(codex_home),
            copilot_home: None,
        };
        let at = |folders| App::ChatGptAndCodex.config_file(Os::MacOs, &folders);
        assert_eq!(at(with(Path::new(""))), Some(home.join(".codex/config.toml")));
        assert_eq!(at(with(Path::new("somewhere"))), None);
    }
}
