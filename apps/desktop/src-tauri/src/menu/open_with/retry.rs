//! An "Open with" launch held back by a password, parked until the main window has
//! asked for it.
//!
//! A refused launch can't be re-run from the frontend's side alone: the rows and the
//! chosen app came from the native menu, and Cmdr's own commands are reachable from
//! every window (`capabilities/CLAUDE.md`). So a command that took an app and paths
//! would let any webview, the viewer included, launch any app on any file. Instead the
//! refusal parks the launch here under a fresh id, the event carries only that id
//! (`OpenWithUnlock::retry_id`), and [`retry_open_with`] takes the launch back by it and
//! runs the same copy-and-launch a menu click does.
//!
//! - **One retry per park.** `take` removes the entry; a retry refused again (a wrong
//!   password) parks it anew under a new id, which its own event carries.
//! - **Bounded.** A prompt the person cancels never takes its entry, so the store keeps
//!   only the newest [`MAX_PARKED`] and lets the oldest go.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use tauri::AppHandle;

use cmdr_fs::ignore_poison::IgnorePoison;

mod wire;

pub use wire::RetryOpenWithError;

/// How many held-back launches the store keeps. A person answers one prompt at a time,
/// so this only bounds what cancelled prompts leave behind.
const MAX_PARKED: usize = 8;

/// A launch waiting on a password: the rows as the menu's click had them (native
/// paths), and the app bundle it picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParkedLaunch {
    pub(crate) rows: Vec<PathBuf>,
    pub(crate) app_path: PathBuf,
}

/// Runs again an "Open with" launch a password held back, once the main window's prompt has
/// the password. `retry_id` names the launch its refusal parked (`OpenWithUnlock::retry_id`);
/// the app and the rows stay in Rust, so no window can name an app or a file of its own. The
/// copy runs off the main thread, and it answers through the same events a menu click does.
#[tauri::command]
#[specta::specta]
pub async fn retry_open_with(app: AppHandle, retry_id: String) -> Result<(), RetryOpenWithError> {
    let parked = take(&retry_id).ok_or(RetryOpenWithError::Expired)?;
    super::copy_then_launch(&app, parked.rows, parked.app_path);
    Ok(())
}

/// The held-back launches by id, oldest first.
type Parked = VecDeque<(String, ParkedLaunch)>;

static PARKED: LazyLock<Mutex<Parked>> = LazyLock::new(|| Mutex::new(VecDeque::new()));

/// Parks `launch` and answers the id that takes it back.
pub(crate) fn park(launch: ParkedLaunch) -> String {
    park_in(&mut PARKED.lock_ignore_poison(), launch)
}

/// Takes the launch parked under `id`, once.
pub(crate) fn take(id: &str) -> Option<ParkedLaunch> {
    take_from(&mut PARKED.lock_ignore_poison(), id)
}

/// [`park`] into an explicit store, which tests hand their own.
fn park_in(parked: &mut Parked, launch: ParkedLaunch) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    while parked.len() >= MAX_PARKED {
        parked.pop_front();
    }
    parked.push_back((id.clone(), launch));
    id
}

/// [`take`] from an explicit store, which tests hand their own.
fn take_from(parked: &mut Parked, id: &str) -> Option<ParkedLaunch> {
    let at = parked.iter().position(|(parked_id, _)| parked_id == id)?;
    parked.remove(at).map(|(_, launch)| launch)
}

#[cfg(test)]
#[path = "retry_test.rs"]
mod tests;
