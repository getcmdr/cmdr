//! Which entries an agent's copy or compress leaves out because they're
//! protected: credentials, Cmdr's own data. Cmdr's answer is the sensitive
//! rules' leave-out check (`tools/sensitive.rs`, through the agent tools'
//! `ContentGate`); a host that gives none protects nothing.

use cmdr_fs::app_path::AppPath;

/// The host's protected-entries check.
///
/// Asked only for an operation started with `StartAnswers` (an agent's), and
/// only by a copy or a fresh compress: per FOLDER the walk is about to enter and
/// per FILE it's about to land, ❌ never per chunk. A hit is left out, whole
/// (a folder with its subtree), and named in the skip list as `protected`.
///
/// A symlink is judged as the link: the copy carries it as a link and never
/// reads what it points at, so ❌ don't follow it to decide.
pub trait ProtectedEntries: Send + Sync {
    /// Whether the entry at `path` (on the operation's SOURCE volume, as that
    /// volume spells it) must stay out. `is_directory` is the listing's own
    /// word.
    fn is_protected(&self, path: &AppPath, is_directory: bool) -> bool;
}
