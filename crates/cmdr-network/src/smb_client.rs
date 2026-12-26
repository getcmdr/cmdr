//! SMB client for share enumeration.
//!
//! Uses the `smb2` crate to list shares on network hosts.
//! Implements caching and authentication handling.

use crate::events::NetworkEvents;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::host::events::SecurityRefusal;
use log::{debug, warn};
use std::time::Duration;

// Re-export public types (re-exports of items used in smb_client's public API)
pub use super::smb_cache::{invalidate_cache, set_list_shares_timeout_ms, set_share_cache_ttl_ms};
pub use cmdr_smb::{AuthMode, ShareListError, ShareListResult};

// Internal imports
use super::os_mount::{list_shares_cli_as_guest, list_shares_cli_on_open_session, list_shares_cli_with_password};
use super::smb_cache::{cache_shares, get_cached_shares, list_shares_timeout_ms, share_cache_ttl_ms};
use cmdr_smb::{classify_authenticated_error, try_list_shares_as_guest, try_list_shares_authenticated};
use cmdr_smb::{classify_error, convert_shares, is_auth_error};

/// Whether a listing may try guest access first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestAttempt {
    /// Guest first, then credentials: the usual flow, since most home NAS
    /// shares let anyone list them.
    Try,
    /// ❗ Never as guest. The person typed an account for this host
    /// (`manual_servers::typed_username`), so a guest listing would answer a
    /// question they didn't ask: on a `map to guest = bad user` Samba a guest
    /// "succeeds" with an almost-empty list. Without credentials the answer is
    /// `AuthRequired`, which the frontend takes to the Keychain and then the
    /// sign-in sheet.
    Skip,
}

impl GuestAttempt {
    /// What this becomes once the caller did or didn't pass credentials.
    ///
    /// ❗ Credentials are the question, so they always skip guest. Someone pressed
    /// "Sign in as…", or the listing is using the stored password: on a
    /// `map to guest = bad user` Samba a guest leg "succeeds" with the guest's
    /// list, which would come back instead of the account's.
    pub(crate) fn given_credentials(self, has_credentials: bool) -> Self {
        if has_credentials { Self::Skip } else { self }
    }
}

/// Lists shares on a network host.
///
/// Attempts guest access first (unless `guest` says not to, or `credentials` are
/// given), else the credentials. Results are cached for the specified TTL.
///
/// # Arguments
/// * `host_id` - Unique identifier for the host (used for caching)
/// * `hostname` - Hostname to connect to (for example, "TEST_SERVER.local")
/// * `ip_address` - Optional resolved IP address (preferred over hostname)
/// * `credentials` - Optional (username, password) tuple for authenticated access
/// * `guest` - Whether guest access may be tried at all
/// * `timeout_ms` - Timeout in milliseconds for the operation (default: the `network.timeout` setting)
/// * `cache_ttl_ms` - Cache TTL in milliseconds (default: the `network.shareCacheDuration` setting)
/// * `events` - Who hears that the listing was refused as a tampering signal
#[allow(
    clippy::too_many_arguments,
    reason = "Mirrors the Tauri commands' top-level parameters, which call it one to one"
)]
pub async fn list_shares(
    host_id: &str,
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    credentials: Option<(&str, &str)>,
    guest: GuestAttempt,
    timeout_ms: Option<u64>,
    cache_ttl_ms: Option<u64>,
    events: &dyn NetworkEvents,
) -> Result<ShareListResult, ShareListError> {
    // Only use cache for non-authenticated requests.
    // When credentials are provided, the user is explicitly authenticating
    // and expects fresh results (not cached guest attempt results).
    if credentials.is_none()
        && let Some(cached) = cached_listing(host_id, guest)
    {
        #[cfg(any(test, feature = "playwright-e2e"))]
        super::share_listing_tally::note(hostname, ip_address, false);
        return Ok(cached);
    }
    #[cfg(any(test, feature = "playwright-e2e"))]
    super::share_listing_tally::note(hostname, ip_address, true);

    let budget = listing_budget(timeout_ms, cache_ttl_ms);
    let listed = list_shares_uncached(hostname, ip_address, port, credentials, guest, budget.timeout).await;
    tell_security_refusal(host_id, &listed, events);
    let result = with_unique_share_names(listed?);
    cache_shares(host_id, &result, budget.cache_ttl_ms);

    Ok(result)
}

/// How long a share listing may take and how long its answer stays cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListingBudget {
    timeout: Duration,
    cache_ttl_ms: u64,
}

/// The caller's budget, else the person's `network.timeout` and `network.shareCacheDuration`
/// as the settings applier last pushed them (`smb_cache`).
fn listing_budget(timeout_ms: Option<u64>, cache_ttl_ms: Option<u64>) -> ListingBudget {
    ListingBudget {
        timeout: Duration::from_millis(timeout_ms.unwrap_or_else(list_shares_timeout_ms)),
        cache_ttl_ms: cache_ttl_ms.unwrap_or_else(share_cache_ttl_ms),
    }
}

/// What the share cache answers a listing of `host_id` that brings no credentials, ❌
/// never a dial: [`list_shares`]'s cache rule, and the whole answer for a reader that
/// may not dial (the share-list volume's non-pane reads).
///
/// ❗ A host that wants an account (`guest` is `Skip`) takes no GUEST listing from the
/// cache: one cached before the account was typed is the answer it refuses.
pub(crate) fn cached_listing(host_id: &str, guest: GuestAttempt) -> Option<ShareListResult> {
    get_cached_shares(host_id).filter(|cached| guest == GuestAttempt::Try || cached.auth_mode != AuthMode::GuestAllowed)
}

/// A listing whose reply was refused for its signature, or whose negotiation the server didn't
/// confirm, is a tampering signal, so the app hears of it (its security log keeps it). Read by the typed variant, ❌ never the message.
fn tell_security_refusal(host_id: &str, listed: &Result<ShareListResult, ShareListError>, events: &dyn NetworkEvents) {
    match listed {
        Err(ShareListError::SignatureInvalid { .. }) => {
            events.share_listing_refused(host_id, SecurityRefusal::ReplySignatureInvalid);
        }
        Err(ShareListError::NegotiationInvalid { .. }) => {
            events.share_listing_refused(host_id, SecurityRefusal::NegotiationInvalid);
        }
        _ => {}
    }
}

/// Lists shares without checking cache.
/// Uses IP address when available to bypass mDNS resolution issues.
/// Falls back to smbutil on macOS when smb2 fails with protocol errors.
async fn list_shares_uncached(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    credentials: Option<(&str, &str)>,
    guest: GuestAttempt,
    timeout: Duration,
) -> Result<ShareListResult, ShareListError> {
    // Before either leg, so neither the smb2 guest attempt nor the CLI fallback
    // (which lists as guest) answers a question the credentials asked.
    let guest = guest.given_credentials(credentials.is_some());
    debug!(target: "cmdr_lib::network::smb_client", "list_shares_uncached: host={:?}, ip_address={:?}, port={}, has_creds={}, guest={:?}",
        LogPrivate::host(hostname),
        ip_address.map(LogPrivate::host),
        port,
        credentials.is_some(),
        guest
    );

    // Try smb2 first
    match list_shares_smb2(hostname, ip_address, port, credentials, guest, timeout).await {
        Ok(result) => Ok(result),
        // ❗ The CLI fallback lists as GUEST (`smbutil view -G`), so a host that
        // wants an account never reaches it: the protocol error is the answer.
        // Nor does a listing under "Always require SMB encryption", which the CLI
        // can't honor.
        Err(ShareListError::ProtocolError { ref message }) if guest == GuestAttempt::Try && cli_fallback_allowed() => {
            // Protocol error (likely RPC incompatibility with Samba). Try the
            // platform fallback: smbutil (macOS) / smbclient (Linux).
            // Logged at warn! so it's visible in the default E2E log without
            // RUST_LOG=debug: we need this for diagnosing intermittent
            // SMB E2E failures where both paths fail and the user only sees
            // the secondary error.
            warn!(target: "cmdr_lib::network::smb_client", "smb2 share listing stopped: host={:?}, port={}, has_creds={}, source=backend, backend=smb2, error_kind=protocol, detail={:?}; falling back to CLI",
                LogPrivate::host(hostname),
                port,
                credentials.is_some(),
                cmdr_fs::log_detail::LogDetail(message),
            );
            list_shares_cli_as_guest(hostname, ip_address, port).await
        }
        // A server that hangs up on smb2's NEGOTIATE likely speaks only SMB1, which the
        // OS's own client may still speak (macOS `smbutil` does). Same guest-only and
        // encryption gates as above. When the CLI can't list it either, the hang-up is
        // the answer: its words point at the protocol, which the CLI's own refusal
        // wouldn't.
        Err(unsupported @ ShareListError::ProtocolUnsupported { .. })
            if guest == GuestAttempt::Try && cli_fallback_allowed() =>
        {
            debug!(target: "cmdr_lib::network::smb_client", "smb2 share listing stopped: host={:?}, port={}, error_kind=protocol_unsupported; trying the CLI, which may speak SMB1",
                LogPrivate::host(hostname),
                port
            );
            match list_shares_cli_as_guest(hostname, ip_address, port).await {
                Ok(result) => Ok(result),
                Err(cli) => {
                    debug!(target: "cmdr_lib::network::smb_client", "SMB1 share-list fallback stopped: error_kind={}; keeping protocol_unsupported",
                        cli.kind()
                    );
                    Err(unsupported)
                }
            }
        }
        Err(e) => Err(e),
    }
}

/// Lists shares using smb2 (pure Rust implementation).
async fn list_shares_smb2(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    credentials: Option<(&str, &str)>,
    guest: GuestAttempt,
    timeout: Duration,
) -> Result<ShareListResult, ShareListError> {
    debug!(target: "cmdr_lib::network::smb_client", "list_shares_smb2: host={:?}, ip={:?}, has_creds={}",
        LogPrivate::host(hostname),
        ip_address.map(LogPrivate::host),
        credentials.is_some()
    );

    // Outer timeout as safety net: the listing also hands smb2 its own deadline
    // for every step, but a step that keeps sending interim answers can outlast it.
    let outer_timeout = timeout;
    // smb2's TCP connect and per-step deadline: slightly shorter so its typed
    // Error::Timeout fires first
    let connect_timeout = timeout.saturating_sub(Duration::from_secs(2));

    if guest.given_credentials(credentials.is_some()) == GuestAttempt::Skip {
        return match credentials {
            Some((user, pass)) => {
                list_authenticated(hostname, ip_address, port, user, pass, outer_timeout, connect_timeout).await
            }
            None => {
                // allowed-pluralize-noun: `{port}` is a port number, and "wants" is a verb.
                debug!(target: "cmdr_lib::network::smb_client", "host={hostname:?}, port={port} wants an account and none was offered; not listing as guest", // allowed-pluralize-noun: `wants` is the verb, `port` a number field
                    hostname = LogPrivate::host(hostname)
                );
                Err(ShareListError::AuthRequired {
                    message: "An account was set up for this server, so it isn't listed as guest".to_string(),
                })
            }
        };
    }

    // Try guest access first, then authenticated. BOTH attempts take the outer
    // timeout, so no leg can wait past the caller's budget even if smb2's own
    // per-step deadline doesn't end it (each step restarts that clock). The guest
    // leg runs first and is what an unauthenticated browse reaches.
    let guest_attempt = tokio::time::timeout(
        outer_timeout,
        try_list_shares_as_guest(hostname, ip_address, port, connect_timeout),
    )
    .await
    .unwrap_or_else(|_| {
        warn!(target: "cmdr_lib::network::smb_client", "Guest share listing on host={hostname:?}, port={port} gave up after {outer_timeout:?}",
            hostname = LogPrivate::host(hostname)
        );
        Err(smb2::Error::Timeout)
    });
    match guest_attempt {
        Ok(shares) => {
            debug!(target: "cmdr_lib::network::smb_client", "Guest access succeeded, got {} shares", shares.len());
            Ok(converted(shares, AuthMode::GuestAllowed))
        }
        Err(e) if guest_refusal_wants_an_account(&e) => {
            // Guest refused. No credentials reach this leg (they skip guest), so
            // try smbutil, which can list through a session macOS already has open
            // to the server (a share Finder mounted). It reads no Keychain item.
            debug!(target: "cmdr_lib::network::smb_client", "Guest share listing refused: backend=smb2, error_kind={:?}, nt_status={:?}, detail={:?}; trying smbutil on an open session",
                e.kind(),
                e.status(),
                cmdr_fs::log_detail::LogDetail(&e.to_string())
            );
            if !cli_fallback_allowed() {
                // The frontend takes `AuthRequired` to the sign-in sheet, and the
                // account's listing goes through smb2, encrypted.
                return Err(ShareListError::AuthRequired {
                    message: "Encryption is required, so the guest listing can't be used and smbutil isn't tried"
                        .to_string(),
                });
            }
            match list_shares_cli_on_open_session(hostname, ip_address, port).await {
                Ok(result) => {
                    debug!(target: "cmdr_lib::network::smb_client", "smbutil listed {} shares on an open session", result.shares.len());
                    Ok(result)
                }
                Err(e) => {
                    debug!(target: "cmdr_lib::network::smb_client", "Open-session share-list fallback stopped: detail={:?}; asking for a sign-in",
                        cmdr_fs::log_detail::LogDetail(&format!("{e:?}"))
                    );
                    Err(ShareListError::AuthRequired {
                        message: "This server requires authentication to list shares".to_string(),
                    })
                }
            }
        }
        Err(e) => {
            debug!(target: "cmdr_lib::network::smb_client", "Guest share listing stopped: source=backend, backend=smb2, error_kind={:?}, nt_status={:?}, detail={:?}",
                e.kind(),
                e.status(),
                cmdr_fs::log_detail::LogDetail(&e.to_string())
            );
            Err(negotiate_hang_up(&e, hostname, ip_address, port, connect_timeout)
                .await
                .unwrap_or_else(|| classify_error(&e)))
        }
    }
}

/// The authenticated listing, with the platform's fallback when smb2 comes back
/// empty or refused.
async fn list_authenticated(
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    user: &str,
    pass: &str,
    outer_timeout: Duration,
    connect_timeout: Duration,
) -> Result<ShareListResult, ShareListError> {
    debug!(target: "cmdr_lib::network::smb_client", "Trying authenticated access with user={user:?}",
        user = LogPrivate::user(user)
    );

    match tokio::time::timeout(
        outer_timeout,
        try_list_shares_authenticated(hostname, ip_address, port, user, pass, connect_timeout),
    )
    .await
    {
        Ok(Ok(shares)) if !shares.is_empty() => {
            debug!(target: "cmdr_lib::network::smb_client", "Authenticated access succeeded, got {} shares", shares.len());
            Ok(converted(shares, AuthMode::CredsRequired))
        }
        Ok(inner) => {
            // smb2 returned 0 shares or failed with creds. The OS's own client gets a turn
            // where it can take a password without argv (Linux: `smbclient -L -A <authfile>`,
            // the password in a 0o600 temp file). macOS's `smbutil view` can't (the URL is its
            // only channel, and it leaks the cleartext password into `ps`-readable argv), so
            // there the underlying smb2 failure is the answer; the user can still mount via
            // the secure NetFS path. A name that didn't resolve gets no turn: the CLI asks
            // the same resolver.
            let name_not_found = matches!(&inner, Err(e) if e.kind() == smb2::ErrorKind::HostLookupFailed);
            if cli_fallback_allowed()
                && !name_not_found
                && let Some(result) = list_shares_cli_with_password(hostname, ip_address, port, user, pass).await
            {
                return match result {
                    Ok(result) => {
                        debug!(target: "cmdr_lib::network::smb_client", "CLI share list with credentials succeeded, got {} shares",
                            result.shares.len()
                        );
                        Ok(result)
                    }
                    Err(e) => {
                        debug!(target: "cmdr_lib::network::smb_client", "Authenticated CLI share-list fallback stopped: detail={:?}",
                            cmdr_fs::log_detail::LogDetail(&format!("{e:?}"))
                        );
                        // A server that hung up on smb2's NEGOTIATE is the clearer
                        // answer than the CLI's own refusal of it.
                        Err(match &inner {
                            Err(smb) => negotiate_hang_up(smb, hostname, ip_address, port, connect_timeout)
                                .await
                                .unwrap_or(e),
                            Ok(_) => e,
                        })
                    }
                };
            }
            match inner {
                Ok(_) => Err(ShareListError::AuthFailed {
                    message: "Invalid username or password".to_string(),
                }),
                Err(e) => {
                    debug!(target: "cmdr_lib::network::smb_client", "Authenticated share listing stopped: source=backend, backend=smb2, error_kind={:?}, nt_status={:?}, detail={:?}",
                        e.kind(),
                        e.status(),
                        cmdr_fs::log_detail::LogDetail(&e.to_string())
                    );
                    // Authenticated context: a rejected session means
                    // wrong credentials, not "authentication required".
                    Err(negotiate_hang_up(&e, hostname, ip_address, port, connect_timeout)
                        .await
                        .unwrap_or_else(|| classify_authenticated_error(&e)))
                }
            }
        }
        Err(_timeout) => Err(ShareListError::Timeout {
            message: format!("Timeout after {}s", outer_timeout.as_secs()),
        }),
    }
}

/// The listing with each share once: the first of the names that fold together
/// (NFC, case-insensitive, the fold `smb_volume_id` keys a share by), in the
/// server's order.
///
/// ❗ A server CAN list one name twice (a macOS file server did, cmdr-reports#81),
/// and the share list keys its rows on the name, so a repeat crashed the window
/// with Svelte's `each_key_duplicate`. Every fresh listing (smb2 or a CLI
/// fallback) passes here before it's cached or answered.
fn with_unique_share_names(mut result: ShareListResult) -> ShareListResult {
    use unicode_normalization::UnicodeNormalization;

    let before = result.shares.len();
    let mut seen = std::collections::HashSet::new();
    result
        .shares
        .retain(|share| seen.insert(share.name.nfc().flat_map(char::to_lowercase).collect::<String>()));
    if result.shares.len() < before {
        debug!(target: "cmdr_lib::network::smb_client", "Dropped {} share(s) the server listed under a name it already gave",
            before - result.shares.len()
        );
    }
    result
}

/// Whether a listing may fall back to `smbutil` / `smbclient`. ❌ Never under "Always
/// require SMB encryption": the CLIs know nothing about it, so a fallback would answer
/// over a connection nobody checked (`crates/cmdr-network/DETAILS.md` § "Requiring SMB encryption").
fn cli_fallback_allowed() -> bool {
    !cmdr_smb::SmbEncryption::is_required()
}

/// Whether the guest leg's refusal means "an account may get further": an auth
/// refusal, or a guest session refused under the encryption requirement (a guest
/// session has no keys, an account's may). A server that can't encrypt at all
/// refuses the account too, and that listing words it (`EncryptionRequired`).
fn guest_refusal_wants_an_account(err: &smb2::Error) -> bool {
    is_auth_error(err) || matches!(err, smb2::Error::EncryptionRequired)
}

/// The most the [`negotiate_hang_up`] probe waits for its TCP connect and its NEGOTIATE
/// reply each. A server that hangs up does so in milliseconds; this only caps what a
/// server that went away mid-listing costs on top of the listing's own wait.
const NEGOTIATE_PROBE_LIMIT: Duration = Duration::from_secs(3);

/// [`ShareListError::ProtocolUnsupported`] when the listing's `err` was a lost connection
/// AND a fresh dial shows why: the server takes the TCP connection and hangs up on the
/// SMB2 NEGOTIATE without a reply (ERR-BAJ53). That's the textbook SMB1-only server (an
/// old NAS, a router's USB share), which smb2 can't speak. `None` keeps the listing's
/// own classification: the dial didn't connect (an outage), the server answered, or the
/// error wasn't a lost connection at all (no second dial for those).
///
/// The phase is what the probe's own call proves, ❌ never read off a message:
/// `probe_server_guid` sends nothing but the NEGOTIATE, and a failed TCP connect is
/// `ConnectFailed` / `Io` / `Timeout`, never `Disconnected`, so a lost connection there
/// is a hang-up at negotiate.
async fn negotiate_hang_up(
    err: &smb2::Error,
    hostname: &str,
    ip_address: Option<&str>,
    port: u16,
    timeout: Duration,
) -> Option<ShareListError> {
    if !lost_connection(err) {
        return None;
    }
    let probe = cmdr_smb::connection::probe_server_guid(
        ip_address.unwrap_or(hostname),
        port,
        timeout.min(NEGOTIATE_PROBE_LIMIT),
    )
    .await;
    debug!(target: "cmdr_lib::network::smb_client", "Negotiate probe after a lost listing connection: host={:?}, port={port}, probe={:?}",
        LogPrivate::host(ip_address.unwrap_or(hostname)),
        probe.as_ref().map(|_| ()).map_err(smb2::Error::kind)
    );
    match probe {
        Err(probe) if lost_connection(&probe) => Some(ShareListError::ProtocolUnsupported {
            message: format!("The server closed the connection on the SMB2 NEGOTIATE: {probe}"),
        }),
        _ => None,
    }
}

/// The socket went away under an exchange, by variant: ❌ not `ErrorKind::ConnectionLost`,
/// which also covers a TCP connect that never got through (`ConnectFailed`).
fn lost_connection(err: &smb2::Error) -> bool {
    matches!(err, smb2::Error::Disconnected | smb2::Error::SendFailed { .. })
}

/// smb2's shares in Cmdr's `ShareInfo` shape, as a fresh listing.
fn converted(shares: Vec<smb2::ShareInfo>, auth_mode: AuthMode) -> ShareListResult {
    let converted_shares = convert_shares(shares);
    debug!(target: "cmdr_lib::network::smb_client", "Converted {} shares", converted_shares.len());
    ShareListResult {
        shares: converted_shares,
        auth_mode,
        from_cache: false,
    }
}

#[cfg(test)]
#[path = "smb_client_test.rs"]
mod tests;

#[cfg(test)]
mod integration_tests {
    use super::*;

    /// Regression test for the srvsvc fragment-reassembly bug fixed in smb2 0.11.3.
    ///
    /// Older Samba / NAS firmware splits a `NetShareEnum` reply across multiple
    /// DCE/RPC fragments when there are many shares (or long comments). smb2 ≤ 0.11.2
    /// treated the resulting `STATUS_BUFFER_OVERFLOW` as fatal and returned a
    /// `ProtocolError`, which sent Cmdr down the macOS smbutil fallback (the leaky
    /// authed path we've since removed). 0.11.3 reassembles the fragments and follows
    /// the overflow, so the full share list comes back over the pure-Rust path.
    ///
    /// The `smb-consumer-50shares` container serves exactly 50 guest-accessible disk
    /// shares (`share_01`..`share_50`), enough to fragment the reply on a default Samba
    /// buffer. We go through Cmdr's own `list_shares` entry point (not smb2's API) so a
    /// regression in the fallback wiring or the smb2 pin would surface here, proving the
    /// user-facing symptom is gone end to end.
    #[tokio::test]
    #[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
    async fn smb_integration_many_shares_enumerate_via_smb2() {
        // Read the port straight from the env (default matches smb2's
        // `DEFAULT_50SHARES_PORT`) rather than `smb2::testing::many_shares_port()`,
        // so this test compiles without the `smb-e2e` feature — the same convention
        // the other `smb_integration_*` tests follow.
        let port: u16 = std::env::var("SMB_CONSUMER_50SHARES_PORT")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(10483);
        // Use `localhost` rather than `127.0.0.1`: the SMB test harness uses `localhost`
        // to dodge the macOS smbutil/NetFS loopback quirk on non-standard ports.
        let host = "localhost";

        let result = list_shares(
            "smb-integration-50shares",
            host,
            None,
            port,
            None, // guest
            GuestAttempt::Try,
            None,    // the `network.timeout` setting
            Some(0), // no caching: force a live round-trip
            &crate::testing::RecordedEvents::default(),
        )
        .await
        .expect("listing 50 shares as guest should succeed via smb2");

        assert_eq!(
            result.shares.len(),
            50,
            "expected all 50 shares from the fragmented srvsvc reply, got {}: {:?}",
            result.shares.len(),
            result.shares.iter().map(|s| &s.name).collect::<Vec<_>>()
        );
        assert!(
            result.shares.iter().any(|s| s.name == "share_01"),
            "expected share_01 in the enumerated set"
        );
        assert!(
            result.shares.iter().any(|s| s.name == "share_50"),
            "expected share_50 (last fragment) in the enumerated set"
        );
    }
}
