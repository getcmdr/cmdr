//! `list_dir`'s live-read gate: what a live read may touch, checked BEFORE it
//! touches it. For a volume whose paths are `std::fs` paths, the target is
//! resolved link by link and every place is checked against the Full Disk
//! Access gate before it's stat'ed, then against the volume's root, the other
//! live volumes, and what the index's scanner skips. Blocking; runs inside the
//! read. The rules and why each exists: `crates/cmdr-tools/DETAILS.md` § The live source.

use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::app_paths::{path_is_under, path_under, rebase};

use super::live_miss::{LiveMiss, OtherVolume, PrivacyGate, Stall};
use crate::ctx::WalkedPlaces;
use crate::host::{DiskAccess, DiskAccessFact};
use crate::place::walk::{PlaceStop, native_place, physical_place, request_steps};

/// The privacy and scanner gate for `path` on `target`'s volume, answering the
/// path to read, on a blocking thread. `local_fs`: the volume's paths are
/// `std::fs` paths, so links resolve here and the Full Disk Access gate applies.
pub(super) async fn gate(
    runtime: &Runtime,
    target: &LiveTarget,
    path: &str,
    local_fs: bool,
    policy: GatePolicy,
) -> Result<String, LiveMiss> {
    let target = LiveTarget {
        path: path.to_string(),
        ..target.clone()
    };
    if local_fs && !target.walked.hold(path) {
        runtime
            .spawn_blocking(move || gate_local(&target, policy.as_ref()))
            .await
            .map_err(|_| LiveMiss::Unreachable(Stall::Failed))?
    } else {
        // A provider-addressed volume (direct SMB, MTP) reaches no local folder, so only the
        // scanner's policy applies: links are the server's to resolve. So it is for a place the
        // host's door already walked, behind the same Full Disk Access question.
        runtime
            .spawn_blocking(move || skipped_by_the_index(&target, &target.path).map(|()| target.path.clone()))
            .await
            .map_err(|_| LiveMiss::Unreachable(Stall::Failed))?
    }
}

/// What passed the entry gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Gated {
    /// The entry's path (its parent's links resolved), safe to stat.
    Entry(String),
    /// The entry is a link: a stat would follow it, so none is made, and it answers as a link.
    Link,
}

/// The gate for ONE ENTRY: a file, or a folder asked about for its size. Like [`gate`] for the
/// entry's parent, but the entry's own last name is the item, a link included: it is checked
/// against the privacy rules before it's touched and the scanner's skips, and never followed.
/// Answers the entry's path in the volume's own spelling, its parent's links resolved.
pub(super) async fn gate_entry(
    runtime: &Runtime,
    target: &LiveTarget,
    path: &str,
    local_fs: bool,
    policy: GatePolicy,
) -> Result<Gated, LiveMiss> {
    let target = LiveTarget {
        path: path.to_string(),
        ..target.clone()
    };
    runtime
        .spawn_blocking(move || {
            if local_fs && !target.walked.hold(&target.path) {
                gate_entry_local(&target, policy.as_ref())
            } else {
                skipped_by_the_index(&target, &target.path).map(|()| Gated::Entry(target.path.clone()))
            }
        })
        .await
        .map_err(|_| LiveMiss::Unreachable(Stall::Failed))?
}

/// [`gate_entry`] on a volume of `std::fs` paths. A path with no last name to keep (a root, a
/// `..`, the volume's root) is a folder like any other, so the folder gate answers it. Blocking.
pub(crate) fn gate_entry_local(target: &LiveTarget, policy: &dyn DiskAccess) -> Result<Gated, LiveMiss> {
    let trimmed = target.path.trim_end_matches('/');
    // The volume's own root has no parent inside the volume, so it gates as the folder it is.
    let Some((parent, name)) = trimmed
        .rsplit_once('/')
        .filter(|(_, name)| !matches!(*name, "" | "." | ".."))
        .filter(|_| trimmed != target.root.trim_end_matches('/'))
    else {
        return gate_local(target, policy).map(Gated::Entry);
    };
    let parent = LiveTarget {
        path: if parent.is_empty() {
            "/".to_string()
        } else {
            parent.to_string()
        },
        ..target.clone()
    };
    let physical_parent = gate_local(&parent, policy)?;
    let entry = format!("{}/{name}", physical_parent.trim_end_matches('/'));
    // The entry's own place is asked before anything touches it, as every place on the way was.
    if native_place(&entry).is_some_and(|place| policy.before_touch(&place) == DiskAccessFact::Pending) {
        return Err(LiveMiss::NeedsDiskAccess(PrivacyGate::Pending));
    }
    skipped_by_the_index(target, &entry)?;
    // A stat follows a link, and any chain-following has a window between check and stat (and
    // stalls on a dead target), so a link is never statted at all: it answers as a link.
    let is_link = native_place(&entry)
        .and_then(|place| std::fs::symlink_metadata(place).ok())
        .is_some_and(|meta| meta.file_type().is_symlink());
    if is_link {
        return Ok(Gated::Link);
    }
    Ok(Gated::Entry(entry))
}

/// The privacy rules a gate applies: the host's Full Disk Access facts (`DiskAccess`), asked
/// before a place is touched and after the OS refuses one. A test hands a fake, so it needs no
/// guarded folder.
pub(crate) type GatePolicy = Arc<dyn DiskAccess>;

/// Whether the index's scanner skips a path on this volume on purpose
/// (`Index::scan_skips`), injected so the tests need no registered volume.
pub(crate) type ScanSkips = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// What a live read is asked to read, and what it needs to judge where a link
/// lands and what the index left out.
#[derive(Clone)]
pub(crate) struct LiveTarget {
    /// The volume's root, as an app path.
    pub root: String,
    /// The folder asked for, as an app path under `root`.
    pub path: String,
    /// Every other live volume.
    pub others: Vec<OtherVolume>,
    /// The scanner's exclusion policy for this volume.
    pub skips: ScanSkips,
    /// The places the host's door already walked for this call: read as they are.
    pub walked: WalkedPlaces,
}

/// Gate a target on a volume whose paths are `std::fs` paths, and answer the
/// path to list: the PHYSICAL folder (every link resolved), spelled under the
/// volume's own root. Blocking.
///
/// ❗ The privacy gate runs on every place the resolution visits, BEFORE that
/// place is stat'ed. `std::fs::canonicalize` would stat a link's target to
/// resolve it, which for a link into `~/Documents` is the very prompt the gate
/// exists to prevent.
pub(crate) fn gate_local(target: &LiveTarget, policy: &dyn DiskAccess) -> Result<String, LiveMiss> {
    // The resolver walks the text's components itself, a `..` included, the way the OS would
    // (`app_text::native` refuses a `..`), so the text crosses name by name ([`native_walk`]).
    // It walks from the path's own root (`/`, or a drive's or a share's on Windows) and
    // answers app text, which the roots below compare in.
    let root = physical_string(&target.root, policy)?;
    let physical = physical_string(&target.path, policy)?;
    let ours = depth(&root);
    // A deeper live root holding the target is another volume's ground (a link
    // from the boot disk onto a share, or out of one share into another).
    let other_owner = target
        .others
        .iter()
        .filter(|other| path_is_under(&physical, &other.root))
        .max_by_key(|other| depth(&other.root));
    let leads_off = !path_is_under(&physical, &root) || other_owner.is_some_and(|other| depth(&other.root) > ours);
    if leads_off {
        return Err(LiveMiss::LeadsOffVolume {
            to: other_owner.cloned(),
            path: physical,
        });
    }
    // Judged in the volume's own spelling, the path space its scanner walks.
    let listed = rebase(&physical, &root, &target.root).unwrap_or(physical);
    skipped_by_the_index(target, &listed)?;
    Ok(listed)
}

/// How deep a root sits: its length without a trailing slash, the same measure
/// the resolver uses to pick the deepest root.
fn depth(root: &str) -> usize {
    root.trim_end_matches('/').len()
}

/// The first folder from the volume's root down to `path` (the leaf included)
/// that the index's scanner skips on purpose, as a miss: a live read never shows
/// ground the index deliberately left out, or one tool would answer two ways for
/// the same folder. Each step is asked separately because the scanner judges one
/// path at a time and never descends below a skipped one. Can stat (see
/// `Index::scan_skips`), so it runs on the read's blocking thread.
fn skipped_by_the_index(target: &LiveTarget, path: &str) -> Result<(), LiveMiss> {
    let Some(rest) = path_under(path, &target.root) else {
        return Ok(());
    };
    let mut prefix = target.root.trim_end_matches('/').to_string();
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        prefix.push('/');
        prefix.push_str(part);
        if (target.skips)(&prefix) {
            return Err(LiveMiss::Excluded { name: part.to_string() });
        }
    }
    Ok(())
}

/// `text` as the place it physically is, back as app text: the shared walk (`place/walk.rs`),
/// asked with no rule beyond the Full Disk Access gate it carries itself.
fn physical_string(text: &str, policy: &dyn DiskAccess) -> Result<String, LiveMiss> {
    let steps = request_steps(text).ok_or(LiveMiss::NotFound)?;
    let physical = physical_place(steps, policy, &mut |_| Ok::<(), Infallible>(())).map_err(|stop| match stop {
        PlaceStop::Refused { why, .. } => match why {},
        PlaceStop::NeedsDiskAccess => LiveMiss::NeedsDiskAccess(PrivacyGate::Pending),
        PlaceStop::Io { error, place, .. } => io_miss(&error, &place, policy),
        PlaceStop::TooManyLinks => LiveMiss::NotFound,
    })?;
    // Back as app text, the spelling the volume root and the others' roots compare in:
    // `C:/Users/x` on Windows, ❌ never the walk's native `C:\Users\x` (#1411). A
    // resolution that leaves Unicode left through a link nothing else could name either.
    cmdr_fs::app_path::app_text::of_native(&physical).ok_or(LiveMiss::NotFound)
}

fn io_miss(error: &std::io::Error, place: &Path, policy: &dyn DiskAccess) -> LiveMiss {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => LiveMiss::NotFound,
        ErrorKind::PermissionDenied if policy.after_denial(place) == DiskAccessFact::Refused => {
            LiveMiss::NeedsDiskAccess(PrivacyGate::Refused)
        }
        ErrorKind::PermissionDenied => LiveMiss::PermissionDenied,
        _ => LiveMiss::Unreachable(Stall::Failed),
    }
}
