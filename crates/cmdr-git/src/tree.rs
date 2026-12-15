//! Tree walks for ref tips and commits.
//!
//! `list_tree` enumerates a commit's tree at a path; `get_tree_entry`
//! returns a single `FileEntry`. Both surface the executable bit through
//! `FileEntry.permissions` so cross-volume copy preserves it.
//!
//! Every lookup here answers [`Lookup`]: `Ok(None)` is "that path isn't in
//! this snapshot", which the portal turns into `VolumeError::NotFound`, while
//! `Err` is reserved for a repo that couldn't answer at all.

use std::borrow::Cow;

use crate::row_path::RowPath;
use cmdr_fs::app_path::{escape_bytes, unescape_bytes};
use gix::bstr::BString;

use gix::object::tree::EntryKind;

use cmdr_fs::entry::FileEntry;

use crate::Lookup;
use crate::column_meta::recursive_tree_size;
use crate::repo::RepoHandle;
use crate::snapshot_dates;
use cmdr_fs::volume::git_error::{FriendlyGitError, FriendlyGitErrorKind};

/// Per-blob byte cap for cross-volume copies and previews. Above this we
/// surface a friendly "blob too big" rather than allocate the whole thing.
pub const MAX_BLOB_BYTES: u64 = 256 * 1024 * 1024;

/// Lists tree entries at `sub_path` inside the commit pointed to by `commit_id`.
///
/// `sub_path` uses forward slashes; an empty string means the commit's
/// root tree. `display_parent` is the absolute virtual path the entries
/// should appear under (used to build each entry's `path`).
pub fn list_tree(
    handle: &RepoHandle,
    commit_id: gix::ObjectId,
    sub_path: &str,
    display_parent: &RowPath,
) -> Lookup<Vec<FileEntry>> {
    let repo = handle.to_thread_local();
    let Some(tree) = resolve_tree_at(&repo, commit_id, sub_path)? else {
        return Ok(None);
    };

    // Per-file Modified dates: each entry's date reflects the most recent
    // commit that touched it (or any file underneath, for subdirs). Falls
    // back to the snapshot date when an entry hasn't been touched within
    // the walk cap. See `snapshot_dates` for the algorithm.
    let snapshot_secs = commit_committer_secs(&repo, commit_id);
    let per_file_dates = snapshot_dates::decode_per_file_dates(handle, commit_id, sub_path).unwrap_or_default();

    let mut out = Vec::new();
    for entry in tree.iter() {
        let entry =
            entry.map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
        // The row's name is git's bytes through the bytes door, so a literal escape-range code
        // point stays literal and a name that isn't UTF-8 lists as its escape. `name` is its
        // SPELLED text, what this module walks and keys dates by.
        let raw: &[u8] = entry.filename();
        let name = escape_bytes(raw).into_owned();
        let kind = entry.mode().kind();
        // A name that is no name (`..`, an empty one) is a hostile repo's: no row, since a
        // copy or delete of it would act on another folder.
        let Some(mut fe) = display_parent.child(raw).and_then(|display_path| {
            display_path.listed_row(raw, matches!(kind, EntryKind::Tree), matches!(kind, EntryKind::Link))
        }) else {
            continue;
        };
        apply_kind(&mut fe, kind, &repo, entry.oid())?;
        fe.icon_id = pick_icon_id(&fe);
        if matches!(kind, EntryKind::Tree) {
            // Recursive byte total so dir sizes inside snapshots aren't
            // blank. Cheap because we already have the entry's tree id.
            let sub = if sub_path.is_empty() {
                name.clone()
            } else {
                format!("{}/{}", sub_path, name)
            };
            if let Some(bytes) = recursive_tree_size(&repo, commit_id, &sub) {
                fe.size = Some(bytes);
                fe.recursive_size = Some(bytes);
            }
        }
        // Per-file date if we found one in the walk; otherwise fall back to
        // the snapshot's commit date so the cell never reads as blank.
        let entry_secs = per_file_dates.get(&name).copied().or(snapshot_secs);
        if let Some(s) = entry_secs {
            fe.modified_at = Some(s);
        }
        out.push(fe);
    }

    // Stable order: dirs first, then case-insensitive name, matching what
    // local listings do.
    out.sort_by(|a, b| match (a.is_directory, b.is_directory) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.wire().to_lowercase().cmp(&b.name.wire().to_lowercase()),
    });

    Ok(Some(out))
}

/// Returns the `FileEntry` for a single tree entry at `sub_path` inside `commit_id`.
pub fn get_tree_entry(
    handle: &RepoHandle,
    commit_id: gix::ObjectId,
    sub_path: &str,
    display_path: &RowPath,
) -> Lookup<FileEntry> {
    let repo = handle.to_thread_local();
    if sub_path.is_empty() {
        let Some(mut fe) = display_path.clone().row(display_path.file_name(), true, false) else {
            return Ok(None);
        };
        fe.permissions = 0o755;
        fe.icon_id = "dir".to_string();
        return Ok(Some(fe));
    }

    let commit = repo
        .find_commit(commit_id)
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    let mut tree = commit
        .tree()
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;

    // Use peel_to_entry_by_path so any intermediate trees walk via the same gix path.
    let Some(entry) = tree
        .peel_to_entry(tree_names(sub_path))
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?
    else {
        return Ok(None);
    };

    let kind = entry.mode().kind();
    // The entry's own name is the sub-path's last, as git's bytes.
    let name = tree_names(sub_path).last().unwrap_or_default();
    let Some(mut fe) =
        display_path
            .clone()
            .row(&name, matches!(kind, EntryKind::Tree), matches!(kind, EntryKind::Link))
    else {
        return Ok(None);
    };
    apply_kind(&mut fe, kind, &repo, entry.oid())?;
    fe.icon_id = pick_icon_id(&fe);
    // Per-file date for the Modified cell. We compute the parent dir's
    // date map (cheap because the cache is shared with `list_tree`) and
    // pull the entry's name out. Falls back to the snapshot date.
    let (parent_path, leaf_name) = split_parent_and_leaf(sub_path);
    let per_file_dates = snapshot_dates::decode_per_file_dates(handle, commit_id, parent_path).unwrap_or_default();
    let entry_secs = per_file_dates
        .get(leaf_name)
        .copied()
        .or_else(|| commit_committer_secs(&repo, commit_id));
    if let Some(s) = entry_secs {
        fe.modified_at = Some(s);
    }
    if matches!(kind, EntryKind::Tree)
        && let Some(bytes) = recursive_tree_size(&repo, commit_id, sub_path)
    {
        fe.size = Some(bytes);
        fe.recursive_size = Some(bytes);
    }
    Ok(Some(fe))
}

/// Splits `sub_path` into `(parent_dir, leaf_name)` using forward slashes.
///
/// `"src/lib/mod.rs"` → `("src/lib", "mod.rs")`. `"foo"` → `("", "foo")`.
fn split_parent_and_leaf(sub_path: &str) -> (&str, &str) {
    match sub_path.rfind('/') {
        Some(idx) => (&sub_path[..idx], &sub_path[idx + 1..]),
        None => ("", sub_path),
    }
}

fn commit_committer_secs(repo: &gix::Repository, commit_id: gix::ObjectId) -> Option<u64> {
    let commit = repo.find_commit(commit_id).ok()?;
    let committer = commit.committer().ok()?;
    let time = committer.time().ok()?;
    u64::try_from(time.seconds).ok()
}

/// Resolves the commit's tree at `sub_path`, descending into nested trees.
pub(crate) fn resolve_tree_at<'r>(
    repo: &'r gix::Repository,
    commit_id: gix::ObjectId,
    sub_path: &str,
) -> Lookup<gix::Tree<'r>> {
    let commit = repo
        .find_commit(commit_id)
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    let mut tree = commit
        .tree()
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    if sub_path.is_empty() {
        return Ok(Some(tree));
    }
    let Some(entry) = tree
        .peel_to_entry(tree_names(sub_path))
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?
    else {
        return Ok(None);
    };
    // A blob where a directory was asked for is the same miss as a name that
    // isn't there: `<snapshot>/README.md/x` has no listing either way.
    if !matches!(entry.mode().kind(), EntryKind::Tree) {
        return Ok(None);
    }
    let obj = entry
        .object()
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    Ok(Some(obj.into_tree()))
}

/// Returns the blob's bytes (or a friendly error for too-large blobs).
pub fn read_blob(handle: &RepoHandle, blob_id: gix::ObjectId) -> Result<Vec<u8>, FriendlyGitError> {
    let repo = handle.to_thread_local();
    let header = repo
        .find_header(blob_id)
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    if header.size() > MAX_BLOB_BYTES {
        return Err(FriendlyGitError::new(
            FriendlyGitErrorKind::BlobTooLarge,
            blob_id.to_string(),
        ));
    }
    let blob = repo
        .find_blob(blob_id)
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    Ok(blob.data.clone())
}

/// A blob a path resolved to: its object and the mode its tree entry records.
pub struct BlobEntry {
    /// The blob's object id, for [`read_blob`].
    pub id: gix::ObjectId,
    /// The entry's permission bits ([`mode_of_kind`]), which is what keeps a
    /// script copied out of a snapshot executable.
    pub mode: u32,
}

/// Resolves the blob at a path inside a commit's tree.
pub fn lookup_blob(handle: &RepoHandle, commit_id: gix::ObjectId, sub_path: &str) -> Lookup<BlobEntry> {
    let repo = handle.to_thread_local();
    let commit = repo
        .find_commit(commit_id)
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    let mut tree = commit
        .tree()
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
    let Some(entry) = tree
        .peel_to_entry(tree_names(sub_path))
        .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?
    else {
        return Ok(None);
    };
    // A directory has no bytes to open, which reads the same way as a name
    // that isn't in the snapshot at all.
    let kind = entry.mode().kind();
    if !matches!(kind, EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link) {
        return Ok(None);
    }
    Ok(Some(BlobEntry {
        id: entry.object_id(),
        mode: mode_of_kind(kind),
    }))
}

/// A tree entry's kind IS its mode: what the listing reports and what a copy
/// out of the snapshot lands with.
fn mode_of_kind(kind: EntryKind) -> u32 {
    match kind {
        EntryKind::Blob => 0o644,
        EntryKind::Link => 0o777,
        EntryKind::BlobExecutable | EntryKind::Tree | EntryKind::Commit => 0o755,
    }
}

fn apply_kind(
    fe: &mut FileEntry,
    kind: EntryKind,
    repo: &gix::Repository,
    oid: &gix::hash::oid,
) -> Result<(), FriendlyGitError> {
    fe.permissions = mode_of_kind(kind);
    match kind {
        EntryKind::Tree => {}
        EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
            fe.size = blob_size(repo, oid);
        }
        EntryKind::Commit => {
            // Submodule pointer. `submodules.rs` sets `redirect_to_path` so
            // the FE opens the working dir directly; we surface as a dir.
            fe.is_directory = true;
        }
    }
    Ok(())
}

fn blob_size(repo: &gix::Repository, oid: &gix::hash::oid) -> Option<u64> {
    repo.find_header(oid.to_owned()).ok().map(|h| h.size())
}

fn pick_icon_id(fe: &FileEntry) -> String {
    if fe.is_symlink {
        return if fe.is_directory {
            "symlink-dir".into()
        } else {
            "symlink-file".into()
        };
    }
    if fe.is_directory {
        return "dir".into();
    }
    if let Some(ext) = extension_of(&fe.name.wire()) {
        return format!("ext:{}", ext.to_lowercase());
    }
    "file".into()
}

/// A tree entry name's extension, by `Path::extension`'s rule for one POSIX name: the
/// text after the last `.`, unless that dot leads the name (`.bashrc` has none) or the
/// name is `..`. A tree name is one name on every OS, so a `\` in it is just a character.
pub(crate) fn extension_of(name: &str) -> Option<&str> {
    if name == ".." {
        return None;
    }
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty()).then_some(extension)
}

/// The names of a `/`-separated SPELLED path inside a tree (each name its app spelling), as
/// gix's `peel_to_entry` walks them, each decoded to git's bytes:
/// what `Path::components` read from it on macOS and Linux (an empty name and a `.` past
/// the first drop), with `/` as the only separator on every OS, since a tree name may
/// hold a `\`.
pub(crate) fn tree_names(sub_path: &str) -> impl Iterator<Item = BString> + '_ {
    sub_path
        .split('/')
        .enumerate()
        .filter(|(at, name)| !name.is_empty() && (*at == 0 || *name != "."))
        // A foreign (unit) escape names no git entry: an empty name, which matches none.
        .map(|(_, name)| BString::from(unescape_bytes(name).map(Cow::into_owned).unwrap_or_default()))
}
