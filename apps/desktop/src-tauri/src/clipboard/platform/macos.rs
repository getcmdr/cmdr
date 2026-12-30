//! macOS: NSPasteboard (or the E2E mock behind the same fns), read and written on the AppKit
//! main thread, since NSPasteboard isn't thread-safe.

use cmdr_fs::volume::{VolumeId, root_volume_id_ref};
use std::path::PathBuf;

use cmdr_operations::MutationError;
use objc2::MainThreadMarker;
use tauri::{AppHandle, Runtime};

use super::super::remote::{CarriedFiles, EntryMark};
use super::super::{
    ClipboardFiles, ClipboardFilesError, ClipboardIntent, CutLeft, HeldEntry, PasteClipboardReply, WriteCount,
};

/// The OS's words as the typed error's log detail.
fn unexpected(detail: String) -> ClipboardFilesError {
    ClipboardFilesError::Unexpected { detail }
}

/// Writes `paths` as file URLs (and their newline-joined text) on the main thread. A cut writes
/// the same: Finder's pasteboard has no cut mark, so Cmdr keeps it (`state.rs`).
pub(crate) fn write_file_urls(
    app: AppHandle,
    paths: Vec<PathBuf>,
    _intent: ClipboardIntent,
) -> Result<WriteCount, ClipboardFilesError> {
    on_main(&app, move |mtm| super::super::write_file_urls_to_clipboard(mtm, &paths))?
        .map(Some)
        .map_err(unexpected)
}

/// Reads the file URLs on the main thread. Never marked cut: the pasteboard can't say so.
pub(crate) fn read_file_urls(app: AppHandle) -> Result<ClipboardFiles, ClipboardFilesError> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let mtm = MainThreadMarker::new().expect("run_on_main_thread runs on the main thread");
        // ❗ The count first: another app's write between the two then makes it too old, which ends
        // nothing, ❌ never a newer clipboard's count on these paths.
        let write_count = super::super::clipboard_write_count(mtm);
        let result = super::super::read_file_urls_from_clipboard(mtm);
        let _ = tx.send(result.map(|paths| (paths, write_count)));
    })
    .map_err(|e| unexpected(format!("Couldn't run on main thread: {e}")))?;

    let (paths, write_count) = rx
        .recv()
        .map_err(|e| unexpected(format!("Couldn't receive pasteboard result: {e}")))?
        .map_err(unexpected)?;
    Ok(ClipboardFiles {
        paths,
        marked_cut: false,
        write_count: Some(write_count),
    })
}

/// Runs `work` on the main thread and waits for its answer.
fn on_main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(MainThreadMarker) -> T + Send + 'static,
) -> Result<T, ClipboardFilesError> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let mtm = MainThreadMarker::new().expect("run_on_main_thread runs on the main thread");
        let _ = tx.send(work(mtm));
    })
    .map_err(|e| unexpected(format!("Couldn't run on main thread: {e}")))?;
    rx.recv()
        .map_err(|e| unexpected(format!("Couldn't receive pasteboard result: {e}")))
}

/// Writes the entry in Cmdr's own type and the names as text, on the main thread.
pub(crate) fn write_remote_entry(app: AppHandle, files: CarriedFiles) -> Result<WriteCount, ClipboardFilesError> {
    on_main(&app, move |mtm| {
        super::super::write_remote_entry_to_clipboard(mtm, &files.entry, files.names.join("\n"))
    })?
    .map(Some)
    .map_err(unexpected)
}

/// Reads Cmdr's own type on the main thread.
pub(crate) fn read_remote_entry(app: AppHandle) -> Result<Option<HeldEntry>, ClipboardFilesError> {
    on_main(&app, |mtm| {
        // The count first, as in [`read_file_urls`].
        let write_count = Some(super::super::clipboard_write_count(mtm));
        super::super::read_remote_entry_from_clipboard(mtm).map(|bytes| HeldEntry { bytes, write_count })
    })
}

/// Runs `work` on the main thread, without waiting for it.
fn later_on_main(app: &AppHandle, work: impl FnOnce(MainThreadMarker) -> Result<(), String> + Send + 'static) {
    let sent = app.run_on_main_thread(move || {
        let mtm = MainThreadMarker::new().expect("run_on_main_thread runs on the main thread");
        if let Err(error) = work(mtm) {
            log::warn!(target: "clipboard", "Couldn't put the rest of a cut on the clipboard: {error}");
        }
    });
    if let Err(error) = sent {
        log::warn!(target: "clipboard", "Couldn't end the cut on the clipboard: {error}");
    }
}

/// Compares and writes in one turn of the main thread, so no write of Cmdr's lands in between.
pub(crate) fn end_remote_cut(app: AppHandle, mark: EntryMark, left: Option<CarriedFiles>) {
    later_on_main(&app, move |mtm| {
        let before = Some(super::super::clipboard_write_count(mtm));
        let held = super::super::read_remote_entry_from_clipboard(mtm).map(|bytes| EntryMark::of(&bytes));
        if held != Some(mark) {
            return Ok(());
        }
        match left {
            Some(files) => {
                let now = super::super::write_remote_entry_to_clipboard(mtm, &files.entry, files.names.join("\n"))?;
                super::super::state::entry_rewritten(&EntryMark::of(&files.entry), before, Some(now));
            }
            None => super::super::clear_clipboard(mtm),
        }
        Ok(())
    });
}

/// As [`end_remote_cut`], by the pasteboard's count: the paths alone can't tell a copy of the same
/// files made since. The rest is a cut by `state.rs`, set in the same turn.
pub(crate) fn end_cut(app: AppHandle, was: ClipboardFiles, left: CutLeft) {
    later_on_main(&app, move |mtm| {
        if was.write_count != Some(super::super::clipboard_write_count(mtm)) {
            super::super::state::end_handed_over(&was.paths);
            return Ok(());
        }
        match left {
            CutLeft::Files(rest) if !rest.is_empty() => {
                let now = super::super::write_file_urls_to_clipboard(mtm, &rest)?;
                super::super::state::leave_cut(rest, Some(now));
            }
            CutLeft::Files(_) | CutLeft::UsedUp => {
                super::super::clear_clipboard(mtm);
                super::super::state::end_handed_over(&was.paths);
            }
        }
        Ok(())
    });
}

/// The file URL's path as an app path, or its lossy text when no app path holds it unescaped.
pub(crate) fn app_text(native: &std::path::Path) -> Option<String> {
    Some(super::posix_app_text(native))
}

/// Nothing to drop: Finder's pasteboard carries no cut mark (the cut lives in `state.rs`).
pub(crate) fn drop_cut_mark(_paths: Vec<PathBuf>) -> Result<(), ClipboardFilesError> {
    Ok(())
}

/// Nothing to rewrite: the cut lives in `state.rs`, which leaves those files out of the next paste.
pub(crate) fn take_off_cut(_was: Vec<PathBuf>, _rest: Vec<PathBuf>) {}

/// Reads the plain text on the main thread.
pub(crate) fn read_text(app: AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let mtm = MainThreadMarker::new().expect("run_on_main_thread runs on the main thread");
        let text = super::super::read_text_from_clipboard(mtm);
        let _ = tx.send(text);
    })
    .map_err(|e| format!("Couldn't run on main thread: {e}"))?;

    rx.recv()
        .map_err(|e| format!("Couldn't receive pasteboard result: {e}"))
}

/// Puts plain `text` on the pasteboard, through the clipboard plugin.
#[cfg(not(feature = "playwright-e2e"))]
pub(crate) fn write_text<R: Runtime>(app: &AppHandle<R>, text: String) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}

/// The E2E build's arm: the in-process mock, where the plugin would replace what the developer had
/// copied.
#[cfg(feature = "playwright-e2e")]
pub(crate) fn write_text<R: Runtime>(_app: &AppHandle<R>, text: String) -> Result<(), String> {
    super::super::write_text_to_clipboard(text);
    Ok(())
}

/// Reads the RAW flavors on the main thread, picks the highest-intent one and converts
/// TIFF→PNG off it, and writes the file.
pub(crate) async fn paste_as_file(
    app: AppHandle,
    volume_id: Option<VolumeId>,
    directory: String,
) -> Result<PasteClipboardReply, MutationError> {
    // 1. Read the RAW flavors on the main thread (NSPasteboard requires it). This
    // does the minimum on-main: just copies bytes off the pasteboard.
    let (tx, rx) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let mtm = MainThreadMarker::new().expect("run_on_main_thread runs on the main thread");
        let data = super::super::read_pasteboard_data(mtm);
        let _ = tx.send(data);
    })
    .map_err(|e| MutationError::Unexpected {
        detail: format!("the main-thread hop didn't run: {e}").into(),
    })?;

    let data = rx.recv().map_err(|e| MutationError::Unexpected {
        detail: format!("the pasteboard read didn't come back: {e}").into(),
    })?;

    // 2. Pick the highest-intent flavor OFF the main thread, in a blocking task —
    // the TIFF→PNG decode is CPU-bound and can be hundreds of ms, so it must not
    // sit on the UI thread OR block the async reactor.
    let payload = tokio::task::spawn_blocking(move || super::super::pick_clipboard_payload(data))
        .await
        .map_err(|e| MutationError::Unexpected {
            detail: format!("the clipboard decode task didn't finish: {e}").into(),
        })?;

    // Tilde-expand for the local `root` volume only; volume paths are volume-relative.
    let expanded = if volume_id.as_ref().is_none_or(|id| id == root_volume_id_ref()) {
        cmdr_fs::tilde::expand_tilde(&directory)
    } else {
        directory
    };

    // 3. Write, detached: a slow write (a large image onto a busy share) answers
    // `StillRunning` and reports its end on `clipboard-paste-settled`, never a
    // timeout that drops the write mid-flight.
    // The pane's folder, read as the app path its volume takes, ❌ never through
    // `PathBuf::from`, which would write beside a folder literally named with a live escape.
    let dir = crate::wire_path::on_volume(&expanded)?;
    super::super::write_payload_replying(
        volume_id,
        dir,
        payload,
        crate::settled::broadcast_settled(app, std::convert::identity),
    )
    .await
}
