//! The standing permission a person makes once per agent, the records around it, and the set a store keeps.

use serde::{Deserialize, Deserializer, Serialize};

use cmdr_fs::name_fold::{self, Folding};

use crate::identity::{AgentId, AgentKey, AgentLabel, IdentityClass, KeyBy};
use crate::limits::GrantLimits;
use crate::places::Allowance;
use crate::time::UnixMillis;

/// The stored form's version. A set with another version is refused whole, never half-read.
pub const STORE_VERSION: u32 = 1;
/// At most this many `Allowed` records. Past it an insert is refused; nothing is evicted.
pub const MAX_ALLOWED: usize = 64;
/// At most this many `NotAllowed` and `Removed` records together. Past it an insert is refused.
pub const MAX_DENIALS: usize = 256;
/// Of those, at most this many may be weak agents', so a process minting weak keys can never crowd a strong agent's
/// "Don't allow" out of the store: the last 64 denial slots only a strong agent can take.
pub const MAX_WEAK_DENIALS: usize = 192;

/// Until when a grant lasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "until", rename_all = "camelCase")]
pub enum Until {
    /// Until a person removes it.
    Forever,
    /// Until this instant, which is already too late: a grant stops at its instant.
    #[serde(rename_all = "camelCase")]
    At {
        /// When it ends.
        at: UnixMillis,
    },
}

impl Until {
    /// Whether the grant has ended at `now`.
    pub fn has_passed(self, now: UnixMillis) -> bool {
        match self {
            Until::Forever => false,
            Until::At { at } => now >= at,
        }
    }
}

/// A person's standing permission for one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    /// The agent's identity. Its id is derived from this, so the two can't disagree.
    pub key: AgentKey,
    /// What the dialog showed, for the Settings card.
    pub label: AgentLabel,
    /// What the person allowed.
    pub allowance: Allowance,
    /// How long it lasts.
    pub until: Until,
    /// When it was made.
    pub made: UnixMillis,
    /// When a person last changed it.
    pub changed: UnixMillis,
}

impl Grant {
    /// The agent's id.
    pub fn agent_id(&self) -> AgentId {
        AgentId::of(&self.key)
    }
}

/// What Cmdr holds about one agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum AgentRecord {
    /// A person allowed it.
    Allowed(Grant),
    /// A person said "Don't allow". Sticky until "Ask me again". A weak agent's record also covers its copies.
    #[serde(rename_all = "camelCase")]
    NotAllowed {
        /// The agent.
        key: AgentKey,
        /// What the dialog showed.
        label: AgentLabel,
        /// When.
        since: UnixMillis,
    },
    /// A person removed its grant. Its next request waits silently instead of opening by itself.
    #[serde(rename_all = "camelCase")]
    Removed {
        /// The agent.
        key: AgentKey,
        /// What the dialog showed.
        label: AgentLabel,
        /// When.
        since: UnixMillis,
    },
}

impl AgentRecord {
    /// The agent this record is about.
    pub fn key(&self) -> &AgentKey {
        match self {
            AgentRecord::Allowed(grant) => &grant.key,
            AgentRecord::NotAllowed { key, .. } | AgentRecord::Removed { key, .. } => key,
        }
    }

    /// The agent's id.
    pub fn agent_id(&self) -> AgentId {
        AgentId::of(self.key())
    }

    fn is_denial(&self) -> bool {
        !matches!(self, AgentRecord::Allowed(_))
    }

    /// Whether this is a `NotAllowed` that also covers `other`: a weak agent's denial covers any later weak key
    /// whose executable has the same file name (folded) or sits in the same folder, so a re-downloaded or
    /// copied-and-renamed binary doesn't re-ask. Only weak `Executable` keys have a file and a folder, so a strong
    /// agent is never covered by a weak one's denial.
    pub fn covers(&self, other: &AgentKey) -> bool {
        let AgentRecord::NotAllowed { key, .. } = self else {
            return false;
        };
        let (KeyBy::Executable { path: mine, .. }, KeyBy::Executable { path: theirs, .. }) = (&key.by, &other.by)
        else {
            return false;
        };
        if key.class() != IdentityClass::Weak || other.class() != IdentityClass::Weak {
            return false;
        }
        let (mine, theirs) = (std::path::Path::new(mine), std::path::Path::new(theirs));
        let same_file_name = match (mine.file_name(), theirs.file_name()) {
            (Some(a), Some(b)) => Folding::Folded.same_name(a, b),
            _ => false,
        };
        let same_folder = match (mine.parent(), theirs.parent()) {
            (Some(a), Some(b)) => {
                name_fold::strip_folded(a, b, Folding::Folded).is_some_and(|rest| rest.as_os_str().is_empty())
            }
            _ => false,
        };
        same_file_name || same_folder
    }
}

/// What an agent's next call stands on, from one lookup. `Copy`, so the rule that reads it stays a pure function of
/// small data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A live grant. `contents` is already cut to policy.
    Granted {
        /// Whether the agent reads file contents.
        contents: bool,
    },
    /// Never seen, pending, expired, removed, or grants off by policy: no scope, and nothing runs.
    Ungranted,
    /// A person said "Don't allow".
    NotAllowed,
}

/// A grant set that can't be held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantSetError {
    /// Written by a newer (or unknown) version of the app.
    UnsupportedVersion(u32),
    /// Two records for one agent.
    DuplicateAgent,
    /// More than [`MAX_ALLOWED`] `Allowed` records.
    TooManyAllowed,
    /// More denial records than [`MAX_DENIALS`], or than [`MAX_WEAK_DENIALS`] weak ones.
    TooManyDenials,
}

/// Why a record wasn't added. Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertRefused {
    /// [`MAX_ALLOWED`] agents are already allowed.
    AllowedFull,
    /// The denial records are full ([`MAX_DENIALS`], or [`MAX_WEAK_DENIALS`] for a weak agent).
    DenialsFull,
}

/// Every record, with its caps enforced on every way in: an insert past a cap is refused (never an eviction), and a
/// stored set past one fails to load. One record per agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrantSet {
    version: u32,
    records: Vec<AgentRecord>,
}

#[derive(Deserialize)]
struct WireGrantSet {
    version: u32,
    records: Vec<AgentRecord>,
}

impl<'de> Deserialize<'de> for GrantSet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = WireGrantSet::deserialize(deserializer)?;
        GrantSet::from_records(wire.version, wire.records)
            .map_err(|refused| serde::de::Error::custom(format!("a grant set that can't be held: {refused:?}")))
    }
}

impl Default for GrantSet {
    fn default() -> Self {
        GrantSet {
            version: STORE_VERSION,
            records: Vec::new(),
        }
    }
}

impl GrantSet {
    /// An empty set.
    pub fn new() -> GrantSet {
        GrantSet::default()
    }

    /// A set from stored parts, or why those parts can't be held.
    pub fn from_records(version: u32, records: Vec<AgentRecord>) -> Result<GrantSet, GrantSetError> {
        if version != STORE_VERSION {
            return Err(GrantSetError::UnsupportedVersion(version));
        }
        let mut set = GrantSet::new();
        for record in records {
            if set.get(record.agent_id()).is_some() {
                return Err(GrantSetError::DuplicateAgent);
            }
            set.insert(record).map_err(|refused| match refused {
                InsertRefused::AllowedFull => GrantSetError::TooManyAllowed,
                InsertRefused::DenialsFull => GrantSetError::TooManyDenials,
            })?;
        }
        Ok(set)
    }

    /// Every record.
    pub fn records(&self) -> &[AgentRecord] {
        &self.records
    }

    /// The record for `id`.
    pub fn get(&self, id: AgentId) -> Option<&AgentRecord> {
        self.records.iter().find(|record| record.agent_id() == id)
    }

    /// How many agents are allowed.
    pub fn allowed_count(&self) -> usize {
        self.records.iter().filter(|record| !record.is_denial()).count()
    }

    /// How many denial records there are, and how many of them are weak agents'.
    pub fn denial_counts(&self) -> (usize, usize) {
        let denials = self.records.iter().filter(|record| record.is_denial());
        let weak = denials
            .clone()
            .filter(|record| record.key().class() == IdentityClass::Weak)
            .count();
        (denials.count(), weak)
    }

    /// Whether another agent of `class` could be given a denial record right now.
    pub fn has_denial_room(&self, class: IdentityClass) -> bool {
        let (all, weak) = self.denial_counts();
        all < MAX_DENIALS && (class == IdentityClass::Strong || weak < MAX_WEAK_DENIALS)
    }

    /// Adds `record`, replacing any record for the same agent. Refused past a cap, with the set untouched.
    pub fn insert(&mut self, record: AgentRecord) -> Result<Option<AgentRecord>, InsertRefused> {
        let id = record.agent_id();
        let existing = self.records.iter().position(|held| held.agent_id() == id);
        if let Some(index) = existing {
            // A replacement is judged against the set without the record it replaces.
            let mut without = self.clone();
            without.records.remove(index);
            without.check_room(&record)?;
        } else {
            self.check_room(&record)?;
        }
        Ok(match existing {
            Some(index) => Some(std::mem::replace(&mut self.records[index], record)),
            None => {
                self.records.push(record);
                None
            }
        })
    }

    fn check_room(&self, record: &AgentRecord) -> Result<(), InsertRefused> {
        if record.is_denial() {
            if !self.has_denial_room(record.key().class()) {
                return Err(InsertRefused::DenialsFull);
            }
        } else if self.allowed_count() >= MAX_ALLOWED {
            return Err(InsertRefused::AllowedFull);
        }
        Ok(())
    }

    /// Removes the record for `id`.
    pub fn remove(&mut self, id: AgentId) -> Option<AgentRecord> {
        let index = self.records.iter().position(|record| record.agent_id() == id)?;
        Some(self.records.remove(index))
    }

    /// Removes every `NotAllowed` and `Removed` record: "Clear the not-allowed list", a person's action.
    pub fn clear_denials(&mut self) {
        self.records.retain(|record| !record.is_denial());
    }

    /// Removes the grants that have ended at `now` (an expired grant asks again normally), and says whose.
    pub fn expire(&mut self, now: UnixMillis) -> Vec<AgentId> {
        let ended: Vec<AgentId> = self
            .records
            .iter()
            .filter_map(|record| match record {
                AgentRecord::Allowed(grant) if grant.until.has_passed(now) => Some(grant.agent_id()),
                _ => None,
            })
            .collect();
        self.records.retain(|record| !ended.contains(&record.agent_id()));
        ended
    }

    /// A `NotAllowed` record that covers `key`, if any (its own record, when it is one, included).
    pub fn covering(&self, key: &AgentKey) -> Option<&AgentRecord> {
        self.records.iter().find(|record| record.covers(key))
    }

    /// What `key`'s next call stands on: one lookup, one answer. Policy that forbids grants makes every standing
    /// `Ungranted`, stored grants and denials dormant; a grant that has ended is `Ungranted`; a live grant's
    /// contents are cut to policy.
    pub fn standing(&self, key: &AgentKey, now: UnixMillis, limits: &GrantLimits) -> Standing {
        if !limits.grants_allowed() {
            return Standing::Ungranted;
        }
        match self.get(AgentId::of(key)) {
            Some(AgentRecord::Allowed(grant)) => {
                if grant.until.has_passed(now) {
                    Standing::Ungranted
                } else {
                    Standing::Granted {
                        contents: limits.clamp(&grant.allowance).contents,
                    }
                }
            }
            Some(AgentRecord::NotAllowed { .. }) => Standing::NotAllowed,
            Some(AgentRecord::Removed { .. }) | None => {
                if self.covering(key).is_some() {
                    Standing::NotAllowed
                } else {
                    Standing::Ungranted
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
