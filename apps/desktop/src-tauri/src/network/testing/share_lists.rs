//! A server's share list and the Servers list, scripted: what a dial answers, what the cache holds, and
//! every dial counted.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::server_meta::ShareListAccount;
use cmdr_fs::testing::test_volume_id;
use cmdr_smb::{AuthMode, ShareInfo, ShareListError, ShareListResult};

use crate::network::servers_listing::ServerSources;
use crate::network::share_list_path::KnownHosts;
use crate::network::share_list_volume::{Freshness, Listed, ServerShares, SmbServerVolume};
use crate::network::{HostSource, NetworkHost};

/// A server's shares, scripted: what a dial answers and what the cache holds, with every
/// dial counted.
#[derive(Default)]
pub struct FakeShares {
    pub hosts: KnownHosts,
    pub dialed: HashMap<String, Result<ShareListResult, ShareListError>>,
    /// The account each scripted dial reports it listed as.
    pub accounts: Mutex<HashMap<String, ShareListAccount>>,
    pub cache: HashMap<String, ShareListResult>,
    pub dials: Mutex<Vec<(String, Freshness)>>,
    pub cache_reads: Mutex<usize>,
    /// What the Servers list's rows are built from; a test swaps it to change them.
    pub servers: Mutex<ServerSources>,
    /// How many times a listing said the rows may have changed.
    pub rows_changes: Mutex<usize>,
    /// Every host id whose cached share list was dropped.
    pub dropped: Mutex<Vec<String>>,
}

impl FakeShares {
    pub fn dials(&self) -> Vec<(String, Freshness)> {
        self.dials.lock_ignore_poison().clone()
    }
}

impl ServerShares for FakeShares {
    fn known_hosts(&self) -> KnownHosts {
        self.hosts.clone()
    }

    fn server_sources(&self) -> ServerSources {
        self.servers.lock_ignore_poison().clone()
    }

    fn rows_may_have_changed(&self) {
        *self.rows_changes.lock_ignore_poison() += 1;
    }

    fn cached(&self, host: &NetworkHost) -> Option<ShareListResult> {
        *self.cache_reads.lock_ignore_poison() += 1;
        self.cache.get(&host.id).cloned()
    }

    fn drop_cached(&self, host_id: &str) {
        self.dropped.lock_ignore_poison().push(host_id.to_string());
    }

    fn list<'a>(
        &'a self,
        host: &'a NetworkHost,
        freshness: Freshness,
    ) -> Pin<Box<dyn Future<Output = Listed> + Send + 'a>> {
        self.dials.lock_ignore_poison().push((host.id.clone(), freshness));
        let result = self.dialed.get(&host.id).cloned().unwrap_or_else(|| {
            Err(ShareListError::HostUnreachable {
                message: "not scripted".to_string(),
            })
        });
        let account = self.accounts.lock_ignore_poison().get(&host.id).cloned();
        Box::pin(async move { Listed { result, account } })
    }
}

pub fn host(name: &str, port: u16) -> NetworkHost {
    NetworkHost {
        id: format!("id-{}", name.to_lowercase()),
        name: name.to_string(),
        hostname: Some(format!("{}.local", name.to_lowercase())),
        ip_address: Some("192.168.50.20".to_string()),
        port,
        source: HostSource::Discovered,
    }
}

pub fn share(name: &str, comment: Option<&str>) -> ShareInfo {
    ShareInfo {
        name: name.to_string(),
        is_disk: true,
        comment: comment.map(str::to_string),
        is_hidden: false,
    }
}

/// A hidden share (`C$`), as a listing marks it.
pub fn hidden_share(name: &str) -> ShareInfo {
    ShareInfo {
        is_hidden: true,
        ..share(name, None)
    }
}

/// `Testnas` with a hidden `C$` beside `public`.
pub fn testnas_with_a_hidden_share() -> FakeShares {
    let mut shares = testnas();
    shares.dialed.insert(
        "id-testnas".to_string(),
        Ok(listed(vec![hidden_share("C$"), share("public", None)])),
    );
    shares
}

pub fn listed(shares: Vec<ShareInfo>) -> ShareListResult {
    ShareListResult {
        shares,
        auth_mode: AuthMode::GuestAllowed,
        from_cache: false,
    }
}

/// `Testnas` on 445 knows two shares, and a dial answers them.
pub fn testnas() -> FakeShares {
    let mut shares = FakeShares {
        hosts: KnownHosts {
            fresh: vec![host("Testnas", 445)],
            ..KnownHosts::default()
        },
        ..FakeShares::default()
    };
    shares.dialed.insert(
        "id-testnas".to_string(),
        Ok(listed(vec![
            share("archive", Some("Old photos")),
            share("public", None),
        ])),
    );
    shares
}

/// `text` as the app-path grammar spells it (a scheme root ends in `/`).
pub fn app(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("an app path")
}

pub fn volume(shares: FakeShares) -> (SmbServerVolume, Arc<FakeShares>) {
    let shares = Arc::new(shares);
    (
        SmbServerVolume::new(Arc::clone(&shares) as Arc<dyn ServerShares>),
        shares,
    )
}

/// A saved SFTP server and a host mDNS found: the Servers list's two kinds of row.
pub fn servers() -> ServerSources {
    use cmdr_fs::server_meta::ServerProtocol;
    use cmdr_saved_servers::{SavedPlace, SavedServer, ServerNameSource};
    let sftp_id = "sftp-testhost-22-test_user_1".to_string();
    let app_root = "sftp://test_user_1@testhost:22".to_string();
    ServerSources {
        saved: vec![SavedServer {
            id: sftp_id.clone(),
            protocol: ServerProtocol::Sftp,
            display_name: "Testhost".to_string(),
            name_source: ServerNameSource::User,
            address: "testhost:22".to_string(),
            username: Some("test_user_1".to_string()),
            pinned: false,
            last_connected_at: Some("2026-09-01T10:00:00Z".to_string()),
            auto_reconnect: Some(true),
            places: vec![SavedPlace {
                volume_id: test_volume_id(&sftp_id),
                name: "Testhost".to_string(),
                pinned: false,
                connected: false,
                app_root,
                username: Some("test_user_1".to_string()),
                auto_reconnect: Some(true),
            }],
            awaiting_first_connect: false,
            saved_from_mount: false,
        }],
        hosts: vec![host("Testnas", 445)],
        ..ServerSources::default()
    }
}

pub fn with_servers(shares: FakeShares, sources: ServerSources) -> FakeShares {
    *shares.servers.lock_ignore_poison() = sources;
    shares
}
