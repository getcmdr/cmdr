//! What an undo of a move between two places remembers when the file came home but the moved
//! copy couldn't be removed (`operation_items.came_home`, schema v10; `DETAILS.md` § "A move
//! back that's half done"). A move that stopped before its originals went leaves the same record,
//! since the file is in both places then too (§ "A move that left both files"). The next undo
//! deletes that copy only on this record's word.
//!
//! The text is JSON with explicit field names, so `sqlite3` reads it as is. ❗ The spelling is
//! durable: a name here is a schema fact. Decoding is STRICT: an unknown or missing field reads
//! as no record, so the undo keeps both files, ❌ never a guess.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{NodeIdentity, Volume};
use serde::{Deserialize, Serialize};

/// One plain file, or one link, as a volume showed it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileLook {
    /// Its size in bytes.
    pub size: Option<u64>,
    /// When it was last saved, in Unix seconds.
    pub modified_at: Option<u64>,
    /// Which node it is, where the volume has a stable answer.
    pub identity: Option<NodeIdentity>,
}

impl FileLook {
    /// The plain file at `path` right now. Blank for a folder, a link, or anything the volume
    /// can't say, and a blank look proves nothing ([`Self::is_still`]).
    pub async fn at(volume: &dyn Volume, path: &AppPath) -> Self {
        // ❗ ❌ Never `get_metadata`, which a phone answers from a listing up to five seconds old: an
        // undo deletes the moved copy on this look's word.
        let Ok(entry) = volume.fresh_metadata(path).await else {
            return Self::default();
        };
        if entry.is_directory || entry.is_symlink {
            return Self::default();
        }
        let Ok(identity) = volume.node_identity(path).await else {
            return Self::default();
        };
        Self {
            size: entry.size,
            modified_at: entry.modified_at,
            identity,
        }
    }

    /// [`Self::at`] for a link itself, wherever it leads. Blank for anything else.
    pub async fn at_link(volume: &dyn Volume, path: &AppPath) -> Self {
        match volume.get_metadata(path).await {
            Ok(entry) if entry.is_symlink => Self {
                size: entry.size,
                modified_at: entry.modified_at,
                identity: volume.node_identity(path).await.ok().flatten(),
            },
            _ => Self::default(),
        }
    }

    /// Whether `now` is provably this very file, unchanged. ❗ It takes a size AND a date: a
    /// file saved over in place keeps its node and may keep its size.
    #[must_use]
    pub fn is_still(&self, now: &Self) -> bool {
        self.compare(now) == Still::TheSame
    }

    /// [`Self::is_still`], with a file that provably changed told from one nothing can be said of.
    #[must_use]
    pub(crate) fn compare(&self, now: &Self) -> Still {
        let says_enough = |look: &Self| look.size.is_some() && look.modified_at.is_some();
        if !says_enough(self) || !says_enough(now) {
            Still::CantTell
        } else if self == now {
            Still::TheSame
        } else if self.identity.is_some() != now.identity.is_some()
            && (self.size, self.modified_at) == (now.size, now.modified_at)
        {
            Still::CantTell
        } else {
            Still::Changed
        }
    }

    /// Whether `now` is provably this very link: which node it is, and a date. A link has no size
    /// everywhere, and needs none: it holds nothing but where it leads.
    #[must_use]
    pub(crate) fn is_still_link(&self, now: &Self) -> bool {
        self.identity.is_some()
            && self.modified_at.is_some()
            && (self.identity, self.modified_at) == (now.identity, now.modified_at)
    }
}

/// What holding two looks at one file against each other came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Still {
    TheSame,
    Changed,
    CantTell,
}

/// Both files of a half-done move, or move back, as it left them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameHome {
    /// The file Cmdr brought back, or the original as the move read it.
    pub(crate) home: FileLook,
    /// The moved copy it couldn't remove.
    pub(crate) moved: FileLook,
    /// When it came home, or the move stopped, in Unix seconds.
    pub(crate) at: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredLook {
    #[serde(deserialize_with = "Option::deserialize")]
    size: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    modified: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    inode: Option<u64>,
    #[serde(deserialize_with = "Option::deserialize")]
    birth_ns: Option<i64>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
    home: StoredLook,
    moved: StoredLook,
    at: i64,
}

impl From<FileLook> for StoredLook {
    fn from(look: FileLook) -> Self {
        Self {
            size: look.size,
            modified: look.modified_at,
            inode: look.identity.map(|id| id.inode),
            birth_ns: look.identity.map(|id| id.birth_nanos),
        }
    }
}

impl StoredLook {
    /// `None` for half an identity, which nothing writes.
    fn read(self) -> Option<FileLook> {
        let identity = match (self.inode, self.birth_ns) {
            (Some(inode), Some(birth_nanos)) => Some(NodeIdentity { inode, birth_nanos }),
            (None, None) => None,
            _ => return None,
        };
        Some(FileLook {
            size: self.size,
            modified_at: self.modified,
            identity,
        })
    }
}

/// The column text for `record`.
pub(crate) fn encode(record: &CameHome) -> String {
    let stored = Stored {
        home: record.home.into(),
        moved: record.moved.into(),
        at: record.at,
    };
    serde_json::to_string(&stored).expect("a struct of numbers always serializes")
}

/// The record `text` holds, or `None` when it isn't exactly what [`encode`] writes.
pub(crate) fn decode(text: &str) -> Option<CameHome> {
    let stored: Stored = serde_json::from_str(text).ok()?;
    Some(CameHome {
        home: stored.home.read()?,
        moved: stored.moved.read()?,
        at: stored.at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOOK: FileLook = FileLook {
        size: Some(5),
        modified_at: Some(7),
        identity: Some(NodeIdentity {
            inode: u64::MAX,
            birth_nanos: -3,
        }),
    };

    /// The durable spelling, and that it reads back whole.
    #[test]
    fn the_text_is_stable_and_reads_back() {
        let record = CameHome {
            home: LOOK,
            moved: FileLook { identity: None, ..LOOK },
            at: 9,
        };
        let text = encode(&record);
        assert_eq!(
            text,
            r#"{"home":{"size":5,"modified":7,"inode":18446744073709551615,"birth_ns":-3},"moved":{"size":5,"modified":7,"inode":null,"birth_ns":null},"at":9}"#
        );
        assert_eq!(decode(&text), Some(record));
    }

    #[test]
    fn a_damaged_record_reads_as_none() {
        let whole = encode(&CameHome {
            home: LOOK,
            moved: LOOK,
            at: 9,
        });
        for damaged in [
            "",
            "{}",
            &whole.replace("\"at\":9", "\"at\":9,\"extra\":1"),
            &whole.replacen("\"size\":5,", "", 1),
            &whole.replacen("\"birth_ns\":-3", "\"birth_ns\":null", 1),
        ] {
            assert_eq!(decode(damaged), None, "{damaged}");
        }
    }

    /// ❗ Each missing or different fact alone means "can't be sure".
    #[test]
    fn a_look_holds_only_with_a_size_a_date_and_the_same_node() {
        assert!(LOOK.is_still(&LOOK));
        for other in [
            FileLook { size: Some(6), ..LOOK },
            FileLook {
                modified_at: Some(8),
                ..LOOK
            },
            FileLook { identity: None, ..LOOK },
            FileLook { size: None, ..LOOK },
            FileLook {
                modified_at: None,
                ..LOOK
            },
            FileLook::default(),
        ] {
            assert!(!LOOK.is_still(&other), "{other:?}");
            assert!(!other.is_still(&LOOK), "{other:?}");
        }
        for undated in [
            FileLook { size: None, ..LOOK },
            FileLook {
                modified_at: None,
                ..LOOK
            },
            FileLook::default(),
        ] {
            assert!(!undated.is_still(&undated), "{undated:?} proves nothing");
        }
        let no_node = FileLook { identity: None, ..LOOK };
        assert!(no_node.is_still(&no_node), "a server without stable nodes");
    }
}
