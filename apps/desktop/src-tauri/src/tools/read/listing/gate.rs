//! `list_dir`'s live-read gate: what a live read may touch, checked BEFORE it
//! touches it. For a volume whose paths are `std::fs` paths, the target is
//! resolved link by link and every place is checked against the Full Disk
//! Access gate before it's stat'ed, then against the volume's root, the other
//! live volumes, and what the index's scanner skips. Blocking; runs inside the
//! read. The rules and why each exists: `tools/DETAILS.md` § The live source.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::volume::app_paths::{path_is_under, path_under, rebase};

use super::live_miss::{LiveMiss, OtherVolume, PrivacyGate, Stall};

/// Links followed before a target counts as a loop (the kernel's `MAXSYMLINKS`).
const MAX_LINK_HOPS: usize = 32;

/// The privacy and scanner gate for `path` on `target`'s volume, answering the
/// path to read, on a blocking thread. `local_fs`: the volume's paths are
/// `std::fs` paths, so links resolve here and the Full Disk Access gate applies.
pub(super) async fn gate(
    target: &LiveTarget,
    path: &str,
    local_fs: bool,
    policy: GatePolicy,
) -> Result<String, LiveMiss> {
    let target = LiveTarget {
        path: path.to_string(),
        ..target.clone()
    };
    if local_fs {
        tauri::async_runtime::spawn_blocking(move || gate_local(&target, &policy))
            .await
            .map_err(|_| LiveMiss::Unreachable(Stall::Failed))?
    } else {
        // A provider-addressed volume (direct SMB, MTP) reaches no local folder,
        // so only the scanner's policy applies: links are the server's to resolve.
        tauri::async_runtime::spawn_blocking(move || {
            skipped_by_the_index(&target, &target.path).map(|()| target.path.clone())
        })
        .await
        .map_err(|_| LiveMiss::Unreachable(Stall::Failed))?
    }
}

/// The privacy rules a gate applies, injected so tests need no guarded folder.
#[derive(Clone, Copy)]
pub(crate) struct GatePolicy {
    /// The Full Disk Access question is still open.
    pub fda_pending: bool,
    /// Whether a macOS privacy gate covers this place.
    pub is_protected: fn(&Path) -> bool,
    /// Whether an observed permission denial here plausibly came from macOS
    /// privacy rather than the folder's own permissions.
    pub denial_is_privacy: fn(&Path) -> bool,
}

impl GatePolicy {
    /// The app's rules as they stand right now.
    pub(crate) fn now() -> Self {
        Self {
            fda_pending: crate::fda_gate::is_fda_pending_runtime(),
            is_protected: cmdr_fs::tcc_paths::is_potentially_tcc_restricted,
            denial_is_privacy: cmdr_fs::tcc_paths::tcc_denial_is_plausible,
        }
    }
}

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
}

/// Gate a target on a volume whose paths are `std::fs` paths, and answer the
/// path to list: the PHYSICAL folder (every link resolved), spelled under the
/// volume's own root. Blocking.
///
/// ❗ The privacy gate runs on every place the resolution visits, BEFORE that
/// place is stat'ed. `std::fs::canonicalize` would stat a link's target to
/// resolve it, which for a link into `~/Documents` is the very prompt the gate
/// exists to prevent.
pub(crate) fn gate_local(target: &LiveTarget, policy: &GatePolicy) -> Result<String, LiveMiss> {
    let check = |place: &Path| {
        if policy.fda_pending && (policy.is_protected)(place) {
            Err(LiveMiss::NeedsDiskAccess(PrivacyGate::Pending))
        } else {
            Ok(())
        }
    };
    // The resolver walks the text's components itself, a `..` included, the way the OS would
    // (`app_text::native` refuses a `..`), so the text crosses name by name ([`native_walk`]).
    // It walks from the path's own root (`/`, or a drive's or a share's on Windows) and
    // answers app text, which the roots below compare in.
    let root = physical_string(&target.root, &check, policy)?;
    let physical = physical_string(&target.path, &check, policy)?;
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

fn physical_string(
    text: &str,
    check: &dyn Fn(&Path) -> Result<(), LiveMiss>,
    policy: &GatePolicy,
) -> Result<String, LiveMiss> {
    let (start, steps) = native_walk(text).ok_or(LiveMiss::NotFound)?;
    let physical = resolve_physical(start, steps, check, policy)?;
    // Back as app text, the spelling the volume root and the others' roots compare in:
    // `C:/Users/x` on Windows, ❌ never the walk's native `C:\Users\x` (#1411). A
    // resolution that leaves Unicode left through a link nothing else could name either.
    crate::app_text::of_native(&physical).ok_or(LiveMiss::NotFound)
}

/// One step of a path still to resolve.
enum Step {
    Up,
    Name(OsString),
}

fn steps_of(path: &Path) -> impl Iterator<Item = Step> + '_ {
    path.components().filter_map(|component| match component {
        Component::ParentDir => Some(Step::Up),
        Component::Normal(name) => Some(Step::Name(name.to_os_string())),
        Component::RootDir | Component::CurDir | Component::Prefix(_) => None,
    })
}

/// App text `text` as the walk's native start and steps, crossed typed: the part before its
/// first `..` name read as an app path (`app_text::parse`, a trailing `/` and `.` names
/// dropped) and crossed at `to_native`, then each later name crossed alone
/// (`AppName::to_native`) and each `..` kept as a step up, for the walk to resolve through
/// any link the OS would. `None` for text that's no absolute app path, or a name this OS can't
/// spell: there's nothing to walk to.
fn native_walk(text: &str) -> Option<(PathBuf, VecDeque<Step>)> {
    use cmdr_fs::app_path::AppName;
    let names: Vec<&str> = text.split('/').collect();
    let first_up = names.iter().position(|name| *name == "..").unwrap_or(names.len());
    let head = match names[..first_up].join("/") {
        // `/..` starts at the root, as the OS reads it; relative text starts nowhere.
        head if head.is_empty() && text.starts_with('/') => "/".to_owned(),
        head => head,
    };
    let head = crate::app_text::parse(&head).ok()?.to_native().ok()?;
    if !head.is_absolute() {
        return None;
    }
    let mut steps: VecDeque<Step> = steps_of(&head).collect();
    for name in &names[first_up..] {
        match *name {
            "" | "." => {}
            ".." => steps.push_back(Step::Up),
            name => steps.push_back(Step::Name(AppName::from_listed_text(name).ok()?.to_native().ok()?)),
        }
    }
    Some((root_of(&head), steps))
}

/// Resolve the walk from `start` through `steps` to the folder it physically is, one
/// component at a time, asking `check` about each place before `lstat` touches it.
fn resolve_physical(
    start: PathBuf,
    steps: VecDeque<Step>,
    check: &dyn Fn(&Path) -> Result<(), LiveMiss>,
    policy: &GatePolicy,
) -> Result<PathBuf, LiveMiss> {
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
        check(&place)?;
        let metadata = std::fs::symlink_metadata(&place).map_err(|e| io_miss(&e, &place, policy))?;
        if !metadata.file_type().is_symlink() {
            resolved = place;
            continue;
        }
        hops += 1;
        if hops > MAX_LINK_HOPS {
            return Err(LiveMiss::NotFound);
        }
        let link = std::fs::read_link(&place).map_err(|e| io_miss(&e, &place, policy))?;
        if link.is_absolute() {
            resolved = root_of(&link);
        }
        for step in steps_of(&link).collect::<Vec<_>>().into_iter().rev() {
            pending.push_front(step);
        }
    }
    Ok(resolved)
}

/// Where an absolute `path` starts: `/`, or on Windows its drive or share root (`C:/`), so
/// a `C:/…` folder and a link to `D:\…` resolve on their own drive (#1411). The same start
/// as `about::place`'s walk.
fn root_of(path: &Path) -> PathBuf {
    path.ancestors()
        .last()
        .map_or_else(|| PathBuf::from("/"), Path::to_path_buf)
}

fn io_miss(error: &std::io::Error, place: &Path, policy: &GatePolicy) -> LiveMiss {
    use std::io::ErrorKind;
    match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory => LiveMiss::NotFound,
        ErrorKind::PermissionDenied if (policy.denial_is_privacy)(place) => {
            LiveMiss::NeedsDiskAccess(PrivacyGate::Refused)
        }
        ErrorKind::PermissionDenied => LiveMiss::PermissionDenied,
        _ => LiveMiss::Unreachable(Stall::Failed),
    }
}
