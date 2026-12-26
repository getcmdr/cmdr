//! What the tools need of the saved servers and shares, answered by `network` and `saved_servers`.

use futures_util::future::FutureExt;
use tauri::{AppHandle, Runtime};
use tauri_specta::Event as _;

use crate::events::network_mapping::VolumeReconnectRequested;
use crate::network::manual_servers::{self, Reachability};
use crate::network::smb_connect_directly::{DirectConnectionOff, UpgradeResult, connect_directly_unless_switched_off};
use crate::network::smb_connect_failure::CredentialsNeededReason;
use crate::network::{known_shares, server_places, ssh_config};
use cmdr_tools::from_app::{AddedServer, DirectConnection, SavedShare, Servers, WhyCredentials};

pub(super) fn answers<R: Runtime>(app: &AppHandle<R>) -> Servers {
    let (add, remove, label, saved, reconnect) = (app.clone(), app.clone(), app.clone(), app.clone(), app.clone());
    Servers {
        add: Box::new(move |address| {
            let app = add.clone();
            async move {
                manual_servers::add_manual_server(
                    &address,
                    &Default::default(),
                    Reachability::Check,
                    crate::config::resolved_app_data_dir(&app).ok().as_deref(),
                    &crate::events::network_mapping::TauriNetworkEvents::new(app.clone()),
                )
                .await
                .map(|result| AddedServer {
                    id: result.host.id,
                    name: result.host.name,
                })
                .map_err(|e| e.to_string())
            }
            .boxed()
        }),
        remove: Box::new(move |host_id| {
            manual_servers::remove_manual_server(
                host_id,
                crate::config::resolved_app_data_dir(&remove).ok().as_deref(),
                &crate::events::network_mapping::TauriNetworkEvents::new(remove.clone()),
            )
        }),
        label: Box::new(move |host_id| {
            manual_servers::manual_server_label(host_id, crate::config::resolved_app_data_dir(&label).ok().as_deref())
        }),
        saved: Box::new(move || crate::suggested_ops::saved_servers_now(&saved)),
        shares: || {
            known_shares::saved_shares()
                .into_iter()
                .map(|row| SavedShare {
                    volume_id: known_shares::place_id(&row),
                    share_name: row.share_name,
                    last_connected_at: row.last_connected_at,
                })
                .collect()
        },
        last_connected_at: |volume_id| known_shares::share_by_volume_id(volume_id).map(|row| row.last_connected_at),
        connect_directly: |volume_id| async move { connect_directly(&volume_id).await }.boxed(),
        ssh_hosts: || ssh_config::ssh_hosts_now().boxed(),
        dial: |ask| {
            async move {
                crate::saved_servers::connect_saved_place(ask.volume_id.as_str(), &ask.attempt_id, None, None).await
            }
            .boxed()
        },
        landing: server_places::landing_of,
        connection_news: crate::volume_registry::connection_news,
        ask_to_reconnect: Box::new(move |volume_id| {
            let event = VolumeReconnectRequested {
                volume_id: volume_id.to_string(),
            };
            if let Err(e) = event.emit(&reconnect) {
                log::warn!(target: "agent::tools", "connect_volume couldn't ask the frontend to reconnect {volume_id}: {e}");
            }
        }),
        nfs_identity: crate::saved_servers::nfs_places::this_mac_identity,
    }
}

/// The upgrade takes no `AppHandle`, so it can't start mDNS: a login saved under a host name needs mDNS already
/// running, which the tool's answer says.
async fn connect_directly(volume_id: &str) -> DirectConnection {
    let answer = match connect_directly_unless_switched_off(volume_id).await {
        Ok(answer) => answer,
        Err(DirectConnectionOff) => return DirectConnection::SwitchedOff,
    };
    match answer {
        UpgradeResult::SwitchedOff => DirectConnection::SwitchedOff,
        UpgradeResult::Success => DirectConnection::Direct,
        UpgradeResult::CredentialsNeeded {
            server,
            share,
            display_name,
            reason,
            ..
        } => DirectConnection::NeedsCredentials {
            server: if display_name.is_empty() { server } else { display_name },
            share,
            why: match reason {
                CredentialsNeededReason::NoCredential => WhyCredentials::NoneSaved,
                CredentialsNeededReason::CredentialRejected => WhyCredentials::Rejected,
                CredentialsNeededReason::AccountNotPermitted => WhyCredentials::AccountNotPermitted,
            },
        },
        UpgradeResult::NetworkError { reason, display_name } => DirectConnection::Unreachable {
            server: display_name,
            reason: format!("{reason:?}"),
        },
        UpgradeResult::VolumeGone => DirectConnection::VolumeGone,
        UpgradeResult::MountNotResponding => DirectConnection::MountNotResponding,
        UpgradeResult::NotSmbMount => DirectConnection::NotSmbMount,
    }
}
