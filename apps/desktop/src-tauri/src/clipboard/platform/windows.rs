//! Windows: files on the clipboard as the Shell puts them there, so Explorer and Cmdr paste each
//! other's copies and cuts. Plain text through `arboard` (`arboard_text.rs`).
//!
//! - **Write**: `CF_HDROP` (the paths), the registered `Preferred DropEffect` (`DROPEFFECT_MOVE`
//!   on a cut, `DROPEFFECT_COPY` on a copy), and `CF_UNICODETEXT` (the paths, one per line),
//!   through the plain clipboard API. Why not `OleSetClipboard`: `DETAILS.md` § "Windows".
//! - **Read**: `CF_HDROP` through `DragQueryFileW` (it reads the ANSI form too), and the cut mark
//!   from `Preferred DropEffect`.
//! - **After a paste-as-move took a whole marked cut** ([`end_cut`]): `Paste Succeeded` with
//!   `DROPEFFECT_MOVE` on the source's data object (`OleGetClipboard`), then the clipboard
//!   emptied if the source left the cut on it, so a cut pastes once, as Explorer's does. One that
//!   left something behind puts the rest on the clipboard, cut.
//!
//! ❗ The clipboard is one system-wide lock another app can hold: every open retries a bounded
//! number of times, on a blocking thread, never the main thread.

use std::ffi::OsString;
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::time::Duration;

use tauri::AppHandle;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, OleGetClipboard, OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::{
    CFSTR_PASTESUCCEEDED, CFSTR_PERFORMEDDROPEFFECT, CFSTR_PREFERREDDROPEFFECT, DragQueryFileW, HDROP,
};
use windows::core::{PCWSTR, w};

use super::super::remote::{CarriedFiles, EntryMark};
use super::super::{ClipboardFiles, ClipboardFilesError, ClipboardIntent, CutLeft, HeldEntry, WriteCount};
use super::shell_formats::{self, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE};

pub(crate) use super::arboard_text::{read_text, write_text};
pub(crate) use super::unsupported::paste_as_file;

/// How many times an open is tried before the clipboard counts as busy.
const OPEN_ATTEMPTS: u32 = 10;
/// The first wait between tries; each next one waits one more step (about 1.1 s in all).
const OPEN_BACKOFF: Duration = Duration::from_millis(20);

/// The OS's words as the typed error's log detail.
fn unexpected(what: &str, error: &windows::core::Error) -> ClipboardFilesError {
    ClipboardFilesError::Unexpected {
        detail: format!("{what}: {error}"),
    }
}

/// The clipboard, open on this thread until dropped. `!Send`: `CloseClipboard` must run on the
/// thread that opened it.
struct OpenClipboardGuard {
    _thread_bound: PhantomData<*const ()>,
}

impl OpenClipboardGuard {
    /// Opens the clipboard, retrying while another app holds it.
    fn acquire() -> Result<Self, ClipboardFilesError> {
        for attempt in 0..OPEN_ATTEMPTS {
            // SAFETY: `OpenClipboard(None)` takes no pointers; a success is balanced by `Drop`'s
            // `CloseClipboard` on this same thread (the guard is `!Send`). No owner window:
            // everything is rendered up front, so nothing asks an owner for a delayed format.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self {
                    _thread_bound: PhantomData,
                });
            }
            std::thread::sleep(OPEN_BACKOFF * (attempt + 1));
        }
        Err(ClipboardFilesError::Busy)
    }
}

impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: balances the successful `OpenClipboard` in `acquire`, on the same thread.
        // a close that fails leaves nothing for a caller to do.
        let _ = unsafe { CloseClipboard() };
    }
}

/// A registered format's id (`Preferred DropEffect`, `Paste Succeeded`), the same for every app.
fn registered_format(name: PCWSTR) -> Result<u32, ClipboardFilesError> {
    // SAFETY: `name` is one of the `windows` crate's static NUL-terminated wide literals.
    let id = unsafe { RegisterClipboardFormatW(name) };
    if id == 0 {
        return Err(unexpected(
            "RegisterClipboardFormatW",
            &windows::core::Error::from_thread(),
        ));
    }
    Ok(id)
}

/// A movable global block holding `bytes`, as the clipboard and `STGMEDIUM` take them. The
/// caller owns it until a taker accepts it.
fn global_with(bytes: &[u8]) -> Result<HGLOBAL, ClipboardFilesError> {
    // SAFETY: a plain allocation of `bytes.len()` bytes (at least one: every caller's block ends
    // in a NUL or holds a DWORD).
    let block = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|e| unexpected("GlobalAlloc", &e))?;
    // SAFETY: `block` is the live movable block just allocated; locking it gives its address.
    let at = unsafe { GlobalLock(block) };
    if at.is_null() {
        let error = windows::core::Error::from_thread();
        // SAFETY: `block` is ours and unlocked; freeing it is the only cleanup it needs.
        // the lock's failure is what the caller hears.
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err(unexpected("GlobalLock", &error));
    }
    // SAFETY: `at` addresses `bytes.len()` writable bytes (the block's size), not overlapping
    // `bytes`, which is a Rust slice.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len()) };
    // SAFETY: balances the `GlobalLock` above. It answers "failed" with no error once the lock
    // count reaches zero, which is the success here.
    // see above; the block stays valid either way.
    let _ = unsafe { GlobalUnlock(block) };
    Ok(block)
}

/// Sets `format` to `bytes` on the open clipboard, which then owns the block.
fn set_format(_open: &OpenClipboardGuard, format: u32, bytes: &[u8]) -> Result<(), ClipboardFilesError> {
    let block = global_with(bytes)?;
    // SAFETY: the clipboard is open on this thread (`_open`) and emptied by us; `block` is a
    // movable global block holding the format's bytes, which the system takes on success.
    if let Err(error) = unsafe { SetClipboardData(format, Some(HANDLE(block.0))) } {
        // SAFETY: the system refused `block`, so it's still ours to free.
        // the refusal is what the caller hears.
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err(unexpected("SetClipboardData", &error));
    }
    Ok(())
}

/// `format`'s bytes on the open clipboard, or `None` when it holds none.
fn read_format(_open: &OpenClipboardGuard, format: u32) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open on this thread (`_open`); the call takes no pointers.
    unsafe { IsClipboardFormatAvailable(format) }.ok()?;
    // SAFETY: as above; the handle stays the clipboard's, valid while it's open.
    let handle = unsafe { GetClipboardData(format) }.ok()?;
    let block = HGLOBAL(handle.0);
    // SAFETY: a clipboard handle for a memory format is a global block.
    let size = unsafe { GlobalSize(block) };
    // SAFETY: as above; locking it gives its address for `size` bytes.
    let at = unsafe { GlobalLock(block) };
    if at.is_null() {
        return None;
    }
    // SAFETY: `at` addresses the block's `size` readable bytes while it's locked.
    let bytes = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), size) }.to_vec();
    // SAFETY: balances the `GlobalLock` above.
    // "failed" with no error is the zero lock count, the success.
    let _ = unsafe { GlobalUnlock(block) };
    Some(bytes)
}

/// The files on the open clipboard, as `DragQueryFileW` lists them (wide or ANSI `CF_HDROP`).
fn read_files(open: &OpenClipboardGuard) -> Result<Vec<PathBuf>, ClipboardFilesError> {
    let format = u32::from(CF_HDROP.0);
    // SAFETY: the clipboard is open on this thread (`open`); the call takes no pointers.
    if unsafe { IsClipboardFormatAvailable(format) }.is_err() {
        return Ok(Vec::new());
    }
    // SAFETY: as above; the handle stays the clipboard's while it's open.
    let handle = unsafe { GetClipboardData(format) }.map_err(|e| unexpected("GetClipboardData(CF_HDROP)", &e))?;
    // A block too small for its own header, or whose list starts past its end, is another app's
    // bug: `DragQueryFileW` would read past it.
    let Some(header) = read_format(open, format) else {
        return Ok(Vec::new());
    };
    if !shell_formats::dropfiles_header_fits(&header) {
        log::warn!(target: "clipboard", "Ignored a malformed CF_HDROP ({} bytes)", header.len());
        return Ok(Vec::new());
    }
    let drop = HDROP(handle.0);
    // SAFETY: `drop` is the clipboard's live `CF_HDROP`; index `u32::MAX` with no buffer asks
    // for the count.
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    for i in 0..count {
        // SAFETY: as above; no buffer asks for the length in units, NUL excluded.
        let len = unsafe { DragQueryFileW(drop, i, None) } as usize;
        if len == 0 {
            continue;
        }
        let mut buffer = vec![0u16; len + 1];
        // SAFETY: as above; `buffer` holds the path and its NUL, and its length is the `cch`.
        let copied = unsafe { DragQueryFileW(drop, i, Some(&mut buffer)) } as usize;
        buffer.truncate(copied);
        if !buffer.is_empty() {
            paths.push(PathBuf::from(OsString::from_wide(&buffer)));
        }
    }
    Ok(paths)
}

/// A path's UTF-16 units, as the Shell's formats carry them.
fn units(path: &std::path::Path) -> Vec<u16> {
    path.as_os_str().encode_wide().collect()
}

/// Puts `paths` on the clipboard as files for `intent`, with their text. The caller crossed them
/// to their plain form (`to_native_plain`), the one other apps read. No count: the clipboard's own
/// mark says whether the newest write was a cut.
pub(crate) fn write_file_urls(
    _app: AppHandle,
    paths: Vec<PathBuf>,
    intent: ClipboardIntent,
) -> Result<WriteCount, ClipboardFilesError> {
    write_files(&paths, intent).map(|()| None)
}

fn write_files(paths: &[PathBuf], intent: ClipboardIntent) -> Result<(), ClipboardFilesError> {
    let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT)?;
    put_files(&OpenClipboardGuard::acquire()?, effect_format, paths, intent)
}

/// [`write_files`] on the open clipboard.
fn put_files(
    open: &OpenClipboardGuard,
    effect_format: u32,
    paths: &[PathBuf],
    intent: ClipboardIntent,
) -> Result<(), ClipboardFilesError> {
    let units: Vec<Vec<u16>> = paths.iter().map(|p| units(p)).collect();
    let effect = match intent {
        ClipboardIntent::Copy => DROPEFFECT_COPY,
        ClipboardIntent::Cut => DROPEFFECT_MOVE,
    };
    // SAFETY: the clipboard is open on this thread (`open`); emptying it makes us its writer.
    unsafe { EmptyClipboard() }.map_err(|e| unexpected("EmptyClipboard", &e))?;
    set_format(open, u32::from(CF_HDROP.0), &shell_formats::dropfiles_block(&units))?;
    set_format(open, effect_format, &shell_formats::effect_bytes(effect))?;
    set_format(open, u32::from(CF_UNICODETEXT.0), &shell_formats::paths_text(&units))?;
    log::info!(target: "clipboard", "Wrote {} file(s) to the clipboard ({intent:?})", paths.len());
    Ok(())
}

/// The files on the clipboard, and whether `Preferred DropEffect` marks them cut.
pub(crate) fn read_file_urls(_app: AppHandle) -> Result<ClipboardFiles, ClipboardFilesError> {
    let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT)?;
    let open = OpenClipboardGuard::acquire()?;
    read_marked_files(&open, effect_format)
}

fn read_marked_files(open: &OpenClipboardGuard, effect_format: u32) -> Result<ClipboardFiles, ClipboardFilesError> {
    let paths = read_files(open)?;
    let marked_cut =
        !paths.is_empty() && read_format(open, effect_format).is_some_and(|bytes| shell_formats::effect_is_cut(&bytes));
    Ok(ClipboardFiles {
        paths,
        marked_cut,
        write_count: None,
    })
}

/// The registered format of an entry of files on a server or a phone (`clipboard::remote`). Every
/// Cmdr build shares it, so they paste each other's.
const REMOTE_ENTRY_FORMAT: PCWSTR = w!("Cmdr remote files");

/// Puts the entry on the clipboard in Cmdr's own format, and the names as text for every other app.
pub(crate) fn write_remote_entry(_app: AppHandle, files: CarriedFiles) -> Result<WriteCount, ClipboardFilesError> {
    write_entry(&files).map(Some)
}

/// Answers which write this was.
fn write_entry(files: &CarriedFiles) -> Result<isize, ClipboardFilesError> {
    let entry_format = registered_format(REMOTE_ENTRY_FORMAT)?;
    let written = {
        let open = OpenClipboardGuard::acquire()?;
        put_entry(&open, entry_format, files)?;
        sequence()
    };
    Ok(count_once_closed(entry_format, &files.entry, written))
}

/// The clipboard's count of changes.
fn sequence() -> isize {
    // SAFETY: takes no arguments.
    unsafe { GetClipboardSequenceNumber() as isize }
}

/// The count that names the write of `entry`, which was `written` before the clipboard closed: closing
/// may add the formats Windows makes itself. ❗ Read only while the clipboard still holds that entry.
/// Otherwise `written` stays, which another app's write has moved past.
fn count_once_closed(entry_format: u32, entry: &[u8], written: isize) -> isize {
    match OpenClipboardGuard::acquire() {
        Ok(open) if held_entry(&open, entry_format).as_deref() == Some(entry) => sequence(),
        _ => written,
    }
}

fn held_entry(open: &OpenClipboardGuard, entry_format: u32) -> Option<Vec<u8>> {
    read_format(open, entry_format).map(shell_formats::entry_of_block)
}

/// [`write_entry`] on the open clipboard.
fn put_entry(open: &OpenClipboardGuard, entry_format: u32, files: &CarriedFiles) -> Result<(), ClipboardFilesError> {
    let names: Vec<Vec<u16>> = files.names.iter().map(|name| name.encode_utf16().collect()).collect();
    // SAFETY: the clipboard is open on this thread (`open`); emptying it makes us its writer.
    unsafe { EmptyClipboard() }.map_err(|e| unexpected("EmptyClipboard", &e))?;
    set_format(open, entry_format, &shell_formats::entry_block(&files.entry))?;
    set_format(open, u32::from(CF_UNICODETEXT.0), &shell_formats::paths_text(&names))
}

/// The entry on the clipboard, or `None` when it holds something else.
pub(crate) fn read_remote_entry(_app: AppHandle) -> Result<Option<HeldEntry>, ClipboardFilesError> {
    read_entry()
}

fn read_entry() -> Result<Option<HeldEntry>, ClipboardFilesError> {
    let entry_format = registered_format(REMOTE_ENTRY_FORMAT)?;
    let open = OpenClipboardGuard::acquire()?;
    let write_count = Some(sequence());
    Ok(held_entry(&open, entry_format).map(|bytes| HeldEntry { bytes, write_count }))
}

/// Runs `work` on a thread of its own: opening the clipboard can wait for another app.
fn later(work: impl FnOnce() -> Result<(), ClipboardFilesError> + Send + 'static) {
    let spawned = std::thread::Builder::new()
        .name("clipboard-cut-end".into())
        .spawn(move || {
            if let Err(error) = work() {
                log::warn!(target: "clipboard", "Couldn't end the cut on the clipboard: {error:?}");
            }
        });
    if let Err(error) = spawned {
        log::warn!(target: "clipboard", "Couldn't start the thread that ends a cut: {error}");
    }
}

/// Compares and writes under one open clipboard, so nobody else's write lands in between.
pub(crate) fn end_remote_cut(_app: AppHandle, mark: EntryMark, left: Option<CarriedFiles>) {
    later(move || end_entry(&mark, left.as_ref()));
}

fn end_entry(mark: &EntryMark, left: Option<&CarriedFiles>) -> Result<(), ClipboardFilesError> {
    let entry_format = registered_format(REMOTE_ENTRY_FORMAT)?;
    let open = OpenClipboardGuard::acquire()?;
    let before = sequence();
    let held = held_entry(&open, entry_format).map(|entry| EntryMark::of(&entry));
    if held.as_ref() != Some(mark) {
        return Ok(());
    }
    let Some(files) = left else {
        // SAFETY: the clipboard is open on this thread (`open`).
        return unsafe { EmptyClipboard() }.map_err(|e| unexpected("EmptyClipboard", &e));
    };
    put_entry(&open, entry_format, files)?;
    let written = sequence();
    drop(open);
    let now = count_once_closed(entry_format, &files.entry, written);
    super::super::state::entry_rewritten(&EntryMark::of(&files.entry), Some(before), Some(now));
    Ok(())
}

/// The app path for a path another app put in `CF_HDROP`, or `None` when it names no file for
/// certain: the crossing refuses a device, a drive-relative `C:foo`, a relative path, and a name
/// needing an escape; `shell_formats::names_its_file` refuses a plain path Win32 reads as another.
pub(crate) fn app_text(native: &std::path::Path) -> Option<String> {
    let app = cmdr_fs::app_path::AppPathBuf::from_native(native).ok()?;
    shell_formats::names_its_file(&units(native), &app).then(|| app.wire().into_owned())
}

/// Empties the clipboard when it still holds exactly Cmdr's earlier cut of `paths`.
pub(crate) fn drop_cut_mark(paths: Vec<PathBuf>) -> Result<(), ClipboardFilesError> {
    let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT)?;
    let open = OpenClipboardGuard::acquire()?;
    if holds_cut(&open, effect_format, &paths)? {
        // SAFETY: the clipboard is open on this thread (`open`).
        unsafe { EmptyClipboard() }.map_err(|e| unexpected("EmptyClipboard", &e))?;
    }
    Ok(())
}

/// A cut that moved whole ends with the handshake; else the rest takes its place. Another app's cut
/// is Cmdr's from then on, and that app's ghosted icons clear, since its clipboard is gone.
pub(crate) fn end_cut(_app: AppHandle, was: ClipboardFiles, left: CutLeft) {
    later(move || {
        let ended = match left {
            CutLeft::UsedUp => settle_cut(&was.paths),
            CutLeft::Files(rest) => leave_rest(&was.paths, rest),
        };
        // Whatever wasn't put back as a waiting cut is over.
        super::super::state::end_handed_over(&was.paths);
        ended
    });
}

/// The clipboard's mark would let any app, and Cmdr's next run, move what has those names now.
pub(crate) fn take_off_cut(was: Vec<PathBuf>, rest: Vec<PathBuf>) {
    later(move || shrink_cut(&was, rest));
}

fn shrink_cut(was: &[PathBuf], rest: Vec<PathBuf>) -> Result<(), ClipboardFilesError> {
    leave_rest(was, rest)?;
    // Rewritten, the rest is a cut of its own by now; else the clipboard moved on, or is empty.
    super::super::state::end_shrunk(was);
    Ok(())
}

/// Puts `rest` on the clipboard, cut, if it still holds the cut of `paths`; empties it when nothing's
/// left. ❗ No word to the source: `Paste Succeeded` speaks for every file.
fn leave_rest(paths: &[PathBuf], rest: Vec<PathBuf>) -> Result<(), ClipboardFilesError> {
    if rest.is_empty() {
        return drop_cut_mark(paths.to_vec());
    }
    let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT)?;
    let open = OpenClipboardGuard::acquire()?;
    if holds_cut(&open, effect_format, paths)? {
        put_files(&open, effect_format, &rest, ClipboardIntent::Cut)?;
        super::super::state::leave_cut(rest, None);
    }
    Ok(())
}

/// The delete-on-paste handshake's target half
/// (learn.microsoft.com/windows/win32/shell/datascenarios § "Handling Delete-on-Paste Operations"):
/// Cmdr's move already took the files (an "optimized move"), so the source gets `Performed
/// DropEffect` = `DROPEFFECT_NONE`, then `Paste Succeeded` = `DROPEFFECT_MOVE`. ❌ Never `Performed
/// DropEffect` = move: with `Paste Succeeded` that asks the source to delete the originals itself.
/// Then, if the cut is still on the clipboard, it goes: a cut pastes once.
fn settle_cut(paths: &[PathBuf]) -> Result<(), ClipboardFilesError> {
    let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT)?;
    let formats = SettleFormats {
        performed: registered_format(CFSTR_PERFORMEDDROPEFFECT)?,
        succeeded: registered_format(CFSTR_PASTESUCCEEDED)?,
    };
    // The clipboard must still hold this very cut: a person who copied something since gets
    // their new clipboard left alone.
    let sequence = {
        let open = OpenClipboardGuard::acquire()?;
        if !holds_cut(&open, effect_format, paths)? {
            return Ok(());
        }
        // SAFETY: takes no arguments.
        unsafe { GetClipboardSequenceNumber() }
    };
    if let Err(error) = tell_paste_succeeded(formats, sequence) {
        // A source that wrote with the plain API (Cmdr itself, many apps) has no data object
        // to tell; the emptying below still ends the cut.
        log::debug!(target: "clipboard", "The cut's source took no `Paste Succeeded`: {error:?}");
    }
    let open = OpenClipboardGuard::acquire()?;
    // SAFETY: takes no arguments.
    let unchanged = unsafe { GetClipboardSequenceNumber() } == sequence;
    if unchanged && holds_cut(&open, effect_format, paths)? {
        // SAFETY: the clipboard is open on this thread (`open`).
        unsafe { EmptyClipboard() }.map_err(|e| unexpected("EmptyClipboard", &e))?;
    }
    Ok(())
}

/// Whether the open clipboard holds exactly `paths` (any order), marked cut.
fn holds_cut(open: &OpenClipboardGuard, effect_format: u32, paths: &[PathBuf]) -> Result<bool, ClipboardFilesError> {
    let on = read_marked_files(open, effect_format)?;
    let mut held = on.paths;
    let mut wanted = paths.to_vec();
    held.sort();
    wanted.sort();
    Ok(on.marked_cut && held == wanted)
}

/// The two registered formats the handshake sets on the source's data object.
#[derive(Clone, Copy)]
struct SettleFormats {
    performed: u32,
    succeeded: u32,
}

/// `Performed DropEffect` = `DROPEFFECT_NONE`, then `Paste Succeeded` = `DROPEFFECT_MOVE`, on the
/// clipboard's data object, in an OLE apartment this thread enters and leaves around the call.
/// Only when the clipboard is still the one `sequence` names: another cut that took its place
/// between the check and `OleGetClipboard` never hears a paste it didn't get.
fn tell_paste_succeeded(formats: SettleFormats, sequence: u32) -> Result<(), ClipboardFilesError> {
    // SAFETY: enters an STA on this dedicated thread; a success is balanced below on it.
    unsafe { OleInitialize(None) }.map_err(|e| unexpected("OleInitialize", &e))?;
    let told = (|| {
        // SAFETY: OLE is initialized on this thread (above).
        let data = unsafe { OleGetClipboard() }.map_err(|e| unexpected("OleGetClipboard", &e))?;
        // SAFETY: takes no arguments.
        if unsafe { GetClipboardSequenceNumber() } != sequence {
            return Err(ClipboardFilesError::Unexpected {
                detail: "the clipboard changed before the source could be told".into(),
            });
        }
        set_effect(&data, formats.performed, DROPEFFECT_NONE)?;
        set_effect(&data, formats.succeeded, DROPEFFECT_MOVE)
    })();
    // SAFETY: balances the successful `OleInitialize` above, on this same thread, after the
    // data object (dropped inside the closure) is released.
    unsafe { OleUninitialize() };
    told
}

/// Sets the registered `format` to the `DROPEFFECT` value `effect` on `data`.
fn set_effect(data: &IDataObject, format: u32, effect: u32) -> Result<(), ClipboardFilesError> {
    let block = global_with(&shell_formats::effect_bytes(effect))?;
    let format_etc = FORMATETC {
        cfFormat: u16::try_from(format).map_err(|_| ClipboardFilesError::Unexpected {
            detail: format!("registered format {format} past u16"),
        })?,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: block },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
    };
    // SAFETY: `format_etc` and `medium` live across the call; `fRelease = true` hands the data
    // object `block` on success.
    if let Err(error) = unsafe { data.SetData(&format_etc, &medium, true) } {
        // SAFETY: refused, so `block` is still ours to free. The refusal is what the caller hears.
        let _ = unsafe { GlobalFree(Some(block)) };
        return Err(unexpected("IDataObject::SetData", &error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::CF_TEXT;

    /// A clipboard path reads as its app path only when it names its file for certain.
    #[test]
    fn an_incoming_path_reads_as_its_app_path_only_when_it_names_its_file() {
        let read = |p: PathBuf| app_text(&p);
        assert_eq!(
            read(PathBuf::from(r"C:\Users\test_user_1\a.txt")).as_deref(),
            Some("C:/Users/test_user_1/a.txt")
        );
        assert_eq!(
            read(PathBuf::from(r"\\?\C:\x\a.")).as_deref(),
            Some("C:/x/a."),
            "verbatim: exactly its file"
        );
        assert_eq!(read(PathBuf::from(r"C:\x\a.")), None, "Win32 opens `a`");
        assert_eq!(read(PathBuf::from(r"C:\x\CON")), None, "the console device");
        assert_eq!(read(PathBuf::from(r"C:foo")), None, "drive-relative");
        assert_eq!(read(PathBuf::from(r"foo\bar")), None, "relative");
        assert_eq!(read(PathBuf::from(r"\\.\PhysicalDrive0")), None, "a device");
    }

    fn read_back() -> ClipboardFiles {
        let effect_format = registered_format(CFSTR_PREFERREDDROPEFFECT).expect("registered");
        read_marked_files(&OpenClipboardGuard::acquire().expect("open"), effect_format).expect("read")
    }

    /// The real clipboard, end to end, in ONE test (nextest runs tests as parallel processes,
    /// and they'd share the one clipboard): a cut reads back as a cut with the same paths in
    /// order, a copy as no cut, the text as one path per line; a settled cut leaves the
    /// clipboard (Cmdr's own, written with the plain API, has no data object to tell), and a
    /// settle finding a copy instead leaves it alone. Clobbers the clipboard, so it runs on CI
    /// only (`CI` set), never over a developer's own clipboard.
    #[test]
    fn cut_copy_and_settle_round_trip_through_the_real_clipboard() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let paths = vec![
            PathBuf::from(r"C:\Users\test_user_1\a.txt"),
            PathBuf::from(r"\\testnas.local\share\folder with spaces\b 🦀.txt"),
        ];

        write_files(&paths, ClipboardIntent::Cut).expect("cut");
        let read = read_back();
        assert_eq!(read.paths, paths);
        assert!(read.marked_cut);

        write_files(&paths, ClipboardIntent::Copy).expect("copy");
        let read = read_back();
        assert_eq!(read.paths, paths);
        assert!(!read.marked_cut);
        let text = read_format(
            &OpenClipboardGuard::acquire().expect("open"),
            u32::from(CF_UNICODETEXT.0),
        );
        let expected = shell_formats::paths_text(&paths.iter().map(|p| units(p)).collect::<Vec<_>>());
        assert_eq!(text.expect("text"), expected);

        settle_cut(&paths).expect("settled");
        assert_eq!(read_back().paths, paths, "a copy stays");

        write_files(&paths, ClipboardIntent::Cut).expect("cut");
        settle_cut(&paths).expect("settled");
        assert!(read_back().paths.is_empty(), "the cut went");

        // A move that stopped early leaves the rest, cut, unless a copy came since.
        let rest = || vec![paths[1].clone()];
        write_files(&paths, ClipboardIntent::Cut).expect("cut");
        leave_rest(&paths, rest()).expect("left");
        let read = read_back();
        assert_eq!(read.paths, rest());
        assert!(read.marked_cut);
        write_files(&paths, ClipboardIntent::Copy).expect("copy");
        leave_rest(&paths, rest()).expect("left");
        let read = read_back();
        assert_eq!(read.paths, paths, "a copy stays");
        assert!(!read.marked_cut);
        write_files(&paths, ClipboardIntent::Cut).expect("cut");
        leave_rest(&paths, Vec::new()).expect("left");
        assert!(read_back().paths.is_empty(), "nothing stayed, so the cut went");

        // A cut file Cmdr took another way (F2, F6, F8) comes off the clipboard, and the others still move.
        let take_first_another_way = || {
            super::super::super::state::set_cut_state(paths.clone(), None);
            super::super::super::cut_paste::note_left_for_good(&app_text(&paths[0]).expect("an app path"));
            super::super::super::state::shrunk_cut().expect("the cut lost a file")
        };
        write_files(&paths, ClipboardIntent::Cut).expect("cut");
        let (was, still_cut) = take_first_another_way();
        assert_eq!(still_cut, rest());
        shrink_cut(&was, still_cut).expect("shrunk");
        let read = read_back();
        assert_eq!(read.paths, rest());
        assert!(read.marked_cut);
        let held = super::super::super::state::held_cut(&read, super::super::super::state::changes())
            .expect("nothing changed since")
            .expect("Cmdr's own cut");
        assert!(held.waits && held.stays == [true]);
        // After a newer copy, that copy stays and the cut is over.
        write_files(&paths, ClipboardIntent::Copy).expect("copy");
        let (was, still_cut) = take_first_another_way();
        shrink_cut(&was, still_cut).expect("shrunk");
        let read = read_back();
        assert_eq!(read.paths, paths, "a copy stays");
        assert!(!read.marked_cut);
        assert_eq!(super::super::super::state::get_cut_state(), None);

        // Cmdr's own format, in the same test for the same reason: it and the files replace each
        // other, and only the very entry is taken off.
        let files = CarriedFiles {
            entry: br#"{"version":1}"#.to_vec(),
            names: vec!["a.jpg".into(), "b 🦀.jpg".into()],
        };
        let entry_back = || {
            let format = registered_format(REMOTE_ENTRY_FORMAT).expect("registered");
            read_format(&OpenClipboardGuard::acquire().expect("open"), format).map(shell_formats::entry_of_block)
        };
        write_files(&paths, ClipboardIntent::Copy).expect("copy");
        write_entry(&files).expect("entry");
        assert!(read_back().paths.is_empty(), "the files went");
        assert_eq!(entry_back(), Some(files.entry.clone()));

        // The count tells one write from the next, the very same bytes included, and reading moves
        // nothing on, not even a text format Windows makes itself.
        let count_now = || read_entry().expect("read").expect("an entry").write_count;
        let ours = write_entry(&files).expect("entry");
        assert_eq!(count_now(), Some(ours));
        let _ = read_format(&OpenClipboardGuard::acquire().expect("open"), u32::from(CF_TEXT.0));
        assert_eq!(count_now(), Some(ours), "reading isn't a write");
        let again = write_entry(&files).expect("entry");
        assert_ne!(again, ours);
        assert_eq!(count_now(), Some(again));

        let rest = CarriedFiles {
            entry: br#"{"version":2}"#.to_vec(),
            names: vec!["b 🦀.jpg".into()],
        };
        end_entry(&EntryMark::of(b"another"), Some(&rest)).expect("ended");
        assert_eq!(entry_back(), Some(files.entry.clone()), "another entry's end leaves it");
        end_entry(&EntryMark::of(&files.entry), Some(&rest)).expect("ended");
        assert_eq!(entry_back(), Some(rest.entry.clone()), "the rest of the cut");
        end_entry(&EntryMark::of(&rest.entry), None).expect("ended");
        assert_eq!(entry_back(), None);
        write_entry(&files).expect("entry");
        write_files(&paths, ClipboardIntent::Copy).expect("copy");
        assert_eq!(entry_back(), None, "a copy of files replaces it");
    }
}
