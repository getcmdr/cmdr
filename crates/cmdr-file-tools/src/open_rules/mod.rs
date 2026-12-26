//! Cmdr's own "open with this app" rules (#729): a list of extension → apps rules, each with an
//! optional app for Open, View, and Edit ([`RuleRole`](crate::open_rules::RuleRole)).
//! Enter, double-click, and MCP's `open_under_cursor` follow the Open app before asking
//! LaunchServices, "View in app" the View app, and F4 the Edit app, whatever the system's own
//! default is. Total Commander's "internal associations", and Finder's "Change All…" without
//! touching the system's setting.
//!
//! - `rules.rs`: the pure list rules (normalizing extensions, save, remove, "always open .ext
//!   with", the one lookup per role), tested on every OS.
//! - `store.rs`: `open-with-rules.json` in the app data dir, read lazily through the app's
//!   `state_files`, an older version read up in memory, cached, written temp+rename.
//! - `host.rs`: what the app asks: the rule for a file, the views Settings shows, a change (the app
//!   hands in whom to tell), and the app chooser.
//! - `platform/`: each OS's answers. macOS finds a rule's app (bundle id, else saved path,
//!   `platform/resolve.rs`) through LaunchServices; Linux offers no rules, and Windows is #729's
//!   O4, so both find no app and list none (`openWithRules` is off there).
//!
//! `file_system/DETAILS.md` § "Open rules" has the decisions.

pub mod host;
pub mod platform;
pub mod rules;
pub mod store;

#[cfg(test)]
mod host_test;
#[cfg(test)]
mod rules_test;
#[cfg(test)]
mod store_test;
#[cfg(test)]
mod test_rules;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use store::OPEN_RULES;

// The macOS context menu's "Cmdr rule for .ext files" is the only caller outside tests, so off macOS
// nothing else names it.
type SetForExtension = fn(&mut Vec<OpenRule>, &str, Option<RuleApp>) -> Result<(), OpenRuleRefusal>;
const _: SetForExtension = rules::set_for_extension;

/// What a rule's app is for: the three ways a person asks for a file in another app.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RuleRole {
    /// Enter, double-click, the context menu's Open, and MCP's `open_under_cursor`.
    Open,
    /// "View in app" (⌥F3).
    View,
    /// F4, and everything else that opens a file in the text editor.
    Edit,
}

/// One rule: the apps these extensions open, view, and edit in. At least one is set, and a role
/// without one goes where it would with no rule ([`OpenRule::app`] is how Rust asks for one).
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRule {
    /// Lowercase, no leading dot, deduplicated, non-empty, in the order the person typed them
    /// (`open_with::extension_cache_key`'s form, so a file's key matches as is).
    pub extensions: Vec<String>,
    /// Enter, double-click, and everything else that opens a file. `None`: its default app.
    pub open: Option<RuleApp>,
    /// "View in app" (⌥F3). `None`: the same as Open.
    pub view: Option<RuleApp>,
    /// F4. `None`: the app in "Edit files in" (`behavior.textEditorApp`).
    pub edit: Option<RuleApp>,
}

impl OpenRule {
    /// The app this rule names for `role`, or `None`: for that role, the rule isn't there.
    pub fn app(&self, role: RuleRole) -> Option<&RuleApp> {
        match role {
            RuleRole::Open => self.open.as_ref(),
            RuleRole::View => self.view.as_ref(),
            RuleRole::Edit => self.edit.as_ref(),
        }
    }

    /// Whether the rule names no app at all, which no kept rule does.
    pub(crate) fn has_no_app(&self) -> bool {
        self.open.is_none() && self.view.is_none() && self.edit.is_none()
    }
}

/// The app a rule names. macOS: the bundle id first, the path as the fallback.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleApp {
    /// `None` for a bundle without one, which then only the path finds.
    pub bundle_id: Option<String>,
    /// Absolute `.app` path when picked: the fallback, and what the name came from. Native, as
    /// the open panel or LaunchServices handed it over.
    pub path: PathBuf,
    /// The name Finder shows, as it was when picked: what a toast calls the app once it's gone.
    pub display_name: String,
}

/// A rule as Settings shows it: the rule plus where each of its apps is now, `None` exactly where
/// the rule has no app for that role.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRuleView {
    pub rule: OpenRule,
    pub open: Option<RuleAppPlace>,
    pub view: Option<RuleAppPlace>,
    pub edit: Option<RuleAppPlace>,
}

/// Where one of a rule's apps is now.
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RuleAppPlace {
    /// The app's current path, or `None` when neither the bundle id nor the saved path finds it.
    pub resolved_path: Option<PathBuf>,
    /// The app's icon as a WebP data URL, when it's found and has one.
    pub icon: Option<String>,
}

/// An app that opens every extension asked about, for the Settings editor's app chooser. `app`
/// goes into an `OpenRule` as is, for any of its roles.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, Deserialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenRuleAppChoice {
    pub app: RuleApp,
    /// WebP data URL, when the bundle has a readable icon.
    pub icon: Option<String>,
    /// Whether macOS opens every one of those extensions in this app by default.
    pub is_default: bool,
}

/// Why changing the rules was refused. Nothing is written.
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
#[derive(Clone, Debug, Serialize, specta::Type, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OpenRuleRefusal {
    /// The rule has no extensions.
    NoExtensions,
    /// An entry isn't a plain extension: empty, a `/` or `.` inside (a file's key is its last
    /// dot's tail, so `tar.gz` could never match), whitespace or a control character inside, or
    /// longer than any filename. `extension` is the entry as sent.
    BadExtension { extension: String },
    /// This extension already belongs to another rule, at `rule_index` in the list.
    ExtensionTaken { extension: String, rule_index: u32 },
    /// The index names no rule.
    IndexOutOfRange,
    /// The rule names no app for Open, View, or Edit.
    NoApp,
}

/// What the rules say about one file for one [`RuleRole`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleOpen {
    /// No rule names an app for the file's extension and this role: the file goes where it would
    /// without rules.
    NoRule,
    /// A rule names one, and it's here.
    App(PathBuf),
    /// A rule names one, and it's gone: nothing opens.
    Missing {
        /// The file's extension.
        extension: String,
        /// The app the rule names.
        app_name: String,
    },
}
