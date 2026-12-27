//! Whether replacing an entry with a link loses what the link leads to (#2436).
//!
//! A link left behind where a file used to be, copied or moved onto that file's new place: the
//! Overwrite takes the only copy, and a link that leads to itself stands there. So every Overwrite
//! asks this first, local (`conflict.rs`) or on a volume (`transfer/volume/conflict.rs`).
//!
//! **One rule, two readers.** The link's target is walked name by name from the folder the link
//! really sits in, as the OS walks it. The place is lost when the way there meets it (the link
//! leads to it, into it, or through it), or ends at a folder around it. [`replacing_locally`]
//! compares by file id, so another spelling, another mount, and a drive that folds case all count
//! as the one entry they are. [`replacing_on_one_volume`] has names, compared folded: a look-alike
//! held back costs a skip, one missed costs the file. A link out of an archive, a backup, or
//! another server is read from where it would land instead ([`landing_locally`],
//! [`landing_on_volume`]).
//!
//! ❗ `CantTell` is an answer of its own, ❌ never "unrelated". `../transfer/DETAILS.md` § "A link
//! never replaces what it leads to".

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::disk as fs;
use cmdr_fs::file_identity::{FileId, Follow};
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use cmdr_operation_log::types::SkipReason;

use crate::types::SkipCause;

/// What replacing an entry with an incoming link comes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Replacing {
    /// Two different things, or a link that leads nowhere: go ahead.
    Unrelated,
    /// The link leads to what stands there, to something in it, or to a folder around it.
    WouldLoseIt,
    /// Nobody can say.
    CantTell,
}

impl Replacing {
    /// Why the incoming link is skipped, as an agent hears it by name and a person in the count.
    /// `None` when the replacement may go ahead.
    pub(crate) fn kept_both(self) -> Option<(SkipCause, SkipReason)> {
        match self {
            Self::Unrelated => None,
            Self::WouldLoseIt => Some((SkipCause::LinkToDestination, SkipReason::LinkToDestination)),
            Self::CantTell => Some((SkipCause::LinkUnverifiable, SkipReason::UnverifiablePrecondition)),
        }
    }
}

/// How many links a walk follows before it calls the way there a loop. No OS follows more: Linux
/// stops at 40, macOS at 32, Windows at 63.
const MAX_LINKS: usize = 64;

/// Whether replacing the local entry at `place` loses what the link at `link` leads to. `CantTell`
/// when `link` is no link.
pub(crate) fn replacing_locally(link: &Path, place: &Path) -> Replacing {
    local_answer(link, place).unwrap_or(Replacing::CantTell)
}

/// Whether a link to `target` would lead to itself once it lands on the local entry at `place`: for
/// a link out of an archive, a backup, or another server, which leads nowhere useful until then.
/// ❌ No question about a folder around `place`: `.` and `..` lead there from any place they land.
pub(crate) fn landing_locally(target: &Path, place: &Path) -> Replacing {
    let answer = || {
        let place = LocalPlace::find(place)?;
        let folder = place.at.parent().unwrap_or(&place.at).to_path_buf();
        Ok::<_, std::io::Error>(match walk_locally(folder, target, &place)? {
            Walked::MeetsThePlace => Replacing::WouldLoseIt,
            Walked::Nowhere => Replacing::Unrelated,
            Walked::Ends(at) if place.id.is_some() && FileId::read_at(&at, Follow::NotLinks)?.is_some() => {
                Replacing::Unrelated
            }
            Walked::Ends(_) => Replacing::CantTell,
        })
    };
    answer().unwrap_or(Replacing::CantTell)
}

/// The local entry an Overwrite would replace.
struct LocalPlace {
    /// Where it really is ([`real_entry`]).
    at: PathBuf,
    id: Option<FileId>,
}

impl LocalPlace {
    fn find(place: &Path) -> std::io::Result<Self> {
        let at = real_entry(place)?;
        let id = FileId::read_at(&at, Follow::NotLinks)?;
        Ok(Self { at, id })
    }

    /// Whether the entry at `at`, with `id`, is this one. One path is one entry whatever the ids
    /// say: some mounts hand out a new one each time (sshfs).
    fn is(&self, at: &Path, id: Option<FileId>) -> bool {
        if at == self.at {
            return true;
        }
        match (id, self.id) {
            (Some(id), Some(place)) => id == place,
            _ => below_folded(at, &self.at),
        }
    }
}

/// Where following a link got to.
enum Walked<P> {
    /// To the place, on the way or at the end.
    MeetsThePlace,
    /// To a name that isn't there, or round in circles.
    Nowhere,
    /// Here, with every link followed.
    Ends(P),
}

/// Follows a link to `target` that sits in the real folder `from`, name by name.
fn walk_locally(from: PathBuf, target: &Path, place: &LocalPlace) -> std::io::Result<Walked<PathBuf>> {
    match walk_names(from, target, place) {
        Err(e) if leads_nowhere(&e) => Ok(Walked::Nowhere),
        walked => walked,
    }
}

/// [`walk_locally`], where a name that isn't there is the `Err`.
fn walk_names(from: PathBuf, target: &Path, place: &LocalPlace) -> std::io::Result<Walked<PathBuf>> {
    let mut at = from;
    let mut ahead: Vec<OsString> = Vec::new();
    follow(&mut at, &mut ahead, target)?;
    let mut links = 1;
    while let Some(name) = ahead.pop() {
        if name == ".." {
            at.pop();
            continue;
        }
        let next = at.join(name); // allowed-std-join: a link's own target, on this machine's disk
        let entry = fs::symlink_metadata(&next)?;
        if place.is(&next, FileId::read_at(&next, Follow::NotLinks)?) {
            return Ok(Walked::MeetsThePlace);
        }
        if !entry.file_type().is_symlink() {
            at = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Ok(Walked::Nowhere);
        }
        follow(&mut at, &mut ahead, &fs::read_link(&next)?)?;
    }
    Ok(Walked::Ends(at))
}

/// [`replacing_locally`], where a read that says nothing useful is the `Err`.
fn local_answer(link: &Path, place: &Path) -> std::io::Result<Replacing> {
    let place = LocalPlace::find(place)?;
    let link = real_entry(link)?;
    let folder = link.parent().unwrap_or(&link).to_path_buf();
    let at = match walk_locally(folder, &fs::read_link(&link)?, &place)? {
        Walked::MeetsThePlace => return Ok(Replacing::WouldLoseIt),
        Walked::Nowhere => return Ok(Replacing::Unrelated),
        Walked::Ends(at) => at,
    };

    // Where the link ends up, and whether the place is in there.
    let end_id = FileId::read_at(&at, Follow::NotLinks)?;
    if at.starts_with(&place.at) || place.is(&at, end_id) {
        return Ok(Replacing::WouldLoseIt);
    }
    let mut ids_known = end_id.is_some() && place.id.is_some();
    if fs::is_dir(&at) {
        for around in place.at.ancestors().skip(1) {
            let around_id = FileId::read_at(around, Follow::NotLinks)?;
            if around == at || (end_id.is_some() && around_id == end_id) {
                return Ok(Replacing::WouldLoseIt);
            }
            ids_known &= around_id.is_some();
        }
    }
    // Two paths to one entry look like two entries where the drive names no nodes.
    Ok(if ids_known {
        Replacing::Unrelated
    } else {
        Replacing::CantTell
    })
}

/// `path` with every link above its last name followed, and the last name kept as it is.
fn real_entry(path: &Path) -> std::io::Result<PathBuf> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    Ok(fs::canonicalize(folder)?.join(name)) // allowed-std-join: the local engine's native paths
}

/// Puts `target`'s names in front of what's `ahead`, and `at` where they start from.
fn follow(at: &mut PathBuf, ahead: &mut Vec<OsString>, target: &Path) -> std::io::Result<()> {
    let mut start = PathBuf::new();
    let mut names = Vec::new();
    for part in target.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => start.push(part),
            Component::CurDir => {}
            Component::ParentDir => names.push(OsString::from("..")),
            Component::Normal(name) => names.push(name.to_owned()),
        }
    }
    if !start.as_os_str().is_empty() {
        // Joined, since a Windows target may start at the root of the drive the link is on.
        *at = fs::canonicalize(at.join(start))?; // allowed-std-join: a root onto a native path
    }
    ahead.extend(names.into_iter().rev());
    Ok(())
}

/// Whether a failed look proves nothing is there: no such name (or drive), one no disk could hold,
/// or a file where a folder should be.
fn leads_nowhere(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename
    )
}

/// Whether `path` is `base` or lies in it, names compared folded.
fn below_folded(path: &Path, base: &Path) -> bool {
    let mut names = path.components();
    base.components().all(|base| {
        names.next().is_some_and(|name| {
            fold_name(&name.as_os_str().to_string_lossy()) == fold_name(&base.as_os_str().to_string_lossy())
        })
    })
}

/// [`replacing_locally`] for two paths on one `volume` this machine can't look at itself.
///
/// The volume's own word on where the link leads comes first (`Volume::resolved_path`), then its
/// links read one by one, then the nodes it names (`Volume::reached_node`).
///
/// # Errors
///
/// A connection that dropped, for the caller to wait out. ❌ Never `CantTell`, which would skip an
/// item for good over a hiccup.
pub(crate) async fn replacing_on_one_volume(
    volume: &dyn Volume,
    link: &AppPath,
    place: &AppPath,
) -> Result<Replacing, VolumeError> {
    match volume_answer(volume, link, place).await {
        Err(e) if e.transport_fault().is_some() => Err(e),
        answer => Ok(answer.unwrap_or(Replacing::CantTell)),
    }
}

/// [`replacing_on_one_volume`], where a read that says nothing useful is the `Err` too.
async fn volume_answer(volume: &dyn Volume, link: &AppPath, place: &AppPath) -> Result<Replacing, VolumeError> {
    let place_kind = volume.entry_kind(place).await?;
    let (real_place, place_is_real) = real_app_entry(volume, place).await?;
    let end = volume.resolved_path(link).await.known();
    if let Some(end) = &end {
        // A real path says nothing about one that may go through a link.
        if !place_is_real {
            return Ok(Replacing::CantTell);
        }
        if one_holds_the_other(end, &real_place) {
            return Ok(Replacing::WouldLoseIt);
        }
        // Only a link standing at the place can be on the way without being where it ends.
        if place_kind != EntryKind::Symlink {
            return Ok(Replacing::Unrelated);
        }
    } else {
        match volume.get_metadata(link).await {
            Ok(_) => {}
            // The link is there, so a volume that follows it here says its target isn't.
            Err(VolumeError::NotFound(_)) => return Ok(Replacing::Unrelated),
            Err(e) => return Err(e),
        }
    }
    match (follow_the_link(volume, link, &real_place).await, end) {
        (Ok(answer), _) => Ok(answer),
        (Err(e), _) if e.transport_fault().is_some() => Err(e),
        (Err(_), Some(_)) => Ok(Replacing::CantTell),
        (Err(_), None) => Ok(by_node(volume, link, place, place_kind).await),
    }
}

/// [`landing_locally`] for a place on a `volume` this machine can't look at itself.
///
/// # Errors
///
/// As [`replacing_on_one_volume`].
pub(crate) async fn landing_on_volume(
    volume: &dyn Volume,
    target: &Path,
    place: &AppPath,
) -> Result<Replacing, VolumeError> {
    let answer = async {
        let (place, _) = real_app_entry(volume, place).await?;
        let folder = place.parent().unwrap_or(&place).to_owned();
        Ok(match walk_on_volume(volume, folder, target, &place).await? {
            Walked::MeetsThePlace => Replacing::WouldLoseIt,
            Walked::Nowhere | Walked::Ends(_) => Replacing::Unrelated,
        })
    };
    match answer.await {
        Err(e) if VolumeError::transport_fault(&e).is_some() => Err(e),
        answer => Ok(answer.unwrap_or(Replacing::CantTell)),
    }
}

/// Follows the link at `link` by what the volume reads out. `Err` when one can't be read or
/// followed.
async fn follow_the_link(volume: &dyn Volume, link: &AppPath, place: &AppPath) -> Result<Replacing, VolumeError> {
    let (link, _) = real_app_entry(volume, link).await?;
    let folder = link.parent().unwrap_or(&link).to_owned();
    let target = volume.read_link_target(&link).await?.ok_or(VolumeError::NotSupported)?;
    Ok(match walk_on_volume(volume, folder, &target, place).await? {
        Walked::MeetsThePlace => Replacing::WouldLoseIt,
        Walked::Ends(at) if one_holds_the_other(&at, place) => Replacing::WouldLoseIt,
        Walked::Nowhere | Walked::Ends(_) => Replacing::Unrelated,
    })
}

/// Whether the link at `link` leads to itself or to a folder it sits in, by the links the volume
/// reads out: for one that says neither where a link leads nor which node it reaches. `false` when
/// they can't be read either.
pub(crate) async fn reads_as_around_itself(volume: &dyn Volume, link: &AppPath) -> bool {
    let answer = async {
        let (link, _) = real_app_entry(volume, link).await?;
        let folder = link.parent().unwrap_or(&link).to_owned();
        let target = volume.read_link_target(&link).await?.ok_or(VolumeError::NotSupported)?;
        Ok::<_, VolumeError>(match walk_on_volume(volume, folder, &target, &link).await? {
            Walked::MeetsThePlace => true,
            Walked::Ends(at) => holds(&at, &link),
            Walked::Nowhere => false,
        })
    };
    answer.await.unwrap_or(false)
}

/// [`walk_locally`] on a volume, by the links it reads out.
async fn walk_on_volume(
    volume: &dyn Volume,
    from: AppPathBuf,
    target: &Path,
    place: &AppPath,
) -> Result<Walked<AppPathBuf>, VolumeError> {
    let mut at = from;
    let mut ahead: Vec<Vec<u8>> = Vec::new();
    follow_on_volume(&mut at, &mut ahead, target);
    let mut links = 1;
    while let Some(name) = ahead.pop() {
        if name == b".." {
            at = at.parent().unwrap_or(&at).to_owned();
            continue;
        }
        let name = AppNameBuf::from_native_bytes(&name).map_err(|_| VolumeError::NotSupported)?;
        let next = at.join(&name).map_err(|_| VolumeError::NotSupported)?;
        if holds(place, &next) {
            return Ok(Walked::MeetsThePlace);
        }
        match volume.read_link_target(&next).await {
            Ok(None) => at = next,
            Ok(Some(target)) => {
                links += 1;
                if links > MAX_LINKS {
                    return Ok(Walked::Nowhere);
                }
                follow_on_volume(&mut at, &mut ahead, &target);
            }
            Err(VolumeError::NotFound(_)) => return Ok(Walked::Nowhere),
            Err(e) => return Err(e),
        }
    }
    Ok(Walked::Ends(at))
}

/// [`follow`] on a volume, whose links hold a server's bytes: split on `/` alone, on every host. A
/// full path starts at the root the volume's own paths do.
fn follow_on_volume(at: &mut AppPathBuf, ahead: &mut Vec<Vec<u8>>, target: &Path) {
    let bytes = target.as_os_str().as_encoded_bytes();
    if bytes.first() == Some(&b'/') {
        *at = at.root().to_owned();
    }
    let names = bytes.split(|&b| b == b'/').rev();
    ahead.extend(names.filter(|name| !matches!(*name, b"" | b".")).map(<[u8]>::to_vec));
}

/// The answer from the nodes the link and the place reach, for a volume that reads out no links
/// (NFS).
async fn by_node(volume: &dyn Volume, link: &AppPath, place: &AppPath, place_kind: EntryKind) -> Replacing {
    // An SMB server that shows a link at all describes the link itself, whoever asks, so its node
    // would always read as another one (`crates/cmdr-smb/DETAILS.md` § "Junctions and symlinks").
    if !volume.backend_kind().listings_mark_links() {
        return Replacing::CantTell;
    }
    let (Some(end), Some(standing)) = (volume.reached_node(link).await, volume.reached_node(place).await) else {
        return Replacing::CantTell;
    };
    if end == standing {
        // Two links to one thing: the one that stands there may be on the other's way, or not.
        return if place_kind == EntryKind::Symlink {
            Replacing::CantTell
        } else {
            Replacing::WouldLoseIt
        };
    }
    // A node doesn't say which folder it's in, so the link may lead into this one.
    if place_kind == EntryKind::Directory {
        return Replacing::CantTell;
    }
    // ❌ Never `is_directory`, which calls a local link no folder.
    match volume.get_metadata(link).await {
        Ok(end) if !end.is_directory => Replacing::Unrelated,
        Ok(_) => around_by_node(volume, end, place).await,
        Err(_) => Replacing::CantTell,
    }
}

/// Whether the folder `end` holds `place`, up to the volume's root: a link can't lead above it.
async fn around_by_node(volume: &dyn Volume, end: FileId, place: &AppPath) -> Replacing {
    let mut around = place.parent();
    while let Some(folder) = around {
        match volume.reached_node(folder).await {
            Some(node) if node == end => return Replacing::WouldLoseIt,
            Some(_) => {}
            None => return Replacing::CantTell,
        }
        around = folder.parent().filter(|_| folder != volume.root());
    }
    Replacing::Unrelated
}

/// [`real_entry`] on a volume, and whether it is one: a volume that can't say where a folder really
/// is has it kept as given.
async fn real_app_entry(volume: &dyn Volume, path: &AppPath) -> Result<(AppPathBuf, bool), VolumeError> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(VolumeError::NotSupported);
    };
    let real = volume.resolved_path(folder).await.known();
    let folder: &AppPath = real.as_deref().unwrap_or(folder);
    let entry = folder.join(name).map_err(|_| VolumeError::NotSupported)?;
    Ok((entry, real.is_some()))
}

/// Whether one of the two is the other, or a folder around it.
fn one_holds_the_other(a: &AppPath, b: &AppPath) -> bool {
    a.same_root(b) && a.names().zip(b.names()).all(|(a, b)| fold_name(a) == fold_name(b))
}

/// Whether `path` is `base` or lies in it.
fn holds(base: &AppPath, path: &AppPath) -> bool {
    path.names().count() >= base.names().count() && one_holds_the_other(base, path)
}

#[cfg(test)]
#[path = "replace_tests.rs"]
mod tests;
