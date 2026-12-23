//! Test builders shared by the crate's cells. Obviously fake names throughout.

use crate::grant::{AgentRecord, Grant, Until};
use crate::identity::{AgentKey, AgentLabel, IdentityLevel, KeyBy, NameSource, SignerFact};
use crate::places::Allowance;
use crate::time::UnixMillis;
use cmdr_fs::volume::VolumeId;

/// A volume id by its text, as a store hands one back.
pub(crate) fn volume_id(id: &str) -> VolumeId {
    VolumeId::from_wire(id)
}

/// A signed app launched by the system: the strong class.
pub(crate) fn strong(name: &str) -> AgentKey {
    AgentKey {
        level: IdentityLevel::App,
        by: KeyBy::CodeIdentity {
            identifier: format!("com.example.{name}"),
            team: Some("TEAM123456".into()),
        },
    }
}

/// An unsigned executable at `path`: the weak class.
pub(crate) fn weak(path: &str) -> AgentKey {
    AgentKey {
        level: IdentityLevel::Unknown,
        by: KeyBy::Executable {
            path: path.into(),
            signer: None,
        },
    }
}

pub(crate) fn label(key: &AgentKey) -> AgentLabel {
    let name = match &key.by {
        KeyBy::CodeIdentity { identifier, .. } => identifier.clone(),
        KeyBy::Executable { path, .. } => path.rsplit('/').next().unwrap_or(path).to_owned(),
    };
    AgentLabel {
        name,
        name_source: match key.by {
            KeyBy::CodeIdentity { .. } => NameSource::Sealed,
            KeyBy::Executable { .. } => NameSource::FileName,
        },
        folder: None,
        signer: SignerFact::NotSigned,
        runtime: None,
        parent: None,
        client_name: None,
    }
}

pub(crate) fn grant(key: &AgentKey, until: Until) -> Grant {
    Grant {
        key: key.clone(),
        label: label(key),
        allowance: Allowance {
            contents: true,
            ..Allowance::nothing()
        },
        until,
        made: UnixMillis(0),
        changed: UnixMillis(0),
    }
}

pub(crate) fn allowed(key: &AgentKey) -> AgentRecord {
    AgentRecord::Allowed(grant(key, Until::Forever))
}

pub(crate) fn not_allowed(key: &AgentKey) -> AgentRecord {
    AgentRecord::NotAllowed {
        key: key.clone(),
        label: label(key),
        since: UnixMillis(0),
    }
}

pub(crate) fn removed(key: &AgentKey) -> AgentRecord {
    AgentRecord::Removed {
        key: key.clone(),
        label: label(key),
        since: UnixMillis(0),
    }
}
