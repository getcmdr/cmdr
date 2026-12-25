//! A mounted share's listing, played on the local disk: a file that's listed under a name its
//! own lookup doesn't reach. Unlike a [`super::PretendListing`], the folder really lists it, so
//! every walk, delete, and copy meets the file the way it meets one on the share: the row's path
//! opens the other file of that name (or nothing), and the folder it's in never empties.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::dir_read::hidden_loops::played::plain;
use crate::ignore_poison::IgnorePoison;

struct Played {
    dir: PathBuf,
    stored: OsString,
    listed: OsString,
}

impl Played {
    /// Whether it's played in `dir`, whichever of Windows' two forms `dir` comes in.
    fn is_in(&self, dir: &Path) -> bool {
        plain(&self.dir) == plain(dir)
    }
}

static PLAYED: Mutex<Vec<Played>> = Mutex::new(Vec::new());
/// How many are played, so a listing pays one relaxed load while none is.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// While it lives, the folder lists its entry `stored` as `listed`.
#[must_use = "the entry lists under its own name again when the guard drops"]
pub struct PlayedTwin {
    dir: PathBuf,
    stored: OsString,
}

impl PlayedTwin {
    /// Makes `dir`, a folder this test alone uses, list its entry `stored` as `listed`. With
    /// another entry really called `listed` they're two files under one name; with none, `listed`
    /// is a file no lookup finds.
    pub fn of(dir: &Path, stored: &str, listed: &str) -> Self {
        let mut played = PLAYED.lock_ignore_poison();
        played.push(Played {
            dir: dir.to_path_buf(),
            stored: stored.into(),
            listed: listed.into(),
        });
        COUNT.store(played.len(), Ordering::Relaxed);
        Self {
            dir: dir.to_path_buf(),
            stored: stored.into(),
        }
    }
}

impl Drop for PlayedTwin {
    fn drop(&mut self) {
        let mut played = PLAYED.lock_ignore_poison();
        played.retain(|twin| twin.dir != self.dir || twin.stored != self.stored);
        COUNT.store(played.len(), Ordering::Relaxed);
    }
}

/// Whether `dir` lists an entry under another name for a living [`PlayedTwin`].
pub fn plays_twins_in(dir: &Path) -> bool {
    COUNT.load(Ordering::Relaxed) > 0 && PLAYED.lock_ignore_poison().iter().any(|twin| twin.is_in(dir))
}

/// What a living [`PlayedTwin`] makes `dir` list its entry `name` as.
pub(crate) fn listed_as(dir: &Path, name: &OsStr) -> Option<OsString> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let played = PLAYED.lock_ignore_poison();
    (played.iter())
        .find(|twin| twin.is_in(dir) && twin.stored == name)
        .map(|twin| twin.listed.clone())
}
