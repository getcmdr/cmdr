//! [`LoopGuard`]: keeps a walk over OS paths out of a link that leads back up its own path,
//! on a mount whose listings call that link a folder.
//!
//! Samba lists a Unix symlink as the folder it points to, so on a share the OS mounted,
//! `loop -> ..` reads as an ordinary folder, and a walk goes into it lap after lap until the
//! path gets too long or the server runs out of links (#2224). Every walk over OS paths
//! asks here before it goes into a folder: `dir_read`'s, and the write engine's
//! (`cmdr-operations` `scan_walker.rs`, `scan_dry_run.rs`). `volume::link_walk` answers the
//! same question for a walk over a `Volume`.
//!
//! **A folder is left out only on proof**, ❌ never on a repeated id alone: a share that spans
//! filesystems repeats ids (every btrfs subvolume's root is 256), and a snapshot nested in its
//! own volume has its parent's id and dates. The proof is another lap: with `album/loop` said
//! to be `album`, `album/loop/loop` has to be there and be the same folder again.
//!
//! - **By id**: the folder has the id of one the walk is inside, and one more lap reaches that
//!   id again.
//! - **By dates**, for a mount that makes up an id per path (GVFS and other FUSE mounts, Linux
//!   `cifs` once it meets a repeat, measured in `DETAILS.md` § "Hidden loops on an OS mount"):
//!   it has the date of one the walk is inside, and [`LAPS_WITHOUT_AN_ID`] laps on there's
//!   still a folder with that date and the same entries.
//!
//! A repeat it can't prove is walked on as a folder with no id, so the depth backstop
//! (`volume::descent::MAX_WALK_DEPTH`) bounds it, with an error, ❌ never silence.
//!
//! A known local disk shows its links, so a walk there pays nothing per folder.

mod platform;

#[cfg(any(test, feature = "testing"))]
pub(crate) mod played;

#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::time::SystemTime;

use crate::dir_read::{FileType, as_listed, read_dir};
use crate::file_identity::{DeviceId, FileId, Follow, NodeStat, SizedNode};
use crate::log_private::LogPrivate;
use crate::os_error::OsErrorClass;
use crate::volume::descent::{Descent, Refusal};

/// How many laps on a folder with no telling id must still be there, unchanged, to count as a
/// loop. High enough that no real tree nests the same folder in itself this often with one
/// date, low enough to fit under the server's limit on links per path (40 on Linux, 32 on
/// macOS) for a loop of two links.
const LAPS_WITHOUT_AN_ID: usize = 16;

/// What a walk knows of a folder before it goes in.
#[derive(Debug, Clone, Copy)]
pub struct FolderFacts {
    id: Option<FileId>,
    modified: Option<SystemTime>,
}

impl From<&NodeStat> for FolderFacts {
    fn from(stat: &NodeStat) -> Self {
        Self {
            id: stat.id(),
            modified: stat.metadata().modified().ok(),
        }
    }
}

impl FolderFacts {
    /// Off a bulk listing that names the folder's id, `None` when it doesn't.
    pub(crate) fn listed(node: &SizedNode) -> Option<Self> {
        let id = node.id()?;
        Some(Self {
            id: Some(id),
            modified: None,
        })
    }

    /// A folder that wouldn't say anything.
    pub(crate) const UNKNOWN: Self = Self {
        id: None,
        modified: None,
    };
}

/// Where a folder sits on the walk's path, on a mount whose listings may hide links: the
/// folders above it, by id and by date. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Place {
    ids: Descent<FileId>,
    dates: Descent<SystemTime>,
}

/// Whether to go into a folder the walk listed.
#[derive(Debug)]
pub enum Entering {
    /// Into it. `None` where listings show their links, so nothing below needs asking.
    Into(Option<Place>),
    /// It's a link back to a folder the walk is already inside: leave it out.
    LoopsBack,
    /// It has no id to check and sits past the depth backstop: [`too_deep_error`].
    TooDeep,
}

/// One walk's guard. Remembers which mount it asked about last, so a walk asks once per mount
/// it meets, ❌ never per folder.
// DEFAULT-OK: a walk that hasn't started has asked nothing.
#[derive(Debug, Default)]
pub struct LoopGuard {
    asked: Option<(Option<DeviceId>, bool)>,
}

impl LoopGuard {
    /// Whether the walk may go into `folder`, whose parent sits at `above` (`None` for the
    /// walk's root, and below a folder whose mount shows its links). `device` is the folder's,
    /// where the OS says.
    pub fn enter(
        &mut self,
        above: Option<&Place>,
        folder: &Path,
        device: Option<DeviceId>,
        facts: &FolderFacts,
    ) -> Entering {
        match above {
            Some(above) => above.enter(folder, facts),
            None => Entering::Into(self.start(folder, device)),
        }
    }

    /// Where a walk stands that opens `folder` with nothing known above it. `None` where
    /// listings show their links.
    pub(crate) fn start(&mut self, folder: &Path, device: Option<DeviceId>) -> Option<Place> {
        let hides = match self.asked {
            // Windows names no device here, and needs none: its walks never cross into
            // another volume (a mount point is a link there), so the root's answer holds.
            Some((asked, hides)) if asked == device => hides,
            _ => {
                let hides = may_hide_links(folder);
                self.asked = Some((device, hides));
                hides
            }
        };
        hides.then(|| Place::at_the_top(folder))
    }
}

fn may_hide_links(folder: &Path) -> bool {
    #[cfg(any(test, feature = "testing"))]
    if played::plays(folder) {
        return true;
    }
    platform::may_hide_links(folder)
}

impl Place {
    /// `folder` with everything above it on its own mount: a link can lead above the walk's
    /// root too, and would bring in what nobody selected.
    fn at_the_top(folder: &Path) -> Self {
        let stat = |path: &Path| NodeStat::stat(&as_listed(path)).ok();
        let facts = |stat: Option<&NodeStat>| stat.map_or(FolderFacts::UNKNOWN, FolderFacts::from);
        let own = facts(stat(folder).as_ref());
        let mut above: Vec<FolderFacts> = folder
            .ancestors()
            .skip(1)
            .take_while(|ancestor| !ancestor.as_os_str().is_empty())
            .map(|ancestor| facts(stat(ancestor).as_ref()))
            .take_while(|facts| facts.id.map(FileId::device) == own.id.map(FileId::device))
            .collect();
        above.reverse();
        Self {
            ids: Descent::root_under(above.iter().map(|facts| facts.id), own.id),
            dates: Descent::root_under(above.iter().map(|facts| facts.modified), own.modified),
        }
    }

    /// How many levels above `folder`'s parent the folder sits that `folder` is a link back to,
    /// or `None` when it isn't proven to be one.
    fn proven_above(&self, folder: &Path, facts: &FolderFacts) -> Option<usize> {
        let by_id = facts
            .id
            .and_then(|id| self.ids.levels_up_to(&id).find(|up| comes_round_by_id(folder, *up, id)));
        by_id.or_else(|| {
            let modified = facts.modified?;
            self.dates
                .levels_up_to(&modified)
                .find(|up| comes_round_by_date(folder, *up, modified))
        })
    }

    fn enter(&self, folder: &Path, facts: &FolderFacts) -> Entering {
        if self.proven_above(folder, facts).is_some() {
            log::info!(
                target: "cmdr_fs::hidden_loops",
                "leaving out {}, a link back to a folder the walk is already inside",
                LogPrivate::dir_path(folder.as_os_str())
            );
            return Entering::LoopsBack;
        }
        // A repeat nothing proves says nothing: real folders share ids too.
        let id = facts.id.filter(|id| self.ids.levels_up_to(id).next().is_none());
        match (self.ids.child(id), self.dates.child_seen_through(None)) {
            (Ok(ids), Ok(dates)) => Entering::Into(Some(Self {
                ids,
                // A date on the way down repeats often, and refuses nothing by itself.
                dates: dates.named(facts.modified),
            })),
            (Err(Refusal::TooDeep | Refusal::LinkLoop), _) | (_, Err(_)) => {
                log::info!(
                    target: "cmdr_fs::hidden_loops",
                    "stopping at {}, too deep to go on with no node to check",
                    LogPrivate::dir_path(folder.as_os_str())
                );
                Entering::TooDeep
            }
        }
    }
}

/// The folder `folder` is a link back to, where its mount may hide links and the path leads
/// back up: for a caller that holds one path and no walk. A few stats per level above it on
/// such a mount, one `statfs` on a local disk.
pub fn leads_back_to(folder: &Path) -> Option<&Path> {
    if !may_hide_links(folder) {
        return None;
    }
    let facts = FolderFacts::from(&NodeStat::stat(&as_listed(folder)).ok()?);
    let up = Place::at_the_top(folder.parent()?).proven_above(folder, &facts)?;
    lap(folder, up).map(|(above, _)| above)
}

/// Which node a walk reaches at `path`, links followed (`Volume::reached_node`): the folder's
/// id, or where the mount makes up an id per path and the path leads back up, the id of the
/// folder it leads to, so a walk over a `Volume` meets the same repeat there.
pub fn reached_node(path: &Path) -> Option<FileId> {
    FileId::at(leads_back_to(path).unwrap_or(path), Follow::Links)
}

/// `folder` and the way to it from the folder `up` levels above its parent.
fn lap(folder: &Path, up: usize) -> Option<(&Path, &Path)> {
    let above = folder.ancestors().nth(up + 1)?;
    Some((above, folder.strip_prefix(above).ok()?))
}

/// Whether going the same way on from `folder` reaches `id` once more.
fn comes_round_by_id(folder: &Path, up: usize, id: FileId) -> bool {
    lap(folder, up).is_some_and(|(_, way)| FileId::at(&as_listed(&folder.join(way)), Follow::Links) == Some(id))
}

/// Whether going the same way on from `folder`, again and again, still finds a folder of the
/// same date, with the entries `folder` has, none of which the folder above lacks.
fn comes_round_by_date(folder: &Path, up: usize, modified: SystemTime) -> bool {
    let Some((above, way)) = lap(folder, up) else {
        return false;
    };
    let mut laps_on = folder.to_path_buf();
    laps_on.extend(std::iter::repeat_n(way, LAPS_WITHOUT_AN_ID));
    let still_there =
        std::fs::metadata(as_listed(&laps_on)).is_ok_and(|m| m.is_dir() && m.modified().ok() == Some(modified));
    if !still_there {
        return false;
    }
    // The laps against each other, and only then against the folder itself, which may show more:
    // Samba reads a relative link along the path as given, so `album/link -> ../beside` dangles
    // as `album/loop/link`, and it leaves the link out there.
    let (Some(above), Some(first)) = (entries(above), entries(folder)) else {
        return false;
    };
    first.iter().all(|entry| above.contains(entry)) && entries(&laps_on) == Some(first)
}

/// What `folder` holds, sorted, or `None` when it won't all say.
fn entries(folder: &Path) -> Option<Vec<(OsString, Option<FileType>)>> {
    let mut found = read_dir(folder)
        .ok()?
        .map(|entry| entry.map(|entry| (entry.file_name(), entry.file_type().ok())))
        .collect::<io::Result<Vec<_>>>()
        .ok()?;
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Some(found)
}

/// What a walk reports for a folder it can't tell from a loop ([`Entering::TooDeep`]).
pub fn too_deep_error() -> io::Error {
    OsErrorClass::LinkLoop
        .host_code()
        .map_or_else(|| io::ErrorKind::Other.into(), io::Error::from_raw_os_error)
}
