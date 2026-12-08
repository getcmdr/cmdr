//! One offered file's `CFSTR_FILECONTENTS` stream: a read-only, forward-only `IStream` over the
//! volume's read stream (`OfferReader`). Its calls arrive on COM's MTA threads (`mod.rs`), where
//! blocking on the volume is fine. A drop target that cancels releases the stream, and dropping
//! it stops the transfer.

use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, S_FALSE, S_OK, STG_E_INVALIDFUNCTION};
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGTY_STREAM, STREAM_SEEK,
    STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::{HRESULT, Ref, implement};

use super::super::super::virtual_offer::{OfferReader, OfferedEntry, filetime_ticks, win32_code_for};
use super::Session;

/// How much `CopyTo` reads per step.
const COPY_STEP: usize = 256 * 1024;

/// One file's bytes for the drop target. ❗ `Agile = false`: an agile object would run its reads
/// on whichever thread holds it, the UI thread included (`mod.rs`).
#[implement(IStream, Agile = false)]
pub(super) struct VirtualStream {
    session: Arc<Session>,
    item: usize,
    entry: usize,
    size: Option<u64>,
    modified_ticks: u64,
    reader: Mutex<StreamState>,
}

struct StreamState {
    reader: OfferReader,
    /// It has failed once: a failed read isn't retried, and is counted once.
    failed: bool,
    /// It reached its end, and the session heard so.
    counted: bool,
}

impl VirtualStream {
    pub(super) fn new(session: Arc<Session>, index: usize, entry: &OfferedEntry) -> Self {
        let reader = OfferReader::new(session.resolve(), entry.source.clone());
        Self {
            item: entry.item,
            entry: index,
            size: entry.size,
            modified_ticks: entry.modified_unix.map_or(0, filetime_ticks),
            session,
            reader: Mutex::new(StreamState {
                reader,
                failed: false,
                counted: false,
            }),
        }
    }

    /// Reads into `buf`, counting the file whole at its end or failed on an error.
    fn read_into(&self, buf: &mut [u8]) -> Result<usize, HRESULT> {
        let mut state = self.reader.lock_ignore_poison();
        if state.failed {
            return Err(STG_E_INVALIDFUNCTION);
        }
        match state.reader.read(buf) {
            Ok(count) => {
                if state.reader.ended() && !state.counted {
                    state.counted = true;
                    self.session.read_whole(self.item, self.entry);
                }
                Ok(count)
            }
            Err(error) => {
                state.failed = true;
                log::warn!(target: "drag_out", "a dropped file's read failed: {}", cmdr_fs::log_error::LogError(&error));
                self.session.failed(self.item);
                Err(HRESULT::from_win32(win32_code_for(&error)))
            }
        }
    }
}

impl ISequentialStream_Impl for VirtualStream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if pv.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM's contract for `Read`: `pv` points to `cb` writable bytes for the call.
        let buf = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize) };
        let (count, answer) = match self.read_into(buf) {
            Ok(count) if count == buf.len() => (count, S_OK),
            // Short only at the end.
            Ok(count) => (count, S_FALSE),
            Err(hresult) => (0, hresult),
        };
        if !pcbread.is_null() {
            // SAFETY: a non-null `pcbread` is the caller's writable `ULONG` for the count.
            unsafe { *pcbread = u32::try_from(count).unwrap_or(u32::MAX) };
        }
        answer
    }

    fn Write(&self, _pv: *const core::ffi::c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
}

impl IStream_Impl for VirtualStream_Impl {
    /// Forward-only: a seek that stays where the stream is (asking the position, or rewinding a
    /// stream nothing has read yet) answers; any other is refused.
    fn Seek(&self, dlibmove: i64, dworigin: STREAM_SEEK, plibnewposition: *mut u64) -> windows::core::Result<()> {
        let here = self.reader.lock_ignore_poison().reader.position();
        let wanted = match dworigin {
            STREAM_SEEK_SET => u64::try_from(dlibmove).ok(),
            STREAM_SEEK_CUR => here.checked_add_signed(dlibmove),
            STREAM_SEEK_END => self.size.and_then(|size| size.checked_add_signed(dlibmove)),
            _ => None,
        };
        if wanted != Some(here) {
            return Err(STG_E_INVALIDFUNCTION.into());
        }
        if !plibnewposition.is_null() {
            // SAFETY: a non-null `plibnewposition` is the caller's writable `ULARGE_INTEGER`.
            unsafe { *plibnewposition = here };
        }
        Ok(())
    }

    fn SetSize(&self, _libnewsize: u64) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CopyTo(
        &self,
        pstm: Ref<IStream>,
        cb: u64,
        pcbread: *mut u64,
        pcbwritten: *mut u64,
    ) -> windows::core::Result<()> {
        let target = pstm.ok()?;
        let mut buf = vec![0u8; COPY_STEP];
        let mut read_total = 0u64;
        let mut written_total = 0u64;
        let result = loop {
            let left = cb.saturating_sub(read_total);
            if left == 0 {
                break Ok(());
            }
            let step = usize::try_from(left).unwrap_or(COPY_STEP).min(COPY_STEP);
            let count = match self.read_into(&mut buf[..step]) {
                Ok(count) => count,
                Err(hresult) => break Err(hresult.into()),
            };
            read_total += count as u64;
            if count == 0 {
                break Ok(());
            }
            let mut written = 0u32;
            // SAFETY: `buf` holds `count` initialized bytes for the call; `written` is a live local.
            let wrote = unsafe {
                target
                    .Write(
                        buf.as_ptr().cast(),
                        u32::try_from(count).unwrap_or(u32::MAX),
                        Some(&mut written),
                    )
                    .ok()
            };
            written_total += u64::from(written);
            if let Err(e) = wrote {
                break Err(e);
            }
            if count < step {
                break Ok(());
            }
        };
        // SAFETY: each non-null out-pointer is the caller's writable `ULARGE_INTEGER`.
        unsafe {
            if !pcbread.is_null() {
                *pcbread = read_total;
            }
            if !pcbwritten.is_null() {
                *pcbwritten = written_total;
            }
        }
        result
    }

    fn Commit(&self, _grfcommitflags: &STGC) -> windows::core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: &LOCKTYPE) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    fn UnlockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: u32) -> windows::core::Result<()> {
        Err(STG_E_INVALIDFUNCTION.into())
    }

    /// The size (as the listing knew it) and write time; no name, which the descriptor carries.
    fn Stat(&self, pstatstg: *mut STATSTG, _grfstatflag: &STATFLAG) -> windows::core::Result<()> {
        if pstatstg.is_null() {
            return Err(E_POINTER.into());
        }
        let ticks = self.modified_ticks;
        let stat = STATSTG {
            r#type: STGTY_STREAM.0.cast_unsigned(),
            cbSize: self.size.unwrap_or(0),
            mtime: windows::Win32::Foundation::FILETIME {
                dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
                dwHighDateTime: (ticks >> 32) as u32,
            },
            ..STATSTG::default()
        };
        // SAFETY: `pstatstg` is the caller's writable `STATSTG`, non-null (checked above).
        unsafe { pstatstg.write(stat) };
        Ok(())
    }

    fn Clone(&self) -> windows::core::Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}
