//! What git says about ONE path: tracked and clean, changed, untracked, or ignored.
//!
//! [`list_status`](crate::list_status) lists CHANGED entries only, so absence there can mean
//! clean, ignored, or outside the repo. This answers the single path instead: an index lookup
//! says whether git tracks it, the ignore stack (`.gitignore`, `info/exclude`, the global
//! file) says whether a rule covers an untracked one, and a status walk limited to the path
//! by a literal pathspec says whether a tracked one changed. No full-repo walk, no cache.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gix::bstr::{BStr, BString, ByteSlice as _};
use gix::status::UntrackedFiles;

use crate::fault_guard::GuardedRead;
use crate::repo::RepoHandle;
use crate::status::{EntryStatusCode, index_worktree_to_entry, tree_index_to_entry};
use crate::untracked::{hides_untracked_files, looking_for_untracked};
use cmdr_fs::volume::git_error::{FriendlyGitError, FriendlyGitErrorKind};

/// What git says about one path in a worktree ([`path_status`]).
///
/// ❗ Only `Clean` says git holds every byte of it: a host may tell a person git can bring a
/// `Clean` item back, and ❌ nothing else. A folder is `Clean` only when every tracked file under
/// it matches the last commit AND nothing untracked or ignored sits beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStatus {
    /// Tracked, and identical to the last commit (for a folder: all of it, with nothing else
    /// inside).
    Clean,
    /// Tracked, with changes no commit holds, staged or not; or a tracked folder holding
    /// untracked files.
    Changed,
    /// Git doesn't track it, and no ignore rule covers it or a folder above it.
    Untracked,
    /// Git doesn't track it, and an ignore rule covers it or a folder above it.
    Ignored,
    /// Tracked, but git doesn't hold all of it: a folder whose tracked files match the last
    /// commit and that also holds ignored files, or a submodule, whose own worktree is another
    /// repo's. In a repo that hides untracked files (`status.showUntrackedFiles=no`), also a
    /// folder holding some: its owner asked not to hear of them, and git still can't restore them.
    TrackedInPart,
}

/// What git says about `relative` (`/`-separated, relative to the worktree root; empty for
/// the root itself) in `repo`. `is_folder` says whether the item is a folder, which decides
/// how the index and the ignore rules read it.
///
/// Blocking: an index read, the ignore files, and for a tracked item a status walk limited
/// to that path. Run it on a blocking thread.
pub fn path_status(repo: &RepoHandle, relative: &str, is_folder: bool) -> Result<PathStatus, FriendlyGitError> {
    let local = repo.to_thread_local();
    let work_dir = local
        .workdir()
        .ok_or_else(|| FriendlyGitError::new(FriendlyGitErrorKind::BareRepo, ""))?
        .to_path_buf();
    let canonical_root = work_dir.canonicalize().unwrap_or(work_dir);
    let read = GuardedRead::over(repo, &canonical_root);
    let relative = relative.trim_matches('/');
    read.vouch(classify(&local, relative, is_folder, &read.stop_flag()))
}

fn classify(
    repo: &gix::Repository,
    relative: &str,
    is_folder: bool,
    stop: &Arc<AtomicBool>,
) -> Result<PathStatus, FriendlyGitError> {
    let index = repo.index_or_empty().map_err(corrupt)?;
    let path: &BStr = relative.as_bytes().as_bstr();
    let own_entry = index.entry_by_path(path);
    if own_entry.is_some_and(|entry| entry.mode == gix::index::entry::Mode::COMMIT) {
        // A submodule: its commit is the outer repo's, its files another repo's.
        let dirty = crate::repo::dirty_submodule_paths(repo, stop)
            .iter()
            .any(|p| p == relative);
        return Ok(if dirty || walk(repo, relative, UntrackedFiles::None, stop)?.changed {
            PathStatus::Changed
        } else {
            PathStatus::TrackedInPart
        });
    }
    let tracked = if is_folder {
        relative.is_empty() && !index.entries().is_empty()
            || index
                .prefixed_entries(format!("{relative}/").as_bytes().as_bstr())
                .is_some_and(|e| !e.is_empty())
    } else {
        own_entry.is_some()
    };
    if !tracked {
        return Ok(if is_ignored(repo, &index, relative, is_folder)? {
            PathStatus::Ignored
        } else {
            PathStatus::Untracked
        });
    }
    // Only a folder can hold untracked files, so a file's walk never looks for them.
    let hides_untracked = is_folder && hides_untracked_files(repo);
    let untracked = if is_folder && !hides_untracked {
        UntrackedFiles::Collapsed
    } else {
        UntrackedFiles::None
    };
    let seen = walk(repo, relative, untracked, stop)?;
    Ok(if seen.changed || seen.untracked {
        PathStatus::Changed
    } else if seen.ignored || (hides_untracked && holds_more_than_git(repo, &index, relative, stop)?) {
        PathStatus::TrackedInPart
    } else {
        PathStatus::Clean
    })
}

/// Whether the folder `relative` holds anything git doesn't, untracked or ignored, for a repo
/// whose walks don't look. `Clean` promises it holds nothing of the kind, so somebody has to.
///
/// ❗ It stops at the first find, which is what makes looking affordable where the setting is on:
/// a home folder full of untracked files answers at once, and only a folder with nothing but
/// tracked files is read to the end. That's why it's gix's plain folder walk: ❌ a status
/// iterator dropped early leaves its walk running (gix 0.91).
fn holds_more_than_git(
    repo: &gix::Repository,
    index: &gix::index::State,
    relative: &str,
    stop: &Arc<AtomicBool>,
) -> Result<bool, FriendlyGitError> {
    use gix::dir::{EntryRef, entry::Status, walk};

    struct FirstFind<'a> {
        relative: &'a str,
        found: bool,
    }
    impl walk::Delegate for FirstFind<'_> {
        fn emit(&mut self, entry: EntryRef<'_>, _collapsed_into: Option<Status>) -> walk::Action {
            let not_in_git = matches!(entry.status, Status::Untracked | Status::Ignored(_));
            if not_in_git && concerns(self.relative, &entry.rela_path.to_str_lossy()) {
                self.found = true;
                return walk::Action::Break(());
            }
            walk::Action::Continue(())
        }
    }

    // Each item as it's met: collapsing a folder into one entry reads all of it first.
    let options = repo
        .dirwalk_options()
        .map_err(corrupt)?
        .emit_untracked(walk::EmissionMode::Matching)
        .emit_ignored(Some(walk::EmissionMode::Matching));
    let mut first = FirstFind { relative, found: false };
    let walked = repo
        .dirwalk(index, only(relative), stop, options, &mut first)
        .map_err(corrupt)?;
    // gix skips a folder it can't read and counts it. Nobody can vouch for what's in there.
    Ok(first.found || walked.dirwalk.read_dir_errors > 0)
}

/// Whether an ignore rule covers `relative` or any folder above it. Once git ignores a
/// folder, nothing below it can be un-ignored, so the first covered folder answers.
fn is_ignored(
    repo: &gix::Repository,
    index: &gix::index::State,
    relative: &str,
    is_folder: bool,
) -> Result<bool, FriendlyGitError> {
    if relative.is_empty() {
        return Ok(false);
    }
    let mut stack = repo
        .excludes(
            index,
            None,
            gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped,
        )
        .map_err(corrupt)?;
    let parts: Vec<&str> = relative.split('/').collect();
    for end in 1..=parts.len() {
        let prefix = parts[..end].join("/");
        let folder = end < parts.len() || is_folder;
        let mode = folder.then_some(gix::index::entry::Mode::DIR);
        let platform = stack
            .at_entry(prefix.as_bytes().as_bstr(), mode)
            .map_err(|e| FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e))?;
        if platform.is_excluded() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What a status walk limited to `relative` saw.
#[derive(Default)]
struct Seen {
    /// A tracked change: staged or not, a conflict, a deletion.
    changed: bool,
    untracked: bool,
    ignored: bool,
}

/// The pathspec for `relative` alone (everything under it, for a folder; all of it for the
/// worktree root). ❗ `literal`, so a `*` or `?` in a name is a character, ❌ never a glob. ❗ `top`,
/// so it's read from the worktree root: gix, like git, otherwise reads it from the process's own
/// folder, and a Cmdr started inside the repo would find no change where there is one.
fn only(relative: &str) -> Vec<BString> {
    if relative.is_empty() {
        Vec::new()
    } else {
        vec![BString::from(format!(":(top,literal){relative}"))]
    }
}

/// One status walk over [`only`] `relative`. With `untracked` as
/// `None` it reads tracked files only, and sees neither untracked nor ignored ones.
fn walk(
    repo: &gix::Repository,
    relative: &str,
    untracked: UntrackedFiles,
    stop: &Arc<AtomicBool>,
) -> Result<Seen, FriendlyGitError> {
    let work_dir = repo
        .workdir()
        .ok_or_else(|| FriendlyGitError::new(FriendlyGitErrorKind::BareRepo, ""))?;
    let platform = repo
        .status(gix::progress::Discard)
        .map_err(corrupt)?
        .should_interrupt_owned(Arc::clone(stop))
        .index_worktree_submodules(crate::repo::submodule_status(false));
    let platform = looking_for_untracked(platform, repo, untracked)
        .map_err(corrupt)?
        .dirwalk_options(|options| options.emit_ignored(Some(gix::dir::walk::EmissionMode::CollapseDirectory)));
    let mut seen = Seen::default();
    for item in platform.into_iter(only(relative)).map_err(corrupt)? {
        let item = item.map_err(corrupt)?;
        let entry = match &item {
            gix::status::Item::IndexWorktree(change) => index_worktree_to_entry(change, work_dir),
            gix::status::Item::TreeIndex(change) => tree_index_to_entry(change),
        };
        let Some((path, code)) = entry else { continue };
        if !concerns(relative, &path) {
            continue;
        }
        match code {
            EntryStatusCode::Untracked => seen.untracked = true,
            EntryStatusCode::Ignored => seen.ignored = true,
            _ => seen.changed = true,
        }
    }
    Ok(seen)
}

/// Whether a walk's `path` is about `relative`: the item itself, something under it, or a
/// collapsed folder above it. A sibling sharing its name's start (`sub-other` beside `sub`)
/// isn't.
fn concerns(relative: &str, path: &str) -> bool {
    let path = path.trim_end_matches('/');
    relative.is_empty()
        || path == relative
        || path.strip_prefix(relative).is_some_and(|rest| rest.starts_with('/'))
        || relative.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))
}

fn corrupt<E: std::error::Error + Send + Sync + 'static>(e: E) -> FriendlyGitError {
    FriendlyGitError::with_source(FriendlyGitErrorKind::CorruptRepo, e.to_string(), e)
}

#[cfg(test)]
#[path = "path_status_tests.rs"]
mod tests;
