//! Which folders a watch goes on: a root, minus what its index leaves out.
//!
//! inotify takes one watch per folder, and `notify` has no way to skip any. Asked for `/`, it
//! walks into `/proc` and `/sys` too: with 2,580 threads running, `/proc` alone took 35,700
//! watches and a second, out of a budget that's 65,536 on many machines, and not one of them
//! ever said anything (`notify` 9.0.1, Linux 6.18, 2026-12-24). It would walk into a dead NFS
//! mount just as well, and hang there. So a folder with left-out ground below it is SPLIT: it's
//! watched alone, and so is each folder in it, whole or split in turn. Nothing watches what
//! appears in a split folder later, so [`Ground::watch_arrivals`] has to.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Weak};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use super::super::super::WatcherError;
use crate::indexing::paths::app_text::local_path;
use crate::indexing::scanner::{self, boot_tree_mounts};

/// What a volume's watch leaves out.
enum LeftOut {
    /// Nothing: a drive of its own is watched whole.
    Nothing,
    /// What the boot disk's scan never enters. Asked anew for each root, since mounts come
    /// and go.
    BootDisk,
    #[cfg(all(test, target_os = "linux"))]
    These(Vec<PathBuf>),
}

impl LeftOut {
    fn below(&self, root: &Path) -> Vec<PathBuf> {
        let mut paths = match self {
            Self::Nothing => Vec::new(),
            Self::BootDisk => {
                let mounts = boot_tree_mounts::current();
                let prefixes = scanner::EXCLUDED_PREFIXES
                    .iter()
                    .map(|prefix| prefix.trim_end_matches('/'));
                prefixes
                    .chain(mounts.mounts.iter().map(|mount| mount.raw.as_str()))
                    .filter_map(|path| Some(local_path(path)?.into_owned()))
                    .collect()
            }
            #[cfg(all(test, target_os = "linux"))]
            Self::These(paths) => paths.clone(),
        };
        paths.retain(|path| is_below(path, root));
        paths
    }
}

fn is_below(path: &Path, folder: &Path) -> bool {
    path != folder && path.starts_with(folder)
}

/// The ground one volume's watches cover.
pub(super) struct Ground {
    left_out: LeftOut,
    split: Mutex<HashSet<PathBuf>>,
}

impl Ground {
    pub(super) fn of(volume_root: &Path) -> Self {
        Self::leaving_out(if volume_root == Path::new("/") {
            LeftOut::BootDisk
        } else {
            LeftOut::Nothing
        })
    }

    fn leaving_out(left_out: LeftOut) -> Self {
        Self {
            left_out,
            split: Mutex::default(),
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn without(paths: Vec<PathBuf>) -> Self {
        Self::leaving_out(LeftOut::These(paths))
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn leaves_out(&self, path: &Path) -> bool {
        let above = path.parent().unwrap_or(path);
        self.left_out.below(above).iter().any(|out| out == path)
    }

    /// Watch `root` and what's below it. Fails when the OS refuses `root` itself or the watch
    /// budget runs out; a folder below that it refuses costs only itself.
    pub(super) fn watch(&self, watcher: &Mutex<RecommendedWatcher>, root: &Path) -> Result<(), WatcherError> {
        self.watch_folder(watcher, root, &self.left_out.below(root))
            // The cause without its paths: `notify` appends the root it was given, which the
            // variant already carries typed.
            .map_err(|e| WatcherError::WatchRefused {
                root: root.to_path_buf(),
                cause: notify::Error::new(e.kind).to_string(),
            })
    }

    fn watch_folder(
        &self,
        watcher: &Mutex<RecommendedWatcher>,
        folder: &Path,
        left_out: &[PathBuf],
    ) -> notify::Result<()> {
        if !left_out.iter().any(|path| is_below(path, folder)) {
            return watcher.lock_ignore_poison().watch(folder, RecursiveMode::Recursive);
        }
        // Watched before it's listed, so a folder made in between is one or the other's.
        self.split.lock_ignore_poison().insert(folder.to_path_buf());
        watcher
            .lock_ignore_poison()
            .watch(folder, RecursiveMode::NonRecursive)?;
        for entry in cmdr_fs::dir_read::read_dir(folder)
            .map_err(notify::Error::io)?
            .flatten()
        {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) || left_out.contains(&path) {
                continue;
            }
            match self.watch_folder(watcher, &path, left_out) {
                Err(e) if matches!(e.kind, notify::ErrorKind::MaxFilesWatch) => return Err(e),
                Err(e) => log::debug!("Watcher: can't watch {}: {:?}", LogPrivate::dir_path(&path), e.kind),
                Ok(()) => {}
            }
        }
        Ok(())
    }

    /// Watch a folder `event` says arrived in a split one. ❗ Before the event is forwarded: the
    /// loop answers it by walking the folder, and what that walk misses the watch has to hear.
    ///
    /// `watcher` is weak because its end is what ends the thread this runs on.
    pub(super) fn watch_arrivals(&self, watcher: &Weak<Mutex<RecommendedWatcher>>, event: &notify::Event) {
        use notify::EventKind;
        use notify::event::{ModifyKind, RenameMode};

        if !matches!(
            event.kind,
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To))
        ) {
            return;
        }
        for path in &event.paths {
            let in_a_split = path
                .parent()
                .is_some_and(|parent| self.split.lock_ignore_poison().contains(parent));
            if !in_a_split || !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            let left_out = path
                .parent()
                .map(|parent| self.left_out.below(parent))
                .unwrap_or_default();
            if left_out.contains(path) {
                continue;
            }
            let Some(watcher) = watcher.upgrade() else { return };
            if let Err(e) = self.watch_folder(&watcher, path, &left_out) {
                log::debug!("Watcher: can't watch {}: {:?}", LogPrivate::dir_path(path), e.kind);
            }
        }
    }
}
