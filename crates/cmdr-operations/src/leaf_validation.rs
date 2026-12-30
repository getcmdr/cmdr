//! Where a transfer's sources may land by name: the ONE check of its
//! `TransferLeaves`, run by every start before the operation is admitted
//! (`transfer/DETAILS.md` § "Named destinations"), and the refusal for a route
//! that can't name each source.

use std::borrow::{Borrow, Cow};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic, is_escape};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::validation::PlainLeafRefusal;

use super::transfer::volume::{failed_path_text, native_roots};
use super::types::{NamedLeavesRefusal, TransferLeaves, WriteOperationError};
use super::unique_name::sibling_in;
use super::validation::{first_shared_name, proven_id, validate_path_length, validate_path_length_text};
use super::wire_paths::{app_below, named_child, start_key};
use cmdr_fs::file_identity::FileId;
use cmdr_fs::volume::Volume;

/// How the start may tell whether two paths are one item: by name alone, or
/// also by `dev+ino` when every path is on this machine's disk and can be
/// statted (`lands_on_itself`, which settles a symlinked or case-differing route).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeafIdentity {
    /// Folded names only: a remote volume's paths can't be statted here.
    Names,
    /// Folded names, and `dev+ino` wherever both paths exist.
    NamesAndInodes,
}

/// The ONE check of a transfer's leaves on the native engines (`write_start.rs`'s local
/// move, and a both-local routed transfer over its re-rooted paths), by name and by
/// `dev+ino`: run before the operation is admitted, and every engine below trusts it.
/// `sources` and `destination` are the paths the engine will walk, in the same frame as
/// the leaves' keys. [`validate_transfer_leaves_at`] is the same check for a route whose
/// paths are app paths.
///
/// - **A single leaf** names exactly one source and never escapes its parent.
/// - **Per-source names** ([`validate_per_source_leaves`]): every key is a
///   source, every name a plain leaf, every landing name distinct ignoring case
///   and Unicode form, nothing lands on another source, and no source already
///   sits in the destination.
pub(crate) fn validate_transfer_leaves(
    leaves: &TransferLeaves,
    sources: &[PathBuf],
    destination: &Path,
) -> Result<(), WriteOperationError> {
    if leaves.is_headed() {
        let app = |path: &Path| {
            crate::wire_paths::engine_app(path).map_err(|_| WriteOperationError::InvalidName {
                path: crate::wire_paths::engine_text(path),
                message: "Not a path a Retry can name".into(),
            })
        };
        let keyed = sources.iter().map(|source| app(source));
        let keyed: Vec<AppPathBuf> = keyed.collect::<Result<_, _>>()?;
        return validate_headed(leaves, &keyed, &app(destination)?);
    }
    let sources: Vec<&Path> = sources.iter().map(PathBuf::as_path).collect();
    let names = leaves
        .per_source_names()
        .map(|names| names.into_iter().collect::<Vec<(PathBuf, &str)>>());
    let names: Option<HashMap<&Path, &str>> = names
        .as_ref()
        .map(|names| names.iter().map(|(source, leaf)| (source.as_path(), *leaf)).collect());
    validate_leaves_in(
        names.as_ref(),
        leaves.single_leaf(),
        &sources,
        destination,
        LeafIdentity::NamesAndInodes,
    )
}

/// [`validate_transfer_leaves`] for a route whose paths are app paths (a remote volume, a
/// zip's inner path), by name alone: the routed start runs it on the typed sources, each
/// read as the start keys it (`wire_paths::start_key`), and the destination it anchored.
pub(crate) fn validate_transfer_leaves_at(
    leaves: &TransferLeaves,
    sources: &[AppPathBuf],
    destination: &AppPath,
) -> Result<(), WriteOperationError> {
    let keyed: Vec<AppPathBuf> = sources.iter().map(|source| start_key(source)).collect();
    if leaves.is_headed() {
        return validate_headed(leaves, &keyed, destination);
    }
    let sources: Vec<&AppPath> = keyed.iter().map(|source| &**source).collect();
    validate_leaves_in(
        leaves.per_source_names_at().as_ref(),
        leaves.single_leaf(),
        &sources,
        destination,
        LeafIdentity::Names,
    )
}

/// The check of a Retry's places ([`TransferLeaves::headed`]): each source has one and each place a source,
/// it's made of plain names, and it isn't too long. ❗ Not whether two meet, or one lands on a source: the
/// first run was held to that, or settled it as a clash, and so is this one.
fn validate_headed(
    leaves: &TransferLeaves,
    sources: &[AppPathBuf],
    destination: &AppPath,
) -> Result<(), WriteOperationError> {
    let not_a_source = |path: &AppPath| WriteOperationError::NamedLeavesRefused {
        path: failed_path_text(path),
        reason: NamedLeavesRefusal::NotASource,
    };
    let known: HashSet<&AppPath> = sources.iter().map(|source| &**source).collect();
    if let Some(stray) = leaves.headed_sources().filter(|source| !known.contains(source)).min() {
        return Err(not_a_source(stray));
    }
    for source in sources {
        let (below, _) = leaves.headed_below(source).ok_or_else(|| not_a_source(source))?;
        let place = app_below(destination, below).map_err(|_| WriteOperationError::InvalidName {
            path: destination.landing_text(below),
            message: "Not a place below the destination".into(),
        })?;
        validate_path_length_text(&failed_path_text(&place), below.rsplit('/').next())?;
    }
    Ok(())
}

/// Both checks' one body, in either path space.
fn validate_leaves_in<P: LeafPath + ?Sized>(
    names: Option<&HashMap<&P, &str>>,
    single: Option<&str>,
    sources: &[&P],
    destination: &P,
    identity: LeafIdentity,
) -> Result<(), WriteOperationError> {
    if let Some(names) = names {
        return validate_per_source_leaves(names, sources, destination, identity);
    }
    let Some(name) = single else {
        return Ok(());
    };
    if sources.len() != 1
        || !sources[0].has_name()
        || name.is_empty()
        || name.contains(['/', '\0'])
        || name == "."
        || name == ".."
    {
        return Err(WriteOperationError::InvalidName {
            path: destination.landing_text(name),
            message: "Choose one item and a filename without path separators".into(),
        });
    }
    destination.landing_length_ok(name)
}

/// The per-source half of [`validate_transfer_leaves`]: every key a source,
/// then [`landing_clash`]'s rules, then each landing's path length.
///
/// Folding is always [`fold_name`] (NFC, then lowercase), whatever the
/// destination's own case rule: a refusal on a case-sensitive disk costs a
/// retry, a collision missed on a case-insensitive one costs a file. Two
/// sources sharing an ORIGINAL name but named apart pass: every engine keys
/// each landing on its source.
fn validate_per_source_leaves<P: LeafPath + ?Sized>(
    names: &HashMap<&P, &str>,
    sources: &[&P],
    destination: &P,
    identity: LeafIdentity,
) -> Result<(), WriteOperationError> {
    let refused = |path: &P, reason| WriteOperationError::NamedLeavesRefused {
        path: path.shown_text(),
        reason,
    };
    // A name for nothing is a caller that lost track of its sources: refuse,
    // never ignore, or the item it meant lands under its old name unannounced.
    let known: HashSet<&P> = sources.iter().copied().collect();
    let mut keys: Vec<&P> = names.keys().copied().collect();
    keys.sort();
    if let Some(stray) = keys.into_iter().find(|key| !known.contains(key)) {
        return Err(refused(stray, NamedLeavesRefusal::NotASource));
    }

    let items: Vec<(&P, Option<&str>)> = sources
        .iter()
        .map(|source| (*source, names.get(source).copied()))
        .collect();
    landing_clash_with(&items, destination, identity, P::file_id).map_err(|clash| match clash {
        LandingClash::NotPlain { leaf, refusal } => WriteOperationError::InvalidName {
            path: destination.landing_text(&leaf),
            message: format!("Not a plain filename: {refusal:?}").into(),
        },
        LandingClash::SameName { landing } => refused(Borrow::<P>::borrow(&landing), NamedLeavesRefusal::SameName),
        LandingClash::OntoASource { landing } => {
            refused(Borrow::<P>::borrow(&landing), NamedLeavesRefusal::OntoASource)
        }
        LandingClash::AlreadyInDestination { source } => {
            refused(Borrow::<P>::borrow(&source), NamedLeavesRefusal::AlreadyInDestination)
        }
        // `landing_clash` never answers this one; it's `check_own_names`'.
        LandingClash::SharedOwnName { name, first, second } => WriteOperationError::DuplicateSourceNames {
            name,
            first: Borrow::<P>::borrow(&first).shown_text(),
            second: Borrow::<P>::borrow(&second).shown_text(),
        },
    })?;
    for source in sources {
        let Some(leaf) = names.get(source) else { continue };
        destination.landing_length_ok(leaf)?;
    }
    Ok(())
}

/// Why items can't land in a folder under the names chosen for them, for
/// [`TransferLeaves::check_landings`]. `P` is the path space's owned path: `PathBuf` for
/// that public check, `AppPathBuf` inside a typed start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandingClash<P = PathBuf> {
    /// A chosen name isn't one plain, visible leaf.
    NotPlain {
        /// The name as chosen (an empty or `..` one has no landing to name it by).
        leaf: String,
        /// Which rule the name breaks.
        refusal: PlainLeafRefusal,
    },
    /// Two items would land under one name, compared ignoring case and Unicode form.
    SameName {
        /// Where the second one would land.
        landing: P,
    },
    /// An item would land where another item of the same batch is.
    OntoASource {
        /// That place.
        landing: P,
    },
    /// An item already sits in the destination folder, so naming it there is a
    /// rename, not a transfer.
    AlreadyInDestination {
        /// That item.
        source: P,
    },
    /// Two items keeping their own names share one (byte-exact) on a route
    /// whose start refuses that. Only [`TransferLeaves::check_own_names`]
    /// answers this.
    SharedOwnName {
        /// The name they share.
        name: String,
        /// The first item carrying it.
        first: P,
        /// The second one.
        second: P,
    },
}

impl TransferLeaves {
    /// The per-source landing rules a transfer's start enforces, by name
    /// alone, for a caller that checks a batch ahead of starting it (an AI
    /// proposal, so a refusal reaches the model while it can still fix the
    /// call). Each item is a source and the name chosen for it, `None` to keep
    /// its own; the start runs these same rules, plus `dev+ino` identity where
    /// it can stat. `transfer/DETAILS.md` § "Named destinations".
    pub fn check_landings(items: &[(&Path, Option<&str>)], destination: &Path) -> Result<(), LandingClash> {
        landing_clash(items, destination, LeafIdentity::Names)
    }

    /// The rule a transfer's start enforces on sources that all KEEP their own
    /// names, for a caller that checks a batch ahead of starting it (an AI
    /// proposal's plain list of paths). Where both ends sit on a local path the
    /// native engines run, and the started operation refuses two sources sharing
    /// a name (byte-exact, `validation::validate_landings_are_distinct`). The
    /// volume engines take them, so this passes there. A batch that names its
    /// sources asks [`Self::check_landings`] instead, which folds, and the native
    /// engines land two sources named apart apart whatever their own names.
    /// `transfer/DETAILS.md` § "Named destinations".
    pub fn check_own_names(
        sources: &[&Path],
        source_volume: &dyn Volume,
        dest_volume: &dyn Volume,
    ) -> Result<(), LandingClash> {
        if native_roots(source_volume, dest_volume).is_none() {
            return Ok(());
        }
        match first_shared_name(sources.iter().copied()) {
            Some((name, first, second)) => Err(LandingClash::SharedOwnName {
                name: name.to_string_lossy().into_owned(),
                first: first.to_path_buf(),
                second: second.to_path_buf(),
            }),
            None => Ok(()),
        }
    }
}

/// A path space a transfer's leaves are checked in: the native engines' `Path` (by name,
/// and by `dev+ino` where it can stat) or the app paths a remote route or a zip's inner
/// path walks (by name alone, `AppPath`). The clash rules ([`landing_clash_with`]) are
/// written once over it, so the two spaces can't drift apart. Implemented for `Path` and
/// `AppPath` only.
pub(crate) trait LeafPath: ToOwned + Ord + Hash {
    /// Where the plain leaf `leaf`, chosen as app text, lands in this folder, for the clash
    /// rules: `Err` when it lands as no one name here.
    ///
    /// # Errors
    ///
    /// The plain-leaf rule a typed join refuses it by (a `\` under a drive folder, where
    /// Windows reads a subfolder).
    fn chosen_landing(&self, leaf: &str) -> Result<Self::Owned, PlainLeafRefusal>;

    /// The text a refusal names `leaf`'s landing in this folder by, joined by text (a name
    /// no rule has passed yet).
    fn landing_text(&self, leaf: &str) -> String;

    /// Where `source` lands in this folder under its own name, with that name folded;
    /// `None` when it has none.
    fn own_landing(&self, source: &Self, identity: LeafIdentity) -> Option<(Self::Owned, String)>;

    /// This path under [`fold_name`], whole, for the per-source comparisons.
    fn folded(&self, identity: LeafIdentity) -> String;

    /// The folder this path sits in.
    fn folder(&self, identity: LeafIdentity) -> Option<&Self>;

    /// Whether this path has a last name (a root has none).
    fn has_name(&self) -> bool;

    /// The text a refusal names this path by.
    fn shown_text(&self) -> String;

    /// The path-length rule for `leaf` landing in this folder
    /// (`validation::validate_path_length`).
    ///
    /// # Errors
    ///
    /// As `validate_path_length`.
    fn landing_length_ok(&self, leaf: &str) -> Result<(), WriteOperationError>;

    /// This path's file id ([`file_id`]); `None` where it can't stat (always, for an
    /// app path, which [`LeafIdentity::Names`] never stats).
    fn file_id(&self) -> Option<FileId>;
}

impl LeafPath for Path {
    fn chosen_landing(&self, leaf: &str) -> Result<PathBuf, PlainLeafRefusal> {
        Ok(sibling_in(self, leaf))
    }

    fn landing_text(&self, leaf: &str) -> String {
        crate::wire_paths::engine_text(&sibling_in(self, leaf))
    }

    fn own_landing(&self, source: &Path, identity: LeafIdentity) -> Option<(PathBuf, String)> {
        let own = own_leaf(source, identity)?;
        Some((landing_at(self, own), fold_name(&own.to_string_lossy()).into_owned()))
    }

    /// Its components first, so a trailing `/` or a `.` can't make one folder two. On a
    /// [`LeafIdentity::Names`] route the app path's canonical text, split by [`app_reading`].
    fn folded(&self, identity: LeafIdentity) -> String {
        if let Some(app) = app_reading(self, identity) {
            return fold_name(&app.wire()).into_owned();
        }
        let normal: PathBuf = self.components().collect();
        fold_name(&normal.to_string_lossy()).into_owned()
    }

    fn folder(&self, identity: LeafIdentity) -> Option<&Path> {
        folder_of(self, identity)
    }

    fn has_name(&self) -> bool {
        self.file_name().is_some()
    }

    fn shown_text(&self) -> String {
        crate::wire_paths::engine_text(self)
    }

    fn landing_length_ok(&self, leaf: &str) -> Result<(), WriteOperationError> {
        validate_path_length(&sibling_in(self, leaf))
    }

    fn file_id(&self) -> Option<FileId> {
        file_id(self)
    }
}

/// An app path's leaves split, join, and fold by the app path's own rules, so on Windows
/// a POSIX server's `a\b.txt` is one name in its folder, ❌ never `b.txt` in `a`. Its
/// refusals name it as the engine's errors do (`failed_path_text`), byte for byte what the
/// `std::path` check showed.
impl LeafPath for AppPath {
    fn chosen_landing(&self, leaf: &str) -> Result<AppPathBuf, PlainLeafRefusal> {
        let name = AppName::from_listed_text(leaf).map_err(|_| PlainLeafRefusal::Separator)?;
        named_child(&self.to_canonical().unwrap_or(Cow::Borrowed(self)), &name).map_err(|_| PlainLeafRefusal::Separator)
    }

    /// The engine's error text for this folder (`failed_path_text`) and `leaf`, joined with
    /// a `/` as `unique_name::sibling_in` joined them.
    fn landing_text(&self, leaf: &str) -> String {
        let mut text = failed_path_text(self);
        if !text.ends_with('/') {
            text.push('/');
        }
        text.push_str(leaf);
        text
    }

    fn own_landing(&self, source: &AppPath, _identity: LeafIdentity) -> Option<(AppPathBuf, String)> {
        let own = source.file_name()?;
        let landing = named_child(&self.to_canonical().unwrap_or(Cow::Borrowed(self)), own).ok()?;
        Some((landing, fold_name(&own.wire()).into_owned()))
    }

    /// The canonical twin's text, so a trailing `/` or a `.` can't make one folder two.
    fn folded(&self, _identity: LeafIdentity) -> String {
        match self.to_canonical() {
            Ok(canonical) => fold_name(&canonical.wire()).into_owned(),
            Err(_) => fold_name(&self.wire()).into_owned(),
        }
    }

    fn folder(&self, _identity: LeafIdentity) -> Option<&AppPath> {
        self.parent()
    }

    fn has_name(&self) -> bool {
        self.file_name().is_some()
    }

    fn shown_text(&self) -> String {
        failed_path_text(self)
    }

    /// The text the `std::path` check measured ([`Self::landing_text`]) and its last name.
    fn landing_length_ok(&self, leaf: &str) -> Result<(), WriteOperationError> {
        validate_path_length_text(&self.landing_text(leaf), Some(leaf))
    }

    fn file_id(&self) -> Option<FileId> {
        None
    }
}

/// [`TransferLeaves::check_landings`] with the identity the caller can afford, in the
/// order a person would fix them: the names themselves, then how they meet
/// each other and the sources.
fn landing_clash(
    items: &[(&Path, Option<&str>)],
    destination: &Path,
    identity: LeafIdentity,
) -> Result<(), LandingClash> {
    landing_clash_with(items, destination, identity, file_id)
}

/// [`landing_clash`] in either path space, with its stat as a seam. `Names` mode never
/// calls `stat`: it runs for remote routes (whose paths mean nothing on this disk) and on
/// a tokio worker for an AI proposal, where one stat of a hung mount stalls it.
fn landing_clash_with<P: LeafPath + ?Sized, Id: Copy + Eq + Hash>(
    items: &[(&P, Option<&str>)],
    destination: &P,
    identity: LeafIdentity,
    stat: impl Fn(&P) -> Option<Id>,
) -> Result<(), LandingClash<P::Owned>> {
    for (_, leaf) in items {
        let Some(leaf) = leaf else { continue };
        if let Err(refusal) = cmdr_fs::validation::validate_plain_leaf(leaf) {
            return Err(LandingClash::NotPlain {
                leaf: (*leaf).to_string(),
                refusal,
            });
        }
    }

    // Where each source lands, its own name included: a renamed item can
    // collide with one that kept its name as easily as with another rename.
    let mut landings: Vec<(&P, P::Owned)> = Vec::with_capacity(items.len());
    let mut taken: HashSet<String> = HashSet::with_capacity(items.len());
    for (source, chosen) in items {
        // A chosen leaf is app text; an own name is the path's.
        let (landing, key) = match chosen {
            Some(leaf) => match destination.chosen_landing(leaf) {
                Ok(landing) => (landing, fold_name(leaf).into_owned()),
                Err(refusal) => {
                    return Err(LandingClash::NotPlain {
                        leaf: (*leaf).to_string(),
                        refusal,
                    });
                }
            },
            None => match destination.own_landing(source, identity) {
                Some(own) => own,
                None => continue,
            },
        };
        if !taken.insert(key) {
            return Err(LandingClash::SameName { landing });
        }
        landings.push((source, landing));
    }

    // A landing on another source replaces it before it's read (a copy) or
    // turns "a to b, b to c" into a lost file when the order runs wrong (a
    // move). Compared folded, and by file id where both have one, which catches
    // the same item reached through another spelling or a symlinked folder.
    let by_name: HashMap<String, &P> = items.iter().map(|(s, _)| (s.folded(identity), *s)).collect();
    let by_inode: HashMap<Id, &P> = match identity {
        LeafIdentity::NamesAndInodes => items.iter().filter_map(|(s, _)| Some((stat(s)?, *s))).collect(),
        LeafIdentity::Names => HashMap::new(),
    };
    for (source, landing) in landings {
        let at: &P = landing.borrow();
        let onto = by_name.get(&at.folded(identity)).or_else(|| match identity {
            LeafIdentity::NamesAndInodes => stat(at).and_then(|id| by_inode.get(&id)),
            LeafIdentity::Names => None,
        });
        // Landing on ITSELF is the next rule's, not a chain.
        if onto.is_some_and(|other| *other != source) {
            return Err(LandingClash::OntoASource { landing });
        }
    }

    // Names go to OTHER folders. One already in the destination is a rename,
    // and the same-volume move's identity guard would drop a case-only one.
    let destination_key = destination.folded(identity);
    let destination_id = (identity == LeafIdentity::NamesAndInodes)
        .then(|| stat(destination))
        .flatten();
    for (source, _) in items {
        let Some(parent) = source.folder(identity) else {
            continue;
        };
        let already_there =
            parent.folded(identity) == destination_key || destination_id.is_some_and(|id| stat(parent) == Some(id));
        if already_there {
            return Err(LandingClash::AlreadyInDestination {
                source: (*source).to_owned(),
            });
        }
    }
    Ok(())
}

/// Where the plain name `leaf` lands in `destination`, for the clash rules, the
/// refusals' text, and the length check: joined by text with the folder's own `/`
/// (`unique_name::sibling_in`), so on Windows a POSIX folder takes `/dst/b.txt`,
/// ❌ never `/dst\b.txt` (one name in `/` to the volume). A native folder the OS
/// spells with `\` joins as `Path::join` did.
fn landing_at(destination: &Path, leaf: &OsStr) -> PathBuf {
    match leaf.to_str() {
        Some(text) => sibling_in(destination, text),
        // allowed-std-join: a name that isn't UTF-8 is a native name on a local route.
        None => destination.join(leaf),
    }
}

/// `path` read as the canonical app path its own text is, on a route whose paths
/// ARE app paths ([`LeafIdentity::Names`]: an AI proposal's, `check_landings`), so on
/// Windows a POSIX server's `a\b.txt` is one name in its folder, ❌ never `b.txt` in
/// `a`. No crossing: the app path borrows the path's text, so every split below is a
/// slice of it. `None` on a local route, whose native paths the OS splits by its own
/// rules, and for text that isn't UTF-8, holds an escape-range code point, or isn't
/// canonical, which keeps the `std::path` reading byte for byte. On macOS and Linux
/// both readings split such text alike. A typed start checks its app paths as they are
/// ([`validate_transfer_leaves_at`]).
fn app_reading(path: &Path, identity: LeafIdentity) -> Option<&AppPath> {
    let text = path.to_str().filter(|text| !text.chars().any(is_escape))?;
    (identity == LeafIdentity::Names)
        .then(|| AppPath::from_normalized(text).ok())
        .flatten()
}

/// `path`'s last name, split as [`app_reading`] splits it.
fn own_leaf(path: &Path, identity: LeafIdentity) -> Option<&OsStr> {
    match app_reading(path, identity) {
        // `app` holds no escape, so its name's wire text is a slice of `path`'s own text.
        Some(app) => app.file_name().and_then(|name| match name.wire() {
            Cow::Borrowed(text) => Some(OsStr::new(text)),
            Cow::Owned(_) => None,
        }),
        None => path.file_name(),
    }
}

/// `path`'s folder, split as [`app_reading`] splits it.
fn folder_of(path: &Path, identity: LeafIdentity) -> Option<&Path> {
    match app_reading(path, identity) {
        // `app` reads `path`'s own text, which holds no escape, so its folder is the ancestor
        // of `path` whose text is the folder's: no path is built from text.
        Some(app) => app.parent().and_then(|parent| {
            let len = parent.wire().len();
            path.ancestors().find(|ancestor| ancestor.as_os_str().len() == len)
        }),
        None => path.parent(),
    }
}

/// `path`'s file id, the one [`crate::validation::lands_on_itself`] goes by; `None` when it
/// doesn't exist or the OS gives no id, which leaves the name rules alone.
fn file_id(path: &Path) -> Option<FileId> {
    proven_id(path)
}

/// Which way an archive changeset goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Changeset {
    Into,
    OutOf,
}

/// Refuses per-source names on a route that can't honour them: an archive
/// changeset (copy or move into a zip, move out of one), whose plan never takes
/// more than one leaf. Every other engine names each source. A single leaf passes, and so
/// does a Retry [out of](Changeset::OutOf) a zip, whose extract is an ordinary copy.
pub(crate) fn refuse_per_source_leaves_here(
    leaves: &TransferLeaves,
    changeset: Changeset,
    destination: &AppPath,
) -> Result<(), WriteOperationError> {
    let is_a_retry_out = changeset == Changeset::OutOf && leaves.is_headed();
    if leaves.is_per_source() && !is_a_retry_out {
        return Err(WriteOperationError::NamedLeavesRefused {
            path: failed_path_text(destination),
            reason: NamedLeavesRefusal::RouteCannotName,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name-only check runs for remote routes (whose paths mean nothing on
    /// this disk) and on a tokio worker for an AI proposal, so one stat of a
    /// hung mount would stall it: `Names` mode must never touch the disk.
    #[test]
    fn names_mode_never_stats() {
        let items: Vec<(&Path, Option<&str>)> = vec![
            (Path::new("/Volumes/hung/a.txt"), Some("b.txt")),
            (Path::new("/Volumes/hung/c.txt"), None),
        ];
        let stat = |path: &Path| -> Option<(u64, u64)> { panic!("statted {}", path.display()) };
        let result = landing_clash_with(&items, Path::new("/Volumes/hung/dest"), LeafIdentity::Names, stat);
        assert_eq!(result, Ok(()));
    }

    fn names_only(items: &[(&str, Option<&str>)], destination: &str) -> Result<(), LandingClash> {
        let items: Vec<(&Path, Option<&str>)> = items.iter().map(|(s, n)| (Path::new(*s), *n)).collect();
        TransferLeaves::check_landings(&items, Path::new(destination))
    }

    /// A remote route's paths are app paths: a POSIX server's `a\b.txt` is ONE name in its
    /// folder on every host, where Windows' `std::path` split it into `b.txt` in `a`.
    #[test]
    fn a_backslash_name_is_one_name_on_a_names_route() {
        // A chosen `a\b.txt` lands beside `/dst/a`, not onto `/dst/a/b.txt`.
        assert_eq!(names_only(&[("/dst/a/b.txt", Some("a\\b.txt"))], "/dst"), Ok(()));
        // Two own names that differ by a `\` don't clash.
        assert_eq!(
            names_only(&[("/src/a\\b.txt", None), ("/src/b.txt", None)], "/dst"),
            Ok(())
        );
        // A source already in the destination is one, whatever its name holds.
        assert_eq!(
            names_only(&[("/dst/a\\b.txt", Some("c.txt"))], "/dst"),
            Err(LandingClash::AlreadyInDestination {
                source: PathBuf::from("/dst/a\\b.txt")
            })
        );
        // Hostile-looking chosen names land as one name, or are refused as no plain one.
        for one_name in ["foo\\..", "..\\bar", "a:b", "x.", "C:\\x"] {
            assert_eq!(
                names_only(&[("/src/a.txt", Some(one_name))], "/dst"),
                Ok(()),
                "{one_name:?}"
            );
        }
        for not_plain in ["/etc/x", "x ", ".."] {
            assert!(
                matches!(
                    names_only(&[("/src/a.txt", Some(not_plain))], "/dst"),
                    Err(LandingClash::NotPlain { .. })
                ),
                "{not_plain:?}"
            );
        }
    }

    #[test]
    fn names_and_inodes_mode_stats_landings_and_destination() {
        let items: Vec<(&Path, Option<&str>)> = vec![(Path::new("/src/a.txt"), Some("b.txt"))];
        let statted = std::cell::RefCell::new(Vec::new());
        let stat = |path: &Path| {
            statted.borrow_mut().push(path.to_path_buf());
            None::<(u64, u64)>
        };
        let result = landing_clash_with(&items, Path::new("/dest"), LeafIdentity::NamesAndInodes, stat);
        assert_eq!(result, Ok(()));
        let statted = statted.into_inner();
        assert!(statted.contains(&PathBuf::from("/dest/b.txt")), "{statted:?}");
        assert!(statted.contains(&PathBuf::from("/dest")), "{statted:?}");
    }

    fn typed(text: &str) -> AppPathBuf {
        AppPathBuf::parse(text, cmdr_fs::app_path::PathFlavor::Posix).expect("a POSIX app path")
    }

    /// A typed start checks its app paths as they are, by name, and names a refusal as the
    /// engine's errors do: two sources named alike, a source already in the destination,
    /// and a source sent with a trailing `/` still found under its key.
    #[test]
    fn a_typed_route_checks_its_leaves_by_the_app_paths_rules() {
        let sources = [typed("/src/a.txt"), typed("/src/b.txt")];
        let same = TransferLeaves::per_source([
            (typed("/src/a.txt"), "c.txt".to_owned()),
            (typed("/src/b.txt"), "C.txt".to_owned()),
        ]);
        let same = validate_transfer_leaves_at(&same, &sources, &typed("/dst"));
        assert!(
            matches!(&same, Err(WriteOperationError::NamedLeavesRefused { path, reason: NamedLeavesRefusal::SameName }) if path == "/dst/C.txt"),
            "{same:?}"
        );
        let at_home = TransferLeaves::per_source([(typed("/src/a.txt"), "d.txt".to_owned())]);
        let home = validate_transfer_leaves_at(&at_home, &sources, &typed("/src"));
        assert!(
            matches!(&home, Err(WriteOperationError::NamedLeavesRefused { path, reason: NamedLeavesRefusal::AlreadyInDestination }) if path == "/src/a.txt"),
            "{home:?}"
        );
        let slashed = AppPath::from_listed_row("/src/a.txt/")
            .expect("a row spelling")
            .into_owned();
        let slashed = validate_transfer_leaves_at(&at_home, &[slashed, typed("/src/b.txt")], &typed("/dst"));
        assert!(slashed.is_ok(), "{slashed:?}");
    }
}
