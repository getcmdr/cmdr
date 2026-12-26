//! Which entries an agent's transfer leaves out because they're protected:
//! credentials, Cmdr's own data, and (where they'd land) autostart places.
//! Cmdr's answer is the sensitive rules (`crates/cmdr-tools/src/sensitive.rs`, through the
//! agent tools' `ContentGate`); a host that gives none protects nothing.

use cmdr_fs::app_path::AppPath;

/// The host's protected-entries check.
///
/// Asked only for an operation started with `StartAnswers` (an agent's): per
/// FOLDER a walk is about to enter and per FILE it's about to land, ❌ never per
/// chunk, and ❌ never of a selected source (the agent tools gate those). A hit
/// is left out, whole (a folder with its subtree), and named in the skip list as
/// `protected`, unless the person agreed to that ground there
/// (`StartAnswers::agreed`). A move that renames can't leave anything out, so it
/// asks both questions of its whole tree first and refuses on a hit
/// (`crate::carried_protected`).
///
/// A symlink is judged as the link, by name: the engine never follows one
/// inside an agent's tree (a link it can't land as a link stays at the source,
/// counted `link`), so ❌ don't follow it to decide.
pub trait ProtectedEntries: Send + Sync {
    /// What protected ground the entry at `path` (on the operation's SOURCE
    /// volume, as that volume spells it) is where it sits: private data, Cmdr's
    /// own data. `is_directory` is the listing's own word; a folder is judged by
    /// what sits under it.
    fn sits_in(&self, path: &AppPath, is_directory: bool) -> Grounds;

    /// What ground an entry LANDING at `path` (on the DESTINATION volume, as that
    /// volume spells it) would be in: private data, Cmdr's own data, or a place a
    /// program starts from by itself (an autostart place, a repository's hooks).
    /// A folder merging into an existing tree lands each child here, so judging
    /// only the top-level name would let `app/.git/hooks/x` merge into a repo.
    fn lands_in(&self, path: &AppPath, is_directory: bool) -> Grounds;
}

/// The kinds of protected ground a place is (or holds), as the host's rules name them.
// DEFAULT-OK: the zero value is no protected ground, which is what an ordinary place is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Grounds {
    /// Credentials, a browser profile, a message store: data a read must not reach.
    pub private: bool,
    /// A place a program starts from by itself, or a repository's hooks: code that runs later.
    pub autostart: bool,
    /// The autostart ground is ONLY a repository's hooks (`.git/hooks`, `.husky`): they run only
    /// inside the repo that holds them, so hooks landing in a folder this operation made (a fresh
    /// repo keeping its own) merge into nothing. Every other autostart place (`systemd/user`,
    /// `LaunchAgents`) is read by the OS by path, whether or not its folder existed a moment ago.
    pub repo_hooks: bool,
    /// Cmdr's own data: no agent reaches it, whoever agrees.
    pub cmdr_data: bool,
}

impl Grounds {
    /// No protected ground.
    pub const NONE: Self = Self {
        private: false,
        autostart: false,
        repo_hooks: false,
        cmdr_data: false,
    };

    /// Whether any kind is set.
    #[must_use]
    pub const fn any(self) -> bool {
        self.private || self.autostart || self.cmdr_data
    }

    /// Both sets of kinds.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self {
            private: self.private || other.private,
            autostart: self.autostart || other.autostart,
            repo_hooks: (self.repo_hooks || !self.autostart)
                && (other.repo_hooks || !other.autostart)
                && (self.autostart || other.autostart),
            cmdr_data: self.cmdr_data || other.cmdr_data,
        }
    }

    /// Whether a landing of these kinds counts only where it merges into a folder that was already
    /// there: a repository's hooks and nothing else (no private data, no OS autostart place).
    #[must_use]
    pub const fn merges_only_into_what_was_there(self) -> bool {
        self.repo_hooks && !self.private && !self.cmdr_data
    }

    /// Whether every kind set here is set in `agreed`. Cmdr's data never is.
    #[must_use]
    pub const fn within(self, agreed: Self) -> bool {
        !self.cmdr_data && (!self.private || agreed.private) && (!self.autostart || agreed.autostart)
    }
}
