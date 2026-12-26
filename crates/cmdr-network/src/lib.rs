// The lint set this crate is held to lives in the workspace root's
// `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
// `unused_crate_dependencies` can't go with them: it's judged per compilation
// unit, so it belongs on the lib alone. `missing_docs` and `unreachable_pub` are
// this crate's own contract, as in every crate whose surface is capped.
#![warn(unused_crate_dependencies)]
#![warn(unreachable_pub)]
#![deny(missing_docs)]

//! Servers: finding SMB hosts, listing and mounting their shares, and saving, signing in to, and
//! connecting SMB, SFTP, WebDAV, S3, and NFS places. What it needs of the running app comes through
//! [`from_app`], once at launch. See `CLAUDE.md` for must-knows and `DETAILS.md` for the map.
//!
//! Discovers SMB-capable hosts on the local network using mDNS/DNS-SD
//! and enumerates shares using the smb-rs crate.
//!
//! What goes through the OS (kernel mounts, the OS's share-list tools, NetFS's sign-in
//! helper) is `os_mount/`, with each OS's arm behind `os_mount/platform/`. `keychain.rs` keeps
//! SMB credentials through `cmdr_secrets`, whose backend is per OS.

pub mod credential_store;
pub mod keychain;
pub(crate) mod keychain_session;

pub mod connect_wiring;
pub mod dial_flights;
pub(crate) mod discovery_cache;
pub mod discovery_gate;
// What the network tells the app about, one method per event.
pub mod events;
// What the app hands the network, and the registry with who hears of its changes.
pub mod from_app;
pub mod known_shares;
pub(crate) mod live_server_edit;
pub mod live_volumes;
pub mod manual_servers;
pub mod mdns_discovery;
pub mod nfs_known_places;
pub mod nfs_volume_wiring;
pub mod one_shot_credentials;
pub mod s3_known_places;
pub mod s3_volume_wiring;
// Every saved server as the Servers list reads it, and the servers commands' wire types.
pub mod saved_listing;
// How a connect ended, in the one vocabulary every caller branches on.
pub mod server_connect_outcome;
pub mod server_guid;
// Every server place the app knows, saved or live, and the one way its session is dropped.
pub mod server_places;
// The Servers list's rows, merged from memory, the stores, and the mount table: never a dial.
pub mod servers_listing;
// Keeps the Servers list current: one re-list per quiet burst of input changes, never a poll.
pub mod servers_relist;

// The durable trusted-SSH-host-key store, which answers the `HostKeys` seam.
// Not SMB's business, but it lives here for the same reason `credential_store`
// does: this module is where the app keeps what it knows about servers.
pub(crate) mod server_list_file;
pub mod sftp_host_keys;
pub mod sftp_known_servers;
pub mod sftp_volume_wiring;
pub mod smb_link_consents;
// The aliases a person named in `~/.ssh/config`, read only.
pub mod ssh_config;
pub mod webdav_certificates;
pub mod webdav_known_servers;
pub mod webdav_volume_wiring;

/// Reads the servers a person let SMB links sign in to off disk. One call at
/// startup, ❗ before any volume is built, or an allowed link asks again.
pub fn load_smb_link_consents(data_dir: &Path) {
    smb_link_consents::load_smb_link_consents(data_dir);
}

/// Reads both SFTP stores off disk: the host keys the user has approved and the
/// servers they've connected to.
///
/// One call at startup, ❗ before any volume is built: a dial that runs before
/// the trust store is loaded reads every server as first contact and asks about
/// a key the user already approved.
pub fn load_sftp_stores(data_dir: &Path) {
    sftp_host_keys::load_trusted_host_keys(data_dir);
    sftp_known_servers::load_known_sftp_servers(data_dir);
}

/// Reads both WebDAV stores off disk: the certificates the user pinned and the
/// servers they've connected to. One call at startup, beside
/// [`load_sftp_stores`], ❗ before any volume is built, for the same reason.
pub fn load_webdav_stores(data_dir: &Path) {
    webdav_certificates::load_trusted_certificates(data_dir);
    webdav_known_servers::load_known_webdav_servers(data_dir);
}

/// Reads the S3 place list off disk. One call at startup, beside
/// [`load_webdav_stores`].
pub fn load_s3_stores(data_dir: &Path) {
    s3_known_places::load_known_s3_places(data_dir);
}

/// Reads the NFS place list off disk. One call at startup, beside
/// [`load_s3_stores`].
pub fn load_nfs_stores(data_dir: &Path) {
    nfs_known_places::load_known_nfs_places(data_dir);
}

// Mounting a share through the OS, the OS's share-list tools, and NetFS's sign-in
// helper: `os_mount::mount_share` and the per-OS arms behind it.
pub mod os_mount;

// Cross-platform: `same_server` and `credential_key` are used on both macOS and Linux
// (mount dedup, `smb_upgrade`, keychain keying).
pub mod server_identity;
// How often a server's shares were asked for: E2E evidence only, so a shipped build counts nothing.
#[cfg(any(test, feature = "playwright-e2e"))]
pub mod share_listing_tally;
pub mod smb_client;
pub mod smb_sign_in_diagnostics;
// Why an smb2 connect didn't get in: who was refused, and at which step. Shared by
// `os_mount::share_access` and both upgrade paths, so they read one answer one way.
pub mod smb_connect_failure;

// SMB submodules - these are implementation details of smb_client
mod smb_cache;
// Who a `statfs` server string is: what to dial, what to call it, its saved credentials.
pub mod smb_account_ladder;
pub mod smb_server_address;
pub mod smb_upgrade;
// The upgrade of what the OS had mounted before Cmdr looked: at launch, and on a Servers visit.
pub mod smb_launch_upgrade;
// Which volume an SMB mount is and where it sits in its share, read off the mount (a seam).
mod smb_mount_identity;
// "Connect directly": the upgrade someone asked for, answered with where it left
// the volume. The auto-upgrade paths stay in `smb_upgrade`.
pub mod smb_connect_directly;
// The per-share "Use Cmdr's fast direct connection" switch, and the pane-open upgrade.
pub mod smb_direct_switch;
// The two switches for every share: connect directly, and keep shares inside Cmdr.
pub mod smb_switches;
// What a person switched off: which switch covers a share, and closing the sessions it covers.
pub mod smb_direct_off;
pub mod smb_pane_upgrade;
// The same dial for a delete or move that has to tell a share's links from its folders.
pub mod smb_link_doubt;
// "Always require SMB encryption": the setting OR the policy, pushed into every SMB session.
pub mod smb_encryption;
// The same requirement on the kernel mount: an SMB share macOS mounted is browsed only once it proves encrypted.
pub mod smb_mount_gate;
// Where a share's move to a new address lands: its first mount there, which favorites and panes follow.
pub mod smb_move_landing;
// Saved SMB share places: recorded when Cmdr mounts a share, brought back by `connect_saved_place`.
pub mod smb_saved_shares;
// Which server each share is on (its NEGOTIATE GUID), so two addresses of one NAS prove one share.
pub mod smb_server_guid;
// What the UI calls a share ("private on Home NAS"): the one spelling every surface shares.
pub mod smb_share_label;
// A choice about one share, keyed by server + share: a leaf both `known_shares` and `smb_share_parent` read.
pub(crate) mod share_choices;
// "Keep SMB shares inside Cmdr only": the in-app-only root's vocabulary and the
// one decision a Cmdr-initiated connect asks before touching the OS mount.
pub mod smb_in_app_only;
// "Show “..” in the top folder": where `..` leads out of a share, and its per-share switch.
pub mod smb_share_parent;
// A server's share list as a listing: the `network` volume, and the path it reads its server from.
pub mod share_list_path;
pub mod share_list_sign_in;
pub mod share_list_volume;
// The password macOS saved for a server, read only on a person's action, once per run.
pub mod system_saved_password;
// Where `..` leads out of a server's top folder: a share list, a share, a place, a bucket.
pub mod top_folder_parent;

// The "we're stuck on the kernel mount" notice's once-per-server ledger. Lives
// beside `smb_upgrade` (its only caller) rather than inside it, so the ledger is
// testable without a live volume manager.
pub mod os_mount_notice;

#[cfg(feature = "smb-e2e")]
pub mod virtual_smb_hosts;

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub use discovery_cache::{
    cached_discovered_hosts, clear_discovered_hosts, fresh_discovered_hosts, get_discovery_state_value,
    get_host_for_resolution, update_host_resolution,
};
pub(crate) use discovery_cache::{on_host_found, on_host_lost};
pub use smb_client::{ShareListError, ShareListResult};

/// Runtime mirror of the `network.enabled` setting. Default `true` matches the
/// settings default. `lib.rs::setup` updates this from the persisted settings;
/// `commands::network::set_network_enabled` keeps it in sync with the live toggle.
static NETWORK_ENABLED: AtomicBool = AtomicBool::new(true);

/// Updates the runtime `network.enabled` flag. Call from app setup (after loading
/// settings) and from the live-toggle command.
pub fn set_network_enabled_flag(enabled: bool) {
    NETWORK_ENABLED.store(enabled, Ordering::Relaxed);
    discovery_gate::set_enabled(enabled);
}

/// Returns whether networking is enabled. Used by BE-side upgrade paths to decide
/// whether they're allowed to kick off mDNS or wait for hostname resolution.
pub(crate) fn is_network_enabled() -> bool {
    NETWORK_ENABLED.load(Ordering::Relaxed)
}

/// The share-list mounts a user can still call off (`mount_network_share`), by the
/// id the frontend minted. Saved-share connects hold their own table
/// (`smb_saved_shares`).
static MOUNT_ATTEMPTS: connect_wiring::AttemptTable = connect_wiring::AttemptTable::new("an smb share mount");

/// Files a share-list mount as cancelable under `attempt_id`. No id, nothing can
/// call it off. ❗ Hold the guard until the mount answers.
pub fn file_mount_attempt(
    attempt_id: Option<&str>,
) -> (
    tokio_util::sync::CancellationToken,
    Option<connect_wiring::AttemptGuard>,
) {
    match attempt_id {
        Some(id) => {
            let (cancel, guard) = MOUNT_ATTEMPTS.register(id);
            (cancel, Some(guard))
        }
        None => (tokio_util::sync::CancellationToken::new(), None),
    }
}

/// Calls off the share-list mount running under `attempt_id`, answering whether
/// one was. ❗ It stops the WAITING: the NetFS call itself can't be taken back.
pub fn cancel_mount(attempt_id: &str) -> bool {
    MOUNT_ATTEMPTS.cancel(attempt_id)
}

/// Whether a host was discovered via mDNS or added manually by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
#[expect(missing_docs, reason = "a doc line here would land in `bindings.ts`")]
pub enum HostSource {
    #[default]
    Discovered,
    Manual,
}

/// A discovered network host advertising SMB services.
///
/// `Deserialize` is needed because this type is the flattened payload of the
/// `network-host-found` / `network-host-resolved` typed events (`tauri_specta::Event`
/// derives require `Deserialize` for the FE-side listener).
/// Fields serialized as explicit `null` when absent so specta's `validate_exported_command`
/// accepts the type in Unified mode.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NetworkHost {
    /// Derived from service name.
    pub id: String,
    /// The advertised service name.
    pub name: String,
    /// For example, "macbook.local". None if not yet resolved.
    pub hostname: Option<String>,
    /// None if not yet resolved.
    pub ip_address: Option<String>,
    /// Usually 445.
    pub port: u16,
    /// How this host was added to the list.
    #[serde(default)]
    pub source: HostSource,
}

/// State of network discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[expect(missing_docs, reason = "a doc line here would land in `bindings.ts`")]
pub enum DiscoveryState {
    Idle,
    Searching,
    /// Initial burst is complete, still listening.
    Active,
}

/// Generates a stable ID from a service name.
pub(crate) fn service_name_to_id(name: &str) -> String {
    // Create a URL-safe ID from the service name
    name.chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_')
        .collect::<String>()
        .to_lowercase()
}

/// Converts a service name to a hostname that can be resolved.
/// Service names like "Tester's MacBook" become "testers-macbook.local".
pub fn service_name_to_hostname(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else if c == ' ' || c == '\'' || c == '-' {
                '-'
            } else {
                // Skip other special characters
                '\0'
            }
        })
        .filter(|c| *c != '\0')
        .collect();

    // Remove consecutive dashes and trim dashes from ends
    let mut result = String::new();
    let mut last_was_dash = true; // Start true to trim leading dashes
    for c in cleaned.chars() {
        if c == '-' {
            if !last_was_dash {
                result.push(c);
                last_was_dash = true;
            }
        } else {
            result.push(c);
            last_was_dash = false;
        }
    }

    // Trim trailing dash
    if result.ends_with('-') {
        result.pop();
    }

    format!("{}.local", result)
}

/// Resolves a host by hostname, returning the first IPv4 address found.
pub fn resolve_host_ip(hostname: &str) -> Option<String> {
    use std::net::ToSocketAddrs;

    // Try to resolve the hostname
    let addr_string = format!("{}:445", hostname);
    match addr_string.to_socket_addrs() {
        Ok(addrs) => {
            // Prefer IPv4 addresses
            for addr in addrs {
                if addr.is_ipv4() {
                    return Some(addr.ip().to_string());
                }
            }
            None
        }
        Err(_) => None,
    }
}

// A network of a test's own: its folder, secret store, registry, and record of what it said.
#[cfg(test)]
mod test_support;
#[cfg(any(test, feature = "testing"))]
#[allow(missing_docs, reason = "test scaffolding; what needs saying says it")]
pub mod testing;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_service_name_to_id() {
        assert_eq!(service_name_to_id("Tester's MacBook"), "testersmacbook");
        assert_eq!(service_name_to_id("NAS-Server"), "nas-server");
        assert_eq!(service_name_to_id("my_server_1"), "my_server_1");
    }

    #[test]
    fn test_network_host_serialization() {
        let host = NetworkHost {
            id: "test-host".to_string(),
            name: "Test Host".to_string(),
            hostname: Some("test.local".to_string()),
            ip_address: Some("192.168.1.100".to_string()),
            port: 445,
            source: HostSource::default(),
        };

        let json = serde_json::to_string(&host).unwrap();
        assert!(json.contains("\"id\":\"test-host\""));
        assert!(json.contains("\"name\":\"Test Host\""));
        assert!(json.contains("\"hostname\":\"test.local\""));
    }

    #[test]
    fn test_host_without_resolution() {
        let host = NetworkHost {
            id: "unresolved".to_string(),
            name: "Unresolved Host".to_string(),
            hostname: None,
            ip_address: None,
            port: 445,
            source: HostSource::default(),
        };

        let json = serde_json::to_string(&host).unwrap();
        // hostname and ip_address serialize as explicit null (no longer omitted)
        assert!(json.contains("\"hostname\":null"));
        assert!(json.contains("\"ipAddress\":null"));
    }

    #[test]
    fn test_service_name_to_hostname() {
        // Basic conversion
        assert_eq!(service_name_to_hostname("MacBook"), "macbook.local");

        // With spaces and apostrophe
        assert_eq!(service_name_to_hostname("Tester's MacBook"), "tester-s-macbook.local");

        // Already hyphenated
        assert_eq!(service_name_to_hostname("NAS-Server"), "nas-server.local");

        // With numbers
        assert_eq!(service_name_to_hostname("My Server 123"), "my-server-123.local");

        // Edge case: consecutive spaces
        assert_eq!(service_name_to_hostname("Server  Name  Here"), "server-name-here.local");

        // Edge case: leading/trailing spaces
        assert_eq!(service_name_to_hostname(" MacBook "), "macbook.local");
    }
}
