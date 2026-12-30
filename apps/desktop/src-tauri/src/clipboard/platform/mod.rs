//! How each OS reaches its clipboard. A platform seam (`docs/guides/platform-seams.md`); the
//! commands above it (`commands/clipboard.rs`) and the cut state are portable.

use std::future::Future;
use std::path::PathBuf;

use cmdr_operations::MutationError;
use tauri::AppHandle;

use super::remote::{CarriedFiles, EntryMark};
use super::{
    ClipboardFiles, ClipboardFilesError, ClipboardIntent, CutLeft, HeldEntry, PasteClipboardReply, WriteCount,
};

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod unsupported;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod arboard_text;

/// A native path as the app path text the frontend works in (`AppPathBuf::from_native`),
/// or its lossy text for a name no app path holds without an escape: macOS's and Linux's answer.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn posix_app_text(native: &std::path::Path) -> String {
    cmdr_fs::app_path::AppPathBuf::from_native(native)
        .map(|path| path.wire().into_owned())
        .unwrap_or_else(|_| native.to_string_lossy().into_owned())
}

// The Windows Shell's file formats as bytes (`CF_HDROP`, `Preferred DropEffect`): pure, so every
// OS's tests pin them.
#[cfg(any(target_os = "windows", test))]
mod shell_formats;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(AppHandle, Vec<PathBuf>, ClipboardIntent) -> Result<WriteCount, ClipboardFilesError> = write_file_urls;
    let _: fn(AppHandle) -> Result<ClipboardFiles, ClipboardFilesError> = read_file_urls;
    let _: fn(&AppHandle, String) -> Result<(), String> = write_text;
    let _: fn(AppHandle) -> Result<Option<String>, String> = read_text;
    let _: fn(AppHandle, ClipboardFiles, CutLeft) = end_cut;
    let _: fn(&std::path::Path) -> Option<String> = app_text;
    let _: fn(Vec<PathBuf>) -> Result<(), ClipboardFilesError> = drop_cut_mark;
    let _: fn(Vec<PathBuf>, Vec<PathBuf>) = take_off_cut;
    let _: fn(AppHandle, CarriedFiles) -> Result<WriteCount, ClipboardFilesError> = write_remote_entry;
    let _: fn(AppHandle) -> Result<Option<HeldEntry>, ClipboardFilesError> = read_remote_entry;
    let _: fn(AppHandle, EntryMark, Option<CarriedFiles>) = end_remote_cut;
    // An `async fn` doesn't coerce to a fn pointer, so this pin names its arguments and the output its
    // future resolves to.
    let _: fn(AppHandle) = |app| {
        fn resolves_to<T, F: Future<Output = T>>(_: F) {}
        resolves_to::<Result<PasteClipboardReply, MutationError>, _>(paste_as_file(app, None, String::new()));
    };
}

/// Puts `paths` (native, plain form) on the clipboard as files for `intent`, and as their text,
/// one per line. Blocks until the OS answers, retrying a clipboard another app holds open, so
/// the command runs it off the async runtime (`spawn_blocking`). Answers which write this was, where
/// the OS counts them.
pub(crate) use imp::write_file_urls;

/// The files on the clipboard, and whether it marks them cut. Blocks as [`write_file_urls`] does.
pub(crate) use imp::read_file_urls;

/// Puts files on a server or a phone on the clipboard, replacing what it held: the entry in a format
/// of Cmdr's own, and the names as text for every other app. Blocks and answers as
/// [`write_file_urls`] does.
pub(crate) use imp::write_remote_entry;

/// The entry [`write_remote_entry`] put there (this Cmdr, another one, or an app that made it up:
/// `clipboard::remote` reads it), or `None` when the clipboard holds something else. Blocks as
/// [`write_file_urls`] does.
pub(crate) use imp::read_remote_entry;

/// Puts what a move left of a cut on the clipboard, in place of the entry the mark names, or empties
/// it for `None`. Only if the clipboard still holds that very entry: a copy made since stays. Returns
/// at once.
pub(crate) use imp::end_remote_cut;

/// Puts plain `text` on the clipboard, replacing what it held. On macOS, a `playwright-e2e` build
/// writes the in-process mock [`read_text`] reads there, ❌ never the developer's own clipboard.
pub(crate) use imp::write_text;

/// The plain text on the clipboard, or `None` when there's none. Blocks until the OS answers.
pub(crate) use imp::read_text;

/// A paste-as-move of the cut files the clipboard held as `was` ended (`clipboard::cut_paste`): the
/// clipboard holds what's left of them, cut, and nothing once they all moved (Windows tells the
/// source app that too, the way it expects). Only if the clipboard still holds that very cut. Returns
/// at once.
pub(crate) use imp::end_cut;

/// The app path the frontend works in for a native path the clipboard held, or `None` when it
/// names no file for certain (Windows: a plain `C:\x\a.` or `C:\x\CON`, a device, `C:foo`).
/// macOS and Linux keep a name no app path holds without an escape as its lossy text, as before
/// typed crossings: it still names the file there, and a move refuses it typed.
pub(crate) use imp::app_text;

/// A cut Cmdr put on the clipboard (`paths`, from `state.rs`) stops reading as a cut, because a
/// newer cut was refused: the next paste mustn't move the earlier files. Windows empties the
/// clipboard when it still holds exactly that cut; macOS and Linux have no mark to drop.
pub(crate) use imp::drop_cut_mark;

/// Files of Cmdr's own cut of `was` moved or went another way, and `rest` is what's still cut (can be
/// empty). Windows, whose clipboard says "cut" to every app and outlives this process, then holds
/// `rest`, if it still holds that very cut; elsewhere the cut is only in `state.rs`. Returns at once.
pub(crate) use imp::take_off_cut;

/// Writes the clipboard's highest-intent non-file content (image, PDF, text) into `directory`
/// as a new `pasted.<ext>` file, under the instant-mutation reply deadline.
pub(crate) use imp::paste_as_file;
