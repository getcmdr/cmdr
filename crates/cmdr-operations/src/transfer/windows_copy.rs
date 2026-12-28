//! Windows-native file copy through `CopyFileExW`, onto the staged temp.
//!
//! What it buys over the chunked loop, all in the one call: every alternate data
//! stream (Mark of the Web's `Zone.Identifier` among them), every file attribute
//! (hidden, system, not-content-indexed, ...), extended attributes, a ReFS or Dev
//! Drive block clone, and an SMB server-side copy (the bytes never cross the wire
//! when both ends are on one server). Progress and cancel go through its progress
//! routine, which runs on this thread after each chunk: the routine reports the
//! bytes, parks on a pause, and answers `PROGRESS_CANCEL` on a stop, which makes
//! `CopyFileExW` delete its own partial (tier 1, `DETAILS.md` § "Two tiers of
//! cancel"). Rationale and the flag choices: `DETAILS.md` § "Copy strategy
//! selection".

use std::any::Any;
use std::cell::Cell;
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::extra_streams::holds_extra_stream;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::metadata::{CarriedMetadata, LandedMetadata, MetadataClasses, StagedItem, StagedTimes, apply_staged};
use windows_sys::Win32::Foundation::{
    ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, HANDLE,
};
use windows_sys::Win32::Storage::FileSystem::{
    COPY_FILE_ALLOW_DECRYPTED_DESTINATION, COPY_FILE_FAIL_IF_EXISTS, COPYFILE_FLAGS, COPYPROGRESSROUTINE_PROGRESS,
    CopyFileExW, LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL, PROGRESS_CONTINUE,
};

use super::super::error_classification::classify_copy_io_error;
use super::super::overwrite::Staged;
use super::super::state::WriteOperationState;
use super::super::types::WriteOperationError;
use super::chunked_copy::ChunkedCopyProgressFn;

/// The flags, each chosen (`DETAILS.md` § "Copy strategy selection"):
/// - `FAIL_IF_EXISTS`: the temp is a name this landing just minted, so anything
///   already there isn't ours to replace.
/// - `ALLOW_DECRYPTED_DESTINATION`: an EFS-encrypted file onto a drive that can't
///   hold EFS (FAT, exFAT, most shares) lands decrypted instead of failing, as the
///   chunked loop's plain read and write always did.
///
/// Left off on purpose: `COPY_SYMLINK` (a link never reaches here: the engine
/// carries links itself, and a file path is followed as the chunked loop's open
/// follows it), `NO_OFFLOAD` (the SMB offload is the point), `RESTARTABLE`
/// (slower, and a cancel deletes the partial anyway), `NO_BUFFERING` (unmeasured
/// here; it slows small files), and the flags only newer Windows takes
/// (`REQUEST_COMPRESSED_TRAFFIC`, `ENABLE_SPARSE_COPY`), which an older one may
/// refuse outright.
pub(super) const COPY_FLAGS: COPYFILE_FLAGS = COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_ALLOW_DECRYPTED_DESTINATION;

/// What [`copy_single_file_windows`] did.
pub(super) enum NativeCopy {
    /// The temp holds the whole file, flushed, dated, and without its read-only
    /// attribute (which comes back as `Locked` in [`Staged::landed`]).
    Copied {
        staged: Staged,
        /// The source holds extra data streams, and the temp's drive can't.
        dropped_streams: bool,
    },
    /// `CopyFileExW` can't copy this pair (the call answered "unsupported"), and
    /// nothing of the file is at the temp: the chunked loop copies it instead.
    CantApply(CantApply),
}

/// Why `CopyFileExW` stood down, and how far its progress got (so a fallback's
/// progress never goes backwards).
#[derive(Debug)]
pub(super) struct CantApply {
    pub refusal: io::Error,
    pub reported: u64,
}

/// Whether a `CopyFileExW` refusal means the call can't apply to this pair (a
/// filesystem or redirector without the operation), rather than a problem the
/// chunked loop would meet too. By Win32 code, ❌ never by message.
pub(super) fn cant_apply(e: &io::Error) -> bool {
    let code = e.raw_os_error().and_then(|code| u32::try_from(code).ok());
    matches!(
        code,
        Some(ERROR_NOT_SUPPORTED | ERROR_INVALID_FUNCTION | ERROR_INVALID_PARAMETER | ERROR_CALL_NOT_IMPLEMENTED)
    )
}

/// Copies `source` onto the staged `temp` with `CopyFileExW`, then flushes it and
/// puts the source's dates on, as the chunked arm does.
///
/// The read-only attribute `CopyFileExW` carries is cleared off the temp (it
/// would refuse the flush's write open, and the landing's replacing swap), and
/// handed to the landing as `Locked` like every flag: it goes on after the rename.
/// Not-content-indexed, which `CopyFileExW` drops, goes on here ([`writable_temp`]).
pub(super) fn copy_single_file_windows(
    source: &Path,
    temp: &Path,
    state: &WriteOperationState,
    progress_callback: Option<ChunkedCopyProgressFn>,
) -> Result<NativeCopy, WriteOperationError> {
    // One open answers the size, the dates, and the flags, as in the chunked arm,
    // and is closed again before the copy opens the source its own way.
    let (carried, times, total, source_attributes, dropped_streams) = {
        use std::os::windows::fs::MetadataExt as _;
        let src_file = cmdr_fs::disk::open(source).map_err(|e| classify_copy_io_error(&e, source, temp))?;
        let src_meta = src_file
            .metadata()
            .map_err(|e| classify_copy_io_error(&e, source, temp))?;
        // ❌ Not the xattrs: they're streams, which the call carries with every other one, or drops
        // with them all (`dropped_streams`).
        let carried = CarriedMetadata::of_local_file_wanting(
            &src_file,
            &src_meta,
            MetadataClasses::ALL.without(MetadataClasses::XATTRS),
        );
        let times = StagedTimes {
            modified: src_meta.modified().ok(),
            accessed: src_meta.accessed().ok(),
        };
        // Asked before the copy, off the open handle, and only for a drive that drops them.
        let dropped_streams = state.destination_streams.drops_at(temp) && holds_extra_stream(&src_file);
        (
            carried,
            times,
            src_meta.len(),
            src_meta.file_attributes(),
            dropped_streams,
        )
    };

    let routine = Routine {
        state,
        source,
        total,
        reported: Cell::new(0),
        progress: progress_callback,
        cancelled: Cell::new(false),
        panic: Cell::new(None),
    };
    let copied = run_copy_file_ex(source, temp, &routine);
    if let Some(payload) = routine.panic.take() {
        std::panic::resume_unwind(payload);
    }
    if routine.cancelled.get() {
        log::debug!(
            "windows_copy: cancelled after {} bytes; CopyFileExW deleted its partial",
            routine.reported.get()
        );
        return Err(WriteOperationError::Cancelled {
            message: "Operation cancelled by user".into(),
        });
    }
    if let Err(e) = copied {
        if cant_apply(&e) {
            remove_leftover(temp);
            return Ok(NativeCopy::CantApply(CantApply {
                refusal: e,
                reported: routine.reported.get(),
            }));
        }
        return Err(classify_copy_io_error(&e, source, temp));
    }

    let dst_file = writable_temp(temp, source_attributes).map_err(|e| classify_copy_io_error(&e, source, temp))?;
    // The flush before the dates, as in the chunked arm (`chunked_copy.rs` says
    // why: a share stamps buffered writes' close time as the mtime).
    state
        .barriers
        .note_written(&dst_file, temp)
        .map_err(|e| WriteOperationError::WriteError {
            path: crate::wire_paths::engine_text(temp),
            message: format!("Couldn't flush destination to disk: {e}").into(),
        })?;
    // `CopyFileExW` keeps the mtime but stamps a new creation date; the source's
    // birth, mtime, and atime go on in one call, best effort.
    let report = apply_staged(StagedItem::File(&dst_file), &carried, times);
    if report.any_refused() {
        log::warn!(
            "windows_copy: {} took only some of the metadata of {}: {report:?}",
            LogPrivate::file_path(temp),
            LogPrivate::file_path(source)
        );
    }
    // The main stream's length: what the chunked arm counts too.
    let bytes = dst_file.metadata().map_or(routine.reported.get(), |meta| meta.len());
    Ok(NativeCopy::Copied {
        staged: Staged {
            bytes,
            landed: LandedMetadata::of_source_acl(source).with_flags(carried.flags),
        },
        dropped_streams,
    })
}

/// One `CopyFileExW` with [`progress_routine`] driving `routine`. The error is
/// read straight after the call.
fn run_copy_file_ex(source: &Path, temp: &Path, routine: &Routine<'_>) -> io::Result<()> {
    let source_wide = wide(&verbatim(source));
    let temp_wide = wide(&verbatim(temp));
    // SAFETY: both paths are NUL-terminated UTF-16 that outlive the call, which only
    // reads them. `lpdata` points at `routine`, which outlives the call; the routine
    // runs synchronously on this thread, only while the call is in progress, and only
    // reads through a shared reference (its mutable state is `Cell`s). A null
    // `pbcancel` is allowed: the routine's answer is the cancel.
    let ok = unsafe {
        CopyFileExW(
            source_wide.as_ptr(),
            temp_wide.as_ptr(),
            Some(progress_routine),
            std::ptr::from_ref(routine).cast::<c_void>(),
            std::ptr::null_mut(),
            COPY_FLAGS,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// What the progress routine reads and updates, on the copying thread.
struct Routine<'a> {
    state: &'a WriteOperationState,
    #[cfg_attr(not(test), expect(dead_code, reason = "only the test park reads it"))]
    source: &'a Path,
    /// The source's main-stream length, the size the scan counted.
    total: u64,
    /// The highest byte count reported so far.
    reported: Cell<u64>,
    progress: Option<ChunkedCopyProgressFn<'a>>,
    /// The routine answered `PROGRESS_CANCEL` for a stop.
    cancelled: Cell<bool>,
    /// A panic out of the progress callback, carried across the C frame and
    /// resumed after the call (unwinding through `CopyFileExW` would abort).
    panic: Cell<Option<Box<dyn Any + Send>>>,
}

impl Routine<'_> {
    /// One callback: report, then stop or park. `true` to carry on.
    ///
    /// `transferred` counts every stream (the main one first, then each
    /// alternate one), so it's clamped to the main stream's length, the size the
    /// scan counted, and kept from going backwards: the bar moves forward only.
    fn on_chunk(&self, transferred: u64) -> bool {
        // Test seam: hold the copy mid-file so a test can cancel or pause under
        // it. No-op in production, which installs no park.
        #[cfg(test)]
        super::chunked_copy::chunk_park::park_if_due(self.source, transferred);

        let done = transferred.min(self.total);
        if done > self.reported.get() {
            self.reported.set(done);
            if let Some(progress) = self.progress {
                progress(done, self.total);
            }
        }
        if self.state.stop_or_park_sync() {
            self.cancelled.set(true);
            return false;
        }
        true
    }
}

/// `CopyFileExW`'s progress routine: called on the copying thread at the start
/// of each stream and after each chunk.
unsafe extern "system" fn progress_routine(
    _total_file_size: i64,
    total_bytes_transferred: i64,
    _stream_size: i64,
    _stream_bytes_transferred: i64,
    _stream_number: u32,
    _callback_reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _source_file: HANDLE,
    _destination_file: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // SAFETY: `data` is the `&Routine` `run_copy_file_ex` passed as `lpdata`, alive
    // for the whole `CopyFileExW` call this routine runs inside, on the same thread.
    let routine = unsafe { &*data.cast::<Routine<'_>>() };
    let transferred = u64::try_from(total_bytes_transferred).unwrap_or(0);
    match std::panic::catch_unwind(AssertUnwindSafe(|| routine.on_chunk(transferred))) {
        Ok(true) => PROGRESS_CONTINUE,
        Ok(false) => PROGRESS_CANCEL,
        Err(payload) => {
            routine.panic.set(Some(payload));
            PROGRESS_CANCEL
        }
    }
}

/// `FILE_ATTRIBUTE_READONLY`.
const READONLY: u32 = 0x1;
/// `FILE_ATTRIBUTE_NOT_CONTENT_INDEXED`.
const NOT_CONTENT_INDEXED: u32 = 0x2000;
/// `FILE_ATTRIBUTE_NORMAL`: what `SetFileAttributesW` takes for "no attribute at all".
const NORMAL: u32 = 0x80;
/// The attributes `SetFileAttributesW` sets (`cmdr_fs`'s `windows_attributes.rs` names
/// them); the rest of the word is the filesystem's.
const SETTABLE: u32 = READONLY | 0x2 | 0x4 | 0x20 | 0x100 | 0x1000 | NOT_CONTENT_INDEXED;

/// The temp's attribute word made right, then the temp opened for writing.
///
/// - Read-only (which `CopyFileExW` carried) comes off: `FlushFileBuffers` needs a
///   write handle, which a read-only file refuses. The landing puts it back.
/// - Not-content-indexed goes on when the source wears it: `CopyFileExW` creates its
///   destination through `CreateFile`, whose attribute argument can't carry that bit,
///   so the copy lands without it (caught by Windows CI, 2026-12-08).
///
/// Every other attribute stays as the copy left it.
fn writable_temp(temp: &Path, source_attributes: u32) -> io::Result<std::fs::File> {
    use std::os::windows::fs::MetadataExt as _;
    use windows_sys::Win32::Storage::FileSystem::SetFileAttributesW;

    let now = cmdr_fs::disk::metadata(temp)?.file_attributes() & SETTABLE;
    let wanted = (now & !READONLY) | (source_attributes & NOT_CONTENT_INDEXED);
    if wanted != now {
        let wide = wide(&verbatim(temp));
        let word = if wanted == 0 { NORMAL } else { wanted };
        // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call, which only reads it.
        if unsafe { SetFileAttributesW(wide.as_ptr(), word) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    cmdr_fs::disk::open_with(std::fs::File::options().write(true), temp)
}

/// Removes whatever a refused `CopyFileExW` left at the temp (it normally deletes
/// its own), so the chunked loop's create starts from nothing: a hidden leftover
/// would refuse its truncating create.
fn remove_leftover(temp: &Path) {
    match cmdr_fs::disk::remove_file(temp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => log::debug!(
            "windows_copy: couldn't remove the leftover at {}: {e}",
            LogPrivate::file_path(temp)
        ),
    }
}

/// `path` in its verbatim `\\?\` spelling, so a path past `MAX_PATH` reaches the
/// file; the path as given when it doesn't cross (a relative test path).
fn verbatim(path: &Path) -> PathBuf {
    AppPathBuf::from_native(path)
        .ok()
        .and_then(|app| app.to_native().ok())
        .unwrap_or_else(|| path.to_path_buf())
}

/// `path` as a NUL-terminated UTF-16 string for a `W` call.
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
#[path = "windows_copy_tests.rs"]
mod tests;
