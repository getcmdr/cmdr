//! How each command was triggered, as counts: the `command_used` events.
//!
//! The main window's dispatch core reports every command that ran ([`record`], through the
//! `record_command_use` IPC): its registry id, the road it came in by ([`CommandTrigger`]), and,
//! for an MCP tool that said who asked, the [`CommandCaller`]. One event per command would be
//! hundreds an hour from a keyboard user, against a spool of 5,000 and 500 events a beat, so they're
//! counted instead:
//!
//! - In memory, [`record`] bumps a counter: no disk, no permission read, one lock.
//! - The heartbeat's tick (every five minutes) folds the counters into its persisted state
//!   ([`merge`]), so a quit or a crash costs at most one tick's counts.
//! - Just before a beat, [`spool`] turns the state's counts into one `command_used` event per
//!   (command, trigger, caller), with `count`, and empties them. The beat carries them if the spool
//!   append lands first, else the next one does; either way nothing is lost.
//!
//! An opted-out or suppressed install never persists or spools a count: the tick throws the
//! counters away ([`take`]), and an opt-out forgets the persisted ones too.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use crate::ignore_poison::IgnorePoison;

/// How a command was triggered: the main window's dispatch road, in the analytics vocabulary.
/// The frontend maps its `DispatchSource` onto it (`routes/(main)/command-usage.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CommandTrigger {
    /// The command's key, caught by the main window's keydown resolver.
    Keyboard,
    /// The menu bar. On macOS usually its shortcut too: the bar's accelerator fires before the
    /// webview sees the key, and the menu event can't say whether a key or a click sent it.
    MenuBar,
    /// A right-click menu's row.
    ContextMenu,
    /// A command palette row.
    Palette,
    /// The Dock menu (macOS) or the taskbar's jump list (Windows).
    Dock,
    /// An MCP tool: an outside client or Ask Cmdr ([`CommandCaller`] says which, where the tool did).
    Mcp,
    /// Another Cmdr window (the settings window's License section).
    OtherWindow,
    /// The mouse's back and forward side buttons.
    Mouse,
    /// The explorer's own controls: the function key bar, a pane's selection keys.
    Explorer,
}

impl CommandTrigger {
    /// The prop value, the serde name.
    fn token(self) -> &'static str {
        match self {
            Self::Keyboard => "keyboard",
            Self::MenuBar => "menu_bar",
            Self::ContextMenu => "context_menu",
            Self::Palette => "palette",
            Self::Dock => "dock",
            Self::Mcp => "mcp",
            Self::OtherWindow => "other_window",
            Self::Mouse => "mouse",
            Self::Explorer => "explorer",
        }
    }
}

/// Who asked through MCP, where the tool's event said (`crates/cmdr-tools/DETAILS.md` § Who's calling): the
/// same split as the operation log's `initiator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CommandCaller {
    /// An outside MCP client.
    AiClient,
    /// Ask Cmdr.
    Agent,
}

impl CommandCaller {
    fn token(self) -> &'static str {
        match self {
            Self::AiClient => "ai_client",
            Self::Agent => "agent",
        }
    }
}

/// What one count is of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CommandKey {
    command_id: String,
    trigger: CommandTrigger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    caller: Option<CommandCaller>,
}

/// One count, as the heartbeat's state file keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CommandCount {
    #[serde(flatten)]
    key: CommandKey,
    count: u64,
}

#[cfg(test)]
impl CommandCount {
    /// `n` keyboard runs of `command_id`, for the heartbeat's tests.
    pub(super) fn for_test(command_id: &str, n: u64) -> Self {
        Self {
            key: CommandKey {
                command_id: command_id.to_string(),
                trigger: CommandTrigger::Keyboard,
                caller: None,
            },
            count: n,
        }
    }
}

/// The counts since the last tick took them.
static TALLY: Mutex<Vec<CommandCount>> = Mutex::new(Vec::new());

/// The longest command id taken: the registry's are short (`selection.selectAll`), and anything
/// else isn't one.
const MAX_COMMAND_ID_LEN: usize = 64;

/// Whether `command_id` reads as a registry id: `[A-Za-z0-9.]`, 1 to 64 long. A registry id is
/// PII-free by construction; this keeps the IPC from carrying anything else into an event.
fn is_command_id(command_id: &str) -> bool {
    (1..=MAX_COMMAND_ID_LEN).contains(&command_id.len())
        && command_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

/// Counts one run of `command_id` from `trigger`. Cheap enough for every dispatch.
pub fn record(command_id: &str, trigger: CommandTrigger, caller: Option<CommandCaller>) {
    if !is_command_id(command_id) {
        log::debug!(target: "analytics", "Dropped a command use: not a registry command id");
        return;
    }
    let key = CommandKey {
        command_id: command_id.to_string(),
        trigger,
        caller,
    };
    add(&mut TALLY.lock_ignore_poison(), key, 1);
}

/// Takes the in-memory counts, leaving none.
pub(super) fn take() -> Vec<CommandCount> {
    std::mem::take(&mut *TALLY.lock_ignore_poison())
}

/// Folds `counts` into `into`, adding up the counts of the same key.
pub(super) fn merge(into: &mut Vec<CommandCount>, counts: Vec<CommandCount>) {
    for CommandCount { key, count } in counts {
        add(into, key, count);
    }
}

fn add(into: &mut Vec<CommandCount>, key: CommandKey, count: u64) {
    match into.iter_mut().find(|c| c.key == key) {
        Some(existing) => existing.count = existing.count.saturating_add(count),
        None => into.push(CommandCount { key, count }),
    }
}

/// Spools `counts` as `command_used` events and empties them.
pub(super) fn spool(counts: &mut Vec<CommandCount>) {
    for count in counts.drain(..) {
        super::events::capture("command_used", props(&count));
    }
}

/// One count's event props: `command_id`, `trigger`, `count`, and `caller` where known.
fn props(count: &CommandCount) -> serde_json::Value {
    let mut props = serde_json::json!({
        "command_id": count.key.command_id,
        "trigger": count.key.trigger.token(),
        "count": count.count,
    });
    if let Some(caller) = count.key.caller {
        props["caller"] = caller.token().into();
    }
    props
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(command_id: &str, trigger: CommandTrigger, caller: Option<CommandCaller>) -> CommandKey {
        CommandKey {
            command_id: command_id.to_string(),
            trigger,
            caller,
        }
    }

    fn count(command_id: &str, trigger: CommandTrigger, caller: Option<CommandCaller>, n: u64) -> CommandCount {
        CommandCount {
            key: key(command_id, trigger, caller),
            count: n,
        }
    }

    #[test]
    fn the_same_command_from_the_same_road_adds_up_and_another_road_counts_apart() {
        let mut counts = vec![count("file.copy", CommandTrigger::Keyboard, None, 2)];
        merge(
            &mut counts,
            vec![
                count("file.copy", CommandTrigger::Keyboard, None, 3),
                count("file.copy", CommandTrigger::ContextMenu, None, 1),
                count("file.copy", CommandTrigger::Mcp, Some(CommandCaller::Agent), 1),
                count("file.copy", CommandTrigger::Mcp, Some(CommandCaller::AiClient), 4),
            ],
        );
        assert_eq!(
            counts,
            vec![
                count("file.copy", CommandTrigger::Keyboard, None, 5),
                count("file.copy", CommandTrigger::ContextMenu, None, 1),
                count("file.copy", CommandTrigger::Mcp, Some(CommandCaller::Agent), 1),
                count("file.copy", CommandTrigger::Mcp, Some(CommandCaller::AiClient), 4),
            ]
        );
    }

    #[test]
    fn an_event_says_the_command_the_trigger_the_count_and_who_asked_where_known() {
        assert_eq!(
            props(&count(
                "file.delete",
                CommandTrigger::Mcp,
                Some(CommandCaller::AiClient),
                3
            )),
            json!({ "command_id": "file.delete", "trigger": "mcp", "caller": "ai_client", "count": 3 })
        );
        assert_eq!(
            props(&count("nav.goHome", CommandTrigger::MenuBar, None, 1)),
            json!({ "command_id": "nav.goHome", "trigger": "menu_bar", "count": 1 })
        );
    }

    /// The prop tokens are the serde names, so the IPC's words and the dashboard's are one set.
    #[test]
    fn the_tokens_are_the_wire_names() {
        for trigger in [
            CommandTrigger::Keyboard,
            CommandTrigger::MenuBar,
            CommandTrigger::ContextMenu,
            CommandTrigger::Palette,
            CommandTrigger::Dock,
            CommandTrigger::Mcp,
            CommandTrigger::OtherWindow,
            CommandTrigger::Mouse,
            CommandTrigger::Explorer,
        ] {
            assert_eq!(serde_json::to_value(trigger).unwrap(), json!(trigger.token()));
        }
        for caller in [CommandCaller::AiClient, CommandCaller::Agent] {
            assert_eq!(serde_json::to_value(caller).unwrap(), json!(caller.token()));
        }
    }

    #[test]
    fn only_a_registry_shaped_id_is_counted() {
        assert!(is_command_id("selection.selectAll"));
        assert!(!is_command_id(""));
        assert!(!is_command_id("/Users/test_user_1/notes.txt"));
        assert!(!is_command_id("a b"));
        assert!(!is_command_id(&"a".repeat(MAX_COMMAND_ID_LEN + 1)));
    }

    /// The heartbeat's state file keeps the counts between ticks and launches.
    #[test]
    fn counts_round_trip_through_the_state_file() {
        let counts = vec![
            count("file.copy", CommandTrigger::Dock, None, 7),
            count("file.move", CommandTrigger::Mcp, Some(CommandCaller::Agent), 1),
        ];
        let text = serde_json::to_string(&counts).unwrap();
        assert_eq!(serde_json::from_str::<Vec<CommandCount>>(&text).unwrap(), counts);
        assert!(!text.contains("caller\":null"), "{text}");
    }

    #[test]
    fn spooling_empties_the_counts() {
        let mut counts = vec![count("file.copy", CommandTrigger::Palette, None, 1)];
        spool(&mut counts);
        assert!(counts.is_empty());
    }
}
