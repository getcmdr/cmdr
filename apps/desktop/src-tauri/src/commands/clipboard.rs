//! Tauri commands for clipboard file operations (copy/cut/paste).

use cmdr_fs::volume::VolumeId;
use std::collections::HashSet;
use std::path::PathBuf;

use super::clipboard_rest;
use crate::clipboard::cut_paste::{CutEnd, Owed};
use crate::clipboard::remote::{self, CarriedFiles, EntryKey, EntryMark};
use crate::clipboard::{
    self, ClipboardFiles, ClipboardFilesError, ClipboardIntent, CutLeft, HeldEntry, MoveDoubt, RestIsOn, WriteCount,
};
use cmdr_agent_tools::place::VolumeFacts;
use cmdr_fs::app_path::NativeRefusal;
use cmdr_fs::deadline::SESSION_IO_TIMEOUT;
use cmdr_operations::MutationError;

#[derive(serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardReadResult {
    paths: Vec<String>,
    is_cut: bool,
    /// Per-path top-level kind, index-aligned with `paths`: `Some(true)` =
    /// directory, `Some(false)` = file, `None` = unknown (stat failed). Lets the
    /// paste path split the completion toast into files vs. folders without
    /// walking trees. Clipboard file URLs are always real local paths, so in
    /// practice these resolve; `None` falls back to the flattened wording, and is
    /// every answer for files on a server or a phone, which aren't asked about.
    is_directory: Vec<Option<bool>>,
    /// Set for files on a server or a phone (`clipboard::remote`), `None` for local ones.
    remote_source: Option<RemoteClipboardSource>,
}

/// Where the clipboard's files on a server or a phone come from.
#[derive(Debug, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteClipboardSource {
    /// Their volume, by the id it has now.
    volume_id: VolumeId,
    /// Why a move of them starts only once the person has seen what goes where, or `None` when it needs
    /// no question: the clipboard still holds what this running Cmdr put there last.
    move_doubt: Option<MoveDoubt>,
}

/// The rows as the clipboard names them, each crossed at the edge to its PLAIN native path (no
/// `\\?\` on Windows: other apps read `CF_HDROP` as plain paths; macOS and Linux have one form).
/// A row with no native form (a phone, a server path, a `..`) refuses the WHOLE set, as the
/// frontend sorts them (`clipboard-operations.ts`; those go through [`write_remote`]): a partial copy would put a subset on the
/// clipboard under a toast saying the copy happened. So does a row whose plain form would name a
/// different file (Windows: a long path, a trailing dot, `CON`), naming it.
fn native_rows(rows: &[String]) -> Result<Vec<PathBuf>, ClipboardFilesError> {
    if rows.is_empty() {
        return Err(ClipboardFilesError::NothingToCopy);
    }
    rows.iter().map(|row| native_row(row)).collect()
}

fn native_row(row: &str) -> Result<PathBuf, ClipboardFilesError> {
    let Ok(Some(path)) = crate::commands::wire_path::app_path(row) else {
        return Err(ClipboardFilesError::NothingToCopy);
    };
    match path.to_native_plain() {
        Ok(native) => Ok(native),
        Err(NativeRefusal::NotPlainSafe(_)) => Err(ClipboardFilesError::NoPlainPath { path: row.to_string() }),
        Err(_) => Err(ClipboardFilesError::NothingToCopy),
    }
}

/// The app paths the frontend works in for the native paths the clipboard held (`C:\x` is
/// `C:/x`), through `read` (the OS arm's `app_text`). One that names no file for certain refuses
/// the WHOLE paste, naming it: pasting the rest would move or copy a subset under a toast saying
/// the paste happened.
fn app_texts(
    natives: &[PathBuf],
    read: impl Fn(&std::path::Path) -> Option<String>,
) -> Result<Vec<String>, ClipboardFilesError> {
    natives
        .iter()
        .map(|native| {
            read(native).ok_or_else(|| {
                log::warn!(
                    target: "clipboard",
                    "Refused a paste: a path names no file for certain: {}",
                    cmdr_fs::log_private::LogPrivate::path(native)
                );
                ClipboardFilesError::UnreadablePath {
                    path: native.to_string_lossy().into_owned(),
                }
            })
        })
        .collect()
}

/// A cut that didn't reach the clipboard leaves no earlier cut armed: Cmdr's cut state goes, and
/// so does the clipboard's move mark while it still holds that earlier cut of Cmdr's, so the next
/// paste copies (or finds the clipboard empty) instead of moving files the person moved on from.
async fn disarm_earlier_cut() {
    let earlier = clipboard::get_cut_state();
    // An entry's cut goes with it: its next paste asks first, as one this run didn't write.
    clipboard::clear_cut_state();
    let Some(earlier) = earlier else {
        return;
    };
    if let Err(error) = off_runtime(move || clipboard::platform::drop_cut_mark(earlier)).await {
        log::warn!(target: "clipboard", "Couldn't drop the earlier cut's mark: {error:?}");
    }
}

/// Runs a blocking clipboard call off the async runtime: the OS answers at once, or after the
/// arm's bounded retries while another app holds the clipboard.
pub(super) async fn off_runtime<T: Send + 'static>(
    call: impl FnOnce() -> Result<T, ClipboardFilesError> + Send + 'static,
) -> Result<T, ClipboardFilesError> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|e| ClipboardFilesError::Unexpected {
            detail: format!("the clipboard task didn't finish: {e}"),
        })?
}

/// Writes `rows` to the clipboard for `intent`, answering how many went.
async fn write_rows(
    app: tauri::AppHandle,
    rows: &[String],
    intent: ClipboardIntent,
) -> Result<usize, ClipboardFilesError> {
    let written = match native_rows(rows) {
        Ok(paths) => {
            let to_write = paths.clone();
            off_runtime(move || clipboard::platform::write_file_urls(app, to_write, intent))
                .await
                .map(|write_count| (paths, write_count))
        }
        Err(refused) => Err(refused),
    };
    let (paths, write_count) = match written {
        Ok(written) => written,
        Err(refused) => {
            if intent == ClipboardIntent::Cut {
                disarm_earlier_cut().await;
            }
            return Err(refused);
        }
    };
    let count = paths.len();
    match intent {
        ClipboardIntent::Copy => clipboard::clear_cut_state(),
        ClipboardIntent::Cut => clipboard::set_cut_state(paths, write_count),
    }
    Ok(count)
}

/// Writes the given paths to the system clipboard and clears any cut state.
///
/// Paths by value, never row numbers: the frontend resolves a pane's selection
/// through the revision-checked `get_selection_snapshot` first, because a watcher
/// insert renumbers rows and old row numbers would name the neighbor.
#[tauri::command]
#[specta::specta]
pub async fn copy_paths_to_clipboard(app: tauri::AppHandle, paths: Vec<String>) -> Result<usize, ClipboardFilesError> {
    write_rows(app, &paths, ClipboardIntent::Copy).await
}

/// Writes the given paths directly to the system clipboard and marks them as cut.
#[tauri::command]
#[specta::specta]
pub async fn cut_paths_to_clipboard(app: tauri::AppHandle, paths: Vec<String>) -> Result<usize, ClipboardFilesError> {
    write_rows(app, &paths, ClipboardIntent::Cut).await
}

/// Puts files on a server or a phone on the clipboard, for a paste within Cmdr; other apps get their
/// names. By volume and app path, as the pane holds them.
#[tauri::command]
#[specta::specta]
pub async fn copy_remote_paths_to_clipboard(
    app: tauri::AppHandle,
    volume_id: String,
    paths: Vec<String>,
) -> Result<usize, ClipboardFilesError> {
    write_remote_rows(app, VolumeId::from_wire(volume_id), paths, ClipboardIntent::Copy).await
}

/// [`copy_remote_paths_to_clipboard`] as a cut: the paste moves them.
#[tauri::command]
#[specta::specta]
pub async fn cut_remote_paths_to_clipboard(
    app: tauri::AppHandle,
    volume_id: String,
    paths: Vec<String>,
) -> Result<usize, ClipboardFilesError> {
    write_remote_rows(app, VolumeId::from_wire(volume_id), paths, ClipboardIntent::Cut).await
}

async fn write_remote_rows(
    app: tauri::AppHandle,
    volume_id: VolumeId,
    rows: Vec<String>,
    intent: ClipboardIntent,
) -> Result<usize, ClipboardFilesError> {
    let facts = crate::location::facts::now().await;
    let write = move |files| clipboard::platform::write_remote_entry(app, files);
    write_remote(EntryKey::of_this_installation, facts, volume_id, rows, intent, write).await
}

/// [`write_remote_rows`] over an injected key, injected facts, and an injected clipboard write.
async fn write_remote(
    key: fn() -> EntryKey,
    facts: VolumeFacts,
    volume_id: VolumeId,
    rows: Vec<String>,
    intent: ClipboardIntent,
    write: impl FnOnce(CarriedFiles) -> Result<WriteCount, ClipboardFilesError> + Send + 'static,
) -> Result<usize, ClipboardFilesError> {
    let count = rows.len();
    let written = off_runtime(move || {
        let key = key();
        let files = remote::carry(&key, &facts, &volume_id, &rows, intent)?;
        let mark = EntryMark::of(&files.entry);
        let mut cut_places = Vec::new();
        if intent == ClipboardIntent::Cut {
            // As a paste will name them, and as the pane's own operations do.
            if let Ok(placed) = remote::read(&key, &files.entry).and_then(|entry| remote::place(&key, &facts, &entry)) {
                cut_places = clipboard_rest::RemoteCut::new(placed.volume_id, placed.paths).places();
            }
            cut_places.extend(rows);
        }
        let write_count = write(files)?;
        Ok((mark, write_count, cut_places))
    })
    .await;
    match written {
        Ok((mark, write_count, cut_places)) => {
            // ❗ In place of the cut state of local files, which this write took off the clipboard.
            clipboard::set_entry(mark, write_count, &cut_places);
            log::info!(target: "clipboard", "Put {count} item(s) of a server or phone on the clipboard ({intent:?})");
            Ok(count)
        }
        Err(refused) => {
            if intent == ClipboardIntent::Cut {
                disarm_earlier_cut().await;
            }
            Err(refused)
        }
    }
}

/// Reads file URLs from the system clipboard and checks whether they were cut: marked so by the
/// clipboard itself (Windows' `Preferred DropEffect`, an Explorer Ctrl+X), or by Cmdr's own cut
/// state.
///
/// The newest write wins: a clipboard written since the recorded cut, with the same files too, pastes as
/// a copy and clears it. Files Cmdr itself moved or deleted since aren't part of the cut.
///
/// Files on a server or a phone come first: a clipboard holds one or the other, since every write
/// replaces all of it.
#[tauri::command]
#[specta::specta]
pub async fn read_clipboard_files(app: tauri::AppHandle) -> Result<ClipboardReadResult, ClipboardFilesError> {
    let reader = app.clone();
    let entry = off_runtime(move || clipboard::platform::read_remote_entry(reader)).await?;
    let Some(held) = entry else {
        clipboard::doubt_about_entry(None);
        let (ender, teller) = (app.clone(), app.clone());
        return read_for_paste(
            move || clipboard::platform::read_file_urls(app),
            move |was, left, rest_is_on| clipboard::platform::end_cut(ender, was, left, rest_is_on),
            clipboard_rest::tell_windows(teller),
        )
        .await;
    };
    let facts = crate::location::facts::now().await;
    let teller = clipboard_rest::tell_windows(app.clone());
    let end_cut = move |mark, left, rest_is_on| clipboard::platform::end_remote_cut(app, mark, left, rest_is_on);
    read_remote_for_paste(EntryKey::of_this_installation, facts, held, end_cut, teller).await
}

/// The paste's read of an entry of files on a server or a phone: `held` as the clipboard had
/// it, placed among `facts`. Once a move of a cut ends, `end_cut` puts what it left on the clipboard
/// in the entry's place, or takes the entry off.
async fn read_remote_for_paste(
    key: fn() -> EntryKey,
    facts: VolumeFacts,
    held: HeldEntry,
    end_cut: impl FnOnce(EntryMark, Option<CarriedFiles>, RestIsOn) + Send + 'static,
    tell: clipboard_rest::TellRestLeft,
) -> Result<ClipboardReadResult, ClipboardFilesError> {
    // Whatever cut was read before, this isn't it.
    clipboard::cut_paste::note_read(&[], None, None);
    let HeldEntry { bytes, write_count } = held;
    let (mark, facts, read) = off_runtime(move || {
        let key = key();
        let read =
            remote::read(&key, &bytes).and_then(|entry| Ok((entry.intent, remote::place(&key, &facts, &entry)?)));
        Ok((EntryMark::of(&bytes), facts, read))
    })
    .await?;
    // ❗ Before a refusal returns: an entry nobody can paste ends the last one written too.
    let mut move_doubt = clipboard::doubt_about_entry(Some((&mark, write_count)));
    let (intent, mut placed) = read?;
    let is_cut = intent == ClipboardIntent::Cut;
    if is_cut {
        // ❗ The clipboard can still name what a move already took: its end asks the source first.
        let still_cut = clipboard::cut_paste::still_on(&mark, placed.paths.clone());
        let nothing_left = still_cut.is_empty();
        if nothing_left {
            // A used-up cut on its way off the clipboard, or put back by another app.
            move_doubt = Some(MoveDoubt::AlreadyMoved);
        } else {
            placed.paths = still_cut;
        }
        let volume_id = placed.volume_id.clone();
        // What nobody could ask about when the last move ended: its place may be empty by now.
        let unsure = clipboard::cut_paste::unsure_of(&mark, &placed.paths);
        if !unsure.is_empty() {
            let gone = clipboard_rest::gone_by_now(volume_id.clone(), unsure, SESSION_IO_TIMEOUT).await;
            clipboard::cut_paste::take_off(&mark, gone);
            placed.paths = clipboard::cut_paste::still_on(&mark, placed.paths);
        }
        let on_volume = clipboard_rest::RemoteCut::new(volume_id.clone(), placed.paths).without_left(&mark);
        placed.paths = on_volume.paths().to_vec();
        if placed.paths.is_empty() {
            // Cmdr took every one of them another way, so the cut has nothing left to move.
            clipboard::use_up_entry(&mark);
            if clipboard::cut_paste::hand_line_on(&mark, None) {
                end_cut(mark, None, Box::new(|| {}));
            }
            return Ok(no_files());
        }
        let (cut, placed_paths) = (placed.paths.len(), placed.paths.clone());
        // ❗ Where the person is asked first, everything is.
        let first_try = clipboard::first_try_of_entry(&mark).filter(|_| move_doubt.is_none());
        let owed: Owed = Box::new(move |operation_id, mut end| {
            clipboard::cut_paste::take_off(&mark, on_volume.taken(&end));
            if end == CutEnd::UsedUp {
                if let Some(held) = clipboard::cut_paste::entry_now(&mark)
                    && clipboard::cut_paste::hand_line_on(&held, None)
                {
                    clipboard::use_up_entry(&held);
                    end_cut(held, None, Box::new(|| {}));
                }
                return;
            }
            let operation_id = operation_id.clone();
            if let Some(held) = clipboard::cut_paste::entry_now(&mark) {
                clipboard::entry_is_asked_about(&held);
                if let Some(first_try) = end.take_first_try() {
                    clipboard::note_first_try_of_entry(&held, first_try);
                }
            }
            tauri::async_runtime::spawn(async move {
                let left = on_volume.left(end).await;
                let mut surely_there = left.paths.clone();
                surely_there.retain(|path| !left.unsure.contains(path));
                let surely_there = clipboard_rest::RemoteCut::new(volume_id.clone(), surely_there);
                if !left.unsure.is_empty() {
                    let count = left.unsure.len();
                    log::info!(target: "clipboard", "Nobody could say whether {count} cut item(s) moved, so the next paste asks");
                    clipboard::cut_paste::note_unsure(&mark, left.unsure);
                    if let Some(held) = clipboard::cut_paste::entry_now(&mark) {
                        clipboard::entry_is_unsure(&held);
                    }
                }
                if let Some(held) = clipboard::cut_paste::entry_now(&mark) {
                    clipboard::entry_is_known(&held);
                }
                let left = clipboard::cut_paste::still_on(&mark, left.paths);
                let count = left.len();
                log::info!(target: "clipboard", "A move of cut items stopped early: {count} of {cut} stay cut");
                if count == cut {
                    return;
                }
                let stays: HashSet<&String> = left.iter().collect();
                clipboard::cut_paste::take_off(&mark, placed_paths.into_iter().filter(|path| !stays.contains(path)));
                leave_remote_rest(
                    key,
                    facts,
                    volume_id,
                    mark,
                    left,
                    end_cut,
                    Box::new(move || {
                        if surely_there.waits(&mark) {
                            tell(operation_id);
                        }
                    }),
                )
                .await;
            });
        });
        clipboard::cut_paste::note_read(&placed.paths, Some(owed), first_try);
    }
    Ok(ClipboardReadResult {
        is_cut,
        is_directory: vec![None; placed.paths.len()],
        remote_source: Some(RemoteClipboardSource {
            volume_id: placed.volume_id,
            move_doubt,
        }),
        paths: placed.paths,
    })
}

/// Puts the items `left` of the cut `mark` names on the clipboard, as a cut of the same volume.
/// Without any, or when they can't be carried, the cut goes: ❌ never the old one, which names files
/// that moved. Another paste of the same cut can end meanwhile, so it starts over when the entry it
/// was about to replace is no longer the one there.
async fn leave_remote_rest(
    key: fn() -> EntryKey,
    facts: VolumeFacts,
    volume_id: VolumeId,
    mark: EntryMark,
    left: Vec<String>,
    end_cut: impl FnOnce(EntryMark, Option<CarriedFiles>, RestIsOn) + Send + 'static,
    rest_is_on: RestIsOn,
) {
    let ended = off_runtime(move || {
        let mut left = left;
        while let Some(held) = clipboard::cut_paste::entry_now(&mark) {
            left = clipboard::cut_paste::still_on(&mark, left);
            let files = if left.is_empty() {
                Ok(None)
            } else {
                remote::carry(&key(), &facts, &volume_id, &left, ClipboardIntent::Cut).map(Some)
            };
            let rest = match &files {
                Ok(Some(files)) => Some(EntryMark::of(&files.entry)),
                Ok(None) | Err(_) => None,
            };
            if !clipboard::cut_paste::hand_line_on(&held, rest) {
                continue;
            }
            match rest {
                Some(rest) => clipboard::hand_entry_on(&held, rest),
                None => clipboard::use_up_entry(&held),
            }
            let refused = files.as_ref().err().cloned();
            end_cut(held, files.unwrap_or(None), rest_is_on);
            return refused.map_or(Ok(()), Err);
        }
        Ok(())
    })
    .await;
    if let Err(error) = ended {
        log::warn!(target: "clipboard", "Couldn't put the rest of a cut on the clipboard: {error:?}");
    }
}

/// [`read_clipboard_files`] over an injected clipboard read, and an injected `end_cut` for what the
/// end of a cut's move does to the clipboard. It reads again when Cmdr's own last write changed meanwhile.
async fn read_for_paste(
    read: impl FnOnce() -> Result<ClipboardFiles, ClipboardFilesError> + Clone + Send + 'static,
    end_cut: impl FnOnce(ClipboardFiles, CutLeft, RestIsOn) + Send + 'static,
    tell: clipboard_rest::TellRestLeft,
) -> Result<ClipboardReadResult, ClipboardFilesError> {
    // Ends: each turn takes another change in the moment of one read.
    let (held, own_cut) = loop {
        let before = clipboard::changes();
        let held = off_runtime(read.clone()).await?;
        match clipboard::held_cut(&held, before) {
            Ok(own_cut) => break (held, own_cut),
            Err(clipboard::ReadAgain) => {
                log::debug!(target: "clipboard", "The cut changed while a paste read it, so it reads again");
            }
        }
    };
    let (mut clipboard_paths, marked_cut) = (held.paths.clone(), held.marked_cut);
    let cut_by_cmdr = own_cut.as_ref().is_some_and(|cut| cut.waits);

    if marked_cut && every_source_is_gone(clipboard_paths.clone()).await {
        return Ok(used_up_cut(clipboard_paths, cut_by_cmdr).await);
    }
    let is_cut = marked_cut || cut_by_cmdr;
    let mut first_try = None;
    if is_cut && let Some(cut) = own_cut {
        clipboard_paths = clipboard_rest::keep(clipboard_paths, &cut.stays);
        if clipboard_paths.is_empty() {
            log::info!(target: "clipboard", "Every cut item moved or went another way since, so the cut is over");
            clipboard::cut_paste::note_read(&[], None, None);
            clipboard::clear_cut_state();
            end_cut(held, CutLeft::Files(Vec::new()), Box::new(|| {}));
            return Ok(no_files());
        }
        first_try = cut.first_try;
    }

    let paths = app_texts(&clipboard_paths, clipboard::platform::app_text)?;
    let owed = is_cut.then(|| -> Owed {
        let (paths, natives) = (paths.clone(), clipboard_paths.clone());
        Box::new(move |operation_id, mut end| {
            let operation_id = operation_id.clone();
            // ❗ While the cut is still that move's, so the rest it leaves has it from the start.
            if let Some(first_try) = end.take_first_try() {
                clipboard::note_first_try_of_cut(&operation_id, first_try);
            }
            tauri::async_runtime::spawn_blocking(move || {
                let left = clipboard_rest::of_local(natives, &paths, end);
                // A move that took nothing left no "rest": the cut is what it was.
                let mut rest_of_it = Vec::new();
                if let CutLeft::Files(rest) = &left {
                    let (count, cut) = (rest.len(), paths.len());
                    log::info!(target: "clipboard", "A move of cut items stopped early: {count} of {cut} stay cut");
                    if count < cut {
                        rest_of_it.clone_from(rest);
                    }
                }
                let rest_is_on: RestIsOn = Box::new(move || {
                    if clipboard::cut_waits(&rest_of_it) {
                        tell(operation_id);
                    }
                });
                end_cut(held, left, rest_is_on);
            });
        })
    });
    clipboard::cut_paste::note_read(&paths, owed, first_try);

    // Resolve each path's top-level kind so the paste completion toast can split
    // files vs. folders. One batched stat off the main thread (the pasteboard
    // read already happened above); per-item failures map to `None`, never an
    // error for the batch. Clipboard URLs are real local paths, so this is fast.
    let paths_for_stat = paths.clone();
    let is_directory =
        tokio::task::spawn_blocking(move || crate::commands::file_system::stat_paths_kinds_blocking(&paths_for_stat))
            .await
            .unwrap_or_else(|_| vec![None; paths.len()]);

    Ok(ClipboardReadResult {
        paths,
        is_cut,
        is_directory,
        remote_source: None,
    })
}

/// Whether none of a cut's files is where the clipboard names it: another app already pasted the
/// cut (Explorer moves a Cmdr cut, and with no data object to answer, nothing tells Cmdr; #1478).
/// Only a file that's surely gone from a folder still there counts ([`moved_away`]); anything else
/// still pastes, and fails typed with its own wording.
async fn every_source_is_gone(natives: Vec<PathBuf>) -> bool {
    tokio::task::spawn_blocking(move || !natives.is_empty() && natives.iter().all(|native| moved_away(native)))
        .await
        .unwrap_or(false)
}

/// The file is "not found" while its folder reads as a folder: moved away. ❗ A missing DRIVE
/// (a pulled stick, a volume not mounted yet) answers "not found" too (Windows'
/// `ERROR_PATH_NOT_FOUND`), so a parent that's missing, unreadable, or not a folder means the
/// cut isn't used up: the paste then fails honestly ("the drive went away"), ❌ never a silently
/// lost cut. Any other error on the file itself (`NotADirectory`, a permission) isn't "gone".
pub(super) fn moved_away(native: &std::path::Path) -> bool {
    let file_is_missing = std::fs::symlink_metadata(native).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    file_is_missing
        && native
            .parent()
            .is_some_and(|folder| std::fs::metadata(folder).is_ok_and(|m| m.is_dir()))
}

/// A cut someone else already pasted is used up, as a cut pasted in Explorer is: the paste finds
/// no files (the frontend's quiet "No files on the clipboard"), ❌ never a move that fails on files
/// that are gone. Cmdr's own cut also leaves the clipboard, so the next Ctrl+V finds it empty
/// too; another app's cut stays that app's to end.
async fn used_up_cut(natives: Vec<PathBuf>, cut_by_cmdr: bool) -> ClipboardReadResult {
    log::info!(
        target: "clipboard",
        "The clipboard's cut of {} item(s) was already pasted elsewhere: its files are gone",
        natives.len()
    );
    clipboard::cut_paste::note_read(&[], None, None);
    if cut_by_cmdr {
        clipboard::clear_cut_state();
        if let Err(error) = off_runtime(move || clipboard::platform::drop_cut_mark(natives)).await {
            log::warn!(target: "clipboard", "Couldn't empty the used-up cut off the clipboard: {error:?}");
        }
    }
    no_files()
}

/// The read of a clipboard with nothing to paste as files.
fn no_files() -> ClipboardReadResult {
    ClipboardReadResult {
        paths: Vec::new(),
        is_cut: false,
        is_directory: Vec::new(),
        remote_source: None,
    }
}

/// Reads plain text from the system clipboard.
///
/// Used by the frontend to paste text into input fields. Going through Rust bypasses
/// WebKit's `navigator.clipboard.readText()` permission popup.
#[tauri::command]
#[specta::specta]
pub async fn read_clipboard_text(app: tauri::AppHandle) -> Result<Option<String>, String> {
    clipboard::platform::read_text(app)
}

/// Reads the highest-intent non-file clipboard flavor (image / PDF / text) and
/// writes it into `directory` as a new `pasted.<ext>` file. Answers
/// `Done { file }` with the created file's name + kind (`file: None` = nothing
/// pasteable, the typed no-op the frontend treats as "no file created", NOT an
/// error), or `StillRunning` past the reply deadline with the real end on
/// `clipboard-paste-settled`.
///
/// Thin edge: reads the RAW pasteboard flavors on the main thread (NSPasteboard is
/// main-thread-only), then picks the flavor + converts TIFF→PNG OFF the main
/// thread (that decode can be hundreds of ms — never on the UI thread), and hands
/// the result to `clipboard::paste_file::write_payload_replying`.
/// `directory` is tilde-expanded for the local `root` volume only.
#[tauri::command]
#[specta::specta]
pub async fn paste_clipboard_as_file(
    app: tauri::AppHandle,
    volume_id: Option<String>,
    directory: String,
) -> Result<clipboard::PasteClipboardReply, MutationError> {
    let volume_id = volume_id.map(VolumeId::from_wire);
    clipboard::platform::paste_as_file(app, volume_id, directory).await
}

#[cfg(test)]
#[path = "clipboard_remote_test.rs"]
mod clipboard_remote_test;

#[cfg(test)]
#[path = "clipboard_local_cut_test.rs"]
mod clipboard_local_cut_test;

#[cfg(test)]
mod tests {
    use super::{ClipboardFiles, ClipboardFilesError, app_texts, disarm_earlier_cut, native_rows, read_for_paste};

    /// Every row crosses, in order; one row with no native file (a server's, a `..`) refuses the
    /// whole set, ❌ never a quiet subset under a "copied" toast.
    #[test]
    fn the_rows_cross_together_or_not_at_all() {
        let dir = crate::test_support::AppTestDir::new("clipboard_rows");
        let a = format!("{}/a.txt", dir.app_path().wire());
        let b = format!("{}/b.txt", dir.app_path().wire());
        let crossed = native_rows(&[a.clone(), b.clone()]).expect("both cross");
        assert_eq!(crossed.len(), 2);
        assert!(crossed[0].ends_with("a.txt") && crossed[1].ends_with("b.txt"));
        assert_eq!(
            native_rows(&[a.clone(), "sftp://testnas.local:22/x".to_string()]),
            Err(ClipboardFilesError::NothingToCopy)
        );
        assert_eq!(
            native_rows(&[a, format!("{b}/../c.txt")]),
            Err(ClipboardFilesError::NothingToCopy)
        );
        assert_eq!(native_rows(&[]), Err(ClipboardFilesError::NothingToCopy));
    }

    /// Windows: a row whose plain form names another file (Win32 strips a trailing dot) refuses
    /// the set by name: Explorer would read `CF_HDROP`'s `dup.` as `dup`.
    #[cfg(windows)]
    #[test]
    fn a_row_with_no_plain_form_refuses_the_set_by_name() {
        let dir = crate::test_support::AppTestDir::new("clipboard_plain");
        let fine = format!("{}/a.txt", dir.app_path().wire());
        let dotted = format!("{}/dup.", dir.app_path().wire());
        assert_eq!(
            native_rows(&[fine, dotted.clone()]),
            Err(ClipboardFilesError::NoPlainPath { path: dotted })
        );
    }

    /// A native path off the clipboard reads back as the app path the panes speak, so the move
    /// it starts names the same path the cut ledger noted.
    #[test]
    fn a_native_clipboard_path_reads_as_its_app_path() {
        let dir = crate::test_support::AppTestDir::new("clipboard_app_text");
        let app = format!("{}/a.txt", dir.app_path().wire());
        let native = dir.app_path().to_native().expect("native").join("a.txt");
        assert_eq!(
            app_texts(std::slice::from_ref(&native), crate::clipboard::platform::app_text),
            Ok(vec![app])
        );
    }

    /// One path that names no file for certain refuses the whole paste, naming it: ❌ never a
    /// silent subset.
    #[test]
    fn one_unreadable_path_refuses_the_whole_paste() {
        let dir = crate::test_support::AppTestDir::new("clipboard_unreadable");
        let native = dir.app_path().to_native().expect("native");
        let fine = native.join("a.txt");
        let odd = native.join("odd");
        let read = |p: &std::path::Path| (!p.ends_with("odd")).then(|| p.to_string_lossy().into_owned());
        assert_eq!(
            app_texts(&[fine, odd.clone()], read),
            Err(ClipboardFilesError::UnreadablePath {
                path: odd.to_string_lossy().into_owned()
            })
        );
    }

    /// A refused cut leaves no earlier cut armed: the next paste mustn't move the files cut
    /// before it.
    #[tokio::test]
    async fn a_refused_cut_disarms_the_earlier_cut() {
        let dir = crate::test_support::AppTestDir::new("clipboard_disarm");
        crate::clipboard::set_cut_state(
            vec![dir.app_path().to_native().expect("native").join("earlier.txt")],
            None,
        );
        disarm_earlier_cut().await;
        assert_eq!(crate::clipboard::get_cut_state(), None);
    }

    /// A cut another app already pasted (every file gone from where the clipboard names it) is
    /// used up: the paste finds no files and Cmdr's cut state goes, ❌ never a move that fails on
    /// files that are gone (#1478).
    #[tokio::test]
    async fn a_cut_whose_files_are_all_gone_reads_as_no_files() {
        let dir = crate::test_support::AppTestDir::new("clipboard_used_up");
        let native = dir.app_path().to_native().expect("native");
        let gone = vec![native.join("x1.txt"), native.join("x2.txt")];
        crate::clipboard::set_cut_state(gone.clone(), None);
        let read = read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths: gone,
                    marked_cut: true,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");
        assert!(read.paths.is_empty(), "got {:?}", read.paths);
        assert!(!read.is_cut);
        assert_eq!(crate::clipboard::get_cut_state(), None);
    }

    /// A cut with one file still there pastes as a move, as before: only a cut wholly gone is
    /// used up.
    #[tokio::test]
    async fn a_cut_with_a_file_still_there_still_moves() {
        let dir = crate::test_support::AppTestDir::new("clipboard_cut_left");
        let native = dir.app_path().to_native().expect("native");
        std::fs::write(native.join("here.txt"), b"x").expect("a source");
        let paths = vec![native.join("here.txt"), native.join("gone.txt")];
        let read = read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths,
                    marked_cut: true,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");
        assert_eq!(read.paths.len(), 2);
        assert!(read.is_cut);
    }

    /// Reads a Cmdr cut of `paths` and asserts it still pastes as a move of them, cut kept.
    async fn assert_cut_kept(paths: Vec<std::path::PathBuf>) {
        crate::clipboard::set_cut_state(paths.clone(), None);
        let on_clipboard = paths.clone();
        let read = read_for_paste(
            move || {
                Ok(ClipboardFiles {
                    paths: on_clipboard,
                    marked_cut: true,
                    write_count: None,
                })
            },
            |_, _, _| {},
            Box::new(|_| {}),
        )
        .await
        .expect("a read");
        assert_eq!(read.paths.len(), paths.len(), "the paste still names the cut");
        assert!(read.is_cut);
        assert_eq!(crate::clipboard::get_cut_state(), Some(paths), "the cut stays");
    }

    /// A cut whose FOLDER is gone (a pulled stick, a drive not mounted yet: Windows says "not
    /// found" for those too) isn't used up: the paste fails honestly, ❌ never a lost cut.
    #[tokio::test]
    async fn a_cut_whose_folder_is_gone_keeps_the_cut() {
        let dir = crate::test_support::AppTestDir::new("clipboard_folder_gone");
        let unplugged = dir.app_path().to_native().expect("native").join("unplugged");
        assert_cut_kept(vec![unplugged.join("a.txt")]).await;
    }

    /// A source whose stat fails with anything but "not found" (here `NotADirectory`: a file
    /// named as a folder) isn't gone: the cut stays and the paste moves, failing typed.
    #[tokio::test]
    async fn a_cut_whose_source_stat_fails_otherwise_keeps_the_cut() {
        let dir = crate::test_support::AppTestDir::new("clipboard_stat_fails");
        let file = dir.app_path().to_native().expect("native").join("file.txt");
        std::fs::write(&file, b"x").expect("a file");
        assert_cut_kept(vec![file.join("child")]).await;
    }
}
