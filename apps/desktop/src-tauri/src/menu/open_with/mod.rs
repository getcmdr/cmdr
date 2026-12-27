//! "Open with": the submenu of apps that open the right-clicked files, and what a pick does.
//!
//! Each listed app's item has a stable ID of the form `open-with:<id>`; `handle_pick`
//! prefix-matches that and resolves the app through `MenuState.context.open_with_apps`, so no
//! path is ever encoded in a menu id. [`OPEN_WITH_OTHER_ID`] is "Other…". On macOS the
//! remembered "Send to" apps head the list (`open-with-send-to:<index>`, `platform/`), and a
//! pick from "Other…", or of a listed app for a folder, joins them (`crates/cmdr-file-tools/src/send_to/`).
//!
//! How the submenu is drawn is per OS (`platform/`): a native muda submenu on macOS, filled from
//! LaunchServices off the main thread (`context_menu_facts.rs`, with a "Finding apps…" stand-in
//! the live menu swaps out), its icons and dimmed "(default)" words through
//! `context_menu_icons.rs`; page rows on Windows, icons as data URLs, with Windows' own "Choose
//! another app" dialog as "Other…" ([`OpenWithTarget`]).
//!
//! The launch ([`launch_with`]) is shared: the volume check, the read-only copy for rows only a
//! route serves, and the toasts that say why nothing launched. A copy held back by a password
//! parks its launch (`retry.rs`), and `retry::retry_open_with` runs it again once the main
//! window's prompt has the password.

use cmdr_listing::{ListingId, Listings};
use std::path::PathBuf;
use std::sync::Arc;

use tauri::{AppHandle, Runtime};

use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;

use crate::remote_edit::{RemoteEditing, ServerFile};

pub(crate) mod platform;
pub(crate) mod retry;

/// Menu item ID prefix for "Open with" candidate apps. Followed by the app's bundle ID.
pub const OPEN_WITH_ID_PREFIX: &str = "open-with:";

/// The "Open with" submenu's own ID, which `context_menu_icons.rs` finds it by to put the
/// app icons on its items. Outside the `open-with:` family, which `handle_menu_event`
/// prefix-routes as launch targets.
pub const OPEN_WITH_SUBMENU_ID: &str = "open-with-submenu";

/// Menu item ID for "Open with → Other…" (NSOpenPanel picker) and Windows' "Choose another
/// app" (its own dialog).
pub const OPEN_WITH_OTHER_ID: &str = "open-with-other";

/// What an "Open with" pick launches: an app (a listed one, or one picked in macOS's panel), or
/// the OS's own open-with dialog (Windows' "Choose another app"), per OS in `platform/`.
pub(crate) use platform::OpenWithTarget;

/// Logs why an "Open with" launch of `target` went no further, the app's path kept private.
fn log_not_launched(target: &OpenWithTarget, why: std::fmt::Arguments<'_>) {
    match target.app_path() {
        Some(app_path) => log::info!("Open with {}: {why}", LogPrivate::path(app_path)),
        None => log::info!("Open with the OS's dialog: {why}"),
    }
}

/// Runs an "Open with" pick (`open-with:<id>`, or [`OPEN_WITH_OTHER_ID`]) on the rows the menu
/// went up over, and answers whether `id` was one. A listed app resolves through
/// `MenuState.context.open_with_apps` (on Windows the key is the Shell handler's id, and the pick
/// comes from the page's menu); "Other…" is macOS's app panel, Windows' "Choose another app"
/// dialog.
pub(crate) fn handle_pick(app: &AppHandle<tauri::Wry>, id: &str) -> bool {
    use crate::ignore_poison::IgnorePoison;
    use tauri::Manager as _;

    if platform::handle_always_pick(app, id) || platform::handle_send_to_pick(app, id) {
        return true;
    }
    let listed = id.strip_prefix(OPEN_WITH_ID_PREFIX);
    if listed.is_none() && id != OPEN_WITH_OTHER_ID {
        return false;
    }
    let menu_state = app.state::<super::MenuState<tauri::Wry>>();
    let ctx = menu_state.context.lock_ignore_poison();
    let app_path = listed.and_then(|bundle_id| ctx.open_with_apps.get(bundle_id).cloned());
    let rows = ctx.paths.clone();
    let listing_id = ctx.listing_id.clone();
    drop(ctx);
    if rows.is_empty() {
        log::warn!("Open with: no rows for {id}");
        return true;
    }
    let picked = if listed.is_some() {
        platform::PickedFrom::Listed
    } else {
        platform::PickedFrom::Other
    };
    let target = match (listed, app_path) {
        (Some(_), Some(app_path)) => OpenWithTarget::app(app_path),
        (Some(bundle_id), None) => {
            log::warn!("Open with: no app for {bundle_id}");
            return true;
        }
        (None, _) => match platform::other_target(app) {
            Some(target) => target,
            None => {
                announce_if_picker_refused(app);
                return true;
            }
        },
    };
    if launch_with(app, &rows, target.clone(), listing_id.as_ref()) != Launch::Not {
        platform::remember_pick(app, &target, picked);
    }
    true
}

/// For "Other…", whose picker no window waits on: when it answered nothing because macOS
/// refused the panel (a silent update replaced the bundle, CRASH-466RV), tells the main window,
/// which says a restart fixes it (`NativePickerRefused`). Call it right after the empty answer.
pub(crate) fn announce_if_picker_refused<R: Runtime>(app: &AppHandle<R>) {
    use crate::native_picker::{EmptyPickReason, NativePickerRefused, take_reason};
    use tauri_specta::Event;
    if take_reason() == EmptyPickReason::PanelRefused
        && let Err(e) = NativePickerRefused.emit(app)
    {
        log::warn!(target: "native_picker", "Couldn't tell the main window the picker was refused: {e}");
    }
}

/// How far an "Open with" launch got, which decides whether "Send to" remembers the pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Launch {
    /// The OS was handed the files.
    Now,
    /// A copy is being made for a row only a route serves; the app gets it when it's done (or
    /// the main window says why not).
    AfterCopy,
    /// Nothing launched, and the log (or a toast) says why.
    Not,
}

/// Whether a row only a route serves (inside an archive, a `.git` snapshot, a backup) is a
/// folder: no app reads one, and a copy stands in for a file only. `is_folder` answers a row's
/// kind where it's known; an unknown one reads as a file, and the launch's own check refuses it.
pub(crate) fn routed_rows_hold_a_folder(
    paths: &[PathBuf],
    is_folder: impl Fn(&std::path::Path) -> Option<bool>,
) -> bool {
    use crate::file_viewer::open_with_extract::any_needs_extraction;
    paths
        .iter()
        .any(|path| any_needs_extraction(std::slice::from_ref(path)) && is_folder(path) == Some(true))
}

/// Whether the row at `path` is a folder, as the pane's listing (`listing_id`) holds it. `None`
/// when the listing doesn't list it (a search result, a listing gone). In memory: the cache's
/// read lock and a name lookup, so the main thread may ask.
pub(crate) fn listed_row_is_folder(
    listings: &Listings,
    listing_id: &ListingId,
    path: &std::path::Path,
) -> Option<bool> {
    let name = path.file_name()?.to_str()?;
    let row = listings.find_file_index(listing_id, name, true).ok()??;
    let entry = listings.file_at(listing_id, row, true).ok()??;
    (entry.name == name).then_some(entry.is_directory)
}

/// The rows a menu's "Open with" acts on, split by how an app gets each. The right-click menu and the
/// pane's own (`menu/pane_open_with/`) both ask here, so they offer the same over the same rows.
#[allow(dead_code, reason = "only macOS's menus split their rows here")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RowsForApps {
    /// The rows with a path of their own on this Mac, or inside something that has one.
    pub native: Vec<PathBuf>,
    /// The names of the files that open through a working copy. Only the name says which apps fit.
    pub server_file_names: Vec<String>,
    /// Whether a row is a folder that no app can be handed: one only a route serves, or one on a
    /// server beside files that do open. Such rows get no "Open with".
    pub hold_a_folder_only_cmdr_reads: bool,
}

/// Splits `rows` for a menu. `known` is a row whose kind the caller already has, for a listing that
/// doesn't hold it. In memory: the route is read off each path, a kind off the pane's listing.
#[allow(dead_code, reason = "only macOS's menus split their rows here")]
pub(crate) fn rows_for_apps(
    editing: Option<&RemoteEditing>,
    listings: &Listings,
    rows: &[String],
    listing_id: Option<&ListingId>,
    known: Option<(&str, bool)>,
) -> RowsForApps {
    use std::path::Path;

    let native: Vec<PathBuf> = rows.iter().filter_map(|row| crate::app_text::native(row)).collect();
    let server_file_names: Vec<String> = editing
        .map(|editing| server_files(editing, listings, rows, listing_id))
        .unwrap_or_default()
        .iter()
        .map(ServerFile::name)
        .collect();
    let listed = |path: &Path| listed_row_is_folder(listings, listing_id?, path);
    let known = known.and_then(|(row, is_folder)| Some((crate::app_text::native(row)?, is_folder)));
    let beside_server_files =
        !server_file_names.is_empty() && rows.iter().any(|row| listed(Path::new(row)) == Some(true));
    let hold_a_folder_only_cmdr_reads = beside_server_files
        || routed_rows_hold_a_folder(&native, |path| {
            let said = known.as_ref().filter(|(row, _)| row == path);
            listed(path).or(said.map(|(_, is_folder)| *is_folder))
        });
    RowsForApps {
        native,
        server_file_names,
        hold_a_folder_only_cmdr_reads,
    }
}

/// Launches `target` on the rows an "Open with" click acts on, for both the listed apps
/// and "Other…".
///
/// A row only a route serves (a file inside an archive) has no file an app can open, so
/// it's pulled into a fresh read-only copy first (`file_viewer/open_with_extract.rs`). That
/// pull streams the file, so it runs off the main thread, and the launch hops back on.
/// Every other launch stays on the main thread, synchronous, as it always was.
///
/// A pull that can't finish (too big, a damaged archive) launches nothing and tells the main
/// window why (`OpenWithCopyRefused`), which shows it as a toast; a locked archive's refusal
/// parks the launch instead, and the main window asks for the password and retries it
/// (`retry::retry_open_with`). A toast also covers a row on a volume whose paths no other app can
/// open right now, like a direct SMB share whose macOS mount is gone (`OpenWithNotOnThisMac`):
/// `listing_id` is the pane's listing the menu went up over, which names that volume; `None` over none.
///
/// A file on a server that opens through a working copy (`crate::remote_edit`) gets one, each row its
/// own, and the app's saves go back to the server. So does a file inside a zip, unless nothing could
/// save it back (a password on it): that one stays a read-only copy.
///
/// On Windows a row whose path has no plain spelling another app reads (`NoPlainPath`) launches
/// nothing and says so (`OpenWithNoPlainPath`).
pub(crate) fn launch_with<R: Runtime>(
    app: &AppHandle<R>,
    rows: &[String],
    target: OpenWithTarget,
    listing_id: Option<&ListingId>,
) -> Launch {
    use crate::file_system::default_app::listing_paths_reach_other_apps;
    use crate::file_viewer::open_with_extract;

    let listings = crate::listing_host::listings();
    let editing = RemoteEditing::of(app);
    if let Some(editing) = &editing
        && launch_working_copies(app, editing, listings, rows, &target, listing_id)
    {
        return Launch::AfterCopy;
    }

    // The menu's rows are app text a pane sent, and another app opens them: each crosses to its
    // native file here. A row with none (a phone's, a server's) drops out, and the pane's volume
    // check below says why nothing launched.
    let paths: Vec<PathBuf> = rows.iter().filter_map(|row| crate::app_text::native(row)).collect();

    if !open_with_extract::any_needs_extraction(&paths) {
        if !listing_paths_reach_other_apps(listing_id) {
            log_not_launched(
                &target,
                format_args!("not launching, the pane's volume has no OS mount behind its paths"),
            );
            announce_not_on_this_mac(app, target.app_name());
            return Launch::Not;
        }
        if paths.is_empty() {
            log_not_launched(&target, format_args!("no row has a file here"));
            announce_not_on_this_mac(app, target.app_name());
            return Launch::Not;
        }
        if let Err(e) = target.launch(&paths) {
            log_not_launched(&target, format_args!("didn't launch: {e}"));
            announce_launch_refused(app, e, &paths);
            return Launch::Not;
        }
        return Launch::Now;
    }
    // The menu offers no "Choose another app" over such rows (`page_open_with_submenu`).
    let Some(app_path) = target.app_path().map(std::path::Path::to_path_buf) else {
        log_not_launched(&target, format_args!("a row needs a copy, and the dialog takes none"));
        return Launch::Not;
    };
    launch_on_copies(app, listings, paths, app_path, listing_id)
}

/// Sends the rows that open through a working copy on their way. `false` when there's none.
fn launch_working_copies<R: Runtime>(
    app: &AppHandle<R>,
    editing: &Arc<RemoteEditing>,
    listings: &'static Listings,
    rows: &[String],
    target: &OpenWithTarget,
    listing_id: Option<&ListingId>,
) -> bool {
    let files = server_files(editing, listings, rows, listing_id);
    if files.iter().any(ServerFile::is_in_a_zip) {
        launch_from_a_zip(
            app,
            Arc::clone(editing),
            listings,
            files,
            target.clone(),
            listing_id.cloned(),
        );
        return true;
    }
    let any = !files.is_empty();
    for file in files {
        editing.open(file, false, launch_working_copy(app, target.clone()));
    }
    any
}

/// Files inside a zip: whether each can be saved back takes a look into the zip, which may be on a
/// server, so it's asked off the main thread.
fn launch_from_a_zip<R: Runtime>(
    app: &AppHandle<R>,
    editing: Arc<RemoteEditing>,
    listings: &'static Listings,
    files: Vec<ServerFile>,
    target: OpenWithTarget,
    listing_id: Option<ListingId>,
) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut only_to_read = Vec::new();
        for file in files {
            if editing.can_be_saved_back(&file).await {
                editing.open(file, false, launch_working_copy(&app, target.clone()));
            } else {
                only_to_read.push(file);
            }
        }
        let copies: Vec<PathBuf> = only_to_read.iter().filter_map(|file| file.native()).collect();
        if only_to_read.is_empty() {
            return;
        }
        match target.app_path().map(std::path::Path::to_path_buf) {
            Some(app_path) if copies.len() == only_to_read.len() => {
                let launch = launch_on_copies(&app, listings, copies, app_path, listing_id.as_ref());
                log::info!("Open with: files from a zip that can't be saved back go as copies: {launch:?}");
            }
            _ => announce_not_on_this_mac(&app, target.app_name()),
        }
    });
}

/// The rows that open through a working copy, by the volume their listing reads through. Folders stay
/// out: no app edits one.
pub(crate) fn server_files(
    editing: &RemoteEditing,
    listings: &Listings,
    rows: &[String],
    listing_id: Option<&ListingId>,
) -> Vec<ServerFile> {
    let Some((listing_id, (volume_id, _))) = listing_id.and_then(|id| Some((id, listings.location(id)?))) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|row| listed_row_is_folder(listings, listing_id, std::path::Path::new(row)) != Some(true))
        .filter_map(|row| editing.server_file(Some(&volume_id), row))
        .collect()
}

/// Hands a working copy to `target`, on the main thread like every pick.
fn launch_working_copy<R: Runtime>(app: &AppHandle<R>, target: OpenWithTarget) -> crate::remote_edit::Launch {
    use crate::file_system::default_app::OpenPathError;
    use crate::file_system::open_with::OpenWithLaunchError;
    use crate::remote_edit::wire::{RemoteEditNotOpened, RemoteEditOpenOutcome};

    let app = app.clone();
    Box::new(move |copy| {
        Box::pin(async move {
            let (tx, launched) = tokio::sync::oneshot::channel();
            let hopped = app.run_on_main_thread(move || {
                let _ = tx.send(hand_over(&target, copy)); // the session waits for it
            });
            let answer = match hopped {
                Ok(()) => launched.await.ok(),
                Err(_) => None,
            };
            let error = match answer {
                Some(Ok(())) => return RemoteEditOpenOutcome::Opened,
                Some(Err(OpenWithLaunchError::NoPlainPath)) => OpenPathError::NoPlainPath,
                Some(Err(e)) => {
                    log::warn!("Open with: a server's file didn't open: {e}");
                    OpenPathError::NotOpened { exit_code: None }
                }
                None => OpenPathError::LaunchRefused { errno: None },
            };
            RemoteEditOpenOutcome::NotOpened {
                why: RemoteEditNotOpened::App { error },
            }
        })
    })
}

#[cfg(not(feature = "playwright-e2e"))]
fn hand_over(target: &OpenWithTarget, copy: PathBuf) -> Result<(), crate::file_system::open_with::OpenWithLaunchError> {
    target.launch(&[copy])
}

/// E2E: records the copy instead, like every other open.
#[cfg(feature = "playwright-e2e")]
fn hand_over(
    _target: &OpenWithTarget,
    copy: PathBuf,
) -> Result<(), crate::file_system::open_with::OpenWithLaunchError> {
    crate::open_mock::record(copy.to_string_lossy().into_owned());
    Ok(())
}

/// [`launch_with`] for rows only a route serves: the app at `app_path` gets read-only copies, and
/// the main window hears how that went. "View in app" sends a file inside an archive through here
/// too. Never blocks and needs no particular thread.
///
/// The menu offers no "Open with" over a folder there (`context_menu_facts::FactsRequest`); the
/// check holds if the listing changed under the open menu, and for "View in app", which asks first
/// here, rather than having the copy pull a folder.
pub(crate) fn launch_on_copies<R: Runtime>(
    app: &AppHandle<R>,
    listings: &Listings,
    paths: Vec<PathBuf>,
    app_path: PathBuf,
    listing_id: Option<&ListingId>,
) -> Launch {
    if routed_rows_hold_a_folder(&paths, |path| {
        listing_id.and_then(|id| listed_row_is_folder(listings, id, path))
    }) {
        let why = crate::file_system::open_with::OpenWithLaunchError::RoutedFolder;
        log::info!("Open with {}: {why}", LogPrivate::path(&app_path));
        return Launch::Not;
    }
    copy_then_launch(app, paths, app_path);
    Launch::AfterCopy
}

/// Copies the rows only a route serves out to fresh read-only files, then launches the app at
/// `app_path` on them. The copy streams the file, so it runs off the main thread, and the
/// launch hops back on. A copy that can't finish launches nothing and tells the main window
/// why; one held back by a password parks the launch for the prompt's retry.
pub(super) fn copy_then_launch<R: Runtime>(app: &AppHandle<R>, paths: Vec<PathBuf>, app_path: PathBuf) {
    use crate::file_viewer::open_with_extract;

    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let copies = match open_with_extract::launch_paths(&paths) {
            Ok(copies) => copies,
            Err(refused) => {
                log::warn!(
                    "Open with: couldn't copy {} out for {}: {}",
                    LogPrivate::path(&refused.path),
                    LogPrivate::path(&app_path),
                    LogError(&refused.error)
                );
                announce_refused_copy(&app, &refused, paths, &app_path);
                return;
            }
        };
        let notice = open_with_extract::OpenWithCopyLaunched::new(
            &paths,
            &copies,
            crate::file_system::open_with::app_display_name(&app_path),
        );
        let launcher = app.clone();
        let hopped =
            app.run_on_main_thread(
                move || match crate::file_system::open_with::open_paths_with(&copies, &app_path) {
                    Ok(()) => announce_launched_copy(&launcher, notice),
                    Err(e) => log::warn!("Open with failed for {}: {e}", LogPrivate::path(&app_path)),
                },
            );
        if let Err(e) = hopped {
            log::warn!("Open with: couldn't reach the main thread to launch: {e}");
        }
    });
}

/// Tells the main window the app got read-only copies, whose changes stay in the copy.
fn announce_launched_copy<R: Runtime>(
    app: &AppHandle<R>,
    notice: Option<crate::file_viewer::open_with_extract::OpenWithCopyLaunched>,
) {
    use tauri_specta::Event;

    if let Some(notice) = notice
        && let Err(e) = notice.emit(app)
    {
        log::warn!("Open with: couldn't tell the main window the app got a copy: {e}");
    }
}

/// Tells the main window an "Open with" launch didn't happen because the file has no
/// path another app can open. `app_name` is `None` for Windows' "Choose another app".
fn announce_not_on_this_mac<R: Runtime>(app: &AppHandle<R>, app_name: Option<String>) {
    use crate::window_events::OpenWithNotOnThisMac;
    use tauri_specta::Event;

    if let Err(e) = (OpenWithNotOnThisMac { app_name }).emit(app) {
        log::warn!("Open with: couldn't tell the main window the file isn't on this computer: {e}");
    }
}

/// Tells the main window why a launch the OS was never asked for didn't happen, where that's
/// something to say: a path with no plain spelling (Windows). The rest is in the log.
fn announce_launch_refused<R: Runtime>(
    app: &AppHandle<R>,
    why: crate::file_system::open_with::OpenWithLaunchError,
    paths: &[PathBuf],
) {
    use crate::file_system::open_with::OpenWithLaunchError;
    use crate::window_events::OpenWithNoPlainPath;
    use tauri_specta::Event;

    if why != OpenWithLaunchError::NoPlainPath {
        return;
    }
    let file_name = paths.first().map(|path| shown_file_name(path)).unwrap_or_default();
    if let Err(e) = (OpenWithNoPlainPath { file_name }).emit(app) {
        log::warn!("Open with: couldn't tell the main window the path is too awkward to hand over: {e}");
    }
}

/// `path`'s last name as the pane draws it: the app spelling of the native name with every
/// escape as U+FFFD, one per byte or unit the host's decoder rejects. `to_string_lossy` would
/// fold a run of them into one, so the label wouldn't match the row. Empty with no name.
fn shown_file_name(path: &std::path::Path) -> String {
    path.file_name()
        .and_then(|name| cmdr_fs::app_path::AppNameBuf::from_native_os(name).ok())
        .map(|name| name.shown().into_owned())
        .unwrap_or_default()
}

/// Tells the main window an "Open with" launch didn't happen, and why. A password refusal
/// first parks the launch (`rows` on the app at `app_path`), so the prompt it raises can retry.
fn announce_refused_copy<R: Runtime>(
    app: &AppHandle<R>,
    refused: &crate::file_viewer::open_with_extract::RefusedCopy,
    rows: Vec<PathBuf>,
    app_path: &std::path::Path,
) {
    use crate::file_viewer::open_with_extract::{OpenWithCopyRefusal, OpenWithCopyRefused};
    use retry::{ParkedLaunch, park};
    use tauri_specta::Event;

    let retry_id = matches!(refused.reason, OpenWithCopyRefusal::NeedsPassword { .. }).then(|| {
        park(ParkedLaunch {
            rows,
            app_path: app_path.to_path_buf(),
        })
    });
    let notice = OpenWithCopyRefused::new(
        refused,
        crate::file_system::open_with::app_display_name(app_path),
        retry_id,
    );
    if let Err(e) = notice.emit(app) {
        log::warn!("Open with: couldn't tell the main window the copy was refused: {e}");
    }
}

#[cfg(test)]
#[path = "label_test.rs"]
mod label_test;

#[cfg(test)]
mod tests {
    use super::routed_rows_hold_a_folder;
    use std::path::{Path, PathBuf};

    /// Each row under an absolute root on every host: a bare `/Users/...` isn't absolute on
    /// Windows, so the archive route would never be seen there.
    fn rows(paths: &[&str]) -> Vec<PathBuf> {
        // allowed-fixed-temp-dir: only an absolute prefix for pure path checks; nothing is written.
        let root = std::env::temp_dir();
        paths.iter().map(|row| root.join(row)).collect()
    }

    /// A folder inside an archive anywhere in the selection, not only as the right-clicked row,
    /// keeps "Open with" off: no app reads it, and a copy stands in for files only.
    #[test]
    fn a_folder_inside_an_archive_anywhere_in_the_selection_counts() {
        let selection = rows(&[
            "test_user_1/bundle.zip/docs/report.pdf",
            "test_user_1/bundle.zip/docs/images",
        ]);
        let is_folder = |path: &Path| Some(path.ends_with("images"));
        assert!(routed_rows_hold_a_folder(&selection, is_folder));
    }

    /// A folder on the disk opens like any folder; a file inside an archive gets a copy; and a
    /// row whose kind isn't known reads as a file, which the launch checks again.
    #[test]
    fn plain_folders_archived_files_and_unknown_rows_dont_count() {
        let on_disk = rows(&["test_user_1/Photos", "test_user_1/bundle.zip/a.txt"]);
        assert!(!routed_rows_hold_a_folder(&on_disk, |path| Some(
            path.ends_with("Photos")
        )));
        let unknown = rows(&["test_user_1/bundle.zip/docs"]);
        assert!(!routed_rows_hold_a_folder(&unknown, |_| None));
    }
}
