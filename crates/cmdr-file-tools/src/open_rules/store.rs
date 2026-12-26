//! The rules file: `open-with-rules.json` in the app data dir, `{ "version": 2, "rules": [...] }`.
//!
//! Version 1 had one `app` per rule, which is version 2's `open`. Such a file reads up in memory
//! with every rule kept, and is written as version 2 by the next change, never by the read.
//!
//! Read on first use, not at startup: most sessions never open a file with Enter before Settings
//! does, and the read is one small local file. Cached after that, and every change is one locked
//! step that writes temp+rename through the app's `state_files`, so a file that won't read is set
//! aside (and the person told once), never saved over.
//!
//! One lock for the cache and the write: an edit's write can't land after a later edit's, and a
//! write is rare and tiny, so an Enter waiting on one waits milliseconds.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use super::rules::tidy_loaded;
use super::{OpenRule, OpenRuleRefusal, RuleApp, RuleRole};
use crate::state_files::{StateFiles, WriteRefusal};
use cmdr_fs::ignore_poison::IgnorePoison;

/// The rules' file, in the data folder.
pub const FILENAME: &str = "open-with-rules.json";
const LOG_TARGET: &str = "open_rules";

/// The format the file is written in. A file with a version this one can't read (a newer Cmdr's)
/// is set aside, like any that won't read.
const VERSION: u32 = 2;

/// On-disk shape. Generic over the list so a write can serialize a borrowed slice.
#[derive(Serialize, Deserialize)]
struct Envelope<L> {
    version: u32,
    #[serde(default)]
    rules: L,
}

/// The one field every version has, read first to know which shape the rest is.
#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

/// A version 1 rule: one app, for opening.
#[derive(Deserialize)]
struct RuleV1 {
    extensions: Vec<String>,
    app: RuleApp,
}

impl From<RuleV1> for OpenRule {
    fn from(rule: RuleV1) -> Self {
        Self {
            extensions: rule.extensions,
            open: Some(rule.app),
            view: None,
            edit: None,
        }
    }
}

/// The rules in a file's bytes, whichever version wrote them, or why they don't read.
fn parse(bytes: &[u8]) -> Result<Vec<OpenRule>, String> {
    let parse_error = |e: serde_json::Error| e.to_string();
    let VersionOnly { version } = serde_json::from_slice(bytes).map_err(parse_error)?;
    match version {
        1 => {
            let envelope: Envelope<Vec<RuleV1>> = serde_json::from_slice(bytes).map_err(parse_error)?;
            Ok(envelope.rules.into_iter().map(OpenRule::from).collect())
        }
        VERSION => {
            let envelope: Envelope<Vec<OpenRule>> = serde_json::from_slice(bytes).map_err(parse_error)?;
            Ok(envelope.rules)
        }
        other => Err(format!("version {other}, expected {VERSION} or older")),
    }
}

/// The rules. Pointed at its file at startup (`attach_at`), read on first use.
pub static OPEN_RULES: RuleStore = RuleStore::new();

/// What an edit did: the list after, and whether it changed (and so was written).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The list after the edit.
    pub rules: Vec<OpenRule>,
    /// Whether the edit changed anything.
    pub changed: bool,
}

/// Declared once as [`OPEN_RULES`]; tests make their own.
pub struct RuleStore {
    state: Mutex<State>,
}

struct State {
    /// Where the file lives, and how it's read and written. `None` before startup attached it (and
    /// in tests that don't): the list then lives in memory only, starting empty.
    file: Option<(PathBuf, StateFiles)>,
    /// `None` until the first read.
    rules: Option<Vec<OpenRule>>,
}

impl State {
    fn rules(&mut self) -> &mut Vec<OpenRule> {
        let file = self.file.as_ref();
        self.rules
            .get_or_insert_with(|| file.map(|(path, files)| read(path, *files)).unwrap_or_default())
    }
}

impl Default for RuleStore {
    fn default() -> Self {
        Self::new()
    }
}

impl RuleStore {
    /// A store with no file yet: empty, and in memory only.
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                file: None,
                rules: None,
            }),
        }
    }

    /// Points the store at its file, and at how the app reads and writes it. The next use reads it.
    pub fn attach_at(&self, path: PathBuf, files: StateFiles) {
        let mut state = self.state.lock_ignore_poison();
        state.file = Some((path, files));
        state.rules = None;
    }

    /// Every rule, in list order.
    pub fn rules(&self) -> Vec<OpenRule> {
        self.state.lock_ignore_poison().rules().clone()
    }

    /// The app the rules name for a file with this extension key (`open_with::extension_cache_key`)
    /// and `role` (`rules::app_for_extension`).
    pub fn app_for_extension(&self, extension_key: &str, role: RuleRole) -> Option<RuleApp> {
        let mut state = self.state.lock_ignore_poison();
        super::rules::app_for_extension(state.rules(), extension_key, role).cloned()
    }

    /// Runs `change` on the list as ONE locked step. A refusal changes nothing; a change that
    /// leaves the list as it was writes nothing.
    pub fn edit(
        &self,
        op: &str,
        change: impl FnOnce(&mut Vec<OpenRule>) -> Result<(), OpenRuleRefusal>,
    ) -> Result<Edited, OpenRuleRefusal> {
        let mut state = self.state.lock_ignore_poison();
        let mut next = state.rules().clone();
        change(&mut next)?;
        let changed = next != *state.rules();
        if changed {
            if let Some((path, files)) = state.file.as_ref()
                && let Err(e) = write(path, *files, &next)
            {
                log::warn!(target: LOG_TARGET, "Couldn't write the open rules after {op}: {e}");
            }
            state.rules = Some(next.clone());
        }
        Ok(Edited { rules: next, changed })
    }
}

/// Reads the list at `path`. No file is no rules. A file that won't read or parse, or carries a
/// version from a newer Cmdr, is set aside and the list starts empty: the person's rules are in the copy.
/// A rule that reads but breaks the list's invariant is tidied here, with a log line.
fn read(path: &Path, files: StateFiles) -> Vec<OpenRule> {
    let tmp = path.with_extension("json.tmp");
    if tmp.exists() {
        // A killed write's leftover, so it can't shadow a later one.
        let _ = std::fs::remove_file(&tmp);
    }
    match files.load(path, parse) {
        Some(rules) => {
            let (rules, dropped) = tidy_loaded(rules);
            if dropped > 0 {
                log::warn!(
                    target: LOG_TARGET,
                    "Dropped {dropped} open-rule entries that weren't plain extensions, repeated one, left a rule empty, or named no app"
                );
            }
            rules
        }
        None => Vec::new(),
    }
}

fn write(path: &Path, files: StateFiles, rules: &[OpenRule]) -> Result<(), WriteRefusal> {
    let envelope = Envelope {
        version: VERSION,
        rules,
    };
    let json = serde_json::to_string_pretty(&envelope).map_err(std::io::Error::other)?;
    (files.write)(path, &json)
}
