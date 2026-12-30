//! The two path spaces a tree places its entries in: the local engine's native
//! `Path` and the volume engines' `AppPath`.
//!
//! Each engine keys its tree in the space it already holds its paths in, so
//! building, finding a source's row, and marking a failure cross nothing: the
//! local walk reports native paths, a volume scan app paths (`ScanRecorder`).
//! A tree is one space for its whole life, chosen by how it was built.
//!
//! The names a tree keeps are the text a driver looks a row up by
//! (`TreeLevel`): the local engine's lossy native name, as its walk spells
//! one, and a volume row's `wire()`. An app tree shows its names with every
//! escape as U+FFFD (`TreeModel::shown`), the same text the lossy native
//! spelling showed.

use std::borrow::{Borrow, Cow};
use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};

use crate::types::TransferLeaves;

/// Each selected source's row (a `NodeId`), by its path in the tree's space.
#[derive(Debug)]
pub(crate) enum TreeSources<V> {
    /// The local engine's.
    Native(HashMap<PathBuf, V>),
    /// The volume engines'.
    App(HashMap<AppPathBuf, V>),
}

/// No sources is a tree nothing selected placed (a compress plan's).
impl<V> Default for TreeSources<V> {
    fn default() -> Self {
        Self::Native(HashMap::new())
    }
}

/// Where the sources land (`TreeLanding`), in the tree's space.
#[derive(Debug)]
pub(crate) enum LandingFolders {
    /// The local engine's.
    Native(Vec<PathBuf>),
    /// The volume engines'.
    App(Vec<AppPathBuf>),
}

/// No landing folder: "nothing lands anywhere a path could name".
impl Default for LandingFolders {
    fn default() -> Self {
        Self::Native(Vec::new())
    }
}

/// A path space the tree can key by. Implemented for `Path` and `AppPath` only.
pub(crate) trait TreePath: Eq + Hash + ToOwned {
    /// The owned path a map keys by (`PathBuf`, `AppPathBuf`).
    type Key: Eq + Hash + Clone + Borrow<Self>;

    /// This path as a key.
    fn to_key(&self) -> Self::Key;

    /// The folder holding this path, `None` at a root.
    fn up(&self) -> Option<&Self>;

    /// The last name as the tree keeps it; the whole path's text at a root.
    fn name_text(&self) -> Cow<'_, str>;

    /// The whole path's text.
    fn whole_text(&self) -> Cow<'_, str>;

    /// The names below `root` as one `/`-joined text (the local engine's as `Path`
    /// spells them), or `None` when this isn't strictly below it.
    fn label_under(&self, root: &Self) -> Option<Cow<'_, str>>;

    /// The folder a twin's row path sits in, past its pick (`cmdr_fs::twin_path`).
    fn twin_folder(&self) -> Option<&Self>;

    /// Whether this is `ancestor` or sits under it, by whole names.
    fn is_under(&self, ancestor: &Self) -> bool;

    /// The names below `ancestor`, outermost first (none for `ancestor` itself), or
    /// `None` when this isn't at or under it.
    fn names_below(&self, ancestor: &Self) -> Option<Vec<String>>;

    /// How long the path's text is: the deepest source wins a lookup, and the
    /// heap count reads it.
    fn text_len(&self) -> usize;

    /// The name this source lands as under `leaves`, the chosen one else its own: one name, or a Retry's
    /// folders and then its name ([`TransferLeaves::headed`]).
    fn landed_as(&self, leaves: &TransferLeaves) -> Option<Vec<String>>;

    /// The last name, `None` at a root.
    fn own_name(&self) -> Option<Cow<'_, str>>;

    /// The path a failure names (`WriteOperationError::item_path`, its wire text),
    /// read back in this space; `None` for text this space holds no path for.
    fn of_failure(text: &str) -> Option<Cow<'_, Self>>;

    /// `sources` as the tree keeps them.
    fn index<V>(sources: HashMap<Self::Key, V>) -> TreeSources<V>;

    /// The sources of a tree in this space, `None` for a tree in the other.
    fn index_in<V>(sources: &TreeSources<V>) -> Option<&HashMap<Self::Key, V>>;

    /// `folders` as a landing keeps them.
    fn folders(folders: Vec<Self::Key>) -> LandingFolders;

    /// The landing folders of a tree in this space (none for one in the other).
    fn folders_in(folders: &LandingFolders) -> &[Self::Key];

    /// Adds `folder` to a landing in this space (a landing in the other is
    /// replaced: one tree, one space).
    fn push_folder(folders: &mut LandingFolders, folder: Self::Key);
}

impl TreePath for Path {
    type Key = PathBuf;

    fn to_key(&self) -> PathBuf {
        self.to_path_buf()
    }

    fn up(&self) -> Option<&Self> {
        self.parent()
    }

    fn name_text(&self) -> Cow<'_, str> {
        self.file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_else(|| self.to_string_lossy())
    }

    fn whole_text(&self) -> Cow<'_, str> {
        self.to_string_lossy()
    }

    fn label_under(&self, root: &Self) -> Option<Cow<'_, str>> {
        match self.strip_prefix(root) {
            Ok(relative) if !relative.as_os_str().is_empty() => Some(relative.to_string_lossy()),
            _ => None,
        }
    }

    fn twin_folder(&self) -> Option<&Self> {
        cmdr_fs::twin_path::folder_of(self)
    }

    fn is_under(&self, ancestor: &Self) -> bool {
        self.starts_with(ancestor)
    }

    fn names_below(&self, ancestor: &Self) -> Option<Vec<String>> {
        let below = self.strip_prefix(ancestor).ok()?;
        Some(
            below
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect(),
        )
    }

    fn text_len(&self) -> usize {
        self.as_os_str().len()
    }

    fn landed_as(&self, leaves: &TransferLeaves) -> Option<Vec<String>> {
        let place = Path::new(leaves.leaf_of(self)?);
        Some(place.iter().map(|name| name.to_string_lossy().into_owned()).collect())
    }

    fn own_name(&self) -> Option<Cow<'_, str>> {
        self.file_name().map(|name| name.to_string_lossy())
    }

    fn of_failure(text: &str) -> Option<Cow<'_, Self>> {
        Some(Cow::Borrowed(cmdr_fs::native_text::os_path(text)))
    }

    fn index<V>(sources: HashMap<PathBuf, V>) -> TreeSources<V> {
        TreeSources::Native(sources)
    }

    fn index_in<V>(sources: &TreeSources<V>) -> Option<&HashMap<PathBuf, V>> {
        match sources {
            TreeSources::Native(sources) => Some(sources),
            TreeSources::App(_) => None,
        }
    }

    fn folders(folders: Vec<PathBuf>) -> LandingFolders {
        LandingFolders::Native(folders)
    }

    fn folders_in(folders: &LandingFolders) -> &[PathBuf] {
        match folders {
            LandingFolders::Native(folders) => folders,
            LandingFolders::App(_) => &[],
        }
    }

    fn push_folder(folders: &mut LandingFolders, folder: PathBuf) {
        match folders {
            LandingFolders::Native(folders) => folders.push(folder),
            LandingFolders::App(_) => *folders = LandingFolders::Native(vec![folder]),
        }
    }
}

impl TreePath for AppPath {
    type Key = AppPathBuf;

    fn to_key(&self) -> AppPathBuf {
        self.to_owned()
    }

    fn up(&self) -> Option<&Self> {
        self.parent()
    }

    fn name_text(&self) -> Cow<'_, str> {
        self.file_name().map_or_else(|| self.wire(), |name| name.wire())
    }

    fn whole_text(&self) -> Cow<'_, str> {
        self.wire()
    }

    fn label_under(&self, root: &Self) -> Option<Cow<'_, str>> {
        let relative = self.strip_prefix(root)?;
        if relative.is_empty() {
            return None;
        }
        Some(match relative {
            Cow::Borrowed(relative) => relative.wire(),
            Cow::Owned(relative) => Cow::Owned(relative.wire().into_owned()),
        })
    }

    fn twin_folder(&self) -> Option<&Self> {
        cmdr_fs::twin_path::folder_of_app(self)
    }

    fn is_under(&self, ancestor: &Self) -> bool {
        self.starts_with(ancestor)
    }

    fn names_below(&self, ancestor: &Self) -> Option<Vec<String>> {
        let below = self.strip_prefix(ancestor)?;
        Some(below.names().map(str::to_owned).collect())
    }

    fn text_len(&self) -> usize {
        self.wire().len()
    }

    fn landed_as(&self, leaves: &TransferLeaves) -> Option<Vec<String>> {
        if let Some((below, _)) = leaves.headed_below(self) {
            return Some(below.split('/').map(str::to_owned).collect());
        }
        let name = leaves.chosen_name_at(self).map(str::to_owned);
        name.or_else(|| Some(self.own_name()?.into_owned()))
            .map(|name| vec![name])
    }

    fn own_name(&self) -> Option<Cow<'_, str>> {
        self.file_name().map(|name| name.wire())
    }

    fn of_failure(text: &str) -> Option<Cow<'_, Self>> {
        AppPath::from_listed_row(text).ok()
    }

    fn index<V>(sources: HashMap<AppPathBuf, V>) -> TreeSources<V> {
        TreeSources::App(sources)
    }

    fn index_in<V>(sources: &TreeSources<V>) -> Option<&HashMap<AppPathBuf, V>> {
        match sources {
            TreeSources::App(sources) => Some(sources),
            TreeSources::Native(_) => None,
        }
    }

    fn folders(folders: Vec<AppPathBuf>) -> LandingFolders {
        LandingFolders::App(folders)
    }

    fn folders_in(folders: &LandingFolders) -> &[AppPathBuf] {
        match folders {
            LandingFolders::App(folders) => folders,
            LandingFolders::Native(_) => &[],
        }
    }

    fn push_folder(folders: &mut LandingFolders, folder: AppPathBuf) {
        match folders {
            LandingFolders::App(folders) => folders.push(folder),
            LandingFolders::Native(_) => *folders = LandingFolders::App(vec![folder]),
        }
    }
}
