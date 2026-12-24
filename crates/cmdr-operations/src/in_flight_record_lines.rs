//! How a ledger line holds a record: the live tag after its op byte, and the read of each
//! shape's stored text into its record in the line's spelling (`LineSpelling`). Its parent,
//! `in_flight_records.rs`, says what a record IS; this says how its line reads.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPathBuf, Namer, NotAnAppPath, PathFlavor, is_escape};
use serde::Deserialize;

use super::{ItemHome, ItemKind, RecordPath, RecordedTemp, TrackedItem, VolumeTemp};

/// How a ledger line spells the volume paths it holds, which its op byte's tag says
/// ([`LIVE_TAG`], `in_flight_temps::encode_line`).
///
/// Decision/Why: a line this build writes holds app paths in their own spelling, escapes
/// live (`wire()`), but a line an earlier build wrote holds them from before escapes went
/// live, when every escape-range code point was literal text. Read live, an old record of
/// a file literally named `caf\u{10FEE9}.txt` would name `caf\xE9.txt`, and the startup
/// sweep would delete or rename that other file. The tag marks each live line, so an
/// unmarked one is an old one and needs no migration (the operation log does the same with
/// one escape mark, `cmdr-operation-log`'s `store/connection.rs`; a ledger is a log of
/// lines with no header to stamp).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineSpelling {
    /// A tagged line: this build's, escapes live.
    Live,
    /// An untagged line: written before escapes went live, every escape-range code point
    /// literal ([`RecordPath::PreFlip`]).
    PreFlip,
}

/// The tag a line this build writes carries right after its op byte (`A2{…}`), the
/// ledger's format 2: its volume paths are app spelling with escapes live
/// ([`LineSpelling`]). An earlier build reads a tagged line as one that doesn't parse and
/// skips it, as it skips an op byte it doesn't know.
pub(crate) const LIVE_TAG: u8 = b'2';

impl LineSpelling {
    /// The line's spelling and its record's JSON, from what follows the op byte.
    pub(crate) fn of_line(after_op: &str) -> (Self, &str) {
        match after_op.strip_prefix(char::from(LIVE_TAG)) {
            Some(json) => (Self::Live, json),
            None => (Self::PreFlip, after_op),
        }
    }
}

/// A volume path as the log's line holds it (`super::serialize_app`'s text), read back in the
/// line's spelling: a live line's through the serde pair's other half
/// ([`AppPathBuf::from_text`]), so it's the app path its producer addressed the volume
/// with; a pre-flip line's the same way while it holds no escape-range code point (the two
/// readings are one there), else kept as its text ([`RecordPath::PreFlip`]). A line it
/// refuses (text no volume path has) is skipped like a torn one
/// (`in_flight_claim::read_recorded`).
///
/// A POSIX server's path (`/srv/x`) reads in the POSIX flavor on every host: `from_text`
/// reads this host's, and on Windows it refuses `/srv/x`, so every record of an SMB or
/// SFTP partial was dropped at the next launch and its temp or aside never swept. On
/// macOS and Linux the two flavors are one.
fn stored_volume_path(path: &Path, spelling: LineSpelling) -> Result<RecordPath, NotAnAppPath> {
    let text = path.to_str().ok_or(NotAnAppPath::NotUnicode)?;
    if spelling == LineSpelling::PreFlip && text.chars().any(is_escape) {
        return Ok(RecordPath::PreFlip(text.to_owned()));
    }
    if is_posix_rooted(text) {
        return AppPathBuf::parse(text, PathFlavor::Posix).map(RecordPath::App);
    }
    AppPathBuf::from_text(text).map(RecordPath::App)
}

/// A pre-flip line's volume path text read with every escape-range code point LITERAL,
/// escaped through `namer` (its volume's), in the flavor [`stored_volume_path`] reads.
pub(super) fn read_literal(text: &str, namer: Namer) -> Result<AppPathBuf, NotAnAppPath> {
    if is_posix_rooted(text) {
        return AppPathBuf::from_external_text(text, PathFlavor::Posix, namer);
    }
    AppPathBuf::from_literal_store(text, namer)
}

/// Whether `text` is a POSIX server's path (`/srv/x`), not a UNC one.
fn is_posix_rooted(text: &str) -> bool {
    text.starts_with('/') && !text.starts_with("//")
}

/// A [`RecordedTemp`]'s line as the log holds it, every path as its text's `std::path`
/// value, as [`StoredItem`] is a [`TrackedItem`]'s.
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum StoredTemp {
    Local(PathBuf),
    OnVolume { volume_id: String, path: PathBuf },
}

impl RecordedTemp {
    /// A `+` / `-` line's record, read in the line's spelling. ❗ A pre-flip volume line
    /// holding an escape-range code point is refused (skipped as unreadable): such a line
    /// only ever named a staged partial, garbage the next transfer's by-name reap removes
    /// (`transfer/volume/cleanup.rs`), so it's dropped, ❌ never read live into another
    /// file's name.
    pub(crate) fn from_line(json: &str, spelling: LineSpelling) -> Option<Self> {
        Self::from_stored(serde_json::from_str(json).ok()?, spelling).ok()
    }

    fn from_stored(stored: StoredTemp, spelling: LineSpelling) -> Result<Self, NotAnAppPath> {
        Ok(match stored {
            StoredTemp::Local(path) => Self::Local(path),
            StoredTemp::OnVolume { volume_id, path } => match stored_volume_path(&path, spelling)? {
                RecordPath::App(path) => Self::OnVolume(VolumeTemp { volume_id, path }),
                RecordPath::PreFlip(_) | RecordPath::Native(_) => return Err(NotAnAppPath::NotUnicode),
            },
        })
    }
}

/// A live line's read: the shape's own `Deserialize`.
impl TryFrom<StoredTemp> for RecordedTemp {
    type Error = NotAnAppPath;

    fn try_from(stored: StoredTemp) -> Result<Self, NotAnAppPath> {
        Self::from_stored(stored, LineSpelling::Live)
    }
}

/// A [`TrackedItem`]'s line as the log holds it: every path as its text's `std::path`
/// value, which the item's home then reads into its own space ([`RecordPath`]). The line's
/// shape is [`TrackedItem`]'s own; only the read comes through here.
#[derive(Deserialize)]
pub(super) struct StoredItem {
    #[serde(flatten)]
    kind: ItemKind<PathBuf>,
    home: ItemHome,
    path: PathBuf,
    #[serde(default)]
    hidden_link: bool,
}

impl TrackedItem {
    /// An `A` / `a` line's record, read in the line's spelling.
    pub(crate) fn from_line(json: &str, spelling: LineSpelling) -> Option<Self> {
        Self::from_stored(serde_json::from_str(json).ok()?, spelling).ok()
    }

    fn from_stored(stored: StoredItem, spelling: LineSpelling) -> Result<Self, NotAnAppPath> {
        let StoredItem {
            kind,
            home,
            path,
            hidden_link,
        } = stored;
        let in_home = |path: &Path| match home {
            ItemHome::VolumeSpace { .. } => stored_volume_path(path, spelling),
            ItemHome::Local | ItemHome::Mount { .. } => Ok(RecordPath::Native(path.to_path_buf())),
        };
        let kind = kind.try_map_destination(|name| in_home(&name))?;
        let path = in_home(&path)?;
        Ok(Self {
            kind,
            home,
            path,
            hidden_link,
        })
    }
}

/// A live line's read: the shape's own `Deserialize`.
impl TryFrom<StoredItem> for TrackedItem {
    type Error = NotAnAppPath;

    fn try_from(stored: StoredItem) -> Result<Self, NotAnAppPath> {
        Self::from_stored(stored, LineSpelling::Live)
    }
}
