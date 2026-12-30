//! macOS: NSPasteboard (or the E2E mock behind the same fns), read and written on the AppKit
//! main thread, since NSPasteboard isn't thread-safe.

use cmdr_fs::volume::{VolumeId, root_volume_id_ref};
use std::path::PathBuf;

use cmdr_operations::MutationError;
use objc2::MainThreadMarker;
use tauri::{AppHandle, Runtime};

use super::super::remote::{CarriedFiles, EntryMark};
use super::super::{
    ClipboardFiles, ClipboardFilesError, ClipboardIntent, CutLeft, HeldEntry, PasteClipboardReply, RestIsOn, WriteCount,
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
pub(crate) fn end_remote_cut(app: AppHandle, mark: EntryMark, left: Option<CarriedFiles>, rest_is_on: RestIsOn) {
    later_on_main(&app, move |mtm| end_remote_cut_now(mtm, mark, left, rest_is_on));
}

fn end_remote_cut_now(
    mtm: MainThreadMarker,
    mark: EntryMark,
    left: Option<CarriedFiles>,
    rest_is_on: RestIsOn,
) -> Result<(), String> {
    let before = Some(super::super::clipboard_write_count(mtm));
    let held = super::super::read_remote_entry_from_clipboard(mtm).map(|bytes| EntryMark::of(&bytes));
    if held != Some(mark) {
        return Ok(());
    }
    match left {
        Some(files) => {
            let now = super::super::write_remote_entry_to_clipboard(mtm, &files.entry, files.names.join("\n"))?;
            super::super::state::entry_rewritten(&EntryMark::of(&files.entry), before, Some(now));
            rest_is_on();
        }
        None => super::super::clear_clipboard(mtm),
    }
    Ok(())
}

/// As [`end_remote_cut`], by the pasteboard's count: the paths alone can't tell a copy of the same
/// files made since. The rest is a cut by `state.rs`, set in the same turn.
pub(crate) fn end_cut(app: AppHandle, was: ClipboardFiles, left: CutLeft, rest_is_on: RestIsOn) {
    later_on_main(&app, move |mtm| end_cut_now(mtm, was, left, rest_is_on));
}

fn end_cut_now(mtm: MainThreadMarker, was: ClipboardFiles, left: CutLeft, rest_is_on: RestIsOn) -> Result<(), String> {
    let still_on = was.write_count == Some(super::super::clipboard_write_count(mtm));
    let put_back = match left {
        CutLeft::Files(rest) if still_on && !rest.is_empty() => {
            super::super::write_file_urls_to_clipboard(mtm, &rest).map(|now| Some((rest, now)))
        }
        CutLeft::Files(_) | CutLeft::UsedUp => {
            if still_on {
                super::super::clear_clipboard(mtm);
            }
            Ok(None)
        }
    };
    if let Ok(Some((rest, now))) = put_back {
        super::super::state::leave_cut(rest, Some(now));
        rest_is_on();
        return Ok(());
    }
    // Whatever wasn't put back as a waiting cut is over, a refused write included.
    super::super::state::end_handed_over(&was.paths);
    put_back.map(|_| ())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{self, cut_paste, state};
    use cmdr_fs::app_path::AppPathBuf;
    use cmdr_operation_log::types::OperationId;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The clipboard and the cut state are one per process: cells take turns.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn mtm() -> MainThreadMarker {
        // SAFETY: a test's clipboard is `store.rs` (`pasteboard.rs::use_mock`), so the marker reaches no
        // AppKit call.
        unsafe { MainThreadMarker::new_unchecked() }
    }

    fn told() -> (Arc<AtomicUsize>, RestIsOn) {
        let times = Arc::new(AtomicUsize::new(0));
        let counts = Arc::clone(&times);
        (
            times,
            Box::new(move || {
                counts.fetch_add(1, Ordering::SeqCst);
            }),
        )
    }

    /// Cuts `paths` and lets a move take the cut over, as a paste does.
    fn cut_taken_over(paths: &[PathBuf]) -> ClipboardFiles {
        let count = clipboard::write_file_urls_to_clipboard(mtm(), paths).expect("a cut");
        state::set_cut_state(paths.to_vec(), Some(count));
        let texts: Vec<String> = paths.iter().filter_map(|path| app_text(path)).collect();
        cut_paste::note_read(&texts, Some(Box::new(|_, _| {})), None);
        let sources: Vec<AppPathBuf> = texts
            .iter()
            .map(|text| AppPathBuf::from_wire(text).expect("an app path"))
            .collect();
        assert!(cut_paste::claim_for_operation(
            &OperationId::from_wire("op-macos-arm"),
            &sources
        ));
        ClipboardFiles {
            paths: paths.to_vec(),
            marked_cut: false,
            write_count: Some(count),
        }
    }

    fn on_clipboard() -> ClipboardFiles {
        ClipboardFiles {
            paths: clipboard::read_file_urls_from_clipboard(mtm()).expect("a read"),
            marked_cut: false,
            write_count: Some(clipboard::clipboard_write_count(mtm())),
        }
    }

    #[test]
    fn the_rest_is_the_waiting_cut_before_anyone_hears_of_it() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let cut = [PathBuf::from("/nowhere/a.txt"), PathBuf::from("/nowhere/b.txt")];
        let rest = cut[1..].to_vec();
        let was = cut_taken_over(&cut);
        let (times, count) = told();
        let expected = rest.clone();
        let rest_is_on: RestIsOn = Box::new(move || {
            assert!(state::cut_waits(&expected));
            count();
        });
        end_cut_now(mtm(), was, CutLeft::Files(rest.clone()), rest_is_on).expect("ended");
        assert_eq!(times.load(Ordering::SeqCst), 1);
        let held = on_clipboard();
        assert_eq!(held.paths, rest);
        let ours = state::held_cut(&held, state::changes()).expect("nothing changed since");
        assert!(ours.is_some_and(|cut| cut.waits), "by the count of that very write");
    }

    #[test]
    fn an_end_that_puts_nothing_back_ends_the_cut_and_says_nothing() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let cut = [PathBuf::from("/nowhere/a.txt"), PathBuf::from("/nowhere/b.txt")];
        for (left, newer_copy) in [
            (CutLeft::UsedUp, false),
            (CutLeft::Files(Vec::new()), false),
            (CutLeft::UsedUp, true),
            (CutLeft::Files(cut[1..].to_vec()), true),
        ] {
            let was = cut_taken_over(&cut);
            if newer_copy {
                clipboard::write_file_urls_to_clipboard(mtm(), &cut).expect("a copy of the same files");
            }
            let changes = state::changes();
            let (times, rest_is_on) = told();
            end_cut_now(mtm(), was, left, rest_is_on).expect("ended");
            assert_eq!(times.load(Ordering::SeqCst), 0);
            assert_eq!(on_clipboard().paths.len(), if newer_copy { 2 } else { 0 });
            assert_ne!(state::changes(), changes, "`state.rs` heard that the cut is over");
            assert_eq!(state::get_cut_state(), None);
        }
    }

    #[test]
    fn the_rest_of_a_remote_cut_is_this_runs_own_and_a_newer_copy_stays() {
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let files = |entry: &[u8]| CarriedFiles {
            entry: entry.to_vec(),
            names: vec!["b.jpg".into()],
        };
        for newer_copy in [false, true] {
            let (cut, rest) = (files(b"the cut"), files(b"the rest"));
            let (mark, rest_mark) = (EntryMark::of(&cut.entry), EntryMark::of(&rest.entry));
            let count = clipboard::write_remote_entry_to_clipboard(mtm(), &cut.entry, String::new()).expect("a cut");
            state::set_entry(mark, Some(count), &[]);
            if newer_copy {
                clipboard::write_file_urls_to_clipboard(mtm(), &[PathBuf::from("/nowhere/x")]).expect("a copy");
            }
            state::hand_entry_on(&mark, rest_mark);
            let (times, rest_is_on) = told();
            end_remote_cut_now(mtm(), mark, Some(rest.clone()), rest_is_on).expect("ended");
            assert_eq!(times.load(Ordering::SeqCst), usize::from(!newer_copy));
            let held = clipboard::read_remote_entry_from_clipboard(mtm());
            if newer_copy {
                assert_eq!(held, None);
                assert_eq!(on_clipboard().paths.len(), 1);
            } else {
                assert_eq!(held, Some(rest.entry));
                let now = Some(clipboard::clipboard_write_count(mtm()));
                assert_eq!(state::doubt_about_entry(Some((&rest_mark, now))), None, "nothing asks");
            }
        }
    }
}
