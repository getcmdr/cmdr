//! IPC commands for the "Go to path" dialog.
//!
//! Thin pass-throughs over the `go_to_path` module. `resolve_go_to_path` touches
//! the filesystem (`metadata`, a `..`'s link read), so every one of those waits
//! runs detached under ONE 2 s `Deadline` inside `go_to_path::resolve`: a hung
//! mount must never freeze IPC.

use crate::go_to_path::by_name::{self, Asked, FoundPlaces, KnownDrives, PaneRows, PlaceName};
use crate::go_to_path::complete::{self, Completions};
use crate::go_to_path::history::{MAX_RECENTS, RECENT_PATHS, RecentPathEntry};
use crate::go_to_path::{self, CompletionAsk, GoToPathResolution, GoToText, PathCompletion};
use crate::listing_host::listings;
use crate::location::path_volume::resolve_path_to_volume;
use crate::volume_registry::get_volume_manager;
use cmdr_fs::deadline::DeadlineError;
use cmdr_fs::name_fold::Folding;
use cmdr_fs::typed_path_host::RESOLVE_DEADLINE;
use cmdr_listing::Listings;

/// Resolves the dialog's `input` against the focused pane's `base_dir`, read as `read_as` says.
/// Serves the live as-you-type answers, the actual jump, and the clipboard-prefill check.
///
/// `go_to_path::resolve` always answers inside its deadline (an unreachable path or a
/// volume that didn't answer is a `GoToPathResolution` variant, not an error), so this
/// never reports `DeadlineError` today; the type stays for the wire.
#[tauri::command]
#[specta::specta]
pub async fn resolve_go_to_path(
    input: String,
    base_dir: String,
    read_as: GoToText,
) -> Result<GoToPathResolution, DeadlineError> {
    Ok(go_to_path::resolve(&input, &base_dir, read_as).await)
}

/// The places a typed folder NAME offers, best first: the recent with that number, what the
/// text names in `base_dir` (`named_here`, [`resolve_go_to_path`]'s answer, once the dialog has
/// it), visited folders and recents, and the folders on screen in `pane`, from memory alone. A
/// row on one of `places` starts with its name. Answers within about 100 ms, saying
/// `visitsPending` when the visits weren't readable by then; `wait` asks for them however long
/// they take.
#[tauri::command]
#[specta::specta]
pub async fn find_folders_by_name(
    input: String,
    base_dir: String,
    named_here: Option<GoToPathResolution>,
    pane: Option<PaneRows>,
    places: Vec<PlaceName>,
    wait: bool,
) -> FoundPlaces {
    let recents = RECENT_PATHS.entries(None);
    let asked = Asked {
        input,
        base_dir,
        named_here,
        pane,
        places,
        recents,
    };
    by_name::find(
        crate::visits_host::visits().cloned(),
        known_drives(),
        pane_listings().clone(),
        asked,
        wait,
    )
    .await
}

/// What the registry and the saved servers say, from memory: nothing is dialed.
fn known_drives() -> KnownDrives {
    let registry = get_volume_manager();
    KnownDrives {
        volumes: registry.list_volumes_with_handles(),
        servers: cmdr_network::server_places::server_places(registry),
    }
}

/// Forgets how often the person opened the folder at `path`: a visited row's ×, and nothing an
/// agent can reach. False when it couldn't, so the row stays and can be tried again.
#[tauri::command]
#[specta::specta]
pub async fn forget_folder_visits(path: String) -> bool {
    let Some(visits) = crate::visits_host::visits() else {
        return false;
    };
    let known = known_drives();
    match tauri::async_runtime::spawn_blocking(move || by_name::forget_visits(visits, &known, &path)).await {
        Ok(Ok(())) => true,
        Ok(Err(e)) => {
            log::warn!(target: "visits", "a folder's visits weren't forgotten: {e}");
            false
        }
        Err(e) => {
            log::warn!(target: "visits", "the task forgetting a folder's visits panicked: {e}");
            false
        }
    }
}

/// Tab in the dialog's box: what the last name of the typed path completes to, from the folders
/// really there (`fill`), or which of the listed ones a later letter leaves (`narrow`). Always
/// answers within the resolver's 2 s. A newer question ends the one before it, and `question` names
/// this one for [`stop_path_completion`].
#[tauri::command]
#[specta::specta]
pub async fn complete_typed_path(
    completions: tauri::State<'_, Completions>,
    input: String,
    base_dir: String,
    ask: CompletionAsk,
    question: String,
) -> Result<PathCompletion, DeadlineError> {
    let asked = complete::Asked {
        input,
        base_dir,
        ask,
        question,
    };
    let collator = pane_listings().collator();
    let order = |a: &str, b: &str| collator.compare(a, b);
    Ok(completions
        .answer(asked, &go_to_path::registry(), folding_of, order)
        .await)
}

/// Stops the read behind `question` and forgets the folders it listed: the text changed, the list is
/// gone, or the dialog closed. One a newer question replaced is a no-op.
#[tauri::command]
#[specta::specta]
pub fn stop_path_completion(completions: tauri::State<'_, Completions>, question: String) {
    completions.stop(&question);
}

/// How the drive holding `path` compares names, from its row in the volume list.
async fn folding_of(path: String) -> Folding {
    let (volume, _) = resolve_path_to_volume(path, RESOLVE_DEADLINE).await;
    let tells_case = volume.map_or(crate::volumes::LOCAL_DISK_CASE_SENSITIVE, |volume| {
        volume.case_sensitive
    });
    if tells_case { Folding::Exact } else { Folding::Folded }
}

/// The panes' listings: the rows on screen, and the order names sort in.
fn pane_listings() -> &'static Listings {
    listings()
}

/// Reads the persisted recent-path entries (newest first).
#[tauri::command]
#[specta::specta]
pub fn get_recent_paths() -> Vec<RecentPathEntry> {
    RECENT_PATHS.entries(None)
}

/// Adds a recent-path entry. Dedupes by resolved path, moves the match to the
/// top, and trims to the fixed cap.
#[tauri::command]
#[specta::specta]
pub fn add_recent_path(app: tauri::AppHandle, entry: RecentPathEntry) -> Result<(), String> {
    RECENT_PATHS.add(&app, entry, MAX_RECENTS);
    crate::shell_open::refresh_jump_list();
    Ok(())
}

/// Removes a recent-path entry by id. No-op when the id isn't present.
#[tauri::command]
#[specta::specta]
pub fn remove_recent_path(app: tauri::AppHandle, id: String) -> Result<(), String> {
    RECENT_PATHS.remove(&app, &id);
    crate::shell_open::refresh_jump_list();
    Ok(())
}

/// Clears every recent-path entry.
#[tauri::command]
#[specta::specta]
pub fn clear_recent_paths(app: tauri::AppHandle) -> Result<(), String> {
    RECENT_PATHS.clear(&app);
    crate::shell_open::refresh_jump_list();
    Ok(())
}
