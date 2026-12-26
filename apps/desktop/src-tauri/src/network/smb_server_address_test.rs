//! Tests for `smb_server_address.rs`: the name forms a server goes by, the mDNS
//! wait, and what a `statfs` server string can be dialed as.

use super::*;
use crate::network::from_app::FromApp;
use crate::network::testing::OwnNetwork;
use std::time::Duration;

#[test]
fn system_keychain_aliases_include_the_mdns_service_form_for_an_ip() {
    use crate::network::{HostSource, NetworkHost};
    let hosts = [NetworkHost {
        id: "testnas".into(),
        name: "Testnas".into(),
        hostname: Some("Testnas.local".into()),
        ip_address: Some("192.168.50.10".into()),
        port: 445,
        source: HostSource::Discovered,
    }];
    // We mount by IP; Finder keyed its password by the mDNS service name. The alias
    // set must include that form so the keychain lookup can find it.
    let aliases = system_keychain_aliases_from("192.168.50.10", &hosts);
    assert!(
        aliases.contains(&"Testnas._smb._tcp.local".to_string()),
        "got {aliases:?}"
    );
    assert!(aliases.contains(&"Testnas.local".to_string()));
    assert!(aliases.contains(&"Testnas".to_string()));
}

/// A server typed as an IP off 445 joins discovery under its discovery name, port and
/// all (`127.0.0.1:11480`). Its friendly name is the host half: the share row adds the
/// port itself, and taking both read "public on [127.0.0.1:11480]:11480".
#[test]
fn a_typed_ip_off_445_is_friendly_named_without_its_port() {
    let hosts = [crate::network::manual_servers::create_network_host("127.0.0.1", 11480)];
    assert_eq!(friendly_name_in("127.0.0.1", &hosts), "127.0.0.1");
    assert_eq!(friendly_name_in("Testnas._smb._tcp.local", &hosts), "Testnas");
}

#[test]
fn system_keychain_aliases_empty_for_an_unknown_server() {
    assert!(system_keychain_aliases_from("10.9.9.9", &[]).is_empty());
}

#[test]
fn is_private_ipv4_recognizes_rfc1918_and_link_local() {
    assert!(is_private_ipv4("10.0.0.1"));
    assert!(is_private_ipv4("192.168.50.10"));
    assert!(is_private_ipv4("172.16.5.7"));
    assert!(is_private_ipv4("169.254.1.2"), "link-local should count");
}

#[test]
fn is_private_ipv4_rejects_public_and_special() {
    assert!(!is_private_ipv4("8.8.8.8"));
    assert!(!is_private_ipv4("100.64.0.1"), "Tailscale/CGNAT not private");
    assert!(!is_private_ipv4("127.0.0.1"), "loopback not private");
    assert!(!is_private_ipv4("testnas"), "hostnames return false");
    assert!(!is_private_ipv4(""));
    assert!(!is_private_ipv4("::1"), "IPv6 currently returns false");
}

/// `discover_server` must return immediately (no polling)
/// when the IP isn't a private-range IPv4 — Tailscale/public DNS won't show
/// up in mDNS so there's nothing to wait for.
#[tokio::test]
async fn wait_helper_returns_immediately_for_non_private_ip() {
    let start = std::time::Instant::now();
    let result = discover_server("8.8.8.8", Duration::from_millis(500)).await.hostname;
    let elapsed = start.elapsed();
    assert_eq!(result, None);
    assert!(
        elapsed < Duration::from_millis(50),
        "expected fast path (< 50ms), took {:?}",
        elapsed
    );
}

/// `network.enabled` is a process-global, so the two tests that flip it must
/// not run concurrently: one setting it `false` while the other polls made
/// the other short-circuit and fail (whichever lost the race).
/// Async-aware: both tests `await` while holding it.
static NETWORK_FLAG_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `discover_server` must short-circuit when the runtime
/// `network.enabled` flag is off, even for a private IP — mDNS isn't running
/// so polling would just burn the timeout.
#[tokio::test]
async fn wait_helper_short_circuits_when_network_disabled() {
    let _serialized = NETWORK_FLAG_LOCK.lock().await;
    let prev = crate::network::is_network_enabled();
    crate::network::set_network_enabled_flag(false);

    let start = std::time::Instant::now();
    let result = discover_server("192.168.50.10", Duration::from_millis(500))
        .await
        .hostname;
    let elapsed = start.elapsed();

    // Restore before assertions so other tests aren't poisoned by panics.
    crate::network::set_network_enabled_flag(prev);

    assert_eq!(result, None);
    assert!(
        elapsed < Duration::from_millis(50),
        "expected fast path (< 50ms), took {:?}",
        elapsed
    );
}

/// Times out gracefully when no host ever shows up in the cache (and falls
/// back to `None` so the caller can use IP-only Keychain lookup).
#[tokio::test]
async fn wait_helper_times_out_gracefully() {
    let _serialized = NETWORK_FLAG_LOCK.lock().await;
    // Ensure network is "enabled" so we exercise the polling path.
    let prev = crate::network::is_network_enabled();
    crate::network::set_network_enabled_flag(true);

    // Use a unique private IP that no test has ever populated, so the cache
    // miss is deterministic.
    let timeout = Duration::from_millis(300);
    let start = std::time::Instant::now();
    let result = discover_server("10.255.255.254", timeout).await.hostname;
    let elapsed = start.elapsed();

    crate::network::set_network_enabled_flag(prev);

    assert_eq!(result, None);
    assert!(
        elapsed >= timeout,
        "should have polled until timeout; elapsed {:?}",
        elapsed
    );
    // Generous upper bound — single poll interval slack.
    assert!(
        elapsed < timeout + Duration::from_millis(250),
        "shouldn't blow past timeout by much; elapsed {:?}",
        elapsed
    );
}

/// An mDNS service name has nothing to dial until discovery resolves it, and the
/// browse only starts when something asks, so an upgrade waits for it like it waits
/// for an IP's name.
#[tokio::test]
async fn wait_helper_waits_for_an_undiscovered_service_name() {
    let _serialized = NETWORK_FLAG_LOCK.lock().await;
    let prev = crate::network::is_network_enabled();
    crate::network::set_network_enabled_flag(true);

    let timeout = Duration::from_millis(300);
    let start = std::time::Instant::now();
    let result = discover_server("Nowhere._smb._tcp.local", timeout).await.hostname;
    let elapsed = start.elapsed();

    crate::network::set_network_enabled_flag(prev);

    assert_eq!(result, None);
    assert!(
        elapsed >= timeout,
        "should have waited for discovery; elapsed {elapsed:?}"
    );
}

/// A DNS hostname is dialable as it is: nothing to wait for.
#[tokio::test]
async fn wait_helper_returns_immediately_for_a_dns_hostname() {
    let start = std::time::Instant::now();
    let result = discover_server("fileserver.corp.example.com", Duration::from_millis(500))
        .await
        .hostname;
    assert_eq!(result, None);
    assert!(
        start.elapsed() < Duration::from_millis(50),
        "took {:?}",
        start.elapsed()
    );
}

// ── What a server string can be dialed as ─────────────────────────────────────

/// An IP or a DNS hostname is dialable as it stands; nothing about it needs mDNS.
#[test]
fn a_plain_address_is_connectable_as_it_stands() {
    assert_eq!(
        resolve_server_address("192.168.50.10"),
        ServerAddress::Connectable("192.168.50.10".to_string())
    );
    assert_eq!(
        resolve_server_address("fileserver.corp.example.com"),
        ServerAddress::Connectable("fileserver.corp.example.com".to_string())
    );
}

/// An mDNS SERVICE instance name that discovery hasn't seen has no address at
/// all, and saying so is the whole point.
///
/// `getaddrinfo` can't resolve one (it names a service, not a host), so handing
/// it to the dialer spends the resolver's timeout (8.2 s on the report that
/// prompted this) and then reports a connection failure for a share that
/// connects fine on the next pass, once discovery goes active. Reported as
/// ERR-48RZX.
#[test]
fn an_undiscovered_mdns_service_name_has_nothing_to_dial() {
    assert_eq!(
        resolve_server_address("DS220j._smb._tcp.local."),
        ServerAddress::UndiscoveredService
    );
}

// ── A bare single-label server name (ERR-BMDSB) ───────────────────────────────

fn discovered_nas(name: &str, hostname: Option<&str>, ip: Option<&str>) -> NetworkHost {
    NetworkHost {
        id: name.to_lowercase(),
        name: name.into(),
        hostname: hostname.map(Into::into),
        ip_address: ip.map(Into::into),
        port: 445,
        source: HostSource::Discovered,
    }
}

#[test]
fn only_a_name_without_dots_colons_or_service_parts_is_single_label() {
    assert!(is_single_label_name("DS718"));
    assert!(is_single_label_name("testnas"));
    assert!(!is_single_label_name("testnas.local"));
    assert!(!is_single_label_name("192.168.50.10"));
    assert!(!is_single_label_name("fd00::7"));
    assert!(!is_single_label_name("Testnas._smb._tcp.local"));
    assert!(!is_single_label_name(""));
}

/// ❗ **A share kernel-mounted under a bare NetBIOS-style name dials what discovery
/// found for that name.** `getaddrinfo` can't resolve `DS718` on its own, so dialing it
/// failed in milliseconds every time while discovery had the server's address in the
/// same second, and the user got the generic "stuck on the system connection" notice
/// (ERR-BMDSB).
#[test]
fn a_single_label_name_dials_the_address_discovery_found_for_it() {
    let hosts = [discovered_nas("DS718", Some("DS718.local"), Some("192.168.50.20"))];
    assert_eq!(
        single_label_address_in("ds718", &hosts),
        Some("192.168.50.20".to_string()),
        "matched case-insensitively, IP first"
    );
    let unresolved_ip = [discovered_nas("DS718", Some("DS718.local"), None)];
    assert_eq!(
        single_label_address_in("DS718", &unresolved_ip),
        Some("DS718.local".to_string())
    );
}

/// A Bonjour name that isn't the host's own still finds it by its `.local` hostname.
#[test]
fn a_single_label_name_matches_a_discovered_hostname_too() {
    let hosts = [discovered_nas("Test NAS", Some("testnas.local"), Some("192.168.50.21"))];
    assert_eq!(
        single_label_address_in("TESTNAS", &hosts),
        Some("192.168.50.21".to_string())
    );
    assert_eq!(single_label_address_in("othernas", &hosts), None);
}

// ── A saved server named by its Bonjour name (ERR-VPGWJ) ──────────────────────

/// The saved server as the discovery cache pins it: always fresh, its address as both
/// its name and its hostname, with no IP.
fn saved_nas(address: &str) -> NetworkHost {
    NetworkHost {
        id: format!("manual-{}", address.to_lowercase()),
        name: address.into(),
        hostname: Some(address.into()),
        ip_address: None,
        port: 445,
        source: HostSource::Manual,
    }
}

/// ❗ **A saved server is no evidence of where its own name leads.** The manual store's
/// hosts sit in the discovery cache as always-fresh, so a server saved as `NUC8` matched
/// itself and "resolved" to `NUC8`, which `getaddrinfo` can't resolve, while Bonjour had
/// `NUC8` at `fileserver.local` (a container whose hostname isn't its service name).
#[test]
fn a_single_label_name_never_resolves_to_a_saved_server_of_that_name() {
    let hosts = [
        saved_nas("NUC8"),
        discovered_nas("NUC8", Some("fileserver.local."), Some("192.168.50.30")),
    ];
    assert_eq!(
        single_label_address_in("NUC8", &hosts),
        Some("192.168.50.30".to_string())
    );
    assert_eq!(single_label_address_in("NUC8", &[saved_nas("NUC8")]), None);
}

/// The same for a mount Finder made by the service name: it dials what Bonjour
/// resolved, ❌ never the saved server's own unresolvable name.
#[test]
fn a_service_name_never_resolves_to_a_saved_server_of_that_name() {
    let hosts = [
        saved_nas("NUC8"),
        discovered_nas("NUC8", Some("fileserver.local."), Some("192.168.50.30")),
    ];
    assert_eq!(
        service_address_in("NUC8._smb._tcp.local.", &hosts),
        Some("192.168.50.30".to_string())
    );
    assert_eq!(service_address_in("NUC8._smb._tcp.local.", &[saved_nas("NUC8")]), None);
}

/// What `single_label_dial_address_with` saw: how many times it asked discovery, and
/// whether it held the browse.
#[derive(Default)]
struct DialProbe {
    asked: std::sync::atomic::AtomicUsize,
    held: std::sync::atomic::AtomicBool,
}

impl DialProbe {
    /// Discovery that finds `found` from its `from`th question on (1-based), else nothing.
    fn discovery(&self, from: usize, found: &'static str) -> impl Fn() -> Option<String> + '_ {
        move || {
            let asked = self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            (asked >= from).then(|| found.to_string())
        }
    }

    fn hold(&self, browse: bool) -> impl FnOnce() -> Option<()> + '_ {
        move || {
            self.held.store(true, std::sync::atomic::Ordering::SeqCst);
            browse.then_some(())
        }
    }

    fn held(&self) -> bool {
        self.held.load(std::sync::atomic::Ordering::SeqCst)
    }
}

const DIAL_WAIT: Duration = Duration::from_millis(400);

/// A name a running browse already resolved dials its address at once: no lookup, no wait.
#[tokio::test]
async fn a_saved_single_label_name_dials_what_a_running_browse_found() {
    let probe = DialProbe::default();
    let address = single_label_dial_address_with(
        "NUC8",
        probe.discovery(1, "192.168.50.30"),
        lookup_by(&[]),
        probe.hold(true),
        DIAL_WAIT,
    )
    .await;
    assert_eq!(address, Some("192.168.50.30".to_string()));
    assert!(!probe.held(), "a fresh answer needs no browse");
}

/// ❗ With no browse running, the share list starts one and waits for it rather than
/// dialing a name nothing resolves (the reporter's every reopen after the browse ended).
#[tokio::test]
async fn a_saved_single_label_name_nothing_resolves_waits_for_the_browse() {
    let probe = DialProbe::default();
    let address = single_label_dial_address_with(
        "NUC8",
        probe.discovery(3, "192.168.50.30"),
        lookup_by(&[]),
        probe.hold(true),
        DIAL_WAIT,
    )
    .await;
    assert_eq!(address, Some("192.168.50.30".to_string()));
    assert!(probe.held());
}

/// A name the resolver knows (a DNS search domain, `/etc/hosts`) dials as it is, with
/// no wait on a browse.
#[tokio::test]
async fn a_single_label_name_the_resolver_knows_dials_as_it_is() {
    let probe = DialProbe::default();
    let start = std::time::Instant::now();
    let address = single_label_dial_address_with(
        "fileserver",
        probe.discovery(usize::MAX, "unused"),
        lookup_by(&[("fileserver", NameLookup::Resolves)]),
        probe.hold(true),
        DIAL_WAIT,
    )
    .await;
    assert_eq!(address, None);
    assert!(!probe.held());
    assert!(start.elapsed() < DIAL_WAIT);
}

/// A name nothing finds waits out the bound once, then dials as it is (and fails as it
/// would have); with the network off there's no browse to wait for.
#[tokio::test]
async fn a_single_label_name_nothing_finds_gives_up_after_the_wait() {
    let probe = DialProbe::default();
    let start = std::time::Instant::now();
    let found = single_label_dial_address_with(
        "NUC8",
        probe.discovery(usize::MAX, "unused"),
        lookup_by(&[]),
        probe.hold(true),
        DIAL_WAIT,
    )
    .await;
    assert_eq!(found, None);
    assert!(start.elapsed() >= DIAL_WAIT);

    let off = DialProbe::default();
    let start = std::time::Instant::now();
    let found = single_label_dial_address_with(
        "NUC8",
        off.discovery(usize::MAX, "unused"),
        lookup_by(&[]),
        off.hold(false),
        DIAL_WAIT,
    )
    .await;
    assert_eq!(found, None);
    assert!(start.elapsed() < DIAL_WAIT, "no browse, no wait");
}

/// Only a bare single-label name is looked up this way: an IP, a DNS or `.local` name,
/// and a service name dial as they are.
#[tokio::test]
async fn only_a_single_label_name_takes_the_discovery_route() {
    for server in ["192.168.50.30", "fileserver.local", "nas.example.com"] {
        let probe = DialProbe::default();
        let found = single_label_dial_address_with(
            server,
            probe.discovery(1, "192.168.50.99"),
            lookup_by(&[]),
            probe.hold(true),
            DIAL_WAIT,
        )
        .await;
        assert_eq!(found, None, "{server}");
    }
}

/// A lookup answer per name, for `dialable_name_with`.
fn lookup_by(table: &'static [(&'static str, NameLookup)]) -> impl AsyncFn(&str) -> NameLookup {
    async move |name: &str| {
        table
            .iter()
            .find(|(known, _)| *known == name)
            .map_or(NameLookup::DoesNotResolve, |(_, answer)| *answer)
    }
}

/// A single-label name DNS doesn't know is tried as its mDNS `.local` hostname.
#[tokio::test]
async fn a_single_label_name_dns_doesnt_know_is_dialed_as_its_local_hostname() {
    let lookup = lookup_by(&[("DS718.local", NameLookup::Resolves)]);
    assert_eq!(dialable_name_with("DS718", lookup).await, Ok("DS718.local".to_string()));
}

/// A single-label name the DNS search domains resolve (`fileserver` on a corporate
/// network) stays as it is: `.local` would be another host, or none.
#[tokio::test]
async fn a_single_label_name_dns_resolves_is_dialed_as_it_is() {
    let lookup = lookup_by(&[
        ("fileserver", NameLookup::Resolves),
        ("fileserver.local", NameLookup::Resolves),
    ]);
    assert_eq!(
        dialable_name_with("fileserver", lookup).await,
        Ok("fileserver".to_string())
    );
}

/// A name nothing resolves is a typed answer: the caller reads it as "can't find
/// this server on the network", ❌ not as an unexpected failure.
#[tokio::test]
async fn a_name_nothing_resolves_is_its_own_answer() {
    assert_eq!(dialable_name_with("DS718", lookup_by(&[])).await, Err(NameNotFound));
    assert_eq!(
        dialable_name_with("nas.corp.example.com", lookup_by(&[])).await,
        Err(NameNotFound)
    );
}

/// A lookup that doesn't answer in time isn't a verdict: the name goes to the dialer
/// as it is, which bounds the wait itself.
#[tokio::test]
async fn a_lookup_that_doesnt_answer_leaves_the_name_to_the_dialer() {
    let lookup = lookup_by(&[("nas.corp.example.com", NameLookup::NoAnswer)]);
    assert_eq!(
        dialable_name_with("nas.corp.example.com", lookup).await,
        Ok("nas.corp.example.com".to_string())
    );
}

/// An IP literal has nothing to look up.
#[tokio::test]
async fn an_ip_is_dialable_without_a_lookup() {
    let lookup = async |_: &str| -> NameLookup { panic!("an IP needs no lookup") };
    assert_eq!(
        dialable_name_with("192.168.50.10", lookup).await,
        Ok("192.168.50.10".to_string())
    );
    assert_eq!(
        dialable_name_with("fd00::7", async |_: &str| NameLookup::DoesNotResolve).await,
        Ok("fd00::7".to_string())
    );
}

/// ❗ **A password the sign-in sheet saved for a server off port 445 is the one the
/// direct-connection upgrade finds.** The sheet saves under the host's discovery name
/// (`localhost:11482`) and the upgrade knows the host and port apart; keyed without the
/// port on one side, the upgrade found nothing and the direct session went out as a
/// guest while the macOS mount was signed in (QA 2026-09-25).
#[tokio::test]
async fn the_upgrade_finds_a_password_the_sheet_saved_off_port_445() {
    let own = OwnNetwork::new();
    crate::network::keychain::save_credentials(&*own.secrets, "keytest-offport:11482", None, "testuser", "pw")
        .expect("the test secret store always accepts");

    let found = get_keychain_password(
        &own.secrets,
        "keytest-offport",
        None,
        11482,
        "public",
        "",
        CredentialLookup::PersonStarted,
    )
    .await;

    assert_eq!(found, Some(("testuser".to_string(), "pw".to_string())));
}

/// A password saved before keys carried the port (under the bare host) still works
/// for a server off 445, tried after the port-keyed ones.
#[tokio::test]
async fn a_password_saved_without_the_port_is_still_found() {
    let own = OwnNetwork::new();
    crate::network::keychain::save_credentials(&*own.secrets, "keytest-legacy", None, "old", "pw")
        .expect("the test secret store always accepts");

    let found = get_keychain_password(
        &own.secrets,
        "keytest-legacy",
        None,
        11482,
        "public",
        "",
        CredentialLookup::PersonStarted,
    )
    .await;

    assert_eq!(found, Some(("old".to_string(), "pw".to_string())));
    // ❗ Noted, so forgetting this server's password takes the entry it was found under.
    crate::network::keychain::forget_server_credentials(&*own.secrets, &["keytest-legacy:11482".to_string()], &[])
        .expect("forgot");
    assert_eq!(
        get_keychain_password(
            &own.secrets,
            "keytest-legacy",
            None,
            11482,
            "public",
            "",
            CredentialLookup::PersonStarted
        )
        .await,
        None
    );
}

/// ❗ **A share Cmdr mounted from a server saved by name signs in as that server's
/// account, whatever address macOS reports the mount by.** macOS resolved the name to an
/// IPv6 ULA and the upgrade asked the Keychain under that address only, so the direct
/// session went out as a guest (QA 2026-11-26). The saved share row ties the mount's id
/// back to the server the password is filed under.
#[tokio::test]
async fn the_upgrade_signs_in_as_the_saved_server_whatever_address_the_mount_has() {
    use crate::network::known_shares::{AuthOptions, ConnectionMode, KnownNetworkShare, forget_rows};
    let own = OwnNetwork::new();
    crate::network::keychain::save_credentials(&*own.secrets, "keytest-saved-by-name", None, "test_user_1", "pw")
        .expect("the test secret store always accepts");
    let row = KnownNetworkShare {
        server_name: "keytest-saved-by-name".to_string(),
        share_name: "public".to_string(),
        protocol: "smb".to_string(),
        last_connected_at: "2026-11-26T20:00:00Z".to_string(),
        last_connection_mode: ConnectionMode::Credentials,
        last_known_auth_options: AuthOptions::CredentialsOnly,
        username: Some("test_user_1".to_string()),
        address: Some("fd00::7".to_string()),
        port: None,
        volume_id: Some(cmdr_fs::volume::smb_volume_id("fd00::7", 445, "public").into_unswept()),
        mount_path: Some("/Volumes/keytest-public".to_string()),
        pinned: true,
        server_guid: None,
        server_guid_proof: Default::default(),
    };
    crate::network::known_shares::update_known_share(row.clone());

    let found = get_keychain_password(
        &own.secrets,
        "fd00::7",
        None,
        445,
        "public",
        "/Volumes/keytest-public",
        CredentialLookup::PersonStarted,
    )
    .await;
    forget_rows(&[row]);

    assert_eq!(found, Some(("test_user_1".to_string(), "pw".to_string())));
}

/// Two SMB servers on one machine keep apart: the port-keyed password of one is never
/// handed to the other.
#[tokio::test]
async fn a_password_for_another_port_of_the_machine_is_not_found() {
    let own = OwnNetwork::new();
    crate::network::keychain::save_credentials(&*own.secrets, "keytest-twoports:11480", None, "other", "pw")
        .expect("the test secret store always accepts");

    assert_eq!(
        get_keychain_password(
            &own.secrets,
            "keytest-twoports",
            None,
            11482,
            "public",
            "",
            CredentialLookup::PersonStarted
        )
        .await,
        None
    );
}

/// Files `username` under `server`'s (and `share`'s, when given) account in the store
/// itself, behind the keychain's in-memory cache: a password saved in an earlier session,
/// which only a store read (and maybe a system prompt) can find.
fn stored_behind_the_cache(own: &FromApp, server: &str, share: Option<&str>, username: &str) {
    let key = crate::network::server_identity::credential_key(server);
    let account = match share {
        Some(share) => format!("smb://{key}/{share}"),
        None => format!("smb://{key}"),
    };
    own.secrets
        .set(&account, format!("{username}\x0012345678").as_bytes())
        .expect("the test secret store always accepts");
}

/// ❗ **A background upgrade (the launch pass, the mount watcher) never reads the
/// Keychain** (#1515): each read can raise a system prompt nobody asked for. A password
/// only the store holds stays unread, under every key the upgrade tries: share-level,
/// server-level, port-keyed, and port-less. And nothing is spent, so the first open a
/// person starts still reads it.
#[tokio::test]
async fn a_background_upgrade_never_reads_the_keychain() {
    let own = OwnNetwork::new();
    stored_behind_the_cache(&own, "keytest-bg-share:11482", Some("public"), "share_user");
    stored_behind_the_cache(&own, "keytest-bg-server:11482", None, "server_user");
    stored_behind_the_cache(&own, "keytest-bg-portless", None, "portless_user");

    for server in ["keytest-bg-share", "keytest-bg-server", "keytest-bg-portless"] {
        assert_eq!(
            get_keychain_password(
                &own.secrets,
                server,
                None,
                11482,
                "public",
                "",
                CredentialLookup::SessionOnly
            )
            .await,
            None,
            "{server}: a background upgrade found a password it could only have read from the store"
        );
    }

    assert_eq!(
        get_keychain_password(
            &own.secrets,
            "keytest-bg-portless",
            None,
            11482,
            "public",
            "",
            CredentialLookup::PersonStarted
        )
        .await
        .map(|(username, _)| username),
        Some("portless_user".to_string()),
        "the background pass spent no read"
    );
}

/// ❗ **The first open a person starts reads the Keychain once, and the upgrade uses
/// what it read from then on** (#1515): a background pass afterwards signs in from
/// memory, and the store isn't asked again.
#[tokio::test]
async fn the_first_person_started_open_reads_once_then_the_upgrade_uses_it() {
    let own = OwnNetwork::new();
    stored_behind_the_cache(&own, "keytest-person:11482", Some("public"), "share_user");

    let first = get_keychain_password(
        &own.secrets,
        "keytest-person",
        None,
        11482,
        "public",
        "",
        CredentialLookup::PersonStarted,
    )
    .await;
    assert_eq!(first.map(|(username, _)| username), Some("share_user".to_string()));

    // Gone from the store: only what the first read left in memory can answer now.
    own.secrets
        .delete("smb://keytest-person:11482/public")
        .expect("deleted from the store");
    for lookup in [CredentialLookup::SessionOnly, CredentialLookup::PersonStarted] {
        assert_eq!(
            get_keychain_password(&own.secrets, "keytest-person", None, 11482, "public", "", lookup)
                .await
                .map(|(username, _)| username),
            Some("share_user".to_string()),
            "{lookup:?} answers from the one read"
        );
    }
}

/// A miss is spent too, under each key the upgrade tries: a second open (the next pane
/// on the share, "Connect directly") asks the store no second time, so no server gets
/// asked twice in a session.
#[tokio::test]
async fn a_person_started_miss_is_not_read_again() {
    let own = OwnNetwork::new();

    assert_eq!(
        get_keychain_password(
            &own.secrets,
            "keytest-miss",
            None,
            11482,
            "public",
            "",
            CredentialLookup::PersonStarted
        )
        .await,
        None
    );
    stored_behind_the_cache(&own, "keytest-miss:11482", Some("public"), "share_user");
    stored_behind_the_cache(&own, "keytest-miss:11482", None, "server_user");
    stored_behind_the_cache(&own, "keytest-miss", None, "portless_user");

    assert_eq!(
        get_keychain_password(
            &own.secrets,
            "keytest-miss",
            None,
            11482,
            "public",
            "",
            CredentialLookup::PersonStarted
        )
        .await,
        None,
        "every key's one read was spent on the miss"
    );
}

/// A mount signed in as an account, with no password saved in Cmdr, stays on the
/// mount: dialing as a guest instead would hand the share to someone with fewer
/// rights. A share that admits guests read-only then refused every copy and
/// rename with `STATUS_ACCESS_DENIED` at CREATE, while the account's own kernel
/// mount wrote fine (2026-12-15, a Samba NAS with a guest-readable share).
#[test]
fn an_account_mount_with_no_saved_password_is_never_upgraded_as_a_guest() {
    assert_eq!(
        auto_sign_in(Some("test_user_1"), None),
        AutoSignIn::StayOnMount {
            account: "test_user_1".to_string()
        }
    );
}

/// A guest's mount upgrades as a guest: the session has the rights the mount had.
/// macOS writes a guest mount as `//GUEST:@server/share`, in any case.
#[test]
fn a_guest_mount_upgrades_as_a_guest() {
    for account in [None, Some(""), Some("GUEST"), Some("guest"), Some("Guest")] {
        assert_eq!(
            auto_sign_in(account, None),
            AutoSignIn::Guest,
            "mount account {account:?}"
        );
    }
}

/// `DOMAIN\Guest` is an account, the same line smb2 draws (`is_guest_on_purpose`).
#[test]
fn a_domain_account_named_guest_is_an_account() {
    assert_eq!(
        auto_sign_in(Some("WORKGROUP\\Guest"), None),
        AutoSignIn::StayOnMount {
            account: "WORKGROUP\\Guest".to_string()
        }
    );
}

/// A saved password signs in, whatever the mount says.
#[test]
fn a_saved_password_signs_the_upgrade_in() {
    let saved = Some(("test_user_1".to_string(), "test_password_1".to_string()));
    for account in [None, Some("test_user_1"), Some("GUEST")] {
        assert_eq!(
            auto_sign_in(account, saved.clone()),
            AutoSignIn::Saved {
                username: "test_user_1".to_string(),
                password: "test_password_1".to_string()
            },
            "mount account {account:?}"
        );
    }
}
