//! Which of a zip's entries an edit picks. A person picks what the list shows,
//! so every delete, rename, and replaced file is looked up in the reader's tree,
//! and tied to its entry by the entry's place in the central directory, ❌ never
//! by comparing stored names: `dir\a.txt`, `./dir/a.txt`, and `dir/a.txt` all
//! show as `dir/a.txt`, and one zip can hold several of them. DETAILS § "Which
//! entry an edit picks".

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::changeset::{Changeset, MutationError};
use crate::apple_double;
use crate::read::{
    ArchiveError, ArchiveIndex, LocalFileSource, SanitizedName, ZipListing, cleaned_entry_name, renamed_entry_name,
    sanitize_entry_name, zip_listing, zip_names,
};

/// A zip as the reader lists it.
pub(super) struct Listing {
    /// Every central-directory entry, in directory order.
    pub(super) entries: Vec<ZipListing>,
    /// `None` for an edit that picks nothing, which needs only the names.
    tree: Option<Tree>,
}

struct Tree {
    index: ArchiveIndex,
    /// What `index` came from, to read it again without some of its files.
    source: LocalFileSource,
}

impl Listing {
    /// Lists the zip at `archive_path`, with its tree when `changeset` picks
    /// anything in it.
    pub(super) fn read(archive_path: &Path, changeset: &Changeset) -> Result<Self, ArchiveError> {
        let source = LocalFileSource::open(archive_path)?;
        if !picks_anything(changeset) {
            return Ok(Self {
                entries: zip_names(&source)?,
                tree: None,
            });
        }
        let (index, entries) = zip_listing(&source)?;
        Ok(Self {
            entries,
            tree: Some(Tree { index, source }),
        })
    }

    /// A zip the reader couldn't list, for an edit that picks nothing in it.
    pub(super) fn unread() -> Self {
        Self {
            entries: Vec::new(),
            tree: None,
        }
    }
}

/// Whether `changeset` deletes, replaces, or renames an item of the zip.
pub(super) fn picks_anything(changeset: &Changeset) -> bool {
    !(changeset.deletes.is_empty() && changeset.replaced_files.is_empty() && changeset.renames.is_empty())
}

/// What becomes of one entry.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fate {
    Stays,
    Goes,
    /// Its new name, separators and unrenamed parts as stored.
    Renamed(String),
}

#[derive(Clone)]
struct Rename {
    from: String,
    to: String,
}

/// The entries an edit removes and renames.
// DEFAULT-OK: an edit that picks nothing.
#[derive(Default)]
pub(super) struct Picks {
    /// The FILES that go, by their entry's place in the central directory. Each
    /// goes alone, ❌ never with an entry stored beneath it or at its own path:
    /// those are hidden, so nobody asked for them gone.
    gone_files: HashSet<usize>,
    /// The folders that go, and the sidecar folder of each, with all beneath.
    gone_folders: HashSet<String>,
    /// Sidecars that go wherever they're spelled at these paths.
    gone_sidecars: HashSet<String>,
    renamed_files: HashMap<usize, Rename>,
    renamed_folders: Vec<Rename>,
    renamed_sidecars: HashMap<String, Rename>,
    /// `Changeset::deletes_spare_hidden`.
    spares_hidden: bool,
    /// The picked paths, by the entry behind each: what [`Self::fate`] ticks off.
    picked_files: HashMap<usize, String>,
    /// The picked paths no entry has answered for yet.
    unmet: HashSet<String>,
}

impl Picks {
    /// Finds everything `changeset` picks in `listing`, or says what isn't there.
    pub(super) fn find(listing: &Listing, changeset: &Changeset) -> Result<Self, MutationError> {
        let mut picks = Self {
            spares_hidden: changeset.deletes_spare_hidden,
            ..Self::default()
        };
        // A new item writes its own sidecar or has none to write, so whatever
        // sits at its sidecar's path is stale.
        let written = changeset.adds.iter().map(|add| add.inner_path.as_str());
        let written = written.chain(changeset.mkdir_sources.keys().map(String::as_str));
        picks
            .gone_sidecars
            .extend(written.map(apple_double::sidecar_entry_name));
        let Some(tree) = &listing.tree else {
            return Ok(picks);
        };

        let mut finder = Finder {
            tree,
            changeset,
            revealed: None,
            lifted: HashSet::new(),
            lifted_entries: HashSet::new(),
        };
        let mut files: Vec<(usize, String, Option<String>)> = Vec::new();
        for replaced in &changeset.replaced_files {
            match finder.find(replaced)? {
                Item::File(entry) => files.push((entry, trimmed(replaced), None)),
                Item::Folder => return Err(not_found(replaced)),
            }
        }
        for delete in &changeset.deletes {
            match finder.find(delete)? {
                Item::File(entry) => files.push((entry, trimmed(delete), None)),
                Item::Folder => picks.delete_folder(trimmed(delete)),
            }
        }
        for (from, to) in &changeset.renames {
            let to = to.trim_matches('/');
            // Nothing is listed there, so a sidecar there has lost its item, and
            // the renamed one would wear it, or fail to bring its own.
            if item_at(&tree.index, to).is_none() {
                picks.gone_sidecars.insert(apple_double::sidecar_entry_name(to));
                picks.gone_folders.insert(sidecar_folder(to));
            }
            match finder.find(from)? {
                Item::File(entry) => files.push((entry, trimmed(from), Some(trimmed(to)))),
                Item::Folder => picks.rename_folder(trimmed(from), trimmed(to)),
            }
        }

        let left_behind = hidden_at(
            &listing.entries,
            files.iter().map(|(_, path, _)| path.as_str()).collect(),
        );
        for (entry, path, to) in files {
            // A file hidden at the same path shows once this one is gone, and
            // keeps its own sidecar; this one takes only what it wore.
            let worn = left_behind.contains(&path).then(|| tree.index.zip_sidecar_of(&path));
            picks.unmet.insert(path.clone());
            picks.picked_files.insert(entry, path.clone());
            match to {
                None => picks.delete_file(entry, &path, worn),
                Some(to) => picks.rename_file(entry, path, to, worn),
            }
        }
        Ok(picks)
    }

    fn delete_file(&mut self, entry: usize, path: &str, worn: Option<Option<usize>>) {
        self.gone_files.insert(entry);
        match worn {
            Some(worn) => self.gone_files.extend(worn),
            None => {
                self.gone_sidecars.insert(apple_double::sidecar_entry_name(path));
            }
        }
    }

    fn rename_file(&mut self, entry: usize, from: String, to: String, worn: Option<Option<usize>>) {
        let sidecar = Rename {
            from: apple_double::sidecar_entry_name(&from),
            to: apple_double::sidecar_entry_name(&to),
        };
        match worn {
            Some(worn) => {
                self.renamed_files.extend(worn.map(|worn| (worn, sidecar)));
            }
            None => {
                self.renamed_sidecars.insert(sidecar.from.clone(), sidecar);
            }
        }
        self.renamed_files.insert(entry, Rename { from, to });
    }

    fn delete_folder(&mut self, path: String) {
        self.unmet.insert(path.clone());
        self.gone_sidecars.insert(apple_double::sidecar_entry_name(&path));
        self.gone_folders.insert(sidecar_folder(&path));
        self.gone_folders.insert(path);
    }

    fn rename_folder(&mut self, from: String, to: String) {
        self.unmet.insert(from.clone());
        let sidecar = Rename {
            from: apple_double::sidecar_entry_name(&from),
            to: apple_double::sidecar_entry_name(&to),
        };
        self.renamed_sidecars.insert(sidecar.from.clone(), sidecar);
        self.renamed_folders.push(Rename {
            from: sidecar_folder(&from),
            to: sidecar_folder(&to),
        });
        self.renamed_folders.push(Rename { from, to });
    }

    /// What the edit does to `entry`, the zip's `at`-th (`None` for one the
    /// reader didn't list). A delete wins over a rename.
    pub(super) fn fate(&mut self, at: Option<usize>, entry: &Seen<'_>) -> Fate {
        if let Some(path) = at.and_then(|at| self.picked_files.get(&at)) {
            self.unmet.remove(path);
        }
        let shown_at = entry.shown_at.unwrap_or(&*entry.cleaned);
        // An item goes with a folder by where the tree shows it, and one the
        // tree hides by its name, unless the edit spares those. A sidecar isn't
        // in the tree at all; it goes with its item. ❗ What the pane counts as not
        // listed never goes along: nobody knew it's in there.
        let goes_with_a_folder =
            !entry.left_out && (entry.is_sidecar || entry.shown_at.is_some() || !self.spares_hidden);
        let mut goes = at.is_some_and(|at| self.gone_files.contains(&at))
            || (entry.is_sidecar && self.gone_sidecars.contains(&*entry.cleaned));
        if !self.gone_folders.is_empty() {
            for folder in with_parents(shown_at).filter(|folder| self.gone_folders.contains(*folder)) {
                self.unmet.remove(folder);
                goes |= goes_with_a_folder;
            }
        }

        let mut rename = at
            .and_then(|at| self.renamed_files.get(&at))
            .or_else(|| self.renamed_sidecars.get(&*entry.cleaned).filter(|_| entry.is_sidecar));
        if rename.is_none() {
            rename = self
                .renamed_folders
                .iter()
                .find(|folder| is_at_or_under(shown_at, &folder.from));
            if let Some(folder) = rename {
                self.unmet.remove(&folder.from);
            }
            rename = rename.filter(|_| !entry.left_out);
        }
        match rename {
            _ if goes => Fate::Goes,
            Some(Rename { from, to }) => match renamed_entry_name(entry.name, from, to) {
                same if same == entry.name => Fate::Stays,
                renamed => Fate::Renamed(renamed),
            },
            None => Fate::Stays,
        }
    }

    /// Whether the edit picks a file by the path `path`.
    pub(super) fn picks_file_at(&self, path: &str) -> bool {
        self.picked_files.values().any(|picked| picked == path)
    }

    /// The picked path of the FILE that's the `at`-th in the central directory.
    pub(super) fn picked_file(&self, at: usize) -> Option<&str> {
        self.picked_files.get(&at).map(String::as_str)
    }

    /// Refuses the edit when a picked item had no entry in the zip the writer
    /// copies from. The reader found it, so this takes a zip the two read
    /// differently, and success would be a lie.
    pub(super) fn check_all_met(self) -> Result<(), MutationError> {
        match self.unmet.into_iter().min() {
            Some(name) => Err(MutationError::EntryNotFound { name }),
            None => Ok(()),
        }
    }
}

/// One entry of the zip, as [`Picks::fate`] looks at it.
pub(super) struct Seen<'a> {
    /// Its name as the reader decodes it, separators as stored.
    pub(super) name: &'a str,
    /// That name cleaned into a path.
    pub(super) cleaned: Cow<'a, str>,
    /// Where the tree shows it.
    pub(super) shown_at: Option<&'a str>,
    /// Whether it's under `__MACOSX`: metadata, never an item the user counts.
    pub(super) is_sidecar: bool,
    /// Whether the reader refuses the name (a `..`, no name at all, 257 folders deep),
    /// so it's in no folder and at no path.
    pub(super) refused: bool,
    /// Whether the pane counts it as a file it doesn't list, or it's the sidecar of
    /// one ([`ArchiveIndex::leaves_out`]).
    pub(super) left_out: bool,
}

impl<'a> Seen<'a> {
    /// The entry of `listing` stored as `name`, a folder or not, which the tree shows at `shown_at`.
    pub(super) fn new(listing: &Listing, name: &'a str, is_dir: bool, shown_at: Option<&'a str>) -> Self {
        let cleaned = cleaned_entry_name(name);
        let refused = matches!(sanitize_entry_name(name), SanitizedName::Quarantined(_));
        let is_hidden_file = !is_dir && shown_at.is_none();
        let tree = listing.tree.as_ref().filter(|_| is_hidden_file);
        Self {
            name,
            refused,
            left_out: refused || tree.is_some_and(|tree| tree.index.leaves_out(name)),
            is_sidecar: apple_double::is_in_macosx_folder(&cleaned),
            cleaned,
            shown_at,
        }
    }
}

enum Item {
    File(usize),
    Folder,
}

/// Looks picked paths up in the tree.
struct Finder<'a> {
    tree: &'a Tree,
    changeset: &'a Changeset,
    /// The tree without [`Self::lifted_entries`], once something needed it.
    revealed: Option<ArchiveIndex>,
    /// The replaced files taken out of the tree so far, and their entries.
    lifted: HashSet<&'a str>,
    lifted_entries: HashSet<usize>,
}

impl Finder<'_> {
    /// The item the list shows at `path`. A folder that replaces a FILE shows
    /// what the file hid, and the edit may replace that too (the copy-into
    /// planner plans against that view, `ArchiveIndex::zip_without_files`), so a
    /// path under a replaced file is looked up with the file gone. ❌ Not under a
    /// deleted one: nobody saw what's beneath it.
    fn find(&mut self, path: &str) -> Result<Item, MutationError> {
        let wanted = path.trim_matches('/');
        if wanted.is_empty() {
            return Err(not_found(path));
        }
        if let Some(item) = item_at(&self.tree.index, wanted) {
            return Ok(item);
        }
        loop {
            let tree = self.revealed.as_ref().unwrap_or(&self.tree.index);
            if let Some(item) = item_at(tree, wanted) {
                return Ok(item);
            }
            let hides_it = |file: &str| file != wanted && is_at_or_under(wanted, file) && !self.lifted.contains(file);
            let replaced = self.changeset.replaced_files.iter().map(|file| file.trim_matches('/'));
            let hider = replaced
                .filter(|file| hides_it(file))
                .find_map(|file| Some((file, tree.zip_entry_at(file)?)));
            let Some((file, entry)) = hider else {
                return Err(not_found(path));
            };
            self.lifted.insert(file);
            self.lifted_entries.insert(entry);
            let revealed = ArchiveIndex::zip_without_entries(&self.tree.source, &self.lifted_entries);
            self.revealed = Some(revealed.map_err(unreadable)?);
        }
    }
}

fn item_at(tree: &ArchiveIndex, path: &str) -> Option<Item> {
    match tree.is_directory(path)? {
        true => Some(Item::Folder),
        false => tree.zip_entry_at(path).map(Item::File),
    }
}

/// Those of `paths` where an entry the list hides sits too: a second file of
/// that path, which shows once the listed one is gone.
fn hidden_at(entries: &[ZipListing], paths: HashSet<&str>) -> HashSet<String> {
    if paths.is_empty() {
        return HashSet::new();
    }
    entries
        .iter()
        .filter(|entry| entry.shown_at.is_none() && !entry.is_dir)
        .map(|entry| cleaned_entry_name(&entry.name))
        .filter(|path| paths.contains(&**path))
        .map(Cow::into_owned)
        .collect()
}

/// The sidecar folder of the folder at `path`, which holds the sidecars of
/// everything inside it.
fn sidecar_folder(path: &str) -> String {
    format!("{}/{path}", apple_double::MACOSX_FOLDER)
}

fn trimmed(path: &str) -> String {
    path.trim_matches('/').to_string()
}

fn not_found(path: &str) -> MutationError {
    MutationError::EntryNotFound { name: path.to_string() }
}

/// The archive's list couldn't be read, so there's no telling what an edit picks.
pub(super) fn unreadable(err: ArchiveError) -> MutationError {
    MutationError::OpenOriginal(std::io::Error::other(err))
}

/// `path` and every folder above it, deepest first.
pub(super) fn with_parents(path: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(path), |path| path.rsplit_once('/').map(|(parent, _)| parent))
}

/// Whether `path` is `folder` or beneath it, by whole names: `foo` holds
/// `foo/a`, never a sibling `foobar`.
fn is_at_or_under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The reader's entries, handed to the `zip` crate's by local header offset, the
/// one thing both crates agree on. Entries sharing an offset (a malformed or
/// hostile zip can point two central records at one local header) take theirs in
/// directory order, which both crates keep once a fold has been ruled out
/// (`refuse_a_folded_duplicate`). By offset alone, both twins took the later
/// one's name, so deleting either took the other too.
pub(super) struct ByHeaderOffset {
    /// Each entry's place in the directory by its offset, the first one's when shared.
    first: HashMap<u64, usize>,
    /// The rest of a shared offset's, last first.
    others: HashMap<u64, Vec<usize>>,
}

impl ByHeaderOffset {
    pub(super) fn new(entries: &[ZipListing]) -> Self {
        let mut first = HashMap::with_capacity(entries.len());
        let mut others: HashMap<u64, Vec<usize>> = HashMap::new();
        for (at, entry) in entries.iter().enumerate().rev() {
            if let Some(later) = first.insert(entry.header_offset, at) {
                others.entry(entry.header_offset).or_default().push(later);
            }
        }
        Self { first, others }
    }

    /// The next entry at `offset`, or `None` when the reader listed none.
    pub(super) fn take(&mut self, offset: u64) -> Option<usize> {
        let at = self.first.remove(&offset)?;
        if let Some(next) = self.others.get_mut(&offset).and_then(Vec::pop) {
            self.first.insert(offset, next);
        }
        Some(at)
    }
}
