//! Whether git's own settings hide untracked files: `status.showUntrackedFiles`.
//!
//! A dotfiles repo has the home folder as its worktree, so every file in it that isn't a
//! dotfile is untracked. Its owner sets `status.showUntrackedFiles=no`, git stops looking
//! for them, and so does Cmdr: the walk then reads tracked files only.

use gix::status::UntrackedFiles;

/// Whether git, asked about `repo` now, would leave untracked files out.
///
/// Read from disk on each call, from every place git keeps settings (the system's, the
/// user's, the repo's, the worktree's, and what those include): `repo` holds the config of
/// when it was opened, and a person turns this on because the pane in front of them is slow.
/// It opens a handful of files, so it belongs beside a walk, ❌ not on a cached answer's way
/// out. A config that can't be read now answers from `repo`'s own.
///
/// `normal` and `all` answer `false` like an unset value: `normal` is git's default, so
/// writing it down asks for nothing new.
pub(crate) fn hides_untracked_files(repo: &gix::Repository) -> bool {
    let mut current = repo.clone();
    // ❗ Read the setting off the reloaded repo and drop it, ❌ never walk with it: a reload
    // brings back the filter drivers `repo::without_filter_drivers` took out.
    let config = match current.reload() {
        Ok(current) => current.config_snapshot(),
        Err(_) => repo.config_snapshot(),
    };
    let setting = &gix::config::tree::Status::SHOW_UNTRACKED_FILES;
    config
        .string(setting)
        .and_then(|value| setting.try_into_show_untracked_files(value).ok())
        .is_some_and(|mode| mode == UntrackedFiles::None)
}

/// `platform` looking for untracked files in `mode`, or for none.
///
/// ❗ Every status walk that answers about untracked files goes through here, ❌ never through
/// gix's `untracked_files` alone: `Repository::status` applies the setting `repo` was OPENED
/// with, and once that was `no`, a later `untracked_files` call silently does nothing.
pub(crate) fn looking_for_untracked<'repo, P>(
    platform: gix::status::Platform<'repo, P>,
    repo: &gix::Repository,
    mode: UntrackedFiles,
) -> gix::Result<gix::status::Platform<'repo, P>>
where
    P: gix::progress::Progress + 'static,
{
    let options = repo.dirwalk_options()?;
    Ok(platform
        .index_worktree_options_mut(|index_worktree| index_worktree.dirwalk_options = Some(options))
        .untracked_files(mode))
}
