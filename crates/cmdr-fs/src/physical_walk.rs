//! Resolving a path to the place it physically is, one component at a time, asking a check
//! about each place BEFORE anything looks at it.
//!
//! The one walk behind every "may I touch this?" gate that has to see through links: the
//! agent tools' live-listing gate and the local reader's link following (#2116). A link to a
//! link, a link through a folder link, and a `..` after a link all end where the OS would end
//! them, and a check that refuses (a privacy rule, an exclusion) sees every place the OS
//! would open on the way, ❌ never only the last one.
//!
//! `..` pops the RESOLVED place, so it's only right once the walk's `start` holds no links:
//! start from a canonical path (`std::fs::canonicalize` of a folder already open), or from a
//! root.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

/// More link hops than this in one walk is a loop.
pub const MAX_LINK_HOPS: usize = 32;

/// One step of a path still to resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `..`.
    Up,
    /// A name.
    Name(OsString),
}

/// `path`'s steps, a root or drive prefix and `.` dropped.
pub fn steps_of(path: &Path) -> impl Iterator<Item = Step> + '_ {
    path.components().filter_map(|component| match component {
        Component::ParentDir => Some(Step::Up),
        Component::Normal(name) => Some(Step::Name(name.to_os_string())),
        Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
    })
}

/// Where an absolute `path` starts: `/`, or on Windows its drive or share root (`C:/`), so a
/// `C:/…` folder and a link to `D:\…` resolve on their own drive (#1411).
pub fn root_of(path: &Path) -> PathBuf {
    path.ancestors()
        .last()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

/// `root` spelled the way `like` is: on Windows `read_link` hands back a plain `D:\x` even for a
/// link made from `\\?\D:\x`, while a walk that started from `std::fs::canonicalize` is verbatim.
/// Left mixed, the same place has two spellings and a `starts_with` check on it misses (a link
/// into a protected place was followed). Off Windows no component is a prefix, so `root` comes back as it was.
fn in_spelling_of(root: PathBuf, like: &Path) -> PathBuf {
    use std::path::Prefix::{Disk, UNC, VerbatimDisk, VerbatimUNC};
    let (Some(Component::Prefix(have)), Some(Component::Prefix(want))) =
        (root.components().next(), like.components().next())
    else {
        return root;
    };
    match (have.kind(), want.kind()) {
        (Disk(d), VerbatimDisk(_)) => PathBuf::from(format!(r"\\?\{}:\", char::from(d))),
        (VerbatimDisk(d), Disk(_)) => PathBuf::from(format!(r"{}:\", char::from(d))),
        (UNC(server, share), VerbatimUNC(..)) => PathBuf::from(format!(
            r"\\?\UNC\{}\{}\",
            server.to_string_lossy(),
            share.to_string_lossy()
        )),
        (VerbatimUNC(server, share), UNC(..)) => {
            PathBuf::from(format!(r"\\{}\{}\", server.to_string_lossy(), share.to_string_lossy()))
        }
        _ => root,
    }
}

/// What stopped a walk.
pub enum WalkStop<E> {
    /// `check` refused a place.
    Refused(E),
    /// An `lstat` or `read_link` failed at `place`.
    Io(io::Error, PathBuf),
    /// More than [`MAX_LINK_HOPS`] links.
    TooManyLinks,
}

/// Resolves `start` through `steps` to the place it physically is, asking `check` about each
/// place before `lstat` touches it.
///
/// # Errors
///
/// [`WalkStop`]: a refused place, a failed `lstat` or `read_link`, or a link loop.
pub fn resolve_physical<E>(
    start: PathBuf,
    steps: VecDeque<Step>,
    check: &mut dyn FnMut(&Path) -> Result<(), E>,
) -> Result<PathBuf, WalkStop<E>> {
    let mut pending = steps;
    let mut resolved = start;
    let mut hops = 0;
    while let Some(step) = pending.pop_front() {
        let name = match step {
            // `resolved` holds no links, so its parent is the physical one.
            Step::Up => {
                resolved.pop();
                continue;
            }
            Step::Name(name) => name,
        };
        let place = resolved.join(&name);
        check(&place).map_err(WalkStop::Refused)?;
        let metadata = crate::disk::symlink_metadata(&place).map_err(|e| WalkStop::Io(e, place.clone()))?;
        if !metadata.file_type().is_symlink() {
            resolved = place;
            continue;
        }
        hops += 1;
        if hops > MAX_LINK_HOPS {
            return Err(WalkStop::TooManyLinks);
        }
        let link = crate::disk::read_link(&place).map_err(|e| WalkStop::Io(e, place.clone()))?;
        if link.is_absolute() {
            resolved = in_spelling_of(root_of(&link), &resolved);
        }
        for step in steps_of(&link).collect::<Vec<_>>().into_iter().rev() {
            pending.push_front(step);
        }
    }
    Ok(resolved)
}
