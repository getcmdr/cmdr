//! Who an SMB server string from `statfs` is, as far as this machine can tell: an
//! address to dial, a name to show, and the credentials saved for it.
//!
//! `statfs` names a server however its mount did (an IP, a DNS hostname, or an mDNS
//! service instance name), while discovery and the credential store know it by
//! other names. The auto-upgrade paths (`smb_upgrade`) and "Connect directly"
//! (`smb_connect_directly`) both read a mount's server through here, so they can't
//! disagree about which server it is.

use crate::network::discovery_gate::{self, DiscoveryLease};
use crate::network::{HostSource, NetworkHost, cached_discovered_hosts, fresh_discovered_hosts};
use cmdr_fs::log_private::LogPrivate;
use cmdr_secrets::SecretStore;
use std::sync::Arc;
use std::time::Duration;

/// The mDNS name discovery pairs with `ip` right now, lowercased (what Keychain
/// keys use). Fresh evidence only: a credential picked off a stale pairing could
/// belong to whichever server had that IP before.
pub(crate) fn resolve_ip_to_hostname(ip: &str) -> Option<String> {
    name_for_ip_in(ip, &fresh_discovered_hosts())
}

fn name_for_ip_in(ip: &str, hosts: &[NetworkHost]) -> Option<String> {
    hosts
        .iter()
        .find(|host| host.ip_address.as_deref() == Some(ip))
        .map(|host| host.name.to_lowercase())
}

/// Returns true if `ip` is a literal IPv4 address in a private range (RFC 1918 or
/// link-local 169.254/16). mDNS can only help for those: public/VPN/Tailscale IPs
/// won't show up in the local mDNS cache, so there's no point waiting on them.
///
/// Returns `false` for non-IP strings (hostnames), since `resolve_ip_to_hostname`
/// only matches discovered hosts by exact IP.
pub(crate) fn is_private_ipv4(ip: &str) -> bool {
    use std::net::Ipv4Addr;
    let Ok(addr) = ip.parse::<Ipv4Addr>() else {
        return false;
    };
    addr.is_private() || addr.is_link_local()
}

/// What discovery could vouch for about a mount's server, with the browse kept
/// running while the caller acts on it.
pub(crate) struct DiscoveredServer {
    /// The mDNS name for an IP `server`, lowercased: what Cmdr keys its Keychain
    /// entries by. `None` when discovery doesn't know it, and for a server that isn't
    /// an IP.
    pub hostname: Option<String>,
    /// Keeps the identity answers the caller reads next (`resolve_server_address`,
    /// the per-share switch, the Keychain aliases) on fresh evidence.
    _browse: Option<DiscoveryLease>,
}

/// Holds the mDNS browse and waits, up to `timeout`, for discovery to vouch for
/// `server`: an IP to be paired with its mDNS name, or an mDNS service name to get
/// an address. Keep the answer alive for as long as the caller reads identity.
///
/// Solves the race where macOS auto-remounts an SMB share, FSEvents fires before
/// discovery has found the host, and a `statfs`-derived IP misses the credentials
/// keyed by hostname, or a service name has nothing to dial. With the browse off
/// until something needs it, every upgrade meets this race, not only the one at
/// login.
///
/// Waits only where mDNS can answer: a private-range IPv4 or a service name, with
/// `network.enabled` on. Anything else is looked up once. Polls every 100 ms.
pub(crate) async fn discover_server(server: &str, timeout: Duration) -> DiscoveredServer {
    let browse = crate::network::is_network_enabled().then(discovery_gate::hold);
    let waits = browse.is_some() && (is_private_ipv4(server) || is_service_name(server));
    let known = || {
        if is_service_name(server) {
            service_address(server).map(|_| None)
        } else {
            resolve_ip_to_hostname(server).map(Some)
        }
    };

    let poll_interval = Duration::from_millis(100);
    let start = std::time::Instant::now();
    let mut answer = known();
    while answer.is_none() && waits && start.elapsed() < timeout {
        tokio::time::sleep(poll_interval).await;
        answer = known();
    }
    if waits && answer.is_none() {
        log::debug!(target: "cmdr_lib::network::smb_server_address", "Discovery didn't vouch for server={server:?} within {timeout:?}; proceeding without",
            server = LogPrivate::host(server)
        );
    }
    DiscoveredServer {
        hostname: answer.flatten(),
        _browse: browse,
    }
}

pub(crate) fn is_service_name(server: &str) -> bool {
    server.contains("._tcp") || server.contains("._udp")
}

/// A server string from `statfs`, once we know whether anything can dial it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ServerAddress {
    /// Ready to dial: an IP, a DNS hostname, or an mDNS service name discovery
    /// has already resolved.
    Connectable(String),
    /// An mDNS SERVICE instance name (`Testnas._smb._tcp.local.`) that discovery
    /// hasn't seen yet.
    ///
    /// Not a hostname, so `getaddrinfo` can never resolve it: dialing it spends
    /// the resolver's timeout and fails every single time. Measured at 8.2 s on
    /// one report, which also cost the user a "this share is stuck on the kernel
    /// mount" warning for a share that connected fine 30 s later, once discovery
    /// went active (ERR-48RZX).
    UndiscoveredService,
}

/// Resolves a server address from `statfs` to something dialable.
///
/// `statfs` can return different formats depending on how the mount was created:
/// - An IP address like `192.168.50.10`: usable as-is
/// - A DNS hostname like `fileserver.corp.example.com`: usable as-is
/// - An mDNS service name like `Testnas._smb._tcp.local`: NOT resolvable by DNS, must be resolved
///   to an IP via the mDNS discovery state
///
/// The last kind is the only one that can come back
/// [`UndiscoveredService`](ServerAddress::UndiscoveredService), and only until
/// discovery finds it.
///
/// A bare single-label name (`DS718`, how a NAS is often mounted by its NetBIOS name)
/// dials what discovery found for it, when it found it: `getaddrinfo` can't resolve
/// one on its own (ERR-BMDSB). [`dialable_name`] covers the rest.
pub(crate) fn resolve_server_address(server: &str) -> ServerAddress {
    if is_single_label_name(server) {
        let address = single_label_address_in(server, &fresh_discovered_hosts());
        if let Some(address) = &address {
            log::debug!(target: "cmdr_lib::network::smb_server_address", "Resolved single-label server={server:?} to host={address:?} by discovery",
                server = LogPrivate::host(server),
                address = LogPrivate::host(address)
            );
        }
        return ServerAddress::Connectable(address.unwrap_or_else(|| server.to_string()));
    }
    if !is_service_name(server) {
        return ServerAddress::Connectable(server.to_string());
    }
    if let Some(address) = service_address(server) {
        log::debug!(target: "cmdr_lib::network::smb_server_address", "Resolved mDNS service name server={server:?} to host={address:?}",
            server = LogPrivate::host(server),
            address = LogPrivate::host(&address)
        );
        return ServerAddress::Connectable(address);
    }

    // DEBUG rather than WARN: an upgrade pass that runs before discovery settles
    // hits this routinely, and the pass that runs after it resolves the name and
    // connects. Handing the unresolved name to the dialer instead is what turned
    // this into a visible failure.
    log::debug!(target: "cmdr_lib::network::smb_server_address", "mDNS service name server={:?} isn't discovered yet, so there's nothing to dial for it",
        LogPrivate::host(server)
    );
    ServerAddress::UndiscoveredService
}

/// The address the running browse resolved the service name `server` to: its IP,
/// else its hostname. Fresh evidence only: dialing a name at the address it had
/// under an earlier browse could reach another server.
fn service_address(server: &str) -> Option<String> {
    service_address_in(server, &fresh_discovered_hosts())
}

/// [`service_address`] over `hosts`. ❗ mDNS answers only ([`bonjour_hosts`]).
fn service_address_in(server: &str, hosts: &[NetworkHost]) -> Option<String> {
    let service_name = server.split("._").next().unwrap_or(server);
    bonjour_hosts(hosts)
        .filter(|host| host.name.eq_ignore_ascii_case(service_name))
        .find_map(|host| host.ip_address.clone().or_else(|| host.hostname.clone()))
}

/// The hosts mDNS itself announced. ❗ The discovery cache also pins every saved server
/// as always-fresh, and a saved server is no evidence of where its own name leads: one
/// saved as `NUC8` "resolved" `NUC8` (and `NUC8._smb._tcp.local.`) to `NUC8`, which
/// `getaddrinfo` can't resolve, while Bonjour had it at `fileserver.local` (ERR-VPGWJ).
fn bonjour_hosts(hosts: &[NetworkHost]) -> impl Iterator<Item = &NetworkHost> {
    hosts.iter().filter(|host| host.source == HostSource::Discovered)
}

/// How long a share-list dial of a single-label name nothing resolves waits for a
/// browse it started to find it. mDNS answers a live server in a few hundred ms
/// (verified on the ERR-VPGWJ bundle, macOS 27.0.1: browse start to resolve, 220 ms).
const SINGLE_LABEL_DISCOVERY_WAIT: Duration = Duration::from_secs(2);

/// The address a share-list dial of `server` takes instead of the name itself, or `None`
/// to dial it as it is. Only for a bare single-label name (a server saved by its Bonjour
/// or NetBIOS name, `NUC8`): what a running browse found for it, else, when the system
/// resolver doesn't know the name either, what a browse this starts finds within
/// [`SINGLE_LABEL_DISCOVERY_WAIT`]. A name the resolver knows (a DNS search domain,
/// `/etc/hosts`) costs no wait.
pub(crate) async fn single_label_dial_address(server: &str) -> Option<String> {
    single_label_dial_address_with(
        server,
        || single_label_address_in(server, &fresh_discovered_hosts()),
        async |name: &str| match tokio::time::timeout(NAME_LOOKUP_LIMIT, tokio::net::lookup_host((name, 445))).await {
            Ok(Ok(_)) => NameLookup::Resolves,
            Ok(Err(_)) => NameLookup::DoesNotResolve,
            Err(_) => NameLookup::NoAnswer,
        },
        || crate::network::is_network_enabled().then(discovery_gate::hold),
        SINGLE_LABEL_DISCOVERY_WAIT,
    )
    .await
}

/// [`single_label_dial_address`] over its seams, for tests: `discovered` asks fresh
/// discovery, `lookup` the system resolver, and `hold` starts the browse (`None`: the
/// network is off, so nothing will be found).
async fn single_label_dial_address_with<L>(
    server: &str,
    discovered: impl Fn() -> Option<String>,
    lookup: impl AsyncFn(&str) -> NameLookup,
    hold: impl FnOnce() -> Option<L>,
    wait: Duration,
) -> Option<String> {
    if !is_single_label_name(server) {
        return None;
    }
    if let Some(address) = discovered() {
        return Some(address);
    }
    match lookup(server).await {
        NameLookup::Resolves | NameLookup::NoAnswer => return None,
        NameLookup::DoesNotResolve => {}
    }
    let _browse = hold()?;
    let poll_interval = Duration::from_millis(100);
    let start = std::time::Instant::now();
    loop {
        if let Some(address) = discovered() {
            log::debug!(target: "cmdr_lib::network::smb_server_address", "Discovery found single-label server={:?} after {:?}",
                LogPrivate::host(server),
                start.elapsed()
            );
            return Some(address);
        }
        if start.elapsed() >= wait {
            log::debug!(target: "cmdr_lib::network::smb_server_address", "Nothing resolves single-label server={:?}, and discovery didn't find it within {wait:?}",
                LogPrivate::host(server)
            );
            return None;
        }
        tokio::time::sleep(poll_interval).await;
    }
}

/// A host name with no domain part (`DS718`, `fileserver`): no dots, no colons (so no
/// IP literal either), and not an mDNS service name.
pub(crate) fn is_single_label_name(server: &str) -> bool {
    !server.is_empty() && !server.contains('.') && !server.contains(':')
}

/// The address discovery found for the single-label name `server`: a host advertised
/// under that name, or whose `.local` hostname starts with it, compared ignoring case
/// (NetBIOS names are uppercase, mDNS names usually aren't). Its IP, else its hostname,
/// like [`service_address`]. Pass fresh hosts only, for the same reason.
fn single_label_address_in(server: &str, hosts: &[NetworkHost]) -> Option<String> {
    let names_it = |host: &&NetworkHost| {
        host.name.eq_ignore_ascii_case(server)
            || host
                .hostname
                .as_deref()
                .and_then(|hostname| hostname.split('.').next())
                .is_some_and(|label| label.eq_ignore_ascii_case(server))
    };
    bonjour_hosts(hosts)
        .filter(names_it)
        .find_map(|host| host.ip_address.clone().or_else(|| host.hostname.clone()))
}

/// What one name lookup said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameLookup {
    Resolves,
    /// The resolver answered: no such name.
    DoesNotResolve,
    /// The resolver didn't answer within [`NAME_LOOKUP_LIMIT`]: no verdict.
    NoAnswer,
}

/// Nothing resolves the server's name, so there's no address to dial. A typed answer,
/// read as [`UpgradeFailure::Unreachable`](crate::network::smb_connect_failure::UpgradeFailure::Unreachable)
/// (we can't find this server on the network): smb2 reports a lookup failure as an
/// uncategorized io error, which classifies as nothing better than `Unexpected`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NameNotFound;

/// How long one name lookup may take before it counts as no verdict.
const NAME_LOOKUP_LIMIT: Duration = Duration::from_secs(3);

/// The name to dial `server` by, checked with the system resolver before smb2 gets it:
/// the name as it is when it resolves, a single-label name as its mDNS `<name>.local`
/// hostname when only that resolves, and [`NameNotFound`] when nothing does. A lookup
/// that doesn't answer in time leaves the name to the dialer, which bounds its own wait.
/// IP literals pass through untouched.
pub(crate) async fn dialable_name(server: &str) -> Result<String, NameNotFound> {
    dialable_name_with(server, async |name: &str| {
        match tokio::time::timeout(NAME_LOOKUP_LIMIT, tokio::net::lookup_host((name, 445))).await {
            Ok(Ok(_)) => NameLookup::Resolves,
            Ok(Err(_)) => NameLookup::DoesNotResolve,
            Err(_) => NameLookup::NoAnswer,
        }
    })
    .await
}

/// [`dialable_name`] over any `lookup`, for tests.
async fn dialable_name_with(server: &str, lookup: impl AsyncFn(&str) -> NameLookup) -> Result<String, NameNotFound> {
    if server.parse::<std::net::IpAddr>().is_ok() {
        return Ok(server.to_string());
    }
    match lookup(server).await {
        NameLookup::Resolves | NameLookup::NoAnswer => return Ok(server.to_string()),
        NameLookup::DoesNotResolve => {}
    }
    if is_single_label_name(server) {
        let local = format!("{server}.local");
        match lookup(&local).await {
            NameLookup::Resolves | NameLookup::NoAnswer => {
                log::debug!(target: "cmdr_lib::network::smb_server_address", "Dialing single-label server={:?} as its mDNS hostname, since DNS doesn't know it",
                    LogPrivate::host(server)
                );
                return Ok(local);
            }
            NameLookup::DoesNotResolve => {}
        }
    }
    log::debug!(target: "cmdr_lib::network::smb_server_address", "Nothing resolves server={:?}, so there's no address to dial",
        LogPrivate::host(server)
    );
    Err(NameNotFound)
}

/// Extracts the friendly display name from a server address.
///
/// For mDNS service names like `Testnas._smb._tcp.local`, returns `Testnas`.
/// For IPs, the mDNS name discovery last paired it with (a stale pairing is fine for a
/// label), else the raw string.
pub(crate) fn friendly_server_name(server: &str) -> String {
    friendly_name_in(server, &cached_discovered_hosts())
}

/// [`friendly_server_name`] over `hosts`. ❗ The host half of a discovery name only: a
/// typed server off 445 is discovered as `host:port`, and a caller that adds the port
/// itself read "public on [127.0.0.1:11480]:11480".
fn friendly_name_in(server: &str, hosts: &[NetworkHost]) -> String {
    if is_service_name(server) {
        return server.split("._").next().unwrap_or(server).to_string();
    }
    name_for_ip_in(server, hosts).map_or_else(
        || server.to_string(),
        |name| {
            crate::network::server_identity::SmbServer::from_name(&name)
                .host()
                .to_string()
        },
    )
}

/// The server-name forms another app (Finder) might have keyed an SMB password under for
/// this server, gathered from the discovery state. Finder typically uses the full mDNS
/// service name (`Testnas._smb._tcp.local`), while we mount by IP — so for each
/// discovered host that's the same identity as `server`, we contribute its advertised
/// name, its `.local` hostname, and the synthesized `{name}._smb._tcp.local` service form.
/// Pure over `hosts` for testability; the live wrapper feeds `fresh_discovered_hosts()`.
/// macOS-only: every caller reads the system keychain, and an ungated definition fails the
/// Linux build via `#![deny(unused)]`.
#[cfg(target_os = "macos")]
pub(crate) fn system_keychain_aliases(server: &str) -> Vec<String> {
    system_keychain_aliases_from(server, &fresh_discovered_hosts())
}

// `test` keeps the pure helper compiling for its unit tests, which run on Linux too.
#[cfg(any(target_os = "macos", test))]
fn system_keychain_aliases_from(server: &str, hosts: &[NetworkHost]) -> Vec<String> {
    use crate::network::server_identity::same_machine;
    let mut out = Vec::new();
    for h in hosts {
        let matches = same_machine(&h.name, server, hosts)
            || h.hostname.as_deref().is_some_and(|hn| same_machine(hn, server, hosts))
            || h.ip_address.as_deref() == Some(server);
        if matches {
            out.push(h.name.clone());
            out.push(format!("{}._smb._tcp.local", h.name));
            if let Some(hn) = &h.hostname {
                out.push(hn.clone());
            }
        }
    }
    out
}

/// Who started an OS-mount → direct upgrade, which decides how far its credential
/// lookup may reach. ❗ Each trigger picks one: ❌ never derived from a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CredentialLookup {
    /// Nobody asked (the launch and Servers-visit adopter pass, the mount watcher):
    /// memory ONLY, a credential this session already read or a sheet proved. ❌ Never
    /// the store, whose every read can raise a Keychain prompt nobody asked for.
    SessionOnly,
    /// A person opened the share (a pane landing on it, "Connect directly"): the store
    /// too, read at most ONCE per key per session, hit or miss, on the memo the share
    /// list and a mount share (`keychain::read_server_credentials_once`).
    PersonStarted,
}

/// The SMB credentials saved for the mount's server, as far as `lookup` may reach.
///
/// Tries multiple keys: by the server of the saved share the mount belongs to
/// (`known_shares::saved_share_of_mount`, by the mount's id or `mount_path`), by hostname
/// (from mDNS discovery), then by IP (from statfs), at both share-level and server-level.
///
/// ❗ Keyed with the `port` (`server_identity::smb_server`), which is how the sign-in
/// sheet saves them: it files a server off 445 under its discovery name
/// (`localhost:11482`). Without it the upgrade never found that password and the direct
/// session went out as a guest while the macOS mount was signed in. Off 445, the
/// port-less keys are tried LAST, so a password saved before keys carried the port
/// still works; on 445 the keys are exactly the port-less ones.
///
/// ❗ Every key, share-level and port-less ones included, goes through the one-read memo
/// under [`CredentialLookup::PersonStarted`] and memory only under
/// [`CredentialLookup::SessionOnly`], so no key is read from a background pass or twice.
pub(crate) async fn get_keychain_password(
    secrets: &Arc<dyn SecretStore>,
    server_ip: &str,
    hostname: Option<&str>,
    port: u16,
    share: &str,
    mount_path: &str,
    lookup: CredentialLookup,
) -> Option<(String, String)> {
    use crate::network::server_identity::smb_server;

    // The saved share's server first: a mount Cmdr made by a server's name reports the
    // address macOS resolved it to (an IPv6 ULA), and the password is filed under the name.
    let saved = crate::network::known_shares::saved_share_of_mount(server_ip, port, share, mount_path)
        .map(|row| row.server_name);
    let mut names: Vec<String> = Vec::new();
    for name in saved
        .into_iter()
        .chain(hostname.map(str::to_string))
        .chain(std::iter::once(server_ip.to_string()))
    {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    // The keys this port files under first, then (off 445) the port-less ones older saves used.
    let mut servers_to_try: Vec<String> = names.iter().map(|name| smb_server(name, port)).collect();
    let with_port = servers_to_try.len();
    if port != 445 {
        servers_to_try.append(&mut names);
    }
    let share = share.to_string();
    let secrets = Arc::clone(secrets);

    tokio::task::spawn_blocking(move || {
        use crate::network::keychain;

        for (index, server) in servers_to_try.iter().enumerate() {
            // A port-less key answering for a server off 445 is noted, so "Also forget the
            // saved password" can take that entry too (`keychain::note_found_under_portless`).
            let note = |server: &str| {
                if index >= with_port {
                    keychain::note_found_under_portless(&smb_server(server, port), server);
                }
            };
            // Share-level credentials first (more specific).
            let share_level = match lookup {
                CredentialLookup::SessionOnly => keychain::cached_share_credentials(server, &share),
                CredentialLookup::PersonStarted => keychain::read_share_credentials_once(&*secrets, server, &share),
            };
            if let Some(creds) = share_level {
                log::debug!(target: "cmdr_lib::network::smb_server_address", "Found Keychain credentials via server={:?}, share={:?}",
                    LogPrivate::host(server),
                    LogPrivate::volume(&share)
                );
                note(server);
                return Some((creds.username, creds.password));
            }
            // Then the server's, asked only now: a share-level hit spends no server read.
            let server_level = match lookup {
                CredentialLookup::SessionOnly => keychain::session_credentials(server),
                CredentialLookup::PersonStarted => keychain::read_server_credentials_once(&*secrets, server),
            };
            if let Some(creds) = server_level {
                log::debug!(target: "cmdr_lib::network::smb_server_address", "Found Keychain credentials via server={:?} (server-level)",
                    LogPrivate::host(server)
                );
                note(server);
                return Some((creds.username, creds.password));
            }
        }

        let tried = std::fmt::from_fn(|f| {
            for (index, server) in servers_to_try.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                write!(f, "server={:?}", LogPrivate::host(server))?;
            }
            Ok(())
        });
        log::debug!(target: "cmdr_lib::network::smb_server_address", "No Keychain credentials for [{tried}], share={share:?}",
            share = LogPrivate::volume(&share)
        );
        None
    })
    .await
    .ok()
    .flatten()
}

/// Who an auto upgrade signs in as.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AutoSignIn {
    /// The password Cmdr saved for this server.
    Saved { username: String, password: String },
    /// No account: the mount is a guest's too, or names no one.
    Guest,
    /// The mount is signed in as `account`, and Cmdr has no password for it.
    StayOnMount { account: String },
}

/// Decides [`AutoSignIn`] from the account the kernel mount names and the password
/// Cmdr saved for the server.
///
/// ❌ Never a guest behind an account's mount: a server that admits guests
/// read-only lets that session list everything and then refuses every write
/// with `STATUS_ACCESS_DENIED` at CREATE, while the mount beside it writes fine.
/// The manual "Connect directly" asks for the password instead, and smb2 refuses
/// a guest answer to a named account for the same reason. Only `guest` in any
/// ASCII case is the guest, as in smb2's `is_guest_on_purpose`: `DOMAIN\Guest`
/// is an account.
pub(crate) fn auto_sign_in(mount_account: Option<&str>, saved: Option<(String, String)>) -> AutoSignIn {
    if let Some((username, password)) = saved {
        return AutoSignIn::Saved { username, password };
    }
    match mount_account {
        Some(account) if !account.is_empty() && !account.eq_ignore_ascii_case("guest") => AutoSignIn::StayOnMount {
            account: account.to_string(),
        },
        _ => AutoSignIn::Guest,
    }
}

#[cfg(test)]
#[path = "smb_server_address_test.rs"]
mod tests;
