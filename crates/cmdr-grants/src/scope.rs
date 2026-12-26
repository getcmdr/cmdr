//! The scope a socket caller works in: what a grant names, resolved against the places the host
//! says exist right now, and judged one physical place at a time.
//!
//! Pure data in, pure answers out. The host resolves a path to its physical place (links followed, `..` answered
//! by the volume) and hands the answer in as [`PlaceFacts`]; nothing here touches a disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::name_fold::{self, Folding};
use cmdr_fs::volume::VolumeId;

use crate::grant::{AgentRecord, Grant, GrantSet, Standing};
use crate::identity::{AgentId, AgentKey};
use crate::limits::GrantLimits;
use crate::path::PhysicalPath;
use crate::places::{Allowance, BroadPlaces, GrantPlaces, HomeRow, LentClass, LentFolder, LentPlace, PickedFolder};
use crate::time::UnixMillis;

/// What makes a place never grantable: it stays out of every scope, whatever a person ticked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NeverKind {
    /// SSH, GPG, cloud, and tool credentials, the OS credential stores, and password managers.
    Credentials,
    /// A browser's profile.
    BrowserData,
    /// Mail, messages, notes, and the chat apps.
    MessageStore,
    /// Cmdr's own data dir.
    CmdrData,
    /// Another app's container (`~/Library/Containers`, `~/Library/Group Containers`).
    AppContainer,
}

/// The host's one predicate for "this place is never grantable". The app implements it over
/// `crates/cmdr-tools/src/sensitive.rs::never_grantable`, the only definition.
pub trait NeverGrantable: Send + Sync {
    /// Why `place` is never grantable, or `None`. Judges the place's NAME, ❌ never what is there.
    fn never_grantable(&self, place: &PlaceFacts) -> Option<NeverKind>;
}

/// One physical place: the volume it's on and its physical path there. A local path is the realpath spelling (see
/// [`PhysicalPath`]); the scope's folding is a safety net, not a way to name a place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaceFacts {
    /// The volume's stable id.
    pub volume: VolumeId,
    /// The physical path (links followed, canonical). For a local volume it includes the mount path; for a scheme
    /// volume it's the server's path, canonicalized by the caller.
    pub path: PhysicalPath,
}

/// The boot volume: Home and the lent folders are on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootVolume {
    /// Its stable id.
    pub id: VolumeId,
    /// How it compares names.
    pub folding: Folding,
}

/// What kind of volume a mounted one is: the class rows name these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountedClass {
    /// An external drive.
    External,
    /// A network share.
    Network,
    /// A saved server.
    SavedServer,
    /// A phone or device.
    Device,
}

/// A volume mounted right now, other than the boot volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountedVolume {
    /// Its stable id.
    pub id: VolumeId,
    /// Which class row covers it.
    pub class: MountedClass,
    /// How it compares names.
    pub folding: Folding,
    /// Where it's rooted: the mount path of a local volume, `/` of a scheme volume.
    pub root: PhysicalPath,
}

/// The physical paths one lent folder row stands for (Media has three; Cloud has one per cloud domain).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LentAnchors {
    /// Which row.
    pub folder: LentFolder,
    /// Its physical paths on the boot volume.
    pub paths: Vec<PhysicalPath>,
}

/// Why the host's facts can't be used. Each is a slip that would widen a scope, so none is tolerated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostFactsRefused {
    /// Home is a bare root: "Home" would be the whole volume.
    HomeIsRoot,
    /// Two volumes (the boot volume included) share an id: one would inherit the other's rules.
    DuplicateVolume,
    /// A lent anchor or carve-out isn't strictly inside Home (a disabled XDG folder is `$HOME` itself).
    AnchorNotBelowHome,
}

/// The facts the host supplies about this machine right now, checked once at construction. A class row resolves
/// against `volumes` at the moment a place is judged, so a drive plugged in later counts at its next call, and a row
/// with no mounted volume contributes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPlaces {
    boot: BootVolume,
    home: PhysicalPath,
    lent_folders: Vec<LentAnchors>,
    carve_outs: Vec<PhysicalPath>,
    volumes: Vec<MountedVolume>,
}

/// What the scope says about one place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Containment {
    /// In the scope, in this lent class.
    Inside(LentClass),
    /// Not in the scope.
    Outside,
    /// Never grantable, whatever the scope holds.
    Never(NeverKind),
}

/// Whether data may move from places in `sources` to a place of class `destination` with nobody there: the
/// destination is in the same lent place as every source, or every source is on ground any same-user process
/// reads anyway. Home to Documents yes; Documents to Documents yes; Documents to `~/x` no; drive A to drive B no.
///
/// Trash isn't a landing: a caller with no destination field doesn't call this.
pub fn lands_within_lent(sources: &[LentClass], destination: &LentClass) -> bool {
    sources
        .iter()
        .all(|source| *source == LentClass::NotLent || source == destination)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    Include,
    Exclude,
}

/// One include or exclude root. The deepest root matching a place decides it; an exclude wins a tie.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    effect: Effect,
    volume: VolumeId,
    path: PathBuf,
    depth: usize,
    folding: Folding,
}

/// What an agent may see and touch for one call. Pure data plus the host's never-grantable predicate.
#[derive(Clone)]
pub struct ResolvedScope {
    rules: Vec<Rule>,
    contents: bool,
    /// The person's choice, for a volume no rule can name yet.
    places: GrantPlaces,
    host: Arc<HostPlaces>,
    never: Arc<dyn NeverGrantable>,
}

impl std::fmt::Debug for ResolvedScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedScope")
            .field("rules", &self.rules)
            .field("contents", &self.contents)
            .finish()
    }
}

impl HostPlaces {
    /// The host's facts, or the slip that would widen a scope: Home a bare root, a repeated volume id, or a lent
    /// anchor or carve-out that isn't strictly inside Home.
    pub fn new(
        boot: BootVolume,
        home: PhysicalPath,
        lent_folders: Vec<LentAnchors>,
        carve_outs: Vec<PhysicalPath>,
        volumes: Vec<MountedVolume>,
    ) -> Result<HostPlaces, HostFactsRefused> {
        if home.is_root() {
            return Err(HostFactsRefused::HomeIsRoot);
        }
        let mut ids: Vec<&VolumeId> = volumes.iter().map(|volume| &volume.id).collect();
        ids.push(&boot.id);
        ids.sort();
        if ids.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(HostFactsRefused::DuplicateVolume);
        }
        let home_normal = name_fold::without_data_volume(home.as_path());
        let anchors = lent_folders
            .iter()
            .flat_map(|row| row.paths.iter())
            .chain(carve_outs.iter());
        for anchor in anchors {
            let anchor = name_fold::without_data_volume(anchor.as_path());
            let strictly_below = name_fold::strip_folded(&anchor, &home_normal, boot.folding)
                .is_some_and(|rest| !rest.as_os_str().is_empty());
            if !strictly_below {
                return Err(HostFactsRefused::AnchorNotBelowHome);
            }
        }
        Ok(HostPlaces {
            boot,
            home,
            lent_folders,
            carve_outs,
            volumes,
        })
    }

    fn volume_folding(&self, volume: &VolumeId) -> Option<Folding> {
        if *volume == self.boot.id {
            return Some(self.boot.folding);
        }
        self.volumes
            .iter()
            .find(|mounted| mounted.id == *volume)
            .map(|mounted| mounted.folding)
    }

    /// `path` as the rules compare it: on the boot volume, the Data volume's spelling of `/` is `/`.
    fn normal(&self, volume: &VolumeId, path: &PhysicalPath) -> PathBuf {
        if *volume == self.boot.id {
            name_fold::without_data_volume(path.as_path())
        } else {
            path.as_path().to_path_buf()
        }
    }

    /// The lent class of `place`, a fact about the place whatever scope looks at it: a lent folder row's anchor, a
    /// carve-out (counts as `Library`), or any non-boot volume as that volume. Everything else on the boot volume
    /// is ground any same-user process reads. A volume the host doesn't know is lent as itself (fail closed).
    ///
    /// The deepest matching anchor decides, so a cloud folder inside `~/Library` is `Cloud`, not `Library`.
    pub fn lent_class(&self, place: &PlaceFacts) -> LentClass {
        if place.volume != self.boot.id {
            return LentClass::Lent(LentPlace::Volume {
                id: place.volume.clone(),
            });
        }
        let path = self.normal(&place.volume, &place.path);
        let anchors = self.lent_folders.iter().flat_map(|row| {
            row.paths
                .iter()
                .map(move |anchor| (LentPlace::Folder { folder: row.folder }, anchor))
        });
        let carve_outs = self.carve_outs.iter().map(|anchor| (LentPlace::Library, anchor));
        anchors
            .chain(carve_outs)
            .filter_map(|(lent, anchor)| {
                let anchor = self.normal(&self.boot.id, anchor);
                name_fold::strip_folded(&path, &anchor, self.boot.folding)?;
                Some((anchor.components().count(), lent))
            })
            .max_by_key(|(depth, _)| *depth)
            .map_or(LentClass::NotLent, |(_, lent)| LentClass::Lent(lent))
    }

    /// An include or exclude root, or `None` when the volume isn't known (nothing to compare names with).
    fn rule(&self, effect: Effect, volume: &VolumeId, path: &PhysicalPath) -> Option<Rule> {
        let folding = self.volume_folding(volume)?;
        let path = self.normal(volume, path);
        Some(Rule {
            effect,
            volume: volume.clone(),
            depth: path.components().count(),
            path,
            folding,
        })
    }

    /// Every anchor path of `folder`.
    fn anchors_of(&self, folder: LentFolder) -> impl Iterator<Item = &PhysicalPath> {
        self.lent_folders
            .iter()
            .filter(move |row| row.folder == folder)
            .flat_map(|row| row.paths.iter())
    }
}

/// Whether the row a volume of `class` sits under is ticked.
fn ticked(places: &BroadPlaces, class: MountedClass) -> bool {
    match class {
        MountedClass::External => places.external_drives,
        MountedClass::Network => places.network_shares,
        MountedClass::SavedServer => places.saved_servers,
        MountedClass::Device => places.devices,
    }
}

impl ResolvedScope {
    fn build(host: Arc<HostPlaces>, never: Arc<dyn NeverGrantable>, allowance: &Allowance) -> ResolvedScope {
        let mut rules = Vec::new();
        match &allowance.places {
            GrantPlaces::Broad { places } => Self::broad_rules(&host, places, &mut rules),
            GrantPlaces::Picked { folders } => {
                for PickedFolder { volume, path } in folders {
                    // A bare root on the boot volume would be the whole disk: it holds nothing.
                    if *volume == host.boot.id && path.is_root() {
                        continue;
                    }
                    rules.extend(host.rule(Effect::Include, volume, path));
                }
            }
        }
        ResolvedScope {
            rules,
            contents: allowance.contents,
            places: allowance.places.clone(),
            host,
            never,
        }
    }

    fn broad_rules(host: &HostPlaces, places: &BroadPlaces, rules: &mut Vec<Rule>) {
        let boot = &host.boot.id;
        if let HomeRow::On { lent } = &places.home {
            rules.extend(host.rule(Effect::Include, boot, &host.home));
            for carve_out in &host.carve_outs {
                rules.extend(host.rule(Effect::Exclude, boot, carve_out));
            }
            for folder in LentFolder::ALL {
                // A ticked row's anchors are included on their own so one that sits inside a carve-out (cloud
                // storage inside `~/Library`) is reached; the deepest root decides.
                let effect = if lent.contains(&folder) {
                    Effect::Include
                } else {
                    Effect::Exclude
                };
                for anchor in host.anchors_of(folder) {
                    rules.extend(host.rule(effect, boot, anchor));
                }
            }
        }
        for volume in &host.volumes {
            if ticked(places, volume.class) {
                rules.extend(host.rule(Effect::Include, &volume.id, &volume.root));
            }
        }
    }

    /// The scope of the agent `key` for this call: its grant's places cut to `limits` when it stands `Granted` at
    /// `now`, and `None` for every other standing (never seen, pending, expired, removed, not allowed, grants off):
    /// no grant means no scope at all, so there's nothing such a caller could be judged inside. The lookup and the
    /// scope come from the one `set`, so a caller can't build a grant's scope for an agent that doesn't stand on one.
    pub fn for_agent(
        set: &GrantSet,
        key: &AgentKey,
        now: UnixMillis,
        limits: &GrantLimits,
        host: Arc<HostPlaces>,
        never: Arc<dyn NeverGrantable>,
    ) -> Option<ResolvedScope> {
        match (set.standing(key, now, limits), set.get(AgentId::of(key))) {
            (Standing::Granted { .. }, Some(AgentRecord::Allowed(grant))) => {
                Some(ResolvedScope::for_grant(grant, limits, host, never))
            }
            _ => None,
        }
    }

    /// What `grant` reaches: its allowance cut to `limits`, resolved against the host's current volumes. Expiry and
    /// "grants off" are [`for_agent`](Self::for_agent)'s.
    pub(crate) fn for_grant(
        grant: &Grant,
        limits: &GrantLimits,
        host: Arc<HostPlaces>,
        never: Arc<dyn NeverGrantable>,
    ) -> ResolvedScope {
        ResolvedScope::build(host, never, &limits.clamp(&grant.allowance))
    }

    /// Whether the agent reads contents here.
    pub fn contents(&self) -> bool {
        self.contents
    }

    /// `place` with the boot volume's Data spelling removed: the one spelling the predicate and the rules both see.
    fn normalized(&self, place: &PlaceFacts) -> Option<PlaceFacts> {
        let path = PhysicalPath::new(self.host.normal(&place.volume, &place.path)).ok()?;
        Some(PlaceFacts {
            volume: place.volume.clone(),
            path,
        })
    }

    /// What this scope says about `place`: never-grantable first (a place's name decides it, so the answer can't
    /// depend on what's there), then the deepest matching include or exclude root.
    pub fn contains(&self, place: &PlaceFacts) -> Containment {
        let Some(place) = self.normalized(place) else {
            return Containment::Outside;
        };
        if let Some(kind) = self.never.never_grantable(&place) {
            return Containment::Never(kind);
        }
        let path = place.path.as_path();
        let deciding = self
            .rules
            .iter()
            .filter(|rule| rule.volume == place.volume)
            .filter(|rule| name_fold::strip_folded(path, &rule.path, rule.folding).is_some())
            // The deepest root decides; at equal depth an exclude beats an include.
            .max_by_key(|rule| (rule.depth, rule.effect == Effect::Exclude));
        match deciding {
            Some(rule) if rule.effect == Effect::Include => Containment::Inside(self.host.lent_class(&place)),
            _ => Containment::Outside,
        }
    }

    /// The folders the scope starts from on `volume`: each include root no other one holds. Empty for a volume it
    /// holds nothing on, and for one the host doesn't know.
    pub fn include_roots(&self, volume: &VolumeId) -> Vec<PathBuf> {
        let inside = |path: &Path| {
            PhysicalPath::new(path).is_ok_and(|path| {
                let place = PlaceFacts {
                    volume: volume.clone(),
                    path,
                };
                matches!(self.contains(&place), Containment::Inside(_))
            })
        };
        let mut roots: Vec<PathBuf> = self
            .rules
            .iter()
            .filter(|rule| rule.effect == Effect::Include && rule.volume == *volume && inside(&rule.path))
            .filter(|rule| !rule.path.parent().is_some_and(inside))
            .map(|rule| rule.path.clone())
            .collect();
        roots.sort_unstable();
        roots.dedup();
        roots
    }

    /// Whether the scope leaves out a folder somewhere below `place`: what `place` adds up or is judged by then
    /// speaks of ground outside. By the rules alone; a never-grantable place can sit anywhere.
    pub fn leaves_out_below(&self, place: &PlaceFacts) -> bool {
        let Some(place) = self.normalized(place) else {
            return true;
        };
        let path = place.path.as_path();
        self.rules.iter().any(|rule| {
            rule.effect == Effect::Exclude
                && rule.volume == place.volume
                && rule.depth > path.components().count()
                && name_fold::strip_folded(&rule.path, path, rule.folding).is_some()
        })
    }

    /// The folders on `volume` that hold ground this scope leaves out: each one above an exclude root, and each one
    /// above an outermost include root, up to the volume's own. A score made from what's below one speaks of
    /// ground outside.
    pub fn holding_ground_outside(&self, volume: &VolumeId) -> Vec<PathBuf> {
        let excluded = self
            .rules
            .iter()
            .filter(|rule| rule.effect == Effect::Exclude && rule.volume == *volume)
            .map(|rule| rule.path.clone());
        let mut above: Vec<PathBuf> = excluded
            .chain(self.include_roots(volume))
            .flat_map(|root| root.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>())
            .collect();
        above.sort_unstable();
        above.dedup();
        above
    }

    /// Whether the scope would hold something on `volume`, a volume of `class` that isn't mounted right now (a saved
    /// server nobody opened yet): its row is ticked, or a folder on it was picked. With a `path` there, whether it would
    /// hold that. ❗ Once the volume is there, [`contains`](Self::contains) judges a place.
    pub fn covers_unmounted(&self, volume: &VolumeId, class: MountedClass, path: Option<&PhysicalPath>) -> bool {
        let below = |picked: &PhysicalPath| {
            path.is_none_or(|path| name_fold::strip_folded(path.as_path(), picked.as_path(), Folding::Exact).is_some())
        };
        let never = path.is_some_and(|path| {
            let place = PlaceFacts {
                volume: volume.clone(),
                path: path.clone(),
            };
            self.never.never_grantable(&place).is_some()
        });
        !never
            && match &self.places {
                GrantPlaces::Broad { places } => ticked(places, class),
                GrantPlaces::Picked { folders } => folders
                    .iter()
                    .any(|folder| folder.volume == *volume && below(&folder.path)),
            }
    }

    /// Whether `place` is a folder above an include root: a walk may touch it to get there, though it isn't inside.
    /// A never-grantable place is never on the way.
    pub fn leads_inside(&self, place: &PlaceFacts) -> bool {
        let Some(place) = self.normalized(place) else {
            return false;
        };
        if self.never.never_grantable(&place).is_some() {
            return false;
        }
        let path = place.path.as_path();
        self.rules.iter().any(|rule| {
            rule.effect == Effect::Include
                && rule.volume == place.volume
                && rule.depth > path.components().count()
                && name_fold::strip_folded(&rule.path, path, rule.folding).is_some()
        })
    }
}

#[cfg(test)]
mod tests;
