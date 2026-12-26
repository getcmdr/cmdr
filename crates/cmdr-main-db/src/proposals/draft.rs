//! The plain shapes a server group stores: the draft, an edit's target, and the stored whole.
//!
//! Their own module, depending on nothing else in the spine, so the read side (`read.rs`) and
//! the write and claim side (`server.rs`) both name them without depending on each other.

use serde::{Deserialize, Serialize};

use crate::types::{DraftProtocol, ServerSaveNote};

/// A server as a proposal describes it: the spine's own plain type, mapped to the saved-server
/// shapes a layer up.
///
/// ❌ No field can hold a secret: no password, key, agent, or auto-reconnect. `key_file` is a path,
/// and only Cmdr writes it, from the user's own SSH config: `propose_server` refuses one a model sends.
/// `deny_unknown_fields` keeps it that way on the way back in, so a stored draft carrying any
/// other key reads as undecodable rather than as a draft with the extra quietly dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ServerDraft {
    /// Which kind of server.
    pub protocol: DraftProtocol,
    /// The name the servers list shows. For SMB, the host's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// SFTP, NFS, and SMB: the host as it's dialed.
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The port, when the draft names one.
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// The account it signs in as.
    pub username: Option<String>,
    /// SMB: the share row saved under the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub share: Option<String>,
    /// SFTP: the remote root; WebDAV: the collection under the URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_root: Option<String>,
    /// WebDAV's URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// S3: the bucket a place opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    /// S3: the saved account the bucket place sits under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// NFS: the export path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// NFS: the user id every request acts as.
    pub uid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// NFS: the group id every request acts as.
    pub gid: Option<u32>,
    /// SFTP: the name in the user's `~/.ssh/config` this add came from. The address, account, and key
    /// file beside it are what the name stood for then, and ❌ never go back to the model
    /// (`crates/cmdr-tools/src/suggestions/list.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_host: Option<String>,
    /// SFTP: the private key's path, from that same config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_file: Option<String>,
    /// The folder a pane opens in once connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_folder: Option<String>,
    /// SMB edit: how many saved shares on the host the change touches, as the proposal counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shares_affected: Option<u32>,
}

impl ServerDraft {
    /// A draft of `protocol` with every other field empty.
    pub fn new(protocol: DraftProtocol) -> Self {
        Self {
            protocol,
            display_name: None,
            host: None,
            port: None,
            username: None,
            share: None,
            remote_root: None,
            url: None,
            bucket: None,
            account_id: None,
            export: None,
            uid: None,
            gid: None,
            ssh_host: None,
            key_file: None,
            start_folder: None,
            shares_affected: None,
        }
    }
}

/// What an edit changes: which saved place, and how that place looked when it was proposed.
/// One value, so an edit can't be stored without the `previous` its diff is checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEdit {
    /// The saved place's id, as `list_volumes` shows it.
    pub editing: String,
    /// The place's editable fields and address as the proposal read them.
    pub previous: ServerDraft,
}

/// A stored server group's proposal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerProposal {
    /// The server as an approval would save it.
    pub draft: ServerDraft,
    /// `None` for an add.
    pub edit: Option<ServerEdit>,
    /// What a partial save left undone, once one completed.
    pub note: Option<ServerSaveNote>,
}
