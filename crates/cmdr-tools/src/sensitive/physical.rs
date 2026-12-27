//! The physical spelling of a walked entry: where its folder REALLY is, so the leave-out judges the
//! anchored rules there too.
//!
//! The rules are multi-part anchors (`.var/app/org.mozilla.firefox`), and the engine's walk spells an
//! entry's path as the caller named its source or destination. A link above an anchor (`~/va` to
//! `~/.var/app`, or a destination `~/cfg` to `~/.config`) hides what sits under it from every anchored
//! rule on that spelling, so packing, copying, or landing through the link would carry a profile out or
//! plant a service in. The spelling here follows every link in the entry's FOLDER (through
//! `cmdr_fs::physical_walk`, the resolver every link-following gate shares) and keeps the entry's own
//! name: an entry is judged as the link it is, never followed.
//!
//! - **A folder that doesn't exist yet is resolved by its longest existing ancestor plus the missing
//!   tail** (like `resolve_existing_parts`): a landing's deeper folders are created later, as real
//!   folders, so the tail stays physical. ❌ Never "no answer": that would judge `cfg/systemd/user` on
//!   its lexical spelling while `cfg/systemd` doesn't exist.
//! - **One lstat per folder**: a folder's place is its PARENT's cached place plus one step, so a walk
//!   pays the full resolve once and an `lstat` per new folder after that.
//! - **Off the caller's thread, with a deadline that fails closed**: a miss resolves on a thread of
//!   its own and waits at most [`BUDGET`]; a mount that doesn't answer reads as [`Spelling::Unchecked`],
//!   which the callers hand on as `Grounds::no_answer`: never let through, ❌ and never called
//!   protected, since the engine waits for the share and asks again (#2594). That "no answer" isn't
//!   remembered, so the share's return is seen at once; a late answer is.
//! - **A mount that's gone is no answer either** (`platform::is_gone_mount`): its folder went with it, and a
//!   folder that isn't there would be judged by its name alone.
//! - A folder's answer is trusted for [`FRESH_FOR`]. No agent tool creates a link, so a link swapped
//!   inside that window is somebody else's doing, and the next operation sees it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::ignore_poison::IgnorePoison as _;
use cmdr_operations::host::Grounds;

use cmdr_fs::physical_walk::{WalkStop, resolve_physical, root_of, steps_of};

/// How long a folder's resolved place is trusted.
const FRESH_FOR: Duration = Duration::from_secs(2);
/// How long a resolve may take before the folder counts as unchecked.
const BUDGET: Duration = Duration::from_secs(2);
/// How many folders are remembered before the table starts over.
const MAX_FOLDERS: usize = 4_096;

/// What the physical judgment found for an entry.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Spelling {
    /// The spelling it already has (or a scheme path no disk resolves): the lexical judgment stands.
    Same,
    /// Where it really is.
    Real(String),
    /// Really somewhere the app has no spelling for, so no rule can judge it.
    NoAppText,
    /// Nothing proved where its folder goes in time: fail closed.
    Unchecked(Grounds),
}

/// A folder's place.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Real(PathBuf),
    Unchecked(Grounds),
}

/// What folders resolved to, and when.
pub(super) struct Cache {
    fresh_for: Duration,
    folders: Mutex<HashMap<PathBuf, (Instant, Place)>>,
}

static CACHE: LazyLock<Arc<Cache>> = LazyLock::new(|| Arc::new(Cache::new(FRESH_FOR)));

impl Cache {
    pub(super) fn new(fresh_for: Duration) -> Self {
        Self {
            fresh_for,
            folders: Mutex::default(),
        }
    }

    fn cached(&self, folder: &Path) -> Option<Place> {
        let table = self.folders.lock_ignore_poison();
        let (at, place) = table.get(folder)?;
        (at.elapsed() < self.fresh_for).then(|| place.clone())
    }

    fn remember(&self, folder: &Path, place: &Place) {
        if matches!(place, Place::Unchecked(_)) {
            return;
        }
        let mut table = self.folders.lock_ignore_poison();
        if table.len() >= MAX_FOLDERS {
            table.clear();
        }
        table.insert(folder.to_path_buf(), (Instant::now(), place.clone()));
    }

    /// Where `folder` really is: its parent's place plus one step (the step alone is looked at), the
    /// full walk only when that step is a link. A folder that isn't there keeps its name under its
    /// parent's real place.
    fn place_of(&self, folder: &Path) -> Place {
        if let Some(place) = self.cached(folder) {
            return place;
        }
        let place = match (folder.parent(), folder.file_name()) {
            (Some(parent), Some(name)) => match self.place_of(parent) {
                Place::Real(parent_real) => step(&parent_real, name, folder),
                unchecked @ Place::Unchecked(_) => unchecked,
            },
            // A root has no links in it.
            _ => Place::Real(folder.to_path_buf()),
        };
        self.remember(folder, &place);
        place
    }
}

/// `name` under `parent_real` (a place with no links), or the whole walk of `folder` when it is a link.
fn step(parent_real: &Path, name: &std::ffi::OsStr, folder: &Path) -> Place {
    let candidate = parent_real.join(name);
    match std::fs::symlink_metadata(&candidate) {
        Ok(meta) if !meta.is_symlink() => Place::Real(candidate),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && super::platform::is_gone_mount(&candidate) => {
            Place::Unchecked(Grounds::NO_ANSWER)
        }
        // Missing: it will be created as a real folder, so the tail stays where it is.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Place::Real(candidate),
        // A step under a plain file is a place inside an archive (`photos.zip/docs`): no disk link can
        // sit under a file, so it keeps its spelling like a missing folder does.
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => Place::Real(candidate),
        Ok(_) => match resolve_physical(root_of(folder), steps_of(folder).collect(), &mut |_| Ok::<(), ()>(())) {
            Ok(real) => Place::Real(real),
            // A link that leads nowhere yet: its target's missing tail is the same story as a missing
            // folder, but nothing says where it ends, so it isn't proved.
            Err(WalkStop::Io { error, .. }) => Place::Unchecked(why(&error)),
            Err(WalkStop::Refused { .. } | WalkStop::TooManyLinks) => Place::Unchecked(Grounds::REFUSED),
        },
        Err(error) => Place::Unchecked(why(&error)),
    }
}

/// Whether asking `error`'s place again may get an answer.
fn why(error: &std::io::Error) -> Grounds {
    match error.kind() {
        std::io::ErrorKind::PermissionDenied => Grounds::REFUSED,
        _ => Grounds::NO_ANSWER,
    }
}

/// `path` (app text) judged where its folder really is: see [`Spelling`].
pub(super) fn of_entry(path: &str) -> Spelling {
    of_entry_in(&CACHE, path, BUDGET)
}

pub(super) fn of_entry_in(cache: &Arc<Cache>, path: &str, budget: Duration) -> Spelling {
    let super::Reach::Native(native) = super::reach(path) else {
        return Spelling::Same;
    };
    let (Some(folder), Some(name)) = (native.parent(), native.file_name()) else {
        return Spelling::Same;
    };
    let place = match cache.cached(folder) {
        Some(place) => place,
        None => within(cache, folder, budget),
    };
    match place {
        Place::Unchecked(why) => Spelling::Unchecked(why),
        Place::Real(real_folder) => {
            let real = real_folder.join(name);
            match real == native {
                true => Spelling::Same,
                false => cmdr_fs::app_path::app_text::of_native(&real).map_or(Spelling::NoAppText, Spelling::Real),
            }
        }
    }
}

/// A miss resolved on a thread of its own, abandoned at `budget`.
fn within(cache: &Arc<Cache>, folder: &Path, budget: Duration) -> Place {
    let (send, answer) = channel();
    let (worker_cache, worker_folder) = (Arc::clone(cache), folder.to_path_buf());
    let spawned = std::thread::Builder::new()
        .name("sensitive-physical-entry".into())
        .spawn(move || {
            let _ = send.send(worker_cache.place_of(&worker_folder));
        });
    match (spawned, answer.recv_timeout(budget)) {
        (Ok(_), Ok(place)) => place,
        (Err(_), _) | (_, Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected)) => {
            Place::Unchecked(Grounds::NO_ANSWER)
        }
    }
}

#[cfg(all(test, unix))] // the cells place real temp folders and links
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let root = dir.path().canonicalize().expect("a real path");
        (dir, root)
    }

    fn fresh() -> Arc<Cache> {
        Arc::new(Cache::new(FRESH_FOR))
    }

    #[test]
    fn a_link_in_the_folder_is_followed() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("home/.var/app")).expect("folders");
        std::fs::create_dir_all(root.join("links")).expect("folders");
        symlink(root.join("home/.var"), root.join("links/v")).expect("a link");
        let spelling = of_entry_in(&fresh(), &text(&root.join("links/v/app/org.x")), BUDGET);
        assert_eq!(spelling, Spelling::Real(text(&root.join("home/.var/app/org.x"))));
    }

    #[test]
    fn an_entry_that_is_itself_a_link_is_judged_as_the_link() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("docs")).expect("folder");
        std::fs::create_dir_all(root.join("elsewhere")).expect("folder");
        symlink(root.join("elsewhere"), root.join("docs/l")).expect("a link");
        assert_eq!(
            of_entry_in(&fresh(), &text(&root.join("docs/l")), BUDGET),
            Spelling::Same,
            "the link's own name stays; its target isn't followed"
        );
    }

    #[test]
    fn a_folder_that_does_not_exist_yet_keeps_its_tail_under_the_real_place_of_its_ancestor() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("home/.config")).expect("folders");
        std::fs::create_dir_all(root.join("links")).expect("folders");
        symlink(root.join("home/.config"), root.join("links/c")).expect("a link");
        // `systemd/user` isn't there: the landing is judged where `~/cfg` leads, not lexically.
        let spelling = of_entry_in(&fresh(), &text(&root.join("links/c/systemd/user/x.service")), BUDGET);
        assert_eq!(
            spelling,
            Spelling::Real(text(&root.join("home/.config/systemd/user/x.service")))
        );
    }

    #[test]
    fn a_place_inside_an_archive_file_keeps_its_spelling() {
        let (_dir, root) = setup();
        std::fs::write(root.join("photos.zip"), b"zip").expect("a file");
        assert_eq!(
            of_entry_in(&fresh(), &text(&root.join("photos.zip/docs/sub/b.txt")), BUDGET),
            Spelling::Same,
            "an entry named inside an archive isn't unchecked just because a file sits in its path"
        );
    }

    #[test]
    fn a_plain_path_is_the_spelling_it_already_has() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("a/b")).expect("folders");
        assert_eq!(
            of_entry_in(&fresh(), &text(&root.join("a/b/c.txt")), BUDGET),
            Spelling::Same
        );
    }

    #[test]
    fn a_folder_is_resolved_once_and_its_answer_expires() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("home/real")).expect("folders");
        std::fs::create_dir_all(root.join("links")).expect("folders");
        symlink(root.join("home/real"), root.join("links/l")).expect("a link");
        let cache = Arc::new(Cache::new(Duration::from_millis(150)));
        let entry = text(&root.join("links/l/x"));
        assert_eq!(
            of_entry_in(&cache, &entry, BUDGET),
            Spelling::Real(text(&root.join("home/real/x")))
        );
        // Re-pointed inside the window: the cached answer stands (no agent tool makes a link).
        std::fs::create_dir_all(root.join("home/other")).expect("folder");
        std::fs::remove_file(root.join("links/l")).expect("unlink");
        symlink(root.join("home/other"), root.join("links/l")).expect("a link");
        assert_eq!(
            of_entry_in(&cache, &entry, BUDGET),
            Spelling::Real(text(&root.join("home/real/x")))
        );
        // allowed-test-sleep: the cache entry's expiry is the subject
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            of_entry_in(&cache, &entry, BUDGET),
            Spelling::Real(text(&root.join("home/other/x")))
        );
    }

    #[test]
    fn a_folder_that_does_not_answer_in_time_is_asked_again() {
        let (_dir, root) = setup();
        std::fs::create_dir_all(root.join("slow")).expect("folder");
        let cache = fresh();
        let entry = text(&root.join("slow/x"));
        // The resolve can't get past the table while this holds it, as it couldn't past a hung mount.
        let hung = cache.folders.lock_ignore_poison();
        let asker = Arc::clone(&cache);
        let folder = root.join("slow");
        let answer = std::thread::spawn(move || within(&asker, &folder, Duration::from_millis(20)))
            .join()
            .expect("an answer");
        assert_eq!(answer, Place::Unchecked(Grounds::NO_ANSWER));
        drop(hung);
        assert_eq!(
            of_entry_in(&cache, &entry, BUDGET),
            Spelling::Same,
            "it answers now, and nothing remembered that it didn't"
        );
    }

    #[test]
    fn a_folder_nobody_may_read_is_refused_and_stays_refused() {
        use std::os::unix::fs::PermissionsExt;

        let (_dir, root) = setup();
        let shut = root.join("shut");
        std::fs::create_dir_all(shut.join("inner")).expect("folders");
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).expect("shut it");
        let still_readable = std::fs::symlink_metadata(shut.join("inner")).is_ok(); // a test run as root
        let spelling = of_entry_in(&fresh(), &text(&shut.join("inner/x")), BUDGET);
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).expect("open it again");
        if !still_readable {
            assert_eq!(spelling, Spelling::Unchecked(Grounds::REFUSED));
        }
    }
}
