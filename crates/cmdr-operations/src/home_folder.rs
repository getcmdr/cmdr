//! What nobody does to the person's own home folder, or a folder that holds it
//! (`/Users`, `/`): delete or trash it (the files go), or move or rename it
//! (macOS then looks for the account in the wrong place; a move onto another
//! volume is copy-then-delete besides). Each start refuses it typed
//! (`write_start.rs`, `routing.rs`, `rename.rs`, `rename/bulk/by_move.rs`), so
//! every caller (a person, MCP, an AI suggestion) hits it. The frontend asks
//! [`Operations::home_folder_guard`] BEFORE it opens a confirm dialog or the
//! rename editor, so no confirm UI ever shows for a refused one; the delete
//! dialog's scan preview refuses too (`scan_preview.rs`), a backstop.
//!
//! The home folder is the host's answer (`OperationsBuilder::home_folder`): the
//! app's real one, the browser demo's `/Users/you`. Only the default volume holds
//! it. Other people's home folders stay deletable.
//!
//! How a source is compared:
//! - Lexically first, with `~` expanded, `.` and `..` folded, and trailing
//!   slashes dropped. That's the whole check on a host with no local disk (the
//!   browser demo), whose volume has no symlinks.
//! - On the local disk, also by FILE IDENTITY: the source's `lstat` (dev, inode)
//!   against `stat` of the home folder and each folder above it. That catches a
//!   path through a symlinked folder, another letter case on a case-insensitive
//!   volume, and a firmlink twin (`/System/Volumes/Data/Users`). `lstat`, so a
//!   symlink POINTING AT the home folder stays deletable: removing it removes
//!   the link, never the folder. A source's own `lstat` runs only when its parent
//!   folder (one `stat` per distinct parent) is a folder above the home
//!   (`ParentVerdicts`), so 200,000 siblings cost one `stat`.

use std::path::{Component, Path, PathBuf};

use super::Operations;
use super::mutation_error::MutationError;
use super::types::{HomeFolderAction, HomeFolderRelation, WriteOperationError};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::file_identity::{FileId, Follow};

mod platform;

/// A source that names the home folder, or a folder holding it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HomeFolderHit {
    /// The source as the caller sent it, `~` expanded.
    pub(crate) path: String,
    pub(crate) relation: HomeFolderRelation,
}

// ❌ No `From<HomeFolderHit>` for the wire types: `module-cycles` reads an impl
// as the module defining the type it produces, which welds this module and
// `types` into a cycle. Each caller builds its variant from the fields.

impl Operations {
    /// The first of `sources` (on `volume_id`) a delete or trash must refuse for
    /// the home folder's sake, if any.
    ///
    /// Typed: on the local disk each source crosses down once (`to_native`) for the lexical
    /// and file-identity checks (a source with no native form, a scheme path, names nothing
    /// there); on a host with no disk (the browser demo) each is compared with the home
    /// folder as app paths, which hold no `.`, `..`, or trailing `/` to fold.
    pub(crate) fn home_folder_hit(&self, volume_id: &str, sources: &[AppPathBuf]) -> Option<HomeFolderHit> {
        if volume_id != cmdr_fs::volume::DEFAULT_VOLUME_ID {
            return None;
        }
        if self.host().volumes().local_disk(volume_id).is_some() {
            let home = self.host().home_folder()?;
            let natives: Vec<PathBuf> = sources.iter().filter_map(|source| source.native_if_any()).collect();
            return home_folder_hit(home, &natives, true);
        }
        let home = self.host().home_on_volume()?;
        sources.iter().find_map(|source| typed_home_hit(home, source))
    }

    /// The typed refusal `action` on `sources` (on `volume_id`) would meet for the
    /// home folder's sake, or `None` when it may go ahead. A lexical compare per
    /// source, plus on the local disk a `stat` per folder above the home, a `stat`
    /// per distinct parent, and an `lstat` per source whose parent is a folder above
    /// the home. Blocking: the app asks it off the main thread. The frontend asks it
    /// before any confirm UI renders.
    pub fn home_folder_guard(
        &self,
        volume_id: &str,
        sources: &[AppPathBuf],
        action: HomeFolderAction,
    ) -> Option<WriteOperationError> {
        self.home_folder_hit(volume_id, sources)
            .map(|hit| WriteOperationError::HomeFolder {
                path: hit.path,
                relation: hit.relation,
                action,
            })
    }

    /// [`Self::home_folder_guard`] for an instant rename, as its typed refusal.
    pub(crate) fn home_folder_rename_guard(&self, volume_id: &str, from: &AppPath) -> Result<(), MutationError> {
        match self.home_folder_hit(volume_id, &[from.to_owned()]) {
            Some(hit) => Err(MutationError::HomeFolder {
                path: hit.path,
                relation: hit.relation,
            }),
            None => Ok(()),
        }
    }
}

/// The lexical rule of [`home_folder_hit`] over a typed `source`, for a host with no local
/// disk: equality or ancestry with its typed home folder.
fn typed_home_hit(home: &AppPath, source: &AppPath) -> Option<HomeFolderHit> {
    use cmdr_fs::app_path::PathArithmetic;
    let relation = if source == home {
        HomeFolderRelation::IsHome
    } else if PathArithmetic::starts_with(home, source) {
        HomeFolderRelation::HoldsHome
    } else {
        return None;
    };
    Some(HomeFolderHit {
        path: source.wire().into_owned(),
        relation,
    })
}

/// [`Operations::home_folder_hit`]'s rule over a home folder in hand. `on_disk`
/// adds the file-identity check, for a host whose default volume is the local
/// disk.
pub(crate) fn home_folder_hit(home: &Path, sources: &[PathBuf], on_disk: bool) -> Option<HomeFolderHit> {
    let lexical_home = lexical(&without_verbatim(home));
    let identities = on_disk.then(|| HomeIdentities::of(home));
    let mut parents = ParentVerdicts::new();

    sources.iter().find_map(|source| {
        // A typed source crosses down verbatim on Windows (`\\?\D:\…`), the home folder
        // doesn't, and `std` reads the two prefixes as different components: compared (and
        // named in the refusal) in the plain spelling, or no source ever matched there.
        let expanded = without_verbatim(&expand_tilde(source, home)).into_owned();
        let lexical_source = lexical(&expanded);
        let relation = if lexical_source == lexical_home {
            Some(HomeFolderRelation::IsHome)
        } else if lexical_home.starts_with(&lexical_source) {
            Some(HomeFolderRelation::HoldsHome)
        } else {
            identities
                .as_ref()
                .filter(|ids| parents.may_hold(ids, &expanded))
                .and_then(|ids| ids.relation_of(&expanded))
        }?;
        Some(HomeFolderHit {
            path: crate::wire_paths::engine_text(&expanded),
            relation,
        })
    })
}

/// `~` and `~/rest` as `home` and `home/rest`; anything else unchanged. `~user`
/// isn't ours to expand, so it stays a name.
fn expand_tilde(path: &Path, home: &Path) -> PathBuf {
    let mut components = path.components();
    match components.next() {
        Some(Component::Normal(first)) if first == "~" => match components.as_path() {
            rest if rest.as_os_str().is_empty() => home.to_path_buf(),
            // allowed-std-join: the home folder's native path
            rest => home.join(rest),
        },
        _ => path.to_path_buf(),
    }
}

/// `path` with a Windows verbatim drive or UNC prefix (`\\?\D:`, `\\?\UNC\server\share`)
/// (the one [`AppPath::to_native`] writes) respelled plain (`D:`, `\\server\share`); any other
/// path as it is. Touches no disk.
fn without_verbatim(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::ffi::OsString;
    use std::path::Prefix;

    // No `cfg`: a POSIX path has no prefix component, so it comes back as it is.
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return std::borrow::Cow::Borrowed(path);
    };
    let plain = match prefix.kind() {
        Prefix::VerbatimDisk(letter) => OsString::from(format!("{}:", char::from(letter))),
        Prefix::VerbatimUNC(server, share) => {
            let mut plain = OsString::from(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
            plain
        }
        _ => return std::borrow::Cow::Borrowed(path),
    };
    let mut out = PathBuf::from(plain);
    for component in components {
        out.push(component.as_os_str());
    }
    std::borrow::Cow::Owned(out)
}

/// `path` with `.` dropped, `..` folded into its parent (never above the root),
/// and trailing slashes gone. Touches no disk.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                // At the root, `..` is the root itself.
                if out.file_name().is_some() {
                    out.pop();
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The file ids of the home folder and of every folder above it, under each
/// spelling the disk gives it. Empty where the OS gives no file id, which leaves
/// the lexical check alone. Every id here is read BY PATH (`FileId::at`): `std`'s
/// metadata carries none on Windows, where reading it off a `Metadata` left the
/// whole identity check silently off.
struct HomeIdentities {
    home: Vec<FileId>,
    holders: Vec<FileId>,
}

impl HomeIdentities {
    fn of(home: &Path) -> Self {
        let canonical = cmdr_fs::disk::canonicalize(home).unwrap_or_else(|_| lexical(home));
        let twin = platform::data_volume_twin(&canonical);
        let spellings: Vec<PathBuf> = std::iter::once(canonical).chain(twin).collect();
        let mut home_ids = Vec::new();
        let mut holders = Vec::new();
        for spelling in &spellings {
            if let Some(id) = FileId::at(spelling, Follow::Links) {
                home_ids.push(id);
            }
            for ancestor in spelling.ancestors().skip(1) {
                if let Some(id) = FileId::at(ancestor, Follow::Links) {
                    holders.push(id);
                }
            }
        }
        Self {
            home: home_ids,
            holders,
        }
    }

    /// Whether `folder` (followed, as a path through it is) is a folder above the home
    /// folder, under any spelling. A `stat` that fails answers `true`: the doubt goes to
    /// the per-source check.
    fn holds_home(&self, folder: &Path) -> bool {
        FileId::at(folder, Follow::Links).is_none_or(|id| self.holders.contains(&id))
    }

    fn relation_of(&self, source: &Path) -> Option<HomeFolderRelation> {
        // The link itself (`lstat`): a symlink to the home folder is its own file, and
        // deleting it removes only the link.
        let id = FileId::at(source, Follow::NotLinks)?;
        if self.home.contains(&id) {
            Some(HomeFolderRelation::IsHome)
        } else if self.holders.contains(&id) {
            Some(HomeFolderRelation::HoldsHome)
        } else {
            None
        }
    }
}

/// Which parent folders can hold a source that is (or holds) the home folder, asked
/// once per distinct parent: a source of 200,000 siblings costs one `stat`, not
/// 200,000 `lstat`s on the main path (#1948, 5 s at 200k).
///
/// Why one parent answers for its children: a folder that IS the home folder has a
/// folder above the home as its parent, and a folder HOLDING it has one too (`/` has
/// no parent and is caught lexically). A folder has one parent, as folders aren't hard
/// linked (APFS, HFS+, ext4, NTFS), so a child of any other folder is never either.
/// The parent is compared by identity, `stat` followed, so a symlinked, case-folded,
/// or firmlinked spelling of it still qualifies.
///
/// ❌ Not where `platform::FOLDER_HAS_ONE_PARENT` is false (Linux: a bind mount shows
/// the home folder, or a folder above it, at an unrelated path with the same identity,
/// under a parent that holds nothing). There every source keeps its own `lstat`.
struct ParentVerdicts {
    by_parent: std::collections::HashMap<PathBuf, bool>,
}

impl ParentVerdicts {
    fn new() -> Self {
        Self {
            by_parent: std::collections::HashMap::new(),
        }
    }

    /// Whether `source`'s own identity is worth an `lstat`.
    fn may_hold(&mut self, identities: &HomeIdentities, source: &Path) -> bool {
        if !platform::FOLDER_HAS_ONE_PARENT {
            return true;
        }
        // No file name (a trailing `..`): its parent isn't the folder above it.
        let (Some(parent), Some(_)) = (source.parent(), source.file_name()) else {
            return true;
        };
        if let Some(&verdict) = self.by_parent.get(parent) {
            return verdict;
        }
        let verdict = identities.holds_home(parent);
        self.by_parent.insert(parent.to_path_buf(), verdict);
        verdict
    }
}

#[cfg(test)]
#[path = "home_folder_tests.rs"]
mod tests;
