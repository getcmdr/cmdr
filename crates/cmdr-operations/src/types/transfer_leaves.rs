//! Where each top-level source of a copy or move lands, by name.

use crate::source_keys;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf};

use serde::{Deserialize, Serialize, Serializer};

/// The name each top-level source of a copy or move takes inside the
/// destination folder: its own, the one leaf a single source's caller chose,
/// a name per source, or the place below the destination each was headed for
/// ([`Self::headed`]). The destination argument still names the parent.
///
/// Every route asks [`Self::leaf_of`] (or [`Self::chosen_for`] where another
/// rename may also apply), so no route can honor a name another forgets. The
/// routed start validates it once, before the operation is admitted
/// (`leaf_validation::validate_transfer_leaves`), and nothing downstream checks it
/// again: a source the binding or the queue prunes later simply never asks.
///
/// On the wire it is the optional `destinationName`, a single leaf. The
/// per-source forms are never on the wire: only Rust builds them, and serializing
/// one refuses rather than drop its names.
/// `transfer/DETAILS.md` § "Named destinations".
// DEFAULT-OK: every source keeps its own name, which is what a transfer that
// named nothing asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "Option<String>")]
pub struct TransferLeaves {
    form: Form,
}

// DEFAULT-OK: keeping every name is what a transfer that named nothing asks for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Form {
    /// Every source keeps its own name.
    #[default]
    Own,
    /// The ONE source lands as this leaf.
    Single(Leaf),
    /// Each keyed source lands as its leaf; any other keeps its own name. Keyed
    /// by the source's app path by the per-source key rule (`source_keys.rs`),
    /// re-keyed where the engine re-roots its sources ([`TransferLeaves::rebased`]).
    PerSource(HashMap<AppPathBuf, Leaf>),
    /// Each source of a Retry lands at its place BELOW the destination, whose text is a relative path
    /// (`deep/b.txt`; no app name holds a `/`). Keyed as `PerSource` is, and every source has one.
    Headed(HashMap<AppPathBuf, Leaf>),
}

/// A chosen leaf: the app text it was sent as, and the native name a LOCAL engine joins.
///
/// ❗ The text is the APP spelling (the transfer dialog maps an untouched box back to the
/// source's own name, escapes and all), so a name that isn't Unicode text (`caf\xE9.txt`)
/// arrives as its escape. The local engines join an `OsStr` onto a native path, and the
/// escape's own UTF-8 there names a DIFFERENT file (`caf` + U+10FEE9, seen on the Linux E2E:
/// a copy landed as `636166f48fbba9…`). So the native name is the text decoded through
/// [`AppName::to_native`], once, here; `None` for text no native name spells, which the start's
/// validation refuses before any engine asks (`leaf_validation.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Leaf {
    text: String,
    native: Option<OsString>,
    /// For a `Headed` one: how many of the folders right above its place may be made.
    may_make: usize,
}

impl Leaf {
    fn new(text: String) -> Self {
        let native = native_leaf(&text);
        Self {
            text,
            native,
            may_make: 0,
        }
    }

    /// One at `below`, a path below the destination.
    fn headed(below: String, may_make: usize) -> Self {
        let native: Option<PathBuf> = below.split('/').map(native_leaf).collect();
        Self {
            text: below,
            native: native.map(PathBuf::into_os_string),
            may_make,
        }
    }
}

/// The native name a local engine joins for `leaf`, app text: every escape decoded to the
/// byte or unit it stands for. `None` for text that is no plain name or that no native name
/// spells (a NUL, the other alphabet's escape, a Windows `:`).
pub(crate) fn native_leaf(leaf: &str) -> Option<OsString> {
    AppName::from_app_spelling(leaf).ok()?.to_native().ok()
}

impl TransferLeaves {
    /// The one source lands as `leaf`.
    pub fn single(leaf: impl Into<String>) -> Self {
        Self {
            form: Form::Single(Leaf::new(leaf.into())),
        }
    }

    /// Each source in `names` lands as its leaf, and every other source keeps
    /// its own name. Keys are the app paths the transfer's start is given; a key
    /// that names no source refuses at the start, typed. No names at all is the
    /// same as [`Self::default`].
    pub fn per_source(names: impl IntoIterator<Item = (AppPathBuf, String)>) -> Self {
        let names: HashMap<AppPathBuf, Leaf> = names
            .into_iter()
            .map(|(source, leaf)| (source_keys::key(&source), Leaf::new(leaf)))
            .collect();
        if names.is_empty() {
            return Self::default();
        }
        Self {
            form: Form::PerSource(names),
        }
    }

    /// Each source lands at a place below the destination, for a Retry of what stayed
    /// (`routing/retry.rs`): the source, that place as names joined by `/`, and how many of the folders
    /// right above it may be made if they aren't there (`transfer/headed_folders.rs`).
    pub(crate) fn headed(places: impl IntoIterator<Item = (AppPathBuf, String, usize)>) -> Self {
        Self {
            form: Form::Headed(
                places
                    .into_iter()
                    .map(|(source, below, may_make)| (source_keys::key(&source), Leaf::headed(below, may_make)))
                    .collect(),
            ),
        }
    }

    /// Whether each source lands at a place of its own below the destination ([`Self::headed`]).
    pub(crate) fn is_headed(&self) -> bool {
        matches!(self.form, Form::Headed(_))
    }

    /// The place below the destination `source` is headed for, and how many of the folders right above
    /// it may be made. `None` for every other form.
    pub(crate) fn headed_below(&self, source: &AppPath) -> Option<(&str, usize)> {
        match &self.form {
            Form::Headed(places) => places
                .get(&source_keys::key(source))
                .map(|leaf| (leaf.text.as_str(), leaf.may_make)),
            Form::Own | Form::Single(_) | Form::PerSource(_) => None,
        }
    }

    /// The sources [`Self::headed`] knows a place for.
    pub(crate) fn headed_sources(&self) -> impl Iterator<Item = &AppPath> {
        let places = match &self.form {
            Form::Headed(places) => Some(places),
            Form::Own | Form::Single(_) | Form::PerSource(_) => None,
        };
        places
            .into_iter()
            .flat_map(|places| places.keys().map(|source| &**source))
    }

    /// Whether every source keeps its own name: nothing to validate, so a start that would
    /// convert its paths just to check leaves skips the conversion.
    pub(crate) fn names_nothing(&self) -> bool {
        matches!(self.form, Form::Own)
    }

    /// The single-source leaf, for the validation that refuses it on a batch.
    pub(crate) fn single_leaf(&self) -> Option<&str> {
        match &self.form {
            Form::Single(leaf) => Some(&leaf.text),
            Form::Own | Form::PerSource(_) | Form::Headed(_) => None,
        }
    }

    /// The per-source names keyed as the start files them (`source_keys::key`), for the
    /// validation of a route whose paths are app paths (a remote volume, a zip's inner
    /// path); `None` for the other forms.
    pub(crate) fn per_source_names_at(&self) -> Option<HashMap<&AppPath, &str>> {
        match &self.form {
            Form::PerSource(names) => Some(
                names
                    .iter()
                    .map(|(source, leaf)| (&**source, leaf.text.as_str()))
                    .collect(),
            ),
            Form::Own | Form::Single(_) | Form::Headed(_) => None,
        }
    }

    /// The per-source names keyed in the local engine's `std::path` spelling, the frame of
    /// the native sources the both-local validation checks them against; `None` for the
    /// other forms.
    pub(crate) fn per_source_names(&self) -> Option<HashMap<PathBuf, &str>> {
        match &self.form {
            Form::PerSource(names) => Some(
                names
                    .iter()
                    .filter_map(|(source, leaf)| Some((source_keys::native_of(source)?, leaf.text.as_str())))
                    .collect(),
            ),
            Form::Own | Form::Single(_) | Form::Headed(_) => None,
        }
    }

    /// Whether this names its sources one by one, by paths that have to stay as they are.
    pub(crate) fn is_per_source(&self) -> bool {
        matches!(self.form, Form::PerSource(_) | Form::Headed(_))
    }

    /// The per-source entries as `change` makes them, in the same form; the forms without any as they are.
    fn with_entries(self, change: impl FnOnce(HashMap<AppPathBuf, Leaf>) -> HashMap<AppPathBuf, Leaf>) -> Self {
        let form = match self.form {
            Form::PerSource(names) => match change(names) {
                none if none.is_empty() => Form::Own,
                names => Form::PerSource(names),
            },
            // ❗ Never `Own` when it runs empty: a source without a place is refused, not taken along.
            Form::Headed(places) => Form::Headed(change(places)),
            form @ (Form::Own | Form::Single(_)) => form,
        };
        Self { form }
    }

    /// The same leaves keyed the way the engine will walk the sources: `to`
    /// maps each source path, exactly as it maps the sources themselves. The
    /// both-local facades re-root sources onto their volume (`src_root.join(p)`)
    /// and call this in the same step, so a key can't drift from its source.
    /// Each key crosses to the start's `std::path` spelling, is mapped there, and comes
    /// back typed, so the native bodies' lookups ([`Self::chosen_for`]) find it.
    #[must_use]
    pub(crate) fn rebased(self, to: impl Fn(&Path) -> PathBuf) -> Self {
        self.with_entries(|names| {
            let rekeyed = names.into_iter().map(|(source, leaf)| {
                // A key with no native spelling names no native source: it stays as filed.
                let rebased = source_keys::native_of(&source).and_then(|native| source_keys::native_key(&to(&native)));
                (rebased.unwrap_or(source), leaf)
            });
            rekeyed.collect()
        })
    }

    /// The same leaves with each source where `to` puts it, for a start that moves its sources
    /// the same way (`serving_root.rs`).
    #[must_use]
    pub(crate) fn placed(self, to: impl Fn(AppPathBuf) -> AppPathBuf) -> Self {
        self.with_entries(|names| names.into_iter().map(|(source, leaf)| (to(source), leaf)).collect())
    }

    /// The same leaves without the ones chosen for anything but `sources`: a start refuses a name for
    /// an item it isn't given.
    #[must_use]
    pub(crate) fn only_for(self, sources: &[AppPathBuf]) -> Self {
        self.with_entries(|mut names| {
            let given: HashSet<_> = sources.iter().map(|source| source_keys::key(source)).collect();
            names.retain(|source, _| given.contains(source));
            names
        })
    }

    /// The leaf `source` lands as when its caller chose one; `None` when it keeps its own.
    /// For a body holding the source in the start's `std::path` spelling.
    fn chosen_leaf(&self, source: &Path) -> Option<&Leaf> {
        match &self.form {
            Form::Own => None,
            Form::Single(leaf) => Some(leaf),
            Form::PerSource(names) | Form::Headed(names) => names.get(&source_keys::native_key(source)?),
        }
    }

    /// The name `source` lands as when its caller chose one, as the app text it was sent,
    /// for a body holding the source typed (the volume engines), looked up as the start
    /// filed it. The volume engine reads the name by the app
    /// path's rules (`transfer/volume/listed_name.rs::top_level`), so a POSIX server's
    /// `a\b.txt` stays one name on Windows. ❗ A [headed](Self::headed) one is a path: names joined by `/`.
    pub(crate) fn chosen_name_at(&self, source: &AppPath) -> Option<&str> {
        match &self.form {
            Form::Own => None,
            Form::Single(leaf) => Some(&leaf.text),
            Form::PerSource(names) | Form::Headed(names) => {
                names.get(&source_keys::key(source)).map(|leaf| leaf.text.as_str())
            }
        }
    }

    /// The chosen name for the LOCAL engines, which join it onto a native path the OS spells: the leaf's native name, each escape decoded (`Leaf`'s doc), ❌
    /// never the app text as an `OsStr`. A leaf no native name spells (the start's
    /// validation refused it first) keeps the source's own name.
    pub(crate) fn chosen_for(&self, source: &Path) -> Option<&OsStr> {
        self.chosen_leaf(source)?.native.as_deref()
    }

    /// [`Self::chosen_name_at`] for a source in the start's `std::path` spelling.
    pub(crate) fn chosen_text(&self, source: &Path) -> Option<&str> {
        self.chosen_leaf(source).map(|leaf| leaf.text.as_str())
    }

    /// The chosen app text for `source` when no native name spells it, for the local
    /// starts' refusal (`validation::validate_landings_are_distinct`); `None` when the
    /// source keeps its own name or its chosen one crosses.
    pub(crate) fn chosen_text_without_native(&self, source: &Path) -> Option<&str> {
        self.chosen_leaf(source)
            .filter(|leaf| leaf.native.is_none())
            .map(|leaf| leaf.text.as_str())
    }

    /// The name `source` lands as: the chosen one, else its own. `None` only
    /// for a path with no final component, which no route transfers by name.
    pub(crate) fn leaf_of<'a>(&'a self, source: &'a Path) -> Option<&'a OsStr> {
        let own = source.file_name()?;
        Some(self.chosen_for(source).unwrap_or(own))
    }
}

// The bindings describe exactly what serde reads and writes: one optional leaf.
impl specta::Type for TransferLeaves {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <Option<String> as specta::Type>::definition(types)
    }
}

impl From<Option<String>> for TransferLeaves {
    fn from(single: Option<String>) -> Self {
        Self {
            form: single.map_or(Form::Own, |leaf| Form::Single(Leaf::new(leaf))),
        }
    }
}

impl Serialize for TransferLeaves {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.form {
            Form::Own => serializer.serialize_none(),
            Form::Single(leaf) => serializer.serialize_some(&leaf.text),
            // One leaf can't say it, and dropping the names would land every
            // file under its old name with nobody told.
            Form::PerSource(_) | Form::Headed(_) => Err(serde::ser::Error::custom(
                "per-source transfer names never go on the wire",
            )),
        }
    }
}

#[cfg(test)]
#[path = "transfer_leaves_wire_tests.rs"]
mod wire_tests;
