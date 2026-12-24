//! What a record IS: the shapes the log holds, the kinds that decide what may
//! be done to each one, and the path space each lives in.
//!
//! Split out of `in_flight_temps.rs` so the vocabulary reads on its own: the
//! ledger next door owns the log and the store, `in_flight_sweep.rs` owns the
//! rules, and every one of them speaks these types.

use std::path::{Path, PathBuf};

use std::borrow::Cow;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, PathArithmetic};
use serde::{Deserialize, Serialize, Serializer};

use crate::state::WriteOperationState;
use cmdr_fs::ignore_poison::IgnorePoison;

/// Which path space a `+`-line partial lives in, in the shape the builds before
/// the kinded records wrote it.
///
/// Nothing in production mints one any more (both engines record kinded items,
/// whose home is a [`RecordHome`]), but the replay cells write those lines
/// through the same door the old builds did, so the shape stays for them.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum TempHome<'a> {
    /// The local filesystem, addressed by an absolute OS path.
    LocalFs,
    /// One volume's own path space, keyed by the volume ID — the identity that
    /// survives a remount, so a record written last week still names the same
    /// share today.
    Volume(&'a str),
}

/// One thing an operation left on disk, as the log holds it.
///
/// Two shapes on purpose; the module docs say why a kinded record can't just be
/// a wider `+` line.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Record {
    /// A `+`/`-` line: a staged partial, with no kind of its own. Only a log an
    /// earlier build wrote holds one; nothing writes it any more.
    Legacy(RecordedTemp),
    /// An `A`/`a` line: something whose kind decides what may be done to it.
    Tracked(TrackedItem),
}

impl Record {
    /// The byte that ADDS this record to the log. Its retire byte is the same
    /// letter in the other case, which is what keeps the two halves of a shape
    /// impossible to mismatch.
    pub(crate) fn add_op(&self) -> u8 {
        match self {
            Self::Legacy(_) => b'+',
            Self::Tracked(_) => b'A',
        }
    }

    pub(crate) fn retire_op(&self) -> u8 {
        match self {
            Self::Legacy(_) => b'-',
            Self::Tracked(_) => b'a',
        }
    }

    /// Whether this record's line carries the live tag ([`LIVE_TAG`]): it holds a volume's
    /// app path in its own spelling, escapes live. A local or mount record holds native paths
    /// only, which read the same either way, so its line stays byte-identical to what every
    /// earlier build wrote; a record still holding a pre-flip line's text
    /// ([`RecordPath::PreFlip`]) goes back untagged, so the next launch reads it as that line
    /// was read.
    pub(crate) fn is_tagged_live(&self) -> bool {
        match self {
            Self::Legacy(RecordedTemp::OnVolume(_)) => true,
            Self::Legacy(RecordedTemp::Local(_)) => false,
            Self::Tracked(item) => matches!(item.home, ItemHome::VolumeSpace { .. }) && !item.holds_pre_flip_text(),
        }
    }

    /// The record as its own JSON shape. `None` for a path that isn't UTF-8.
    pub(crate) fn encode(&self) -> Option<String> {
        match self {
            Self::Legacy(temp) => serde_json::to_string(temp).ok(),
            Self::Tracked(item) => serde_json::to_string(item).ok(),
        }
    }

    /// The volume this record waits on, or `None` for one the local filesystem
    /// can answer for on its own.
    pub(crate) fn volume_id(&self) -> Option<&str> {
        match self {
            Self::Legacy(RecordedTemp::Local(_)) => None,
            Self::Legacy(RecordedTemp::OnVolume(temp)) => Some(&temp.volume_id),
            Self::Tracked(item) => item.home.volume_id(),
        }
    }

    /// Whether this record names `path` on `volume_id`, compared in the
    /// record's own path space: as is for a volume's namespace, relative to
    /// `root` for a mount (the way [`RecordHome::record_path`] stated it).
    pub(crate) fn names(&self, volume_id: &str, root: &AppPath, path: &AppPath) -> bool {
        match self {
            Self::Legacy(RecordedTemp::Local(_)) => false,
            Self::Legacy(RecordedTemp::OnVolume(temp)) => temp.volume_id == volume_id && *temp.path == *path,
            Self::Tracked(item) => match &item.home {
                ItemHome::Local => false,
                ItemHome::VolumeSpace { volume_id: id } => id == volume_id && item.path.may_be_app(path),
                ItemHome::Mount { volume_id: id } => {
                    id == volume_id
                        && mount_record_path(id, root, path).is_some_and(|stated| item.path.is_native(&stated))
                }
            },
        }
    }

    /// Whether this record's thing sits directly in `folder` on `volume_id`,
    /// compared in the record's own path space, as [`Self::names`] compares.
    pub(crate) fn sits_in(&self, volume_id: &str, root: &AppPath, folder: &AppPath) -> bool {
        let Self::Tracked(item) = self else {
            return false;
        };
        match (&item.home, &item.path) {
            (ItemHome::VolumeSpace { volume_id: id }, path) if id == volume_id => {
                path.readings().iter().any(|path| path.parent() == Some(folder))
            }
            (ItemHome::Mount { volume_id: id }, RecordPath::Native(path)) if id == volume_id => {
                mount_record_path(id, root, folder).is_some_and(|stated| path.parent() == Some(stated.as_path()))
            }
            _ => false,
        }
    }

    /// The path the record names, as the record holds it (relative to its
    /// volume's root for a mount-homed [`Record::Tracked`]).
    ///
    /// For the tests alone: the sweep reaches a path through [`Located`], which
    /// resolves the home rather than reading this raw.
    ///
    /// [`Located`]: super::in_flight_sweep
    #[cfg(test)]
    pub(crate) fn path(&self) -> RecordPath {
        match self {
            Self::Legacy(RecordedTemp::Local(path)) => RecordPath::Native(path.clone()),
            Self::Legacy(RecordedTemp::OnVolume(temp)) => RecordPath::App(temp.path.clone()),
            Self::Tracked(item) => item.path.clone(),
        }
    }
}

/// `path` on a mount whose root is `root`, stated as that mount's records state it
/// (relative to the root, [`RecordHome::record_path`]), in its native spelling. `None` for
/// a path this host can't spell, which no mount's record names.
fn mount_record_path(volume_id: &str, root: &AppPath, path: &AppPath) -> Option<PathBuf> {
    Some(RecordHome::mount(volume_id, &native(root)?).record_path(&native(path)?))
}

/// A local path as the native value a mount's records and the local surface speak, at
/// the native door (`to_native`): the records' one crossing out. Only this machine's own
/// paths come here (a mount's root, a path on it); a volume's own namespace stays typed
/// ([`RecordPath::App`]). A row-spelled value's trailing `/` or `.` drops first, as the
/// records' `Path::strip_prefix` dropped it. `None` for one this host can't spell (or a
/// `..`, which no record holds), so no native record names it.
pub(crate) fn native(path: &AppPath) -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    {
        path.to_canonical().ok()?.to_native().ok()
    }
    // A page in the browser has no local disk, so no mount record names anything there.
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        None
    }
}

/// A path as a record holds it, in its home's own space ([`ItemHome`]).
///
/// ❗ The variant follows the home, ❌ never the text: a local or mount home's paths are
/// this machine's own (native, a mount's relative to its root), and a volume's own
/// namespace holds the app path its producer addressed the volume with. So a POSIX
/// server's name keeps its exact app spelling in memory on every host: a `std::path`
/// value has no spelling for a byte escape on Windows, and
/// came back as a different name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum RecordPath {
    /// This machine's own path: absolute for [`ItemHome::Local`], relative to the mount
    /// root (or whole, when it wasn't under it) for [`ItemHome::Mount`].
    Native(PathBuf),
    /// A path in a volume's own namespace ([`ItemHome::VolumeSpace`]).
    App(AppPathBuf),
    /// A volume path from a line written BEFORE escapes went live (an unmarked line,
    /// [`LineSpelling::PreFlip`]) that holds an escape-range code point, kept as that line's
    /// text: there every such code point is LITERAL (no escape existed yet), and which escape
    /// spells it depends on the volume's namer, which only the volume knows
    /// ([`Self::in_volume`], once it's here). ❌ Never read live: `caf\u{10FEE9}` would name
    /// the byte `E9`, a different file the sweep would then delete or rename.
    PreFlip(String),
}

impl RecordPath {
    /// The native path, when the record holds one.
    pub(crate) fn native(&self) -> Option<&Path> {
        match self {
            Self::Native(path) => Some(path),
            Self::App(_) | Self::PreFlip(_) => None,
        }
    }

    /// The app path in the volume whose names `namer` spells: the path itself, or a
    /// [`Self::PreFlip`] text read literally through `namer`. `None` for a native path, or a
    /// pre-flip text that's no app path.
    pub(crate) fn in_volume(&self, namer: Namer) -> Option<Cow<'_, AppPath>> {
        match self {
            Self::App(path) => Some(Cow::Borrowed(path)),
            Self::PreFlip(text) => lines::read_literal(text, namer).ok().map(Cow::Owned),
            Self::Native(_) => None,
        }
    }

    /// Every app path this record may name with no volume to ask: its own, or a
    /// [`Self::PreFlip`] text read through either alphabet. A question that can't wait for
    /// the volume (is this name recorded? does it sit in this folder?) answers yes when any
    /// reading does, so a pre-flip record over-protects, ❌ never leaves an aside or a
    /// landing unrecorded for a by-name reap.
    fn readings(&self) -> Vec<Cow<'_, AppPath>> {
        match self {
            Self::App(path) => vec![Cow::Borrowed(path.as_app_path())],
            Self::PreFlip(_) => [Namer::Bytes, Namer::Units]
                .into_iter()
                .filter_map(|namer| self.in_volume(namer))
                .collect(),
            Self::Native(_) => Vec::new(),
        }
    }

    /// The path as a `std::path` value, whichever space it's in: a test's way to
    /// compare it to the spelling a producer held beside it. A volume path reads at
    /// `testing::std_view` (its plain native spelling, else its wire text): a share's `/a` is
    /// no path this host spells on Windows, so `to_native` would refuse it.
    #[cfg(test)]
    pub(crate) fn to_path_buf(&self) -> PathBuf {
        match self {
            Self::Native(path) => path.clone(),
            Self::App(path) => crate::testing::std_view(path),
            Self::PreFlip(text) => PathBuf::from(text),
        }
    }

    /// Whether this may be the volume-space record of `path` ([`Self::readings`]).
    fn may_be_app(&self, path: &AppPath) -> bool {
        self.readings().iter().any(|held| **held == *path)
    }

    /// Whether this is the native record of `path`.
    fn is_native(&self, path: &Path) -> bool {
        matches!(self, Self::Native(held) if held == path)
    }
}

/// The inner path's own `Debug`, so a log line reads as it did when records held
/// `PathBuf`s.
impl std::fmt::Debug for RecordPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Native(path) => path.fmt(f),
            Self::App(path) => path.fmt(f),
            Self::PreFlip(text) => text.fmt(f),
        }
    }
}

/// The line's text: a native path's own (`PathBuf`'s, which refuses one that isn't UTF-8, leaving the
/// record off the log: `Record::encode`'s `None`, ❌ never a lossy look-alike), a volume path's
/// text ([`AppPath::to_text`], its own spelling, escapes and all).
impl Serialize for RecordPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Native(path) => path.serialize(serializer),
            Self::App(path) => serialize_app(path, serializer),
            // The line's own text back, written unmarked ([`Record::spelling`]).
            Self::PreFlip(text) => serializer.serialize_str(text),
        }
    }
}

/// A volume path's line text ([`RecordPath`]'s `Serialize`).
fn serialize_app<S: Serializer>(path: &AppPath, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_text())
}

#[path = "in_flight_record_lines.rs"]
mod lines;
pub(crate) use lines::{LIVE_TAG, LineSpelling};

/// One partial as the old lines hold it.
///
/// Serialized untagged, which is what makes the two shapes tell themselves
/// apart on disk and keeps a local record byte-identical to what every earlier
/// build wrote.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged, try_from = "lines::StoredTemp")]
pub(crate) enum RecordedTemp {
    /// A path on the local filesystem.
    ///
    /// This is also what a BARE-PATH line means: that's all the old one-field
    /// format could express correctly, since a volume path recorded without its
    /// volume resolves against the local filesystem — usually as nothing, and
    /// occasionally as somebody else's file.
    Local(PathBuf),
    /// A path in one volume's own space.
    OnVolume(VolumeTemp),
}

/// A partial living in a volume's path space.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct VolumeTemp {
    /// The volume ID the path belongs to (`cmdr_fs::volume::ids`).
    pub(crate) volume_id: String,
    /// The path, in that volume's own space.
    #[serde(serialize_with = "serialize_app")]
    pub(crate) path: AppPathBuf,
}

/// Something on disk that isn't the user's file under its own name yet, with the
/// kind that decides what a sweep may do to it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "lines::StoredItem")]
pub(crate) struct TrackedItem {
    /// What it is, and whatever that kind needs to decide its fate.
    #[serde(flatten)]
    pub(crate) kind: ItemKind,
    /// Which path space [`path`](Self::path) is in.
    pub(crate) home: ItemHome,
    /// Where it is: the absolute path for [`ItemHome::Local`], a path relative to
    /// the mount's root for [`ItemHome::Mount`] (so a drive that comes back at a
    /// different mount point is still found), and the volume's own app path for
    /// [`ItemHome::VolumeSpace`].
    pub(crate) path: RecordPath,
    /// It may be a link that its volume's listings call what it leads to, as a Samba share's do.
    /// ❗ Through the OS's mount of that share, moving or deleting it would move or delete what it
    /// leads to, so a sweep waits for the direct connection it was recorded over (#2298).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) hidden_link: bool,
}

impl TrackedItem {
    /// Whether a path this item holds is still a pre-flip line's text, which only its
    /// volume's namer reads ([`RecordPath::PreFlip`]).
    pub(crate) fn holds_pre_flip_text(&self) -> bool {
        let pre_flip = |path: &RecordPath| matches!(path, RecordPath::PreFlip(_));
        pre_flip(&self.path)
            || self.kind.destination().is_some_and(pre_flip)
            || self.kind.onward().is_some_and(pre_flip)
    }
}

/// What a recorded thing IS, which is what decides whether a sweep may remove
/// it, must put it back, or must leave it exactly where it is.
///
/// ❗ Every `destination` here is stored in the same path space as its item's
/// own path, because an aside is always a sibling of what it displaced. `P` is
/// that space's path: a [`RecordPath`] in a record, a native `PathBuf` from the
/// local engine (`in_flight_temps::track`), an app path from a volume one
/// (`in_flight_temps::track_in`).
///
/// ❗ **The variant order is the sweep's order** (a volume's records come out of
/// a `BTreeSet`, and `TrackedItem` orders by kind first): a [`Landing`] settles
/// before the [`FileAside`] its swap left, so a crash that left both (the
/// original aside, the new bytes rescued onto a landing) finishes the landing,
/// and the aside's rule then sees the replacement whole at the name.
///
/// [`Landing`]: ItemKind::Landing
/// [`FileAside`]: ItemKind::FileAside
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ItemKind<P = RecordPath> {
    /// A staged write: bytes on their way in, which nothing else has. A leftover
    /// is garbage.
    Temp,
    /// A staged write's temp holding complete bytes on their way to
    /// `destination`, from the moment the way there may be cleared. From then
    /// on it can be the destination's only copy, so ❌ no sweep ever deletes
    /// one: it finishes the landing, or keeps the bytes under a real name.
    /// The cross-volume engine re-records its `Temp` as this
    /// (`transfer/staged_write.rs::land`).
    Landing {
        destination: P,
        /// The temp's size when it was recorded, so the sweep can tell the
        /// bytes we wrote from anything else wearing the name.
        expected_size: u64,
    },
    /// The file `overwrite::stage_and_land_file`, or a cross-volume swap on a
    /// destination without a one-step replace
    /// (`transfer/staged_write_landing_aside.rs`), renamed aside so a
    /// replacement could take its name, with the size that replacement was to
    /// end up at. The only kind whose destination can be checked against a
    /// number.
    FileAside {
        destination: P,
        /// The complete replacement's size in bytes, so the sweep can tell a
        /// landing that finished from one that stopped part-way.
        expected_size: u64,
    },
    /// The file `overwrite::displace_with_directory` moved aside so a folder
    /// could be built at its name, leaf by leaf over the rest of the copy.
    DisplacedFile { destination: P },
    /// The entry `overwrite::safe_overwrite_dir` set aside while its closure
    /// materialized the replacement.
    DirOverwriteAside { destination: P },
    /// The destination a same-volume Overwrite renamed aside to free the name
    /// for the rename that replaces it
    /// (`transfer/volume/displaced_destination.rs`).
    VolumeAside { destination: P },
    /// The file a synchronize run set aside while a FOLDER lands at its name, over several copies
    /// (`synchronize/run_replacement.rs`). As long as this is its kind, that run didn't get the
    /// folder complete: it records the file as a [`VolumeAside`](Self::VolumeAside) once it did,
    /// before it removes anything. So a sweep moves the folder it finds at the name beside it and
    /// puts the file back, unless somebody finished the folder since.
    HeldForFolder {
        destination: P,
        /// The complete folder's size in bytes, as the comparison counted it, so the sweep can
        /// tell a folder that's whole by now from the part the run landed. 0 when it's unknown.
        expected_size: u64,
    },
    /// The item a batch rename, or its undo, parked under a name of Cmdr's own for a moment
    /// ([`BULK_RENAME_TEMP_PREFIX`](cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX)), so names could
    /// swap or change only their case. ❗ A whole file or folder of the person's, with nothing
    /// replacing it, so ❌ no sweep ever deletes one, or takes another file for it: it only gets
    /// a name back (`in_flight_parked.rs`). Both names are in the record, since after a crash
    /// the history has neither.
    Parked {
        /// The name it was parked from.
        destination: P,
        /// The name it was on its way to.
        onward: P,
    },
    /// A cross-filesystem move's `.cmdr-staging-<op>` folder. ❗ The sweep only
    /// ever `remove_dir`s one: a destination that left before Phase 3 leaves a
    /// whole staged tree in here, and it can be the only copy.
    StagingDir,
}

impl<P> ItemKind<P> {
    /// Whether this item holds bytes the user is missing from its folder: an
    /// original set aside under a `.cmdr-temp-*` name so a replacement could
    /// take its name, or a complete landing on its way to its name.
    pub(crate) fn holds_bytes_the_user_misses(&self) -> bool {
        match self {
            Self::FileAside { .. }
            | Self::DisplacedFile { .. }
            | Self::DirOverwriteAside { .. }
            | Self::VolumeAside { .. }
            | Self::HeldForFolder { .. }
            | Self::Parked { .. }
            | Self::Landing { .. } => true,
            Self::Temp | Self::StagingDir => false,
        }
    }

    /// Where this item belongs if it has to go back, for the kinds that
    /// displaced something.
    pub(crate) fn destination(&self) -> Option<&P> {
        match self {
            Self::Temp | Self::StagingDir => None,
            Self::FileAside { destination, .. }
            | Self::Landing { destination, .. }
            | Self::DisplacedFile { destination }
            | Self::DirOverwriteAside { destination }
            | Self::VolumeAside { destination }
            | Self::HeldForFolder { destination, .. }
            | Self::Parked { destination, .. } => Some(destination),
        }
    }

    /// The other name an item may go to, for the one kind that has two.
    pub(crate) fn onward(&self) -> Option<&P> {
        match self {
            Self::Parked { onward, .. } => Some(onward),
            _ => None,
        }
    }

    /// The same kind with its names stated in another path space, for the hop from a
    /// producer's absolute paths into a record's.
    pub(crate) fn map_destination<Q>(self, mut moved: impl FnMut(P) -> Q) -> ItemKind<Q> {
        let mapped = self.try_map_destination(|path| Ok::<Q, std::convert::Infallible>(moved(path)));
        match mapped {
            Ok(kind) => kind,
            Err(never) => match never {},
        }
    }

    /// [`Self::map_destination`] for a hop that can refuse a name.
    pub(crate) fn try_map_destination<Q, E>(self, mut moved: impl FnMut(P) -> Result<Q, E>) -> Result<ItemKind<Q>, E> {
        Ok(match self {
            Self::FileAside {
                destination,
                expected_size,
            } => ItemKind::FileAside {
                destination: moved(destination)?,
                expected_size,
            },
            Self::Landing {
                destination,
                expected_size,
            } => ItemKind::Landing {
                destination: moved(destination)?,
                expected_size,
            },
            Self::DisplacedFile { destination } => ItemKind::DisplacedFile {
                destination: moved(destination)?,
            },
            Self::DirOverwriteAside { destination } => ItemKind::DirOverwriteAside {
                destination: moved(destination)?,
            },
            Self::VolumeAside { destination } => ItemKind::VolumeAside {
                destination: moved(destination)?,
            },
            Self::Parked { destination, onward } => ItemKind::Parked {
                destination: moved(destination)?,
                onward: moved(onward)?,
            },
            Self::HeldForFolder {
                destination,
                expected_size,
            } => ItemKind::HeldForFolder {
                destination: moved(destination)?,
                expected_size,
            },
            Self::Temp => ItemKind::Temp,
            Self::StagingDir => ItemKind::StagingDir,
        })
    }
}

/// Which path space a [`TrackedItem`] lives in, and therefore which primitives
/// may be pointed at it.
///
/// ❗ The [`Mount`](Self::Mount) / [`VolumeSpace`](Self::VolumeSpace) split is
/// load-bearing, ❌ never derivable from the path or from the volume's root. A
/// direct SMB session roots at `/` in its OWN namespace, so a sweep that read
/// that as "the local filesystem, mounted" would point `std::fs::remove_file` at
/// `/photos/holiday.raw` on the user's Mac. The producer knows which one it
/// holds, and says so.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ItemHome {
    /// The local filesystem, at a path that's always there: the boot volume, so
    /// the launch sweep can act on it before the volume registry exists.
    Local,
    /// A local MOUNT that can go away (a USB drive, a kernel-mounted share).
    /// The path is relative to the mount root, so a remount at
    /// `/Volumes/Backups 1` still finds it, and the sweep uses `std::fs` once
    /// the volume is back in the registry.
    Mount { volume_id: String },
    /// A volume's OWN namespace, where this machine's filesystem calls mean
    /// nothing. The sweep goes through the `Volume` that wrote it, ❌ never
    /// `std::fs`.
    VolumeSpace { volume_id: String },
}

impl ItemHome {
    /// The volume this home waits on, or `None` for the boot disk.
    pub(crate) fn volume_id(&self) -> Option<&str> {
        match self {
            Self::Local => None,
            Self::Mount { volume_id } | Self::VolumeSpace { volume_id } => Some(volume_id),
        }
    }
}

/// The path space the local engine's absolute paths get recorded in (the local
/// disk, or a mount that can leave), and the root they're stated relative to. A
/// volume's own namespace is a [`VolumeHome`].
#[derive(Clone)]
pub(crate) struct RecordHome {
    pub(crate) home: ItemHome,
    /// `Some` for a mount home: the root paths are stored relative to.
    root: Option<PathBuf>,
}

impl RecordHome {
    /// The local filesystem, for a path on a volume that can't leave.
    pub(crate) fn local() -> Self {
        Self {
            home: ItemHome::Local,
            root: None,
        }
    }

    /// A local mount that can go away, its paths stated relative to `root`.
    pub(crate) fn mount(volume_id: &str, root: &Path) -> Self {
        Self {
            home: ItemHome::Mount {
                volume_id: volume_id.to_string(),
            },
            root: Some(root.to_path_buf()),
        }
    }

    /// How the record should state `absolute`.
    pub(crate) fn record_path(&self, absolute: &Path) -> PathBuf {
        match &self.root {
            // A path that isn't under the root after all is stored whole rather
            // than dropped: a record that names the wrong place is still a
            // record a sweep will refuse, where no record is a leftover nobody
            // ever looks for again.
            Some(root) => absolute.strip_prefix(root).unwrap_or(absolute).to_path_buf(),
            None => absolute.to_path_buf(),
        }
    }
}

/// A volume's own namespace ([`ItemHome::VolumeSpace`]): where a volume engine
/// records, its paths the app paths it addresses that volume with.
#[derive(Clone, Debug)]
pub(crate) struct VolumeHome {
    volume_id: String,
    /// What a record made with it says of its item ([`TrackedItem::hidden_link`]).
    pub(crate) hidden_link: bool,
}

impl VolumeHome {
    /// `volume_id`'s own namespace.
    pub(crate) fn new(volume_id: &str) -> Self {
        Self {
            volume_id: volume_id.to_string(),
            hidden_link: false,
        }
    }

    /// The same, for a record of an item that may be a link the volume's listings don't mark
    /// (`hidden_links::may_be_a_hidden_link`).
    pub(crate) fn of_a_hidden_link(mut self, may_be: bool) -> Self {
        self.hidden_link = may_be;
        self
    }

    /// The home a record of it names.
    pub(crate) fn home(&self) -> ItemHome {
        ItemHome::VolumeSpace {
            volume_id: self.volume_id.clone(),
        }
    }
}

/// The path space a cross-volume operation's staged partials live in: the
/// DESTINATION volume's, since a staged temp is a sibling of the file being
/// written (`transfer/staged_write.rs`).
///
/// `None` when the operation didn't name that volume, which every volume
/// copy/move deferred does and only a bare test state doesn't. The persisted
/// ledger then skips the path rather than guessing at a path space (see
/// `in_flight_temps::track_temp`); the operation's own in-memory ledger still
/// carries it, and that one deletes through the volume handle it already holds.
pub(crate) fn dest_home(state: &WriteOperationState) -> Option<VolumeHome> {
    state.dest_volume_id().map(VolumeHome::new)
}

/// Where a LOCAL-filesystem path this operation writes belongs in the ledger.
///
/// A path under the transfer's destination volume, when that volume isn't the
/// boot disk, is recorded against that VOLUME: the module docs say why a
/// removable drive's leftovers can't be local-homed. Everything else is local.
///
/// ❗ Reads the operation's typed sides (`transfer_sides.rs`), ❌ never a
/// prefix match against the mount table: the transfer was HANDED both volumes,
/// and the prefix test here is only asking whether this particular path is on
/// the side we already know the id of.
pub(crate) fn home_for(state: &WriteOperationState, path: &Path) -> RecordHome {
    let Some(sides) = state.sides.as_ref() else {
        return RecordHome::local();
    };
    let destination = &sides.destination;
    if destination.root == Path::new("/") || !path.starts_with(&destination.root) {
        return RecordHome::local();
    }
    RecordHome::mount(&destination.volume_id, &destination.root)
}

/// A recorded item, held by whoever created the thing it names so they can say
/// how it ended.
///
/// ❗ Not a `Drop` guard. What happens to an aside when its operation stops is a
/// data-safety decision with three different answers (`in_flight_temps::retire`,
/// `in_flight_temps::keep_for_arrival`, or leaving it recorded for the next
/// launch), and a guard would silently pick one of them on every early return.
///
/// `A` is where its producer holds the thing: a native `PathBuf` for the local
/// engine, the app path a volume engine addresses its volume with
/// (`AppPathBuf`).
#[derive(Clone, Debug)]
pub(crate) struct TrackedRecord<A = PathBuf> {
    pub(crate) record: Record,
    /// Where the thing is right now, as its producer holds it, so the producer
    /// doesn't have to re-derive it from the record's path space.
    pub(crate) absolute: A,
}

impl TrackedRecord {
    /// Where the thing is on this machine.
    pub(crate) fn absolute(&self) -> &Path {
        &self.absolute
    }
}

/// Drops `temp` from the operation's in-memory list of a volume's temps
/// (`WriteOperationState::in_flight_volume_temps`).
pub(crate) fn unlist_volume_temp(state: &WriteOperationState, temp: &AppPath) {
    state
        .in_flight_volume_temps
        .lock_ignore_poison()
        .retain(|listed| **listed != *temp);
}

/// Where a producer holds what it recorded ([`TrackedRecord`]'s `A`), and the
/// operation's in-memory temp list that spelling goes on: the local engine's
/// native paths on `in_flight_temps`, a volume engine's app paths on
/// `in_flight_volume_temps`.
pub(crate) trait Listed: Clone + PartialEq {
    /// Puts this temp on its list.
    fn list(self, state: &WriteOperationState);
    /// Takes this temp off its list.
    fn unlist(&self, state: &WriteOperationState);
}

impl Listed for PathBuf {
    fn list(self, state: &WriteOperationState) {
        state.in_flight_temps.lock_ignore_poison().push(self);
    }

    fn unlist(&self, state: &WriteOperationState) {
        state
            .in_flight_temps
            .lock_ignore_poison()
            .retain(|listed| listed != self);
    }
}

impl Listed for AppPathBuf {
    fn list(self, state: &WriteOperationState) {
        state.in_flight_volume_temps.lock_ignore_poison().push(self);
    }

    fn unlist(&self, state: &WriteOperationState) {
        unlist_volume_temp(state, self);
    }
}
