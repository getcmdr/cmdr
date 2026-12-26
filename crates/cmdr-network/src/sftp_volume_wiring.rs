//! SFTP volume wiring: turns "the user asked for this server" into a registered
//! `SftpVolume`.
//!
//! ❗ **A backend never registers itself.** This module knows both the backend
//! and the volume registry, and neither of those knows this module — the same
//! shape `mtp::volume_wiring` and `crate::smb_upgrade` take. The rule and its
//! rationale: `crates/cmdr-network/DETAILS.md` § "Backends never register themselves".
//!
//! The commands above this (`commands/sftp.rs`) are pass-throughs; the flow lives
//! here, because a connect is three things happening in one order: dial, register
//! (retiring any predecessor), and remember the server for next time.

use crate::from_app::FromApp;
use crate::live_volumes::LiveVolumes;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_volumes::VolumeManager;
use std::path::Path;
use std::sync::Arc;

use cmdr_fs::volume::{Volume, VolumeId};
use cmdr_sftp::auth::{SignInRefusal, SignInRound, SignInWith, UnattendedReconnect};
use cmdr_sftp::volume::{HostKeyApproval, SignInAnswer};
use cmdr_sftp::{SftpConnectError, SftpConnectOutcome, SftpConnectionParams, SftpVolume};

use super::connect_wiring::{self, AttemptTable};
use super::live_server_edit::{self, ConnectedPlace, PlaceEdit};
use super::one_shot_credentials::{self, SecretOffer};
use super::sftp_known_servers::{self, KnownSftpServer};
use cmdr_saved_servers::server_fields::{self, SavedServerOutcome};

/// What a connect attempt produced, in the terms a sign-in UI branches on.
///
/// ❗ Every outcome is a variant, including the ones that look like failures.
/// The frontend has to tell "the key needs approving" from "the password is
/// wrong" from "nothing was ever offered", and ❌ none of those may be recovered
/// from a message.
pub enum SftpConnection {
    /// A live volume, registered under `volume_id`.
    Connected {
        /// The id every listing, tab, and index entry is filed under.
        volume_id: VolumeId,
    },
    /// The server's host key needs a human. ❗ No session is held across the
    /// prompt: this dial has already been dropped.
    NeedsHostKeyApproval(cmdr_sftp::transport::HostKeyPrompt),
    /// The key is explicitly revoked in `~/.ssh/known_hosts`. ❌ Not approvable:
    /// a revocation says the key is known to be compromised.
    HostKeyRevoked {
        /// The SSH key-type name the server presented.
        algorithm: String,
        /// Its OpenSSH `SHA256:…` fingerprint.
        fingerprint: String,
    },
    /// The server didn't let us in: what it takes, and why not. ❗ Retrying with the
    /// same secret can lock the account, so only a person moves this forward.
    SignInRefused(SignInRefusal),
    /// The handshake didn't finish inside the connect budget.
    TimedOut,
    /// No route, refused, DNS, or the SFTP subsystem itself declining.
    Unreachable,
    /// The user called it off, or the server moved to a new address while the
    /// dial was out. ❗ Nothing was registered, remembered, or stored, so there is
    /// nothing to report and nothing to retry.
    Cancelled,
}

// ============================================================================
// Calling a connect off
// ============================================================================

/// The connect attempts a user could still call off, and the guard that empties
/// the table. The mechanism, and why each backend holds its OWN table:
/// `connect_wiring.rs`.
static ATTEMPTS: AttemptTable = AttemptTable::new("an sftp");

/// Calls off the connect filed under `attempt_id`, answering whether one was
/// running. An id nobody is holding is a plain `false`.
pub fn cancel_connect(attempt_id: &str) -> bool {
    ATTEMPTS.cancel(attempt_id)
}

/// Calls off every connect dialing `place`, for a move that took it to a new
/// address (`server_move.rs`). Answers how many were running.
pub fn cancel_dials_to(place: &VolumeId) -> usize {
    ATTEMPTS.cancel_dials_to(place)
}

/// The attempt table itself, for a cell that dials nothing but needs an attempt
/// filed the way a connect files one.
#[cfg(any(test, feature = "testing"))]
pub fn attempts() -> &'static AttemptTable {
    &ATTEMPTS
}

/// Dials `params`, and on success registers the volume and remembers the server.
///
/// `attempt_id` is the caller's own name for this attempt, and what
/// [`cancel_connect`] needs to call it off. ❗ A cancelled connect leaves
/// nothing behind: no volume, no saved server, no secret.
///
/// `secret` is what a sign-in sheet just collected, and `None` is every dial
/// that isn't answering one (the dial then reads the store, as it always has).
/// ❗ `remember: false` runs the dial against a store wrapper that answers this
/// one account from memory and forgets it when the attempt ends, so ❌ no secret
/// reaches the Keychain and none is held by the volume:
/// `one_shot_credentials.rs`.
///
/// ❗ Every dial goes through `cmdr_sftp::connect_sftp_volume`, and a connect the
/// caller walks away from leaves the far end nothing: the SFTP hello's teardown
/// runs from a guard's `Drop` rather than from anyone's `await`. Calling one OFF
/// goes through the token instead, which stops the dial where it stands in every
/// phase and is what makes it answer `Cancelled`.
/// `crates/cmdr-sftp/DETAILS.md` § "2. An abandoned `Sftp::new`" has the terms.
///
/// `with` is what a person picked in the sign-in sheet, and all this dial offers. ❗ The
/// pick is saved only by a dial that connected, like everything else here.
///
/// `display_name` and `start_folder` aren't connection params: they travel
/// beside `params` into the saved entry, which a connect rebuilds whole. ❗ So a
/// caller that doesn't set them passes the SAVED values, or a connect would wipe
/// what an edit stored. A start folder the root no longer holds is dropped here
/// rather than saved. The volume is named by the label
/// (`server_fields::server_label`), so an unnamed server's tab and switcher
/// row both read `username@host`.
pub async fn connect_and_register(
    app: &FromApp,
    display_name: &str,
    start_folder: Option<String>,
    params: SftpConnectionParams,
    attempt_id: &str,
    secret: Option<SecretOffer>,
    with: Option<SignInWith>,
) -> SftpConnection {
    connect_and_register_since(
        app,
        display_name,
        start_folder,
        params,
        connect_wiring::DialAttempt {
            id: attempt_id,
            set_out: connect_wiring::DialTicket::now(),
        },
        secret,
        with,
    )
    .await
}

/// [`connect_and_register`] for a dial whose target was read from the store
/// at `set_out`, taken BEFORE that read (`connect_wiring::DialTicket`).
pub async fn connect_and_register_since(
    app: &FromApp,
    display_name: &str,
    start_folder: Option<String>,
    params: SftpConnectionParams,
    attempt: connect_wiring::DialAttempt<'_>,
    secret: Option<SecretOffer>,
    with: Option<SignInWith>,
) -> SftpConnection {
    let round = with.map(|with| round_of(with, secret.as_ref()));
    let attended = round.is_some();
    let volume_id = cmdr_fs::volume::sftp_volume_id(&params.host, params.port, &params.username);
    let start_folder = server_fields::sftp_start_folder_for_root(&params.remote_root.to_string_lossy(), start_folder);
    let (host, offer) =
        one_shot_credentials::host_for_dial(app, &params.credential_service(), &params.username, secret).await;
    let (cancel, attempt) = ATTEMPTS.register_dialing(attempt.id, vec![volume_id.clone()], attempt.set_out);
    let label = server_fields::server_label(display_name, &params.username, &params.host);
    let outcome =
        cmdr_sftp::volume::sign_in_to_sftp_volume(&label, &volume_id, params.clone(), round, host, cancel).await;

    let volume = match outcome {
        Ok(SftpConnectOutcome::Connected(volume)) => volume,
        Ok(SftpConnectOutcome::NeedsHostKeyApproval(prompt)) => return SftpConnection::NeedsHostKeyApproval(prompt),
        Err(e) => return failed(e),
    };
    // The server moved while this dial was out: remembering it here would save
    // the old address again, beside the moved entry (`connect_wiring.rs`).
    let Some(_landing) = attempt.land().await else {
        connect_wiring::let_go(Arc::new(volume)).await;
        return SftpConnection::Cancelled;
    };
    // Only now: a secret filed before the dial outlived a cancelled or refused one. ❗ And
    // a sign-in the agent answered proved nothing about the passphrase typed beside it.
    if !attended || volume.auth_rung().took_a_secret() {
        offer.went_through().await;
    }
    // The dial's own params, plus the key a person picked for it.
    let params = volume.redial_params();

    connect_wiring::install_retiring_incumbent(&app.live, &volume_id, Arc::new(volume)).await;
    sftp_known_servers::remember(KnownSftpServer {
        host: params.host.clone(),
        port: params.port,
        username: params.username.clone(),
        display_name: display_name.to_string(),
        remote_root: params.remote_root.to_string_lossy().to_string(),
        start_folder,
        key_file: params.key_file.as_ref().map(|p| p.to_string_lossy().to_string()),
        use_agent: params.use_agent,
        auto_reconnect: params.auto_reconnect,
        // A first connect pins the new place; `remember` carries the stored value
        // across for a server that is already saved, so a reconnect can't re-pin
        // one the user unpinned.
        pinned: true,
        last_connected_at: cmdr_fs::timestamps::now_rfc3339(),
    });
    log::info!(target: "volume", "registered SFTP volume {volume_id}");
    SftpConnection::Connected { volume_id }
}

/// One round of the sheet, for the crate: the pick, and the secret typed beside it.
fn round_of(with: SignInWith, secret: Option<&SecretOffer>) -> SignInRound {
    SignInRound {
        with,
        typed_secret: secret.map(|offer| offer.secret.clone()),
    }
}

/// How a sign-in on a registered volume ended.
pub struct SftpSignIn {
    /// The dial's answer, in the same terms a first connect gives.
    pub connection: SftpConnection,
    /// The Remember box was on and the secret store wouldn't keep the secret. The
    /// connection stands.
    pub remember_refused: bool,
}

/// Signs back in on the registered volume `volume_id` with what a person picked in the
/// sheet, ❌ never registering a second one.
///
/// Cancelable under `attempt_id`, like a first connect. ❗ A picked key is saved on the
/// server only once it connected; a cancelled or refused round leaves the saved entry,
/// the volume, and the secret store as they were.
pub async fn sign_in(
    volumes: &VolumeManager,
    volume_id: &str,
    with: SignInWith,
    secret: Option<SecretOffer>,
    attempt_id: &str,
) -> SftpSignIn {
    let ended = |connection| SftpSignIn {
        connection,
        remember_refused: false,
    };
    let Some(volume) = volumes.get(volume_id) else {
        return ended(SftpConnection::Unreachable);
    };
    let Some(sftp) = volume.as_any().downcast_ref::<SftpVolume>() else {
        return ended(SftpConnection::Unreachable);
    };
    let picked_a_key = matches!(with, SignInWith::Agent | SignInWith::KeyFile { .. });
    let remember = secret.as_ref().is_some_and(|offer| offer.remember);
    let round = round_of(with, secret.as_ref());
    let volume_id = sftp.volume_id().clone();
    let (cancel, _attempt) =
        ATTEMPTS.register_dialing(attempt_id, vec![volume_id.clone()], connect_wiring::DialTicket::now());
    let signed_in = match sftp.sign_in(round, remember, cancel).await {
        Ok(SignInAnswer::SignedIn(signed_in)) => signed_in,
        Ok(SignInAnswer::NeedsHostKeyApproval(prompt)) => {
            return ended(SftpConnection::NeedsHostKeyApproval(prompt));
        }
        Err(e) => return ended(failed(e)),
    };
    if picked_a_key {
        let params = sftp.redial_params();
        let key_file = params.key_file.as_ref().map(|p| p.to_string_lossy().to_string());
        sftp_known_servers::set_keys(&params.host, params.port, &params.username, key_file, params.use_agent);
    }
    SftpSignIn {
        connection: SftpConnection::Connected { volume_id },
        remember_refused: signed_in.remember_refused,
    }
}

/// The typed connect errors, widened into the outcome the frontend branches on.
///
/// The diagnostic string stays in the log: ❌ no backend prose reaches a user,
/// and the frontend's own copy is what a person reads.
fn failed(error: SftpConnectError) -> SftpConnection {
    match error {
        SftpConnectError::HostKeyRevoked { algorithm, fingerprint } => {
            SftpConnection::HostKeyRevoked { algorithm, fingerprint }
        }
        SftpConnectError::SignInRefused(refusal) => SftpConnection::SignInRefused(refusal),
        SftpConnectError::TimedOut => SftpConnection::TimedOut,
        SftpConnectError::Cancelled => SftpConnection::Cancelled,
        SftpConnectError::Unreachable(what) | SftpConnectError::Transport(what) => {
            log::info!(target: "volume", "an sftp connection didn't come up: {what}");
            SftpConnection::Unreachable
        }
    }
}

/// Saves a server without dialing it: an edit, or an add that doesn't connect.
///
/// ❗ The saved entry is the durable copy and a CONNECTED place holds a live one,
/// so an edit moves both, with no redial: the label and the root through an
/// instance sharing the session, the "reconnect automatically" switch at once,
/// and the key file and agent switch for the next unattended redial. The live
/// session confirms a moved root or start folder first, and ❗ a refusal moves
/// NOTHING, the store included. The order and the refusals: `live_server_edit.rs`.
pub async fn save_without_connecting(live: &LiveVolumes, server: KnownSftpServer) -> SavedServerOutcome {
    let Ok(start_folder) =
        server_fields::sftp_start_folder_under_root(&server.remote_root, server.start_folder.as_deref())
    else {
        return SavedServerOutcome::StartFolderOutsideRoot;
    };
    let server = KnownSftpServer { start_folder, ..server };
    let volume_id = cmdr_fs::volume::sftp_volume_id(&server.host, server.port, &server.username);
    // Typed rather than a guess at the id's shape, the same way `disconnect` asks.
    let Some(connected) = live
        .registry
        .get(&volume_id)
        .filter(|volume| volume.as_any().is::<SftpVolume>())
    else {
        // Not connected: the store is the only copy, and the next connect dials it.
        sftp_known_servers::remember(server);
        return SavedServerOutcome::Saved;
    };
    let sftp = connected
        .as_any()
        .downcast_ref::<SftpVolume>()
        .expect("filtered to an SftpVolume above");
    let place = ConnectedPlace {
        volume_id,
        live: Arc::clone(&connected),
        app_prefix: cmdr_fs::volume::sftp_app_root(&server.host, server.port, &server.username),
        saved_start_folder: sftp_known_servers::find(&server.host, server.port, &server.username)
            .and_then(|saved| saved.start_folder),
        home: sftp.home_folder().map(str::to_string),
    };
    let label = server.label();
    let edit = PlaceEdit {
        label: &label,
        remote_root: &server.remote_root,
        start_folder: server.start_folder.as_deref(),
    };
    let accepted = match live_server_edit::check(
        &place,
        &edit,
        |name: &str, root: &Path| Arc::new(sftp.sharing_connection(name, root)) as Arc<dyn Volume>,
        live_server_edit::CHECK_BUDGET,
    )
    .await
    {
        Ok(accepted) => accepted,
        Err(refusal) => return refusal,
    };
    sftp.set_auto_reconnect(server.auto_reconnect);
    sftp.set_redial_params(
        Path::new(&server.remote_root),
        server
            .key_file
            .as_deref()
            .map(|key| cmdr_fs::native_text::os_path(key).to_path_buf()),
        server.use_agent,
    );
    sftp_known_servers::remember(server);
    accepted.install(live);
    SavedServerOutcome::Saved
}

/// Moves the "reconnect automatically" switch on a saved server: the store, and
/// the live volume's copy when one is connected, so it takes effect now rather
/// than on the next connect. Answers whether a saved entry was there.
///
/// ❗ The row menu's narrow twin of [`save_without_connecting`], which moves the
/// same two copies as part of a whole edit. Store first: with no saved entry
/// there's nothing to switch, and a live volume nobody saved keeps what its
/// connect gave it.
pub fn apply_auto_reconnect(volumes: &VolumeManager, host: &str, port: u16, username: &str, on: bool) -> bool {
    if !sftp_known_servers::set_auto_reconnect(host, port, username, on) {
        return false;
    }
    let volume_id = cmdr_fs::volume::sftp_volume_id(host, port, username);
    if let Some(live) = volumes.get(&volume_id)
        && let Some(sftp) = live.as_any().downcast_ref::<SftpVolume>()
    {
        sftp.set_auto_reconnect(on);
    }
    true
}

/// The secret-store service for a server's accounts (the account is the scope),
/// built by the crate's own `credential_service` so what a writer files is
/// exactly what a dial reads.
pub fn credential_service(host: &str, port: u16) -> String {
    SftpConnectionParams::new(host, port, "", "/").credential_service()
}

/// Whether an unattended reconnect can actually happen for a mounted volume.
///
/// `None` when nothing SFTP is registered under that id, which is the honest
/// answer: the rung is a fact about a live session, and there is no session to
/// have one.
pub async fn unattended_reconnect(volumes: &VolumeManager, volume_id: &str) -> Option<UnattendedReconnect> {
    let volume = volumes.get(volume_id)?;
    let sftp = volume.as_any().downcast_ref::<SftpVolume>()?;
    Some(sftp.unattended_reconnect().await)
}

/// Records a host key a human approved, ❗ only if the server still presents it.
///
/// Pure delegation to `cmdr_sftp::volume::approve_host_key`, which is where the
/// re-check lives; this exists so the command layer stays a pass-through.
pub async fn approve_host_key(
    volume_host: &VolumeHost,
    host: &str,
    port: u16,
    algorithm: &str,
    fingerprint: &str,
) -> Result<HostKeyApproval, SftpConnectError> {
    cmdr_sftp::volume::approve_host_key(volume_host, host, port, algorithm, fingerprint).await
}

/// The account's home folder on `volume`'s server, as it said when `volume` connected.
/// `None` for a volume that isn't SFTP, too.
pub(crate) fn home_folder(volume: &dyn Volume) -> Option<String> {
    let sftp = volume.as_any().downcast_ref::<SftpVolume>()?;
    sftp.home_folder().map(str::to_string)
}

/// Drops an SFTP volume's session and takes it out of the registry.
///
/// Answers whether there was one to disconnect. ❗ Dropping the session IS the
/// clean shutdown: `SftpVolume::disconnect` takes it out of its lock and lets it
/// go, and ❌ there is no `Sftp::close()` anywhere, because it hangs forever over
/// a `russh` channel.
pub async fn disconnect(live: &LiveVolumes, volume_id: &str) -> bool {
    let Some(volume) = live.registry.get(volume_id) else {
        return false;
    };
    // Typed rather than a guess at the id's shape: only an `SftpVolume` has a
    // session to drop, and asking the value itself is what makes "is this an SFTP
    // volume?" a fact instead of a string match.
    let Some(sftp) = volume.as_any().downcast_ref::<SftpVolume>() else {
        return false;
    };
    sftp.disconnect().await;
    live.registry.unregister(volume_id);
    live.news.volumes_changed();
    log::info!(target: "volume", "disconnected SFTP volume {volume_id}");
    true
}

#[cfg(test)]
#[path = "sftp_volume_wiring_test.rs"]
mod sftp_volume_wiring_test;
