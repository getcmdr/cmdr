//! The app's answer to the agent tools' `ContentGate` seam: the rules in `sensitive.rs`
//! (credentials, Cmdr's own data, the autostart places, links followed), the same ones the pane
//! `create_folder_in_pane` / `create_file_in_pane` ask (`actions/file_ops.rs`).
//!
//! - **A target** (`write_target`): the read rules plus the autostart places, links followed.
//! - **A source** (`write_source`): the read rules, links followed, the item's own name included.
//! - **A place's identity** (`place_identity`): its real path and node, so a destination swapped
//!   for a link while a person was deciding reads as a different place.
//! - **A folder's protected contents** (`sits_in`, where an entry sits; `lands_in`, where it
//!   would land, by the target rules): the engine's leave-out hook, by name, once per folder and
//!   file the walk meets ([`protected_entries`] installs it on the engine).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_agent_tools::{ContentGate, PlaceIdentity, WriteTargetRefusal};
use cmdr_fs::app_path::AppPath;
use cmdr_operations::host::{Grounds, ProtectedEntries};

use crate::sensitive::{self, Holds, Physical, Protected, WriteStop};

/// How long a link-following resolve may take before the place counts as unchecked: a hung mount
/// fails closed.
const GATE_BUDGET: Duration = Duration::from_secs(2);

/// The app's write rules.
pub struct AppContentGate;

/// The engine's protected-entries hook, answered by the same rules as the gate. Installed when the
/// engine is built (`host_wiring::operations::install`), since the engine can't be changed after.
pub fn protected_entries() -> Arc<dyn ProtectedEntries> {
    cmdr_agent_tools::leave_out_hook(Arc::new(AppContentGate))
}

/// Runs a blocking resolve off the async worker. A task that died answers unchecked: fail closed.
async fn blocking<T: Send + 'static>(
    resolve: impl FnOnce() -> Result<T, WriteStop> + Send + 'static,
) -> Result<T, WriteTargetRefusal> {
    match tauri::async_runtime::spawn_blocking(resolve).await {
        Ok(answer) => answer.map_err(refusal_of),
        Err(_) => Err(WriteTargetRefusal::Unchecked),
    }
}

impl ContentGate for AppContentGate {
    fn write_target<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WriteTargetRefusal>> + Send + 'a>> {
        let path = path.to_string();
        Box::pin(blocking(move || {
            sensitive::write_target_gate_within(&path, GATE_BUDGET)
        }))
    }

    fn write_source<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), WriteTargetRefusal>> + Send + 'a>> {
        let path = path.to_string();
        Box::pin(blocking(move || {
            sensitive::write_source_gate_within(&path, GATE_BUDGET)
        }))
    }

    fn place_identity<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<PlaceIdentity, WriteTargetRefusal>> + Send + 'a>> {
        let path = path.to_string();
        Box::pin(async move {
            let physical = blocking(move || sensitive::physical_place_within(&path, GATE_BUDGET)).await?;
            Ok(match physical {
                Physical::Disk { real, node } => PlaceIdentity::Disk {
                    real: real.to_string_lossy().into_owned(),
                    node,
                },
                Physical::Named => PlaceIdentity::Named,
            })
        })
    }

    fn holds_under<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<WriteTargetRefusal>, WriteTargetRefusal>> + Send + 'a>> {
        let path = path.to_string();
        Box::pin(async move {
            let holds = blocking(move || sensitive::holds_within(&path, GATE_BUDGET)).await?;
            Ok(holds
                .into_iter()
                .map(|held| match held {
                    Holds::CmdrData => WriteTargetRefusal::CmdrData,
                    Holds::Autostart => WriteTargetRefusal::Autostart,
                    Holds::Protected(reason) => refusal_of(WriteStop::Protected(reason)),
                })
                .collect())
        })
    }

    fn sits_in(&self, path: &AppPath, is_directory: bool) -> Grounds {
        sensitive::sits_in(&path.wire(), is_directory)
    }

    fn lands_in(&self, path: &AppPath, is_directory: bool) -> Grounds {
        sensitive::lands_in(&path.wire(), is_directory)
    }
}

/// A stop as the crate's fact.
pub(crate) fn refusal_of(stop: WriteStop) -> WriteTargetRefusal {
    match stop {
        WriteStop::Protected(Protected::Credentials | Protected::PrivateKey) => WriteTargetRefusal::Credentials,
        WriteStop::Protected(Protected::BrowserData) => WriteTargetRefusal::BrowserData,
        WriteStop::Protected(Protected::MessageStore) => WriteTargetRefusal::MessageStore,
        WriteStop::Protected(Protected::CmdrData) => WriteTargetRefusal::CmdrData,
        WriteStop::Autostart => WriteTargetRefusal::Autostart,
        WriteStop::Unchecked => WriteTargetRefusal::Unchecked,
    }
}
