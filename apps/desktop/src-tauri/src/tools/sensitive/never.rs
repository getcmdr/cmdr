//! The host's answer to a grant's "is this place never grantable?" (`cmdr_grants::NeverGrantable`),
//! over the one definition, [`never_grantable`](super::never_grantable).
//!
//! Everything it compares with is read once, when it's built: this host's data dir, its moved
//! per-user dirs, and its home, each as spelled and with its links followed. So judging a place is
//! pure, which is what lets a walk ask before it touches anything.

use std::path::PathBuf;

use cmdr_grants::{NeverGrantable, NeverKind, PlaceFacts};

use super::rules::{Dir, Moved};
use super::{MOVED_DIRS, folded_dirs, is_under, never_grantable, resolve_existing};

/// The host's never-grantable places.
pub(crate) struct AppNeverGrantable {
    /// Cmdr's data dir, each way it's spelled.
    data_dirs: Vec<PathBuf>,
    /// The per-user dirs the environment moved, each way they're spelled.
    moved: Vec<Moved>,
    /// Other apps' containers in this person's home, wherever that is: the rules know a home folder
    /// by its usual place, and one can sit elsewhere.
    containers: Vec<PathBuf>,
}

impl AppNeverGrantable {
    /// This host's, as it stands. Blocking: it follows the links of the host's own dirs.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "the grant book (G6a) builds the first scope outside tests")
    )]
    pub(crate) fn now() -> Self {
        Self::of(crate::config::standalone_app_data_dir(), &MOVED_DIRS, dirs::home_dir())
    }

    pub(super) fn of(data_dir: Option<PathBuf>, moved: &[(Dir, PathBuf)], home: Option<PathBuf>) -> Self {
        // `/tmp` and `/var` are links on a Mac, so a walked place never sits under the name a custom
        // `CMDR_DATA_DIR` gives its dir: each is held as spelled and as resolved.
        let both = |path: PathBuf| [resolve_existing(&path), Some(path)].into_iter().flatten();
        let resolved: Vec<(Dir, PathBuf)> = moved
            .iter()
            .filter_map(|(dir, path)| Some((*dir, resolve_existing(path)?)))
            .collect();
        Self {
            data_dirs: data_dir.into_iter().flat_map(both).collect(),
            moved: [folded_dirs(moved), folded_dirs(&resolved)].concat(),
            containers: home
                .into_iter()
                .flat_map(both)
                .flat_map(|home| [home.join("Library/Containers"), home.join("Library/Group Containers")])
                .collect(),
        }
    }

    /// [`NeverGrantable::never_grantable`] for a place's text.
    pub(super) fn judge(&self, path: &str) -> Option<NeverKind> {
        if let Some(kind) = never_grantable(path, None, &self.moved) {
            return Some(kind);
        }
        if let Some(kind) = self
            .data_dirs
            .iter()
            .find_map(|dir| never_grantable(path, Some(dir), &self.moved))
        {
            return Some(kind);
        }
        self.containers
            .iter()
            .any(|dir| is_under(path, &dir.to_string_lossy()))
            .then_some(NeverKind::AppContainer)
    }
}

impl NeverGrantable for AppNeverGrantable {
    fn never_grantable(&self, place: &PlaceFacts) -> Option<NeverKind> {
        self.judge(&place.path.as_path().to_string_lossy())
    }
}

/// A kind as an agent reads it, in the write gate's own words where both name one.
pub(crate) fn kind_token(kind: NeverKind) -> &'static str {
    match kind {
        NeverKind::Credentials => "credentials",
        NeverKind::BrowserData => "browserData",
        NeverKind::MessageStore => "messageStore",
        NeverKind::CmdrData => "cmdrData",
        NeverKind::AppContainer => "appContainer",
    }
}
