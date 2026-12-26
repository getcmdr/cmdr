//! The real [`ServerSaver`]: the saved stores as the Servers list reads them, and each save
//! through the core the add and edit server sheets run. One arm per core, nothing else, so an approved card saves
//! exactly what "Add anyway" or the edit sheet would.

use futures_util::future::BoxFuture;

use crate::network::manual_servers::{self, HostEdit};
use crate::network::ssh_config::ssh_hosts_blocking;
use crate::saved_servers::{save_place_edit, save_target, smb_hosts};
use cmdr_agent::suggestion_answers::server::{SaveResult, ServerSave, ServerSaver};
use cmdr_saved_servers::SshHost;
use cmdr_suggested_ops::server::SavedServers;

/// The app's saved-server stores and save cores.
pub(super) struct AppSaver {
    app: tauri::AppHandle,
}

impl AppSaver {
    pub fn new(app: tauri::AppHandle) -> Self {
        Self { app }
    }
}

impl ServerSaver for AppSaver {
    fn saved(&self) -> SavedServers {
        crate::suggested_ops::saved_servers_now(&self.app)
    }

    fn ssh_host(&self, alias: &str) -> Option<SshHost> {
        ssh_hosts_blocking().into_iter().find(|host| host.alias == alias)
    }

    fn save(&self, save: ServerSave) -> BoxFuture<'static, SaveResult> {
        let app = self.app.clone();
        Box::pin(async move {
            match save {
                ServerSave::Add(target) => SaveResult::of_outcome(save_target(target).await),
                ServerSave::Edit { id, edit } => SaveResult::of_outcome(save_place_edit(&id, edit).await),
                // ❌ Never a checked `add_manual_server`: that one probes and joins the discovery list at once.
                ServerSave::SmbAdd {
                    address,
                    name,
                    username,
                } => SaveResult::of_smb_add(
                    manual_servers::save_manual_server_without_contact(
                        &address,
                        &HostEdit { name, username },
                        crate::config::resolved_app_data_dir(&app).ok().as_deref(),
                    )
                    .map(|_| ()),
                ),
                // No address, so the edit saves in place: it can't move the host or its passwords.
                ServerSave::SmbHostEdit {
                    host_id,
                    name,
                    username,
                } => SaveResult::of_outcome(
                    smb_hosts::edit_host(&host_id, HostEdit { name, username }, None, &app).await,
                ),
            }
        })
    }
}
