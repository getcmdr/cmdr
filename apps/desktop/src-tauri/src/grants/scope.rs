//! What a granted agent works in, on this machine right now: the grant's own scope
//! (`cmdr_grants::ResolvedScope`), and the ground it's judged on ([`Ground`]), which says which
//! volume a physical place is on and whether links there are this computer's to follow.
//!
//! The two are read together, from one snapshot of the host, so a place is never judged by a volume
//! list the scope wasn't built from. Reading them touches nothing the scope leaves out: the volume
//! registry, the mount table, and the host's own folders.
//!
//! ❌ Nothing here imports `crate::tools` (`module-pairs`): what the tools know (the volume facts, the
//! never-grantable rules) is handed in.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_agent_tools::GrantedGround;
use cmdr_agent_tools::place::{RequestSteps, VolumeFacts, VolumeKind};
use cmdr_fs::app_path::AppPath;
use cmdr_fs::name_fold::{Folding, strip_folded, without_data_volume};
use cmdr_fs::physical_walk::{Step, root_of, steps_of};
use cmdr_fs::volume::app_paths::path_under;
use cmdr_fs::volume::{VolumeId, path_volume_id, root_volume_id};
use cmdr_grants::{
    BootVolume, Containment, HostPlaces, LentAnchors, LentFolder, MountedClass, MountedVolume, PhysicalPath,
    PlaceFacts, ResolvedScope,
};

use super::platform::{Os, this_os};

/// One granted call's scope, and the ground it's judged on.
#[derive(Debug, Clone)]
pub(crate) struct AgentScope {
    resolved: Arc<ResolvedScope>,
    ground: Arc<Ground>,
}

/// What a scope says about a native place, and whether the walk may look at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OnGround {
    pub(crate) containment: Containment,
    /// Its links are this computer's to follow. `false` on a volume Cmdr reaches through its own
    /// connection (a share over SMB): links there are the server's, so the place is its text.
    pub(crate) walkable: bool,
}

impl AgentScope {
    #[allow(dead_code, reason = "the grant book (G6a) builds the first scope outside tests")]
    pub(crate) fn new(resolved: Arc<ResolvedScope>, ground: Arc<Ground>) -> Self {
        Self { resolved, ground }
    }

    /// The grant's own scope, for the lookup that reads what it includes.
    #[cfg(all(test, unix))] // `Lookup::granted_for_test` is all that asks
    pub(crate) fn resolved(&self) -> &Arc<ResolvedScope> {
        &self.resolved
    }

    /// What the scope says about `place`, a native path with no `..` left. By name: it looks at
    /// nothing.
    pub(crate) fn judge(&self, place: &Path) -> OnGround {
        match self.ground.volume_at(place) {
            Some((facts, walkable)) => OnGround {
                containment: self.resolved.contains(&facts),
                walkable,
            },
            None => OnGround {
                containment: Containment::Outside,
                walkable: false,
            },
        }
    }

    /// Whether a walk may pass through `place` on its way inside: a folder above something allowed, on its
    /// own volume or on one mounted below it (`/Volumes` holds every drive, and is on the boot disk).
    pub(crate) fn leads_inside(&self, place: &Path) -> bool {
        let Some((facts, _)) = self.ground.volume_at(place) else {
            return false;
        };
        self.resolved.leads_inside(&facts)
            || self.ground.mounted_below(place).any(|root| {
                matches!(self.resolved.contains(&root), Containment::Inside(_)) || self.resolved.leads_inside(&root)
            })
    }

    /// What the scope says about a place on a server, a phone, or a bucket. One no live volume
    /// holds is outside: nothing says whose it is.
    pub(crate) fn judge_on_volume(&self, path: &AppPath) -> Containment {
        match self.ground.on_volume(path) {
            Some(facts) => self.resolved.contains(&facts),
            None => Containment::Outside,
        }
    }

    /// Whether the scope leaves out a folder below `path`, an app path: a sum over it, or a score made from what's
    /// below, would speak of ground outside. A place nothing can tell of counts as one that does.
    pub(crate) fn leaves_out_below(&self, path: &str) -> bool {
        self.facts_of(path)
            .is_none_or(|place| self.resolved.leaves_out_below(&place))
    }

    /// The volume an app path is on and its path there, by name.
    fn facts_of(&self, path: &str) -> Option<PlaceFacts> {
        match crate::app_text::native(path) {
            Some(native) => self.ground.volume_at(&native).map(|(facts, _)| facts),
            None => self
                .ground
                .on_volume(&cmdr_fs::app_path::app_text::read_on_volume(path).ok()?),
        }
    }

    /// Whether the grant covers `volume_id` though it isn't connected right now: a saved server, or a drive that's
    /// away. `false` for one that's here, and for one nobody has, alike.
    pub(crate) fn covers_away(&self, volume_id: &str) -> bool {
        self.covers_away_at(volume_id, None)
    }

    /// Whether `path`, an app path on the volume `volume_id`, is inside, for a volume that may have been away when
    /// this call began: no place on one is judged yet, so its row or the folder picked on it decides.
    pub(crate) fn holds_on(&self, volume_id: &str, path: &str) -> bool {
        let place = match crate::app_text::native(path) {
            Some(native) => PhysicalPath::new(native),
            None => PhysicalPath::new(server_path(path).unwrap_or_default()),
        };
        GrantedGround::holds(self, path) || place.is_ok_and(|place| self.covers_away_at(volume_id, Some(place)))
    }

    fn covers_away_at(&self, volume_id: &str, path: Option<PhysicalPath>) -> bool {
        self.ground
            .away
            .iter()
            .any(|(id, class)| id.as_str() == volume_id && self.resolved.covers_unmounted(id, *class, path.as_ref()))
    }

    /// `request` starting from the home folder's real place when it's spelled through a link to it
    /// (`/home` is one on some systems): the host's own fact, so no step past it is looked at early.
    pub(crate) fn starting_from_the_real_home(&self, request: RequestSteps) -> RequestSteps {
        self.ground.starting_from_the_real_home(request)
    }
}

impl GrantedGround for AgentScope {
    fn holds(&self, path: &str) -> bool {
        self.facts_of(path)
            .is_some_and(|place| matches!(self.resolved.contains(&place), Containment::Inside(_)))
    }

    fn leads_inside(&self, path: &str) -> bool {
        match crate::app_text::native(path) {
            Some(native) => AgentScope::leads_inside(self, &native),
            None => self
                .facts_of(path)
                .is_some_and(|place| self.resolved.leads_inside(&place)),
        }
    }

    fn roots_on(&self, volume_id: &str) -> Vec<String> {
        let id = VolumeId::from_wire(volume_id);
        self.as_app_paths(&id, self.resolved.include_roots(&id))
    }

    fn leaves_out_below(&self, path: &str) -> bool {
        AgentScope::leaves_out_below(self, path)
    }

    fn holding_ground_outside(&self, volume_id: &str) -> Vec<String> {
        let id = VolumeId::from_wire(volume_id);
        self.as_app_paths(&id, self.resolved.holding_ground_outside(&id))
    }
}

impl AgentScope {
    /// `places` on the volume `id`, as the app spells them.
    fn as_app_paths(&self, id: &VolumeId, places: Vec<PathBuf>) -> Vec<String> {
        let server = self
            .ground
            .volumes
            .iter()
            .find(|volume| volume.id == *id && volume.native.is_none());
        places
            .into_iter()
            .filter_map(|root| match server {
                None => crate::app_text::of_native(&root),
                Some(volume) => on_server(&volume.root, &root),
            })
            .collect()
    }
}

/// A volume mounted right now, beside the one home is on.
#[derive(Debug, Clone)]
struct GroundVolume {
    id: VolumeId,
    /// Its root as the app spells it: what a scheme path is matched on.
    root: String,
    /// Its root as this OS spells it, `None` for a scheme volume.
    native: Option<PathBuf>,
    walkable: bool,
}

/// Which volume a place is on, from one snapshot of the host.
#[derive(Debug)]
pub(crate) struct Ground {
    boot: BootVolume,
    /// Home as the environment spells it and as it really is, when the two differ.
    home_link: Option<(PathBuf, PathBuf)>,
    volumes: Vec<GroundVolume>,
    /// Places something is mounted that no volume Cmdr knows covers. A place there is on a volume no
    /// grant names, ❌ never on the disk the mount point sits on.
    strangers: Vec<PathBuf>,
    /// The volumes Cmdr knows that aren't connected right now. No place is on one.
    away: Vec<(VolumeId, MountedClass)>,
}

impl Ground {
    /// The volume `place` is on, its path there, and whether links there are ours to follow. The
    /// deepest mount holding it decides; with none, it's on the volume home is on.
    fn volume_at(&self, place: &Path) -> Option<(PlaceFacts, bool)> {
        let place = without_data_volume(&plain(place)?);
        let path = PhysicalPath::new(&place).ok()?;
        let depth = |root: &Path| {
            strip_folded(&place, root, self.boot.folding)?;
            Some(root.components().count())
        };
        let known = self
            .volumes
            .iter()
            .filter_map(|volume| Some((depth(volume.native.as_deref()?)?, Some(volume))));
        let strange = self
            .strangers
            .iter()
            .filter_map(|mount| Some((depth(mount)?, None::<&GroundVolume>)));
        let deepest = known.chain(strange).max_by_key(|(depth, _)| *depth);
        Some(match deepest {
            None => (
                PlaceFacts {
                    volume: self.boot.id.clone(),
                    path,
                },
                true,
            ),
            Some((_, Some(volume))) => (
                PlaceFacts {
                    volume: volume.id.clone(),
                    path,
                },
                volume.walkable,
            ),
            // An id nothing granted can name: the scope knows no such volume, so it's outside.
            Some((_, None)) => (
                PlaceFacts {
                    volume: path_volume_id(&place.to_string_lossy()),
                    path,
                },
                false,
            ),
        })
    }

    /// The root of every volume Cmdr knows that's mounted somewhere below `place`.
    fn mounted_below(&self, place: &Path) -> impl Iterator<Item = PlaceFacts> {
        let place = plain(place).map(|place| without_data_volume(&place));
        self.volumes.iter().filter_map(move |volume| {
            let root = volume.native.as_deref()?;
            let below = strip_folded(root, place.as_deref()?, self.boot.folding)?;
            if below.as_os_str().is_empty() {
                return None;
            }
            Some(PlaceFacts {
                volume: volume.id.clone(),
                path: PhysicalPath::new(root).ok()?,
            })
        })
    }

    /// The scheme volume holding `path`, and the path the server knows it by.
    fn on_volume(&self, path: &AppPath) -> Option<PlaceFacts> {
        let text = path.wire();
        let volume = self
            .volumes
            .iter()
            .filter(|volume| volume.native.is_none() && path_under(&text, &volume.root).is_some())
            .max_by_key(|volume| volume.root.len())?;
        Some(PlaceFacts {
            volume: volume.id.clone(),
            path: PhysicalPath::new(server_path(&text)?).ok()?,
        })
    }

    fn starting_from_the_real_home(&self, request: RequestSteps) -> RequestSteps {
        let Some((spelled, real)) = &self.home_link else {
            return request;
        };
        let home: Vec<Step> = steps_of(spelled).collect();
        let under_home = request.start == root_of(spelled)
            && request.steps.len() >= home.len()
            && request.steps.iter().zip(&home).all(|(asked, step)| asked == step);
        if !under_home {
            return request;
        }
        RequestSteps {
            start: root_of(real),
            steps: steps_of(real)
                .chain(request.steps.into_iter().skip(home.len()))
                .collect(),
        }
    }
}

/// The path a server knows a scheme path by: what's after `scheme://authority`.
fn server_path(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("://")?;
    Some(rest.find('/').map_or("/", |at| &rest[at..]))
}

/// [`server_path`] the other way: `place` on the server `root` is on, as an app path. Name by name with `/`, which
/// a Windows build's own paths aren't joined with.
fn on_server(root: &str, place: &Path) -> Option<String> {
    let (scheme, rest) = root.split_once("://")?;
    let address = rest.split('/').next()?;
    let names: Vec<_> = place
        .components()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        })
        .collect();
    Some(format!("{scheme}://{address}/{}", names.join("/")))
}

/// What a snapshot is read from, handed in so a test can stand a home of its own under it.
pub(crate) struct HostFacts<'a> {
    /// The volumes Cmdr knows (`crate::location`'s facts, through the tools' own seam).
    pub(crate) volumes: &'a VolumeFacts,
    /// Whether links on this volume are this computer's to follow
    /// (`Volume::supports_local_fs_access`).
    pub(crate) walkable: &'a dyn Fn(&str) -> bool,
    /// Every mount point, `None` when the table can't be read.
    pub(crate) mounts: Option<Vec<PathBuf>>,
    /// Home, as the environment spells it.
    pub(crate) home: PathBuf,
    /// The lent folders this OS has, by row, as the OS names them.
    pub(crate) lent: Vec<(LentFolder, Vec<PathBuf>)>,
    /// What the Home row leaves out besides them ([`carve_outs`]).
    pub(crate) carve_outs: Vec<PathBuf>,
}

/// Reads the ground and the places a scope resolves against. Blocking: it follows the links of the
/// host's own folders. `None` when a fact is missing (no real home, no mount table, two volumes under
/// one id): no ground means no scope, ❌ never a wider one.
pub(crate) fn read_ground(facts: HostFacts<'_>) -> Option<(Arc<HostPlaces>, Arc<Ground>)> {
    let boot = BootVolume {
        id: root_volume_id(),
        folding: boot_folding(),
    };
    let home = plain(&cmdr_fs::disk::canonicalize(&facts.home).ok()?)?;
    // In the one spelling `Ground::volume_at` compares places in: macOS can name a mount through its Data volume.
    let as_compared = |path: &Path| Some(without_data_volume(&plain(path)?));
    let mounts: Vec<PathBuf> = facts.mounts?.iter().filter_map(|mount| as_compared(mount)).collect();
    // A mount above home (`/`, `/home`) is the volume home is on.
    let holds_home = |mount: &Path| strip_folded(&home, mount, boot.folding).is_some();

    let mut volumes = Vec::new();
    let mut mounted = Vec::new();
    for fact in facts.volumes.volumes.iter().filter(|fact| fact.live) {
        let Some(class) = class_of(fact.kind) else { continue };
        let native = crate::app_text::native_plain(&fact.root).and_then(|root| as_compared(&root));
        if let Some(root) = &native {
            // A cloud drive's folder, or the boot disk: a row of its own in the switcher, on the disk
            // home is on. Only a real mount is another volume.
            let on_the_boot_volume = fact.kind == VolumeKind::Local && !mounts.contains(root);
            if holds_home(root) || on_the_boot_volume {
                continue;
            }
        }
        let root = match &native {
            Some(root) => PhysicalPath::new(root).ok()?,
            None => PhysicalPath::new(server_path(&fact.root)?).ok()?,
        };
        let id = VolumeId::from_wire(&fact.id);
        mounted.push(MountedVolume {
            id: id.clone(),
            class,
            // A server or a drive may tell two cases apart, and nothing here asked it. Only includes
            // sit on these volumes, so comparing exactly can only leave a place out.
            folding: Folding::Exact,
            root,
        });
        volumes.push(GroundVolume {
            id,
            root: fact.root.clone(),
            walkable: native.is_some() && (facts.walkable)(&fact.id),
            native,
        });
    }
    let strangers = mounts
        .into_iter()
        .filter(|mount| !holds_home(mount))
        .filter(|mount| !volumes.iter().any(|volume| volume.native.as_deref() == Some(mount)))
        .collect();

    let anchor = |spelled: &Path| anchors_of(spelled, &facts.home, &home, boot.folding);
    let lent = facts
        .lent
        .iter()
        .map(|(folder, paths)| LentAnchors {
            folder: *folder,
            paths: paths.iter().flat_map(|path| anchor(path)).collect(),
        })
        .collect();
    let carve_outs = facts.carve_outs.iter().flat_map(|path| anchor(path)).collect();
    let places = HostPlaces::new(boot.clone(), PhysicalPath::new(&home).ok()?, lent, carve_outs, mounted)
        .inspect_err(|refused| {
            log::warn!(target: "grants::scope", "This computer's folders can't hold a grant's scope: {refused:?}");
        })
        .ok()?;
    let away = facts.volumes.volumes.iter().filter(|fact| !fact.live);
    let away = away
        .filter_map(|fact| Some((VolumeId::from_wire(&fact.id), class_of(fact.kind)?)))
        .collect();
    Some((
        Arc::new(places),
        Arc::new(Ground {
            away,
            home_link: (facts.home != home).then_some((facts.home, home)),
            boot,
            volumes,
            strangers,
        }),
    ))
}

/// Where a folder of the person's home is, for a rule on it: by name under the real home, and where
/// it really is when it's a link to elsewhere in home (`~/Documents` onto a synced folder), so
/// neither way in goes around the rule. One that isn't strictly inside home (a disabled XDG folder is
/// home itself, a Documents moved to another drive) is no part of the Home row.
fn anchors_of(spelled: &Path, home_spelled: &Path, home: &Path, folding: Folding) -> Vec<PhysicalPath> {
    let by_name = strip_folded(spelled, home_spelled, folding)
        .or_else(|| strip_folded(spelled, home, folding))
        .map(|below| home.join(below));
    let real = cmdr_fs::disk::canonicalize(spelled).ok().and_then(|real| plain(&real));
    let mut found: Vec<PhysicalPath> = Vec::new();
    for place in [by_name, real].into_iter().flatten() {
        let below = strip_folded(&place, home, folding).is_some_and(|below| !below.as_os_str().is_empty());
        if let Ok(place) = PhysicalPath::new(place)
            && below
            && !found.contains(&place)
        {
            found.push(place);
        }
    }
    found
}

/// Which row of the dialog a volume is under, `None` for the servers' own list.
fn class_of(kind: VolumeKind) -> Option<MountedClass> {
    match kind {
        VolumeKind::Local => Some(MountedClass::External),
        VolumeKind::Smb | VolumeKind::Network => Some(MountedClass::Network),
        VolumeKind::Sftp | VolumeKind::Webdav | VolumeKind::S3 => Some(MountedClass::SavedServer),
        VolumeKind::Mtp | VolumeKind::Adb => Some(MountedClass::Device),
        VolumeKind::Virtual => None,
    }
}

/// How the volume home is on compares names. Where a disk can be either, folded: the excludes are all
/// here, and one that misses a spelling would let it through.
fn boot_folding() -> Folding {
    match this_os() {
        Os::Linux => Folding::Exact,
        Os::Macos | Os::Windows => Folding::Folded,
    }
}

/// `path` in the one spelling places are compared in: on Windows, without the `\\?\` that
/// `canonicalize` and the mount table answer with. `None` for a place no app path names.
pub(crate) fn plain(path: &Path) -> Option<PathBuf> {
    match this_os() {
        Os::Windows => crate::app_text::native_plain(&crate::app_text::of_native(path)?),
        Os::Macos | Os::Linux => Some(path.to_path_buf()),
    }
}

/// What the Home row leaves out whole, beside the lent folders. On a Mac, `~/Library` and `~/.Trash`:
/// Full Disk Access guards a long, undocumented, growing set inside them, and no file task needs them
/// wholesale (`docs/notes/agent-access/home-row-without-full-disk-access.md`).
pub(crate) fn carve_outs(os: Os, home: &Path) -> Vec<PathBuf> {
    match os {
        Os::Macos => vec![home.join("Library"), home.join(".Trash")],
        Os::Windows | Os::Linux => Vec::new(),
    }
}

/// The folders each lent row stands for. `known` are the OS's own answers for its named folders (a
/// Linux or Windows person can move them); a Mac's sit where they always do, and its cloud drives in
/// two fixed places inside `~/Library`. ❗ One the OS has no answer for (a Linux with no `user-dirs.dirs`)
/// is where it usually sits: left out, an unticked Documents would be plain home ground.
pub(crate) fn lent_folders(os: Os, home: &Path, known: KnownFolders) -> Vec<(LentFolder, Vec<PathBuf>)> {
    if os == Os::Macos {
        let at = |names: &[&str]| names.iter().map(|name| home.join(name)).collect::<Vec<_>>();
        return vec![
            (LentFolder::Desktop, at(&["Desktop"])),
            (LentFolder::Documents, at(&["Documents"])),
            (LentFolder::Downloads, at(&["Downloads"])),
            (LentFolder::Media, at(&["Pictures", "Movies", "Music"])),
            (
                LentFolder::Cloud,
                at(&["Library/CloudStorage", "Library/Mobile Documents/com~apple~CloudDocs"]),
            ),
        ];
    }
    let or_usual = |known: Option<PathBuf>, usual: &str| known.unwrap_or_else(|| home.join(usual));
    vec![
        (LentFolder::Desktop, vec![or_usual(known.desktop, "Desktop")]),
        (LentFolder::Documents, vec![or_usual(known.documents, "Documents")]),
        (LentFolder::Downloads, vec![or_usual(known.downloads, "Downloads")]),
        (
            LentFolder::Media,
            vec![
                or_usual(known.pictures, "Pictures"),
                or_usual(known.videos, "Videos"),
                or_usual(known.music, "Music"),
            ],
        ),
    ]
}

/// The OS's named folders, as it answers for them.
#[derive(Debug, Default, Clone)]
pub(crate) struct KnownFolders {
    pub(crate) desktop: Option<PathBuf>,
    pub(crate) documents: Option<PathBuf>,
    pub(crate) downloads: Option<PathBuf>,
    pub(crate) pictures: Option<PathBuf>,
    pub(crate) videos: Option<PathBuf>,
    pub(crate) music: Option<PathBuf>,
}

/// [`read_ground`] for this computer. `None` when there's no home to speak of, or while the Full
/// Disk Access question is open: following `~/Documents` to see whether it's a link would answer it.
#[allow(dead_code, reason = "the grant book (G6a) builds the first scope outside tests")]
pub(crate) fn read_this_computer(
    volumes: &VolumeFacts,
    walkable: &dyn Fn(&str) -> bool,
) -> Option<(Arc<HostPlaces>, Arc<Ground>)> {
    if crate::fda_gate::is_fda_pending_runtime() {
        return None;
    }
    let os = this_os();
    let home = dirs::home_dir()?;
    let known = KnownFolders {
        desktop: dirs::desktop_dir(),
        documents: dirs::document_dir(),
        downloads: dirs::download_dir(),
        pictures: dirs::picture_dir(),
        videos: dirs::video_dir(),
        music: dirs::audio_dir(),
    };
    read_ground(HostFacts {
        volumes,
        walkable,
        mounts: cmdr_local::mounts::list(),
        lent: lent_folders(os, &home, known),
        carve_outs: carve_outs(os, &home),
        home,
    })
}

#[cfg(test)]
mod spelling_tests {
    use super::*;

    /// On every OS, with a path that went through this OS's own joining.
    #[test]
    fn a_servers_place_is_spelled_as_the_server_does() {
        let root = "sftp://testnas.local/photos";
        for text in ["sftp://testnas.local/photos/2026/may", "sftp://testnas.local/"] {
            let place = PhysicalPath::new(server_path(text).expect("a server's path")).expect("absolute");
            assert_eq!(on_server(root, place.as_path()).as_deref(), Some(text));
        }
    }
}

#[cfg(test)]
#[path = "scope_tests.rs"]
mod tests;
