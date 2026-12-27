//! Dialing a place the user saved: one flight per place, then the per-protocol dial.

use cmdr_fs::volume::VolumeId;
use cmdr_saved_servers::SavedPlaceDial;
use std::sync::LazyLock;

use cmdr_sftp::SftpConnectionParams;
use cmdr_sftp::auth::SignInWith;
use tokio_util::sync::CancellationToken;

use super::saved::{SavedEntry, saved_by_id};
use super::{
    SavedPlaceRefusal, ServerConnectOutcome, outcome_from_nfs, outcome_from_s3, outcome_from_sftp, outcome_from_webdav,
};
use cmdr_network::dial_flights::{DialFlights, Share};
use cmdr_network::one_shot_credentials::SecretOffer;
use cmdr_network::{nfs_volume_wiring, s3_volume_wiring, sftp_volume_wiring, smb_saved_shares, webdav_volume_wiring};
use cmdr_saved_servers::webdav_params;

/// The saved-place dials out right now, by place.
static SAVED_PLACE_DIALS: LazyLock<DialFlights<SavedPlaceDial>> = LazyLock::new(DialFlights::new);

/// Dials the saved place `volume_id`, joining a dial already out when it may.
///
/// A caller holding nothing but stored credentials shares a dial already out; one
/// carrying a typed secret or account dials its own, after it. `attempt_id` calls off
/// only this caller ([`cancel_connect`]), as does dropping the future; the dial itself
/// stops once nobody waits on it.
pub(crate) async fn connect_saved_place(
    volume_id: &VolumeId,
    attempt_id: &str,
    secret: Option<SecretOffer>,
    username: Option<String>,
) -> SavedPlaceDial {
    sign_in_to_saved_place(volume_id, attempt_id, secret, username, None).await
}

/// [`connect_saved_place`], answering a sign-in sheet. `ssh` is what the person picked on
/// an SFTP place's sheet, which no other protocol has.
pub(crate) async fn sign_in_to_saved_place(
    volume_id: &VolumeId,
    attempt_id: &str,
    secret: Option<SecretOffer>,
    username: Option<String>,
    ssh: Option<SignInWith>,
) -> SavedPlaceDial {
    let share = if secret.is_none() && username.is_none() && ssh.is_none() {
        Share::Plain
    } else {
        Share::Never
    };
    let place = volume_id.clone();
    let dial = move |call_off: CancellationToken| dial_saved_place(place, secret, username, ssh, call_off);
    SAVED_PLACE_DIALS
        .dial(
            tauri::async_runtime::handle().inner().clone(),
            volume_id.as_str(),
            attempt_id,
            share,
            dial,
        )
        .await
        .unwrap_or(Ok(ServerConnectOutcome::Cancelled))
}

/// Calls off the connect running under `attempt_id`, whichever protocol owns it,
/// answering whether one was.
///
/// A saved place's caller waits on a shared dial under its own id, which only the
/// flight knows; the backends only ever see the flight's. Each backend holds its OWN
/// attempt table, so this asks every one; an id nobody holds answers `false`, which a
/// cancel racing a finished connect legitimately does.
pub(crate) fn cancel_connect(attempt_id: &str) -> bool {
    SAVED_PLACE_DIALS.cancel(attempt_id) || cancel_backend_attempts(attempt_id)
}

/// Asks every backend's attempt table (and the two SMB dials no table files) to
/// call off `attempt_id`.
fn cancel_backend_attempts(attempt_id: &str) -> bool {
    let sftp = sftp_volume_wiring::cancel_connect(attempt_id);
    let webdav = webdav_volume_wiring::cancel_connect(attempt_id);
    let s3 = s3_volume_wiring::cancel_connect(attempt_id);
    let nfs = nfs_volume_wiring::cancel_connect(attempt_id);
    let smb = smb_saved_shares::cancel_connect(attempt_id);
    let smb_share_list_mount = cmdr_network::cancel_mount(attempt_id);
    // The sheet's "Eject and save" runs under the same kind of id, and its Cancel is this one.
    let eject_and_save = crate::server_move::smb::cancel_eject_and_save(attempt_id);
    sftp || webdav || s3 || nfs || smb || smb_share_list_mount || eject_and_save
}

/// One dial of a saved place, under an attempt id of its own: callers come and go,
/// and only the flight calls this off ([`DialFlights`]).
async fn dial_saved_place(
    volume_id: VolumeId,
    secret: Option<SecretOffer>,
    username: Option<String>,
    ssh: Option<SignInWith>,
    call_off: CancellationToken,
) -> SavedPlaceDial {
    let attempt_id = format!("saved-place-dial-{}", uuid::Uuid::new_v4());
    let dial = dial_saved_place_now(volume_id, &attempt_id, secret, username, ssh);
    tokio::pin!(dial);
    let outcome = tokio::select! {
        biased;
        outcome = &mut dial => outcome,
        () = call_off.cancelled() => {
            // ❗ Marked ahead as well as cancelled: an SFTP or S3 dial reads the
            // Keychain before it files its attempt, and a plain cancel would miss it.
            cmdr_network::connect_wiring::call_off_early(&attempt_id);
            cancel_backend_attempts(&attempt_id);
            // A cancel comes back FROM the dial, so it lands as `Cancelled` and
            // registers nothing.
            dial.await
        }
    };
    cmdr_network::connect_wiring::forget_call_off(&attempt_id);
    outcome
}

/// The dial itself, by the saved entry's protocol.
async fn dial_saved_place_now(
    volume_id: VolumeId,
    attempt_id: &str,
    secret: Option<SecretOffer>,
    username: Option<String>,
    ssh: Option<SignInWith>,
) -> SavedPlaceDial {
    if crate::volume_registry::get_volume_manager().get(&volume_id).is_some() {
        return Err(SavedPlaceRefusal::AlreadyConnected { volume_id });
    }
    // ❗ Before the store read: a move landing between the read and the dial's
    // landing must still refuse it, or a dial to the old address (a host-key
    // approval answered after the move) saves it again (`connect_wiring::DialTicket`).
    let set_out = cmdr_network::connect_wiring::DialTicket::now();
    let Some(saved) = saved_by_id(&volume_id) else {
        return Err(SavedPlaceRefusal::NoSuchServer { volume_id });
    };
    Ok(match saved {
        SavedEntry::Sftp(entry) => {
            let mut params = SftpConnectionParams::new(&entry.host, entry.port, &entry.username, entry.remote_root);
            params.key_file = entry.key_file.map(std::path::PathBuf::from);
            params.use_agent = entry.use_agent;
            params.auto_reconnect = entry.auto_reconnect;
            outcome_from_sftp(
                sftp_volume_wiring::connect_and_register_since(
                    crate::network_host::network(),
                    &entry.display_name,
                    entry.start_folder,
                    params,
                    cmdr_network::connect_wiring::DialAttempt {
                        id: attempt_id,
                        set_out,
                    },
                    secret,
                    ssh,
                )
                .await,
            )
        }
        SavedEntry::Webdav(entry) => {
            let Some(mut params) = webdav_params(&entry.url, &entry.username, &entry.remote_root) else {
                return Ok(ServerConnectOutcome::InvalidUrl);
            };
            params.auto_reconnect = entry.auto_reconnect;
            outcome_from_webdav(
                webdav_volume_wiring::connect_and_register_since(
                    crate::network_host::network(),
                    set_out,
                    &entry.display_name,
                    entry.start_folder,
                    params,
                    attempt_id,
                    secret,
                )
                .await,
            )
        }
        SavedEntry::S3(entry) => outcome_from_s3(
            s3_volume_wiring::connect_and_register_since(
                crate::network_host::network(),
                set_out, // Nothing typed: the account keeps the name it has.
                "",
                entry,
                attempt_id,
                secret,
            )
            .await,
        ),
        SavedEntry::Nfs(entry) => outcome_from_nfs(
            nfs_volume_wiring::connect_and_register_since(
                crate::network_host::network(),
                set_out,
                "",
                entry,
                attempt_id,
            )
            .await,
        ),
        // A saved SMB share: mounted as its account, then connected the usual way.
        SavedEntry::Smb(row) => {
            smb_saved_shares::connect_saved_share(
                crate::network_host::network(),
                row,
                set_out,
                attempt_id,
                secret,
                username,
            )
            .await
        }
    })
}
