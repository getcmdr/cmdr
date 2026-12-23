//! Tauri commands for network host discovery and SMB share listing.

use crate::network::smb_sign_in_diagnostics::{CredentialSource, log_sign_in_refusal};
use crate::network::{
    DiscoveryState, NetworkHost, ShareListError, ShareListResult, cached_discovered_hosts, get_discovery_state_value,
    get_host_for_resolution, resolve_host_ip, service_name_to_hostname, smb_client, update_host_resolution,
};

use crate::network::os_mount_notice::FallbackNotice;
use crate::network::smb_account_ladder;
use crate::network::smb_connect_directly::{self, UpgradeResult};
use crate::network::smb_direct_switch::{self, DirectConnectionSwitch};
use crate::network::smb_in_app_only::WayIn;
use crate::network::smb_share_parent::{self, ShareParent};
use crate::network::smb_upgrade::register_smb_volume;

/// Gets every host discovery knows, including ones a stopped browse found: the
/// Servers view shows them straight away while a fresh browse runs.
/// Lets links on `server` sign in to `target`, after a person said yes in the
/// pane. ❌ Only the frontend's dialog calls this: no MCP or Ask Cmdr tool may.
/// `false` for a name Cmdr refuses to ask about.
#[tauri::command]
#[specta::specta]
pub fn allow_smb_link_target(server: String, target: String) -> bool {
    crate::network::smb_link_consents::allow(&server, &target)
}

/// Takes a pair back, so links on `server` ask again on their next call.
#[tauri::command]
#[specta::specta]
pub fn forget_smb_link_target(server: String, target: String) -> bool {
    crate::network::smb_link_consents::forget(&server, &target)
}

/// Every pair a person allowed, for a settings screen.
#[tauri::command]
#[specta::specta]
pub fn list_smb_link_consents() -> Vec<crate::network::smb_link_consents::SmbLinkConsent> {
    crate::network::smb_link_consents::list()
}

#[tauri::command]
#[specta::specta]
pub fn list_network_hosts() -> Vec<NetworkHost> {
    cached_discovered_hosts()
}

/// Gets the current discovery state.
#[tauri::command]
#[specta::specta]
pub fn get_network_discovery_state() -> DiscoveryState {
    get_discovery_state_value()
}

/// Resolves a network host by ID, returning the host with hostname and IP address populated.
/// This is an async command that uses spawn_blocking for the DNS lookup to avoid blocking
/// the main thread pool. Multiple hosts can resolve in parallel.
#[tauri::command]
#[specta::specta]
pub async fn resolve_host(host_id: String) -> Option<NetworkHost> {
    // Get host info (brief mutex hold)
    let info = get_host_for_resolution(&host_id)?;

    // If already resolved, return current state quickly
    if info.ip_address.is_some() {
        return Some(NetworkHost {
            id: info.id,
            name: info.name,
            hostname: info.hostname,
            ip_address: info.ip_address,
            port: info.port,
            source: info.source,
        });
    }

    // Generate hostname
    let hostname = info.hostname.unwrap_or_else(|| service_name_to_hostname(&info.name));
    let hostname_clone = hostname.clone();

    // Do DNS resolution in a blocking task (this is the slow part - runs on separate thread)
    let ip_address = tokio::task::spawn_blocking(move || resolve_host_ip(&hostname_clone))
        .await
        .ok()
        .flatten();

    // Update host with results (brief mutex hold)
    update_host_resolution(&host_id, hostname, ip_address)
}

// --- Known Shares Commands ---

use crate::network::known_shares::{
    self, AuthOptions, ConnectionMode, KnownNetworkShare, get_known_share as get_known_share_inner,
};

/// Gets a specific known share by server and share name.
#[tauri::command]
#[specta::specta]
pub fn get_known_share_by_name(server_name: String, share_name: String) -> Option<KnownNetworkShare> {
    get_known_share_inner(&server_name, &share_name)
}

/// Updates or adds a known network share after successful connection.
#[tauri::command]
#[specta::specta]
pub fn update_known_share(
    server_name: String,
    share_name: String,
    last_connection_mode: ConnectionMode,
    last_known_auth_options: AuthOptions,
    username: Option<String>,
) {
    let share = KnownNetworkShare {
        server_name,
        share_name,
        protocol: "smb".to_string(),
        last_connected_at: crate::timestamps::now_rfc3339(),
        last_connection_mode,
        last_known_auth_options,
        username,
        address: None,
        port: None,
        volume_id: None,
        mount_path: None,
        pinned: false,
        server_guid: None,
        server_guid_proof: crate::network::server_guid::GuidProof::Unauthenticated,
    };

    known_shares::update_known_share(share);
}

/// The username to pre-fill for `server_name`, or `None` if it has never been signed in to.
///
/// Takes the server by name and answers for that one server, rather than handing back a
/// map the caller has to key into: the identity rule lives in `known_shares`, not in the
/// IPC contract. See `known_shares::get_username_hint`.
///
/// ❗ The account the person TYPED for this host (the add or edit sheet) wins over the
/// share history: it is a stated preference, where the history is only who signed in
/// last, and Edit is where it changes. It's looked up where the host is dialed
/// (`dialable_server_of`), where "Sign in as…" saves it, else under its name when that is
/// an address (a mounted share's upgrade knows only `host` or `host:port`); the share
/// history by its name.
#[tauri::command]
#[specta::specta]
pub fn get_username_hint(host: NetworkHost, app_handle: tauri::AppHandle) -> Option<String> {
    manual_servers::dialable_server_of(&host)
        .or_else(|| manual_servers::dialable_name(&host.name))
        .and_then(|server| manual_servers::typed_username(&app_handle, &server))
        .or_else(|| known_shares::get_username_hint(&host.name))
}

// --- Keychain Commands ---

use crate::network::keychain::{self, KeychainError, SmbCredentials};

/// Saves SMB credentials to the Keychain.
/// Credentials are stored under "Cmdr" service name.
#[tauri::command]
#[specta::specta]
pub fn save_smb_credentials(
    server: String,
    share: Option<String>,
    username: String,
    password: String,
) -> Result<(), KeychainError> {
    keychain::save_credentials(&server, share.as_deref(), &username, &password)
}

/// Whether a server-level password was already read this session, from the
/// in-memory cache only. ❗ Never touches the Keychain (`keychain::has_cached_credentials`):
/// the share list uses it to offer "Forget saved password" without costing a prompt.
#[tauri::command]
#[specta::specta]
pub fn has_cached_smb_credentials(server: String) -> bool {
    keychain::has_cached_credentials(&server)
}

/// Deletes SMB credentials from the Keychain.
#[tauri::command]
#[specta::specta]
pub fn delete_smb_credentials(server: String, share: Option<String>) -> Result<(), KeychainError> {
    keychain::delete_credentials(&server, share.as_deref())
}

/// Returns whether credential storage is using an encrypted file fallback
/// instead of the system keyring. The frontend can use this to show a one-time
/// info toast when the user first saves credentials without a system keyring.
#[tauri::command]
#[specta::specta]
pub fn is_using_credential_file_fallback() -> bool {
    crate::secrets::is_file_backed()
}

/// Lists shares on a host using stored or provided credentials.
/// This is the main command for authenticated share listing.
///
/// # Arguments
/// * `host_id` - Unique identifier for the host (used for caching)
/// * `hostname` - Hostname to connect to
/// * `ip_address` - Optional resolved IP address
/// * `port` - SMB port
/// * `username` - Username for authentication (or None for guest)
/// * `password` - Password for authentication (or None for guest)
/// * `credential_source` - Whether the credentials were typed for this attempt or read from a
///   saved entry, for the refusal log line
/// * `timeout_ms` - Optional timeout in milliseconds (default: the `network.timeout` setting)
/// * `cache_ttl_ms` - Optional cache TTL in milliseconds (default: the `network.shareCacheDuration` setting)
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::too_many_arguments,
    reason = "Tauri command requires all parameters to be top-level"
)]
pub async fn list_shares_with_credentials(
    host_id: String,
    hostname: String,
    ip_address: Option<String>,
    port: u16,
    username: Option<String>,
    password: Option<String>,
    credential_source: CredentialSource,
    timeout_ms: Option<u64>,
    cache_ttl_ms: Option<u64>,
    app_handle: tauri::AppHandle,
) -> Result<ShareListResult, ShareListError> {
    let credentials = match (username, password) {
        (Some(u), Some(p)) => Some((u, p)),
        _ => None,
    };
    let credentials = credentials.as_ref().map(|(u, p)| (u.as_str(), p.as_str()));

    // A saved server named by its Bonjour name dials what discovery found for it; the
    // names below (the account, the session credential) stay the ones the sheet sent.
    let (dial_host, dial_ip) =
        crate::network::share_list_sign_in::share_list_dial_address(hostname.clone(), ip_address.clone()).await;
    let result = smb_client::list_shares(
        &host_id,
        &dial_host,
        dial_ip.as_deref(),
        port,
        credentials,
        smb_account_ladder::guest_attempt_for(&app_handle, &hostname, ip_address.as_deref(), port),
        timeout_ms,
        cache_ttl_ms,
    )
    .await;
    log_sign_in_refusal(&hostname, port, credentials, credential_source, &result);
    // ❗ The account the sheet just proved is the server's session credential, Remember
    // or not: the pane's re-list and the mount that follows sign in as it.
    if let (Ok(_), Some((username, password))) = (&result, credentials) {
        let proved = SmbCredentials {
            username: username.to_string(),
            password: password.to_string(),
        };
        let hosts = crate::network::share_list_volume::app_known_hosts(&app_handle);
        let names = crate::network::share_list_sign_in::names_for_sheet_answer(
            &hosts,
            &host_id,
            &hostname,
            ip_address.as_deref(),
            port,
        );
        for name in names {
            keychain::remember_for_session(&name, proved.clone());
        }
    }
    result
}

// --- Mount Commands ---

use crate::network::os_mount::{self, MountError, MountResult};

/// Mounts an SMB share to the local filesystem.
///
/// Attempts to mount the specified share on the server. If credentials are
/// provided, they are used for authentication. If the share is already mounted,
/// returns the existing mount path without re-mounting.
///
/// After a successful OS mount, also establishes a direct smb2 connection and
/// registers the share as an `SmbVolume` in the `VolumeManager`. This means
/// Cmdr's own file operations go through smb2 (fast), while Finder/Terminal
/// use the OS mount (compatible). If smb2 connection fails, the volume falls
/// through to a regular `LocalPosixVolume` (registered by the watcher).
///
/// The exception is in-app-only mode (`network.smbInAppOnly`, decided by
/// `smb_in_app_only::way_in`): no OS mount is made at
/// all, the `MountResult` carries the share's `smb-in-app://…` root, and a
/// refused dial is the whole answer (there is no kernel mount to fall back
/// to). The credential ladder above wraps either door unchanged.
///
/// # Arguments
/// * `server` - Server hostname or IP address
/// * `share` - Name of the share to mount
/// * `username` - Optional username for authentication (a sheet's answer, which
///   becomes the server's session credential once the mount proves it)
/// * `password` - Optional password for authentication. With neither, the mount
///   signs in as the server's session credential, else its stored password, read
///   at most once per session (`network::share_list_sign_in::mount_with_session`)
/// * `port` - SMB port (default 445)
/// * `timeout_ms` - Optional timeout in milliseconds (default: 20000)
/// * `host_name` - The name the person knows the server by (the discovery list's
///   `name`), which a saved share row is filed under. `None` files it under
///   `server`.
/// * `attempt_id` - The frontend's id that `cancel_server_connect` calls this mount
///   off by. `None` can't be called off.
///
/// ❗ A mount that went through is SAVED as a share place, with the account it
/// signed in as (`network::smb_saved_shares`, `network/DETAILS.md` § "Saved SMB shares"):
/// this is Cmdr's own mount, which is someone's intent, unlike the mounts the
/// watcher and the upgrade paths see.
///
/// # Returns
/// * `Ok(MountResult)` - Mount successful, with path to mount point
/// * `Err(MountError)` - Mount failed with specific error type
#[tauri::command]
#[specta::specta]
#[allow(
    clippy::too_many_arguments,
    reason = "Tauri command requires all parameters to be top-level"
)]
pub async fn mount_network_share(
    server: String,
    share: String,
    username: Option<String>,
    password: Option<String>,
    port: Option<u16>,
    timeout_ms: Option<u64>,
    host_name: Option<String>,
    attempt_id: Option<String>,
    app_handle: tauri::AppHandle,
) -> Result<MountResult, MountError> {
    let actual_port = port.unwrap_or(445);
    // ❗ Before the mount: a move of this server landing while the mount is out must
    // keep it from saving the old address again (`remember_mount_since`).
    let set_out = crate::network::connect_wiring::DialTicket::now();
    let (cancel, _filed) = crate::network::file_mount_attempt(attempt_id.as_deref());
    // In-app-only ("Keep SMB shares inside Cmdr only"): this connect dials the
    // direct smb2 session and makes NO system mount. The credential ladder
    // below wraps the same closure either way, so a sheet's answer, the
    // session credential, and the one stored read behave exactly as for a
    // kernel mount; only what the closure DOES differs.
    let names: Vec<&str> = std::iter::once(server.as_str()).chain(host_name.as_deref()).collect();
    let in_app_only = match crate::network::smb_in_app_only::way_in(&names, &share, actual_port) {
        WayIn::InAppOnly => true,
        WayIn::SystemMount => false,
        WayIn::SwitchedOff(scope) => return Err(MountError::DirectConnectionOff { server, share, scope }),
    };
    let mount = |credentials: Option<SmbCredentials>| {
        let (username, password) = credentials.map(|c| (c.username, c.password)).unzip();
        let server = server.clone();
        let share = share.clone();
        let cancel = cancel.clone();
        // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
        Box::pin(async move {
            if in_app_only {
                crate::network::smb_in_app_only::register_smb_volume_in_app_only(
                    &server,
                    &share,
                    username.as_deref(),
                    password.as_deref(),
                    actual_port,
                )
                .await
                .map(|(_, root)| MountResult {
                    mount_path: root,
                    already_mounted: false,
                })
            } else {
                os_mount::mount_share(server, share, username, password, actual_port, timeout_ms, &cancel).await
            }
        })
    };
    // No credentials from the frontend: the server's session credential, else its one
    // stored read (`network::share_list_sign_in`). Sent ones are a sheet's answer, which
    // becomes the session credential once the mount proves it.
    let (result, username, password) = match (username, password) {
        (Some(username), Some(password)) => {
            let offered = SmbCredentials { username, password };
            let names =
                crate::network::share_list_sign_in::mount_session_names(&server, host_name.as_deref(), actual_port);
            let result = crate::network::share_list_sign_in::mount_with_sheet_answer(offered.clone(), &names, |c| {
                mount(Some(c))
            })
            .await?;
            (result, Some(offered.username), Some(offered.password))
        }
        _ => {
            let (result, used) = crate::network::share_list_sign_in::mount_with_session(
                &app_handle,
                &server,
                host_name.as_deref(),
                actual_port,
                mount,
            )
            .await?;
            let (username, password) = used.map(|c| (c.username, c.password)).unzip();
            (result, username, password)
        }
    };

    // Try to establish a direct smb2 connection and register as SmbVolume.
    // If this fails, the FSEvents watcher will register a LocalPosixVolume
    // as fallback (slower but still functional). Someone just asked for this
    // mount, so a fallback is worth telling them about.
    //
    // In-app-only already registered its session as the mount itself: there
    // is no kernel mount for a fallback to fall back to, and dialing again
    // beside a synthetic root would only replace the volume just installed.
    if !in_app_only {
        // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
        Box::pin(register_smb_volume(
            &server,
            &share,
            &result.mount_path,
            username.as_deref(),
            password.as_deref(),
            actual_port,
            FallbackNotice::Announce,
        ))
        .await;
    }

    crate::network::smb_saved_shares::remember_mount_since(
        crate::network::smb_saved_shares::MountedShare {
            host_name: host_name.as_deref().unwrap_or(&server),
            address: &server,
            port: actual_port,
            share: &share,
            username: username.as_deref(),
            mount_path: &result.mount_path,
        },
        set_out,
    )
    .await;

    Ok(result)
}

/// Upgrades an existing OS-mounted SMB volume to use a direct smb2 connection, with
/// the credentials Cmdr stored for its share.
///
/// Called from the "Connect directly for faster access" UI action. Every answer,
/// a volume that's gone or isn't an SMB mount included:
/// `network::smb_connect_directly::UpgradeResult`.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_to_smb_volume(volume_id: String) -> UpgradeResult {
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(smb_connect_directly::connect_directly(&volume_id)).await
}

/// Whether the SMB share behind `volume_id` may use Cmdr's fast direct connection
/// (the per-share switch), or `None` when there's no SMB share behind it to ask
/// about. See `network::smb_direct_switch`.
#[tauri::command]
#[specta::specta]
pub async fn get_smb_direct_connection_enabled(volume_id: String) -> Option<bool> {
    smb_direct_switch::direct_connection_enabled_for(&volume_id).await
}

/// Switches the SMB share behind `volume_id` onto or off Cmdr's fast direct
/// connection. Off closes the share's direct connection now, whatever is running on it; on
/// only saves, and the caller runs "Connect directly". See `network::smb_direct_switch`.
#[tauri::command]
#[specta::specta]
pub async fn set_smb_direct_connection_enabled(volume_id: String, enabled: bool) -> DirectConnectionSwitch {
    smb_direct_switch::set_direct_connection_for(&volume_id, enabled).await
}

/// Lets a share connect directly again, by the names its refusal carried
/// (`MountError::DirectConnectionOff`): the offer a share kept inside Cmdr only makes when
/// it's opened while switched off. See `network::smb_direct_switch`.
#[tauri::command]
#[specta::specta]
pub async fn allow_smb_direct_connection(server: String, share: String) {
    // Saves to disk, so off the async workers.
    let _ = tokio::task::spawn_blocking(move || smb_direct_switch::allow_direct_connection(&server, &share)).await;
}

/// Where `..` in the top folder of the SMB share behind `volume_id` leads (the server
/// and its name), plus the share's own "Show “..”" choice, or `None` when no SMB
/// share is behind it. See `network::smb_share_parent`.
#[tauri::command]
#[specta::specta]
pub async fn get_smb_share_parent(volume_id: String) -> Option<ShareParent> {
    smb_share_parent::share_parent_of(&volume_id)
}

/// Saves the "Show “..”" choice for the SMB share behind `volume_id`, measured against
/// `default_show` (the `network.showShareParentRow` setting): a choice matching it
/// clears the share's override. `false` when no SMB share is behind it, and nothing
/// was saved.
#[tauri::command]
#[specta::specta]
pub async fn set_smb_share_parent_row(volume_id: String, show: bool, default_show: bool) -> bool {
    smb_share_parent::set_parent_row_of(&volume_id, show, default_show)
}

// Per-drive indexing enable/disable/rescan lives in `commands/indexing.rs` as a
// single drive-type-agnostic surface (`enable_drive_index` / `disable_drive_index`
// / `rescan_drive_index`), so the freshness UX drives any drive (local or SMB)
// through one set of commands. The SMB-specific gate + typed `DriveIndexRefusal`
// it surfaces still live in `indexing::start_indexing_for_smb`.

/// Upgrades an existing OS-mounted SMB volume using explicit credentials.
///
/// Called with what the user typed into the sign-in sheet `upgrade_to_smb_volume`
/// led to.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_to_smb_volume_with_credentials(
    volume_id: String,
    username: Option<String>,
    password: Option<String>,
    remember_in_keychain: bool,
) -> UpgradeResult {
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(smb_connect_directly::connect_directly_with_credentials(
        &volume_id,
        username,
        password,
        remember_in_keychain,
    ))
    .await
}

/// Does the system (login) keychain hold an SMB password another app (Finder) saved for
/// this volume's server? Attributes-only probe — **never triggers the consent dialog** —
/// so the frontend can decide whether to offer the "Use the password macOS saved"
/// affordance. macOS-only; returns `false` everywhere else.
#[tauri::command]
#[specta::specta]
pub async fn system_has_saved_smb_password(volume_id: String) -> Result<bool, String> {
    Ok(smb_connect_directly::system_has_saved_password(&volume_id).await)
}

/// Upgrades an OS-mounted SMB volume to a direct smb2 connection using the password
/// another app (Finder) already saved in the login keychain, so the user doesn't retype
/// it. Reading it raises the macOS consent dialog, so this is **user-initiated only**:
/// never call it at startup. Where there's no system keychain, it asks for the password.
#[tauri::command]
#[specta::specta]
pub async fn upgrade_to_smb_volume_using_saved_password(volume_id: String) -> UpgradeResult {
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(smb_connect_directly::connect_directly_with_system_saved_password(
        &volume_id,
    ))
    .await
}

/// Proof that a person's action sent the call that reads the password macOS saved (the
/// consent dialog it raises would be a surprise anywhere else). ❗ Its field is private to
/// this module, so only the commands below can mint one: a background thread, a prefetch,
/// an upgrade sweep, or a launch path has none to pass to
/// `network::system_saved_password::read_once`.
pub struct PersonAsked(());

/// The account macOS saved a password under for `host`'s server, and whether that password
/// may still be tried this run, for the share list's sign-in sheet: it pre-fills the
/// username and decides whether to offer "Use the password macOS saved". Attributes only:
/// ❌ never raises the consent dialog. `None` off macOS, or when nothing is saved.
#[tauri::command]
#[specta::specta]
pub async fn system_saved_smb_account(
    host: NetworkHost,
) -> Option<crate::network::system_saved_password::SystemSavedAccount> {
    crate::network::system_saved_password::account_for(&host).await
}

/// Lists `host`'s shares with the password macOS saved for its server, for a person who
/// opened a share list that needs a sign-in Cmdr has none of its own for, or who pressed
/// "Use the password macOS saved". Raises the consent dialog, at most once per server per
/// run. `Ok(None)`: nothing to try (none saved, denied, or already asked).
#[tauri::command]
#[specta::specta]
pub async fn list_shares_with_system_saved_password(
    host: NetworkHost,
    app_handle: tauri::AppHandle,
) -> Result<Option<ShareListResult>, ShareListError> {
    let asked = PersonAsked(());
    crate::network::share_list_sign_in::list_with_system_saved_password(&app_handle, &asked, &host).await
}

// --- Disconnect Command ---

/// Unmounts all SMB shares mounted from `host`, answering the mount paths that went.
/// Uses a 15s timeout because `statfs` on hung mounts can block indefinitely
/// and `diskutil unmount` may wait for the OS to release the mount.
///
/// ❗ Takes the whole host, because what identifies its mounts is where it dials:
/// every name it goes by (hostname, IP, the discovery name's host half), each on
/// ITS port. A display label matched nothing `statfs` says, and a name without the
/// port would take another server's mounts on the same machine.
#[tauri::command]
#[specta::specta]
pub async fn disconnect_network_host(host: NetworkHost) -> Vec<String> {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::time::Duration;

    // Drop the cached share list so a later browse re-fetches fresh shares and
    // auth mode rather than serving a stale (up to 30 s TTL) entry for a host
    // the user just disconnected from.
    smb_client::invalidate_cache(&host.id);

    let targets = crate::network::server_identity::smb_servers_of(&host);
    let in_app_ids = crate::network::smb_in_app_only::in_app_volume_ids_of(&targets);
    let unmounted = blocking_with_timeout(Duration::from_secs(15), vec![], move || {
        os_mount::unmount_smb_shares_from_host(&targets)
    })
    .await;
    // In-app-only shares of this host have no mount to unmount: their
    // sessions are dropped the remote-place way.
    for volume_id in &in_app_ids {
        crate::network::smb_in_app_only::disconnect_volume(volume_id).await;
    }
    unmounted
}

/// Whether a share from `host` is mounted, found the way [`disconnect_network_host`] finds what
/// to unmount (`os_mount::smb_mounts_from_host`: the kernel's mount table snapshot, or Windows'
/// mapped drives; neither touches a mount, so it can't stall), matched by every name the host
/// dials on its port. What a Servers row's menu asks before it offers Disconnect, so the item
/// never answers "no mounted shares". Reads no password. Off the main thread under the 2 s read
/// tier: Windows' drive table refreshes from the OS when its cache is stale.
#[tauri::command]
#[specta::specta]
pub async fn smb_host_has_mounts(host: NetworkHost) -> bool {
    use cmdr_fs::deadline::blocking_with_timeout;
    use std::time::Duration;

    let targets = crate::network::server_identity::smb_servers_of(&host);
    // An in-app-only share counts as connected too: the row's Disconnect
    // must not vanish for a host whose shares were never system-mounted.
    let in_app_connected = !crate::network::smb_in_app_only::in_app_volume_ids_of(&targets).is_empty();
    blocking_with_timeout(Duration::from_secs(2), in_app_connected, move || {
        in_app_connected || !os_mount::smb_mounts_from_host(&targets).is_empty()
    })
    .await
}

/// Disconnects a single SMB volume by tearing down its OS mount.
///
/// Thin delegate to [`crate::file_system::volume::eject::disconnect_smb`]; the
/// typed `EjectError` IS the wire type, so it crosses unchanged. Called by the
/// "Disconnect" button in the pane's reconnect view and the gave-up
/// `VolumeUnreachableBanner`.
#[tauri::command]
#[specta::specta]
pub async fn disconnect_smb_volume(volume_id: String) -> Result<(), crate::file_system::volume::eject::EjectError> {
    crate::file_system::volume::eject::disconnect_smb(&volume_id).await
}

// --- Manual Server Commands ---

use crate::network::manual_servers::{self, ManualConnectResult};

/// Connects to a manually-specified server: parses, checks reachability, persists, and injects.
///
/// `name` is the Add form's Name field; `None` or empty leaves the server unnamed, so
/// the UI calls it by its address. `username` is the account the person means to sign
/// in as (else the one an `smb://user@host` address names): it prefills the first
/// sign-in, and a host with one is never listed as guest.
///
/// `check_reachability: false` is the sheet's "Add anyway", offered only after a check
/// answered `Unreachable`: it saves without contact, like an approved Ask Cmdr card
/// (`awaitingFirstConnect`: no probe, no discovery entry, no share listing until the
/// user connects). An address that doesn't parse is refused either way.
#[tauri::command]
#[specta::specta]
pub async fn connect_to_server(
    address: String,
    name: Option<String>,
    username: Option<String>,
    check_reachability: bool,
    app_handle: tauri::AppHandle,
) -> Result<ManualConnectResult, manual_servers::AddServerError> {
    let details = manual_servers::HostEdit {
        name: name.unwrap_or_default(),
        username,
    };
    let reachability = if check_reachability {
        manual_servers::Reachability::Check
    } else {
        manual_servers::Reachability::Skip
    };
    manual_servers::add_manual_server(&address, &details, reachability, &app_handle).await
}

/// Sets the account the SMB server `host` is used with: "Sign in as…" in its share
/// list, or `None` for guest. The same preference a typed username is, so the listing
/// stops trying guest and signs in as it. Answers whether the store could be written.
///
/// ❗ Saved at the address the host is dialed at (`dialable_server_of`: its hostname or
/// IP, on its port), ❌ never its name: a discovered host's name is its Bonjour display
/// name (`SMB Test (Auth)`), which no dial can reach. An unresolved host saves nothing.
#[tauri::command]
#[specta::specta]
pub fn set_smb_account_preference(host: NetworkHost, username: Option<String>, app_handle: tauri::AppHandle) -> bool {
    let Some(server) = manual_servers::dialable_server_of(&host) else {
        log::warn!(
            target: "network::manual_servers",
            "Not saving an account for {:?}: discovery hasn't resolved its address",
            cmdr_fs::log_private::LogPrivate::host(&host.name)
        );
        return false;
    };
    let set = manual_servers::set_account(&server, username.as_deref(), &app_handle);
    if set {
        crate::volume_broadcast::emit_volumes_changed();
    }
    set
}

/// The user took a network action: opened the Servers view, "Connect to server…", or
/// upgraded a mounted share to direct smb2. Brings back the manual servers (a
/// toggle-off cleared them) and runs the existing-SMB-mount upgrade pass: if macOS
/// auto-remounted shares at login, this is the first moment we can open direct smb2
/// connections to them (TCP to a private IP gates on the Local Network permission).
///
/// Starts no browse of its own: the Servers view holds one while it's on screen
/// (`set_servers_view_shown`), and the upgrade pass holds one while it resolves.
#[tauri::command]
#[specta::specta]
pub fn note_network_action(app_handle: tauri::AppHandle) {
    manual_servers::load_manual_servers(&app_handle);
    crate::file_system::upgrade_existing_smb_mounts();

    #[cfg(feature = "smb-e2e")]
    crate::network::virtual_smb_hosts::setup_virtual_smb_hosts(&app_handle);
}

/// The Servers view (a pane on the network volume) is on screen, or no longer is.
/// While it is, the mDNS browse runs, so hosts arriving and leaving show live;
/// `discovery_gate` stops it once nothing else needs it either.
///
/// The frontend sends its whole truth each time (any view shown at all), so a
/// repeat is harmless and a reloaded page corrects whatever the last one left.
#[tauri::command]
#[specta::specta]
pub fn set_servers_view_shown(shown: bool) {
    use crate::ignore_poison::IgnorePoison;
    use crate::network::discovery_gate::{self, DiscoveryLease};
    use std::sync::Mutex;

    static VIEW_LEASE: Mutex<Option<DiscoveryLease>> = Mutex::new(None);
    let mut lease = VIEW_LEASE.lock_ignore_poison();
    match (shown, lease.is_some()) {
        (true, false) => *lease = Some(discovery_gate::hold()),
        (false, true) => *lease = None,
        _ => {}
    }
}

/// Live-apply the `network.enabled` toggle. When `false`, stops mDNS and clears the discovered
/// host list (frontend store empties via emitted `network-host-lost` events). When `true`, the
/// browse resumes if the Servers view is holding it.
#[tauri::command]
#[specta::specta]
pub fn set_network_enabled(enabled: bool, app_handle: tauri::AppHandle) {
    crate::network::set_network_enabled_flag(enabled);
    if !enabled {
        crate::network::clear_discovered_hosts(&app_handle);
    }
}
