//! [`Location`]: a place in Cmdr, a path together with the volume it lives on.

use serde::{Deserialize, Serialize};

/// A navigable destination: a path together with the volume it lives on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Location {
    /// The volume the path lives on, as `list_volumes` names it.
    pub volume_id: String,
    /// The app path on that volume.
    pub path: String,
}
