//! What the operation this one repeats landed, as its start hands it on. `../brought_before.rs` says what
//! it's for and compares.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};

/// What earlier runs of a job landed, for the run that goes on from there.
// DEFAULT-OK: a first run has nothing before it.
#[derive(Debug, Clone, Default)]
pub struct LandedBefore {
    /// Where an item of this run may meet them: ❗ this run's own then, so never replaced.
    pub(crate) never_replaced: Vec<AppPathBuf>,
    /// All of it, for the rest of a stopped job. `None` when nobody can vouch for it.
    pub(crate) all: Option<Arc<Brought>>,
}

/// Which file earlier runs landed where. A queue row holds this for as long as it's kept, so it's hashes. ❗ By
/// where a file came from too: two picked ones can share a name, and only one of them landed.
// DEFAULT-OK: nothing landed yet.
#[derive(Debug, Clone, Default)]
pub(crate) struct Brought {
    landings: HashSet<u64>,
    /// Where each that landed under another name than its own went.
    renamed: HashMap<PathBuf, PathBuf>,
    renamed_apps: HashMap<AppPathBuf, AppPathBuf>,
}

impl Brought {
    pub(crate) fn note(&mut self, source: &Path, place: &Path) {
        if source.file_name() == place.file_name() {
            self.landings.insert(hash_of(&(source, place)));
        } else {
            self.renamed.insert(source.to_path_buf(), place.to_path_buf());
        }
    }

    /// [`Self::note`] on a volume.
    pub(crate) fn note_app(&mut self, source: &AppPath, place: &AppPath) {
        if source.file_name() == place.file_name() {
            self.landings.insert(hash_of(&(source, place)));
        } else {
            self.renamed_apps.insert(source.to_owned(), place.to_owned());
        }
    }

    /// `later` on top of these.
    pub(crate) fn and(mut self, later: &Self) -> Self {
        self.landings.extend(&later.landings);
        self.renamed.extend(later.renamed.clone());
        self.renamed_apps.extend(later.renamed_apps.clone());
        self
    }

    /// Where `source`, headed for the taken `place`, landed. ❗ Whether it's still that file is for a look
    /// at both to say.
    pub(crate) fn place_of<'a>(&'a self, source: &Path, place: &'a Path) -> Option<&'a Path> {
        let is_known = self.landings.contains(&hash_of(&(source, place)));
        is_known
            .then_some(place)
            .or_else(|| self.renamed.get(source).map(|landed| &**landed))
    }

    /// [`Self::place_of`] on a volume.
    pub(crate) fn app_place_of<'a>(&'a self, source: &AppPath, place: &'a AppPath) -> Option<&'a AppPath> {
        let is_known = self.landings.contains(&hash_of(&(source, place)));
        is_known
            .then_some(place)
            .or_else(|| self.renamed_apps.get(source).map(|landed| &**landed))
    }
}

fn hash_of(place: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    place.hash(&mut hasher);
    hasher.finish()
}
