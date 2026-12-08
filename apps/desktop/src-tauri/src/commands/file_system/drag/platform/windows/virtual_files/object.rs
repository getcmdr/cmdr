//! The data object a virtual drag carries: `CFSTR_FILEDESCRIPTORW` and `CFSTR_FILECONTENTS`, plus
//! whatever `SetData` stores (Cmdr's own drag mark, the Shell's drag image and drop
//! descriptions, a target's `Performed DropEffect`). Asynchronous (`IDataObjectAsyncCapability`),
//! so Explorer copies on a thread of its own and the drag returns at the drop.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use cmdr_fs::ignore_poison::IgnorePoison;
use windows::Win32::Foundation::{
    DV_E_FORMATETC, DV_E_LINDEX, DV_E_TYMED, E_NOTIMPL, E_POINTER, GlobalFree, HGLOBAL, OLE_E_ADVISENOTSUPPORTED, S_OK,
};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl, IEnumFORMATETC,
    IEnumSTATDATA, IStream, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::ReleaseStgMedium;
use windows::Win32::UI::Shell::{
    CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, IDataObjectAsyncCapability, IDataObjectAsyncCapability_Impl,
    SHCreateStdEnumFmtEtc,
};
use windows::core::{BOOL, HRESULT, PCWSTR, Ref, implement};

use super::super::super::virtual_offer::file_group_descriptor;
use super::Session;
use super::stream::VirtualStream;

/// A virtual drag's data object. ❗ `Agile = false`: it must stay in the MTA it was made in, so
/// the UI thread only ever holds a proxy (`mod.rs`).
#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
pub(super) struct VirtualDataObject {
    session: Arc<Session>,
    /// What `SetData` stored, by clipboard format: global-memory blocks, copied in.
    stored: Mutex<Vec<(u16, Vec<u8>)>>,
    /// Whether a target may copy asynchronously (Cmdr says yes; a target may say no).
    async_mode: AtomicBool,
    in_operation: AtomicBool,
}

impl VirtualDataObject {
    pub(super) fn new(session: Arc<Session>) -> Self {
        Self {
            session,
            stored: Mutex::new(Vec::new()),
            async_mode: AtomicBool::new(true),
            in_operation: AtomicBool::new(false),
        }
    }

    fn stored(&self, format: u16) -> Option<Vec<u8>> {
        let stored = self.stored.lock_ignore_poison();
        stored
            .iter()
            .find(|(f, _)| *f == format)
            .map(|(_, bytes)| bytes.clone())
    }
}

/// A registered clipboard format's id, asked once per name.
fn registered(cell: &OnceLock<u16>, name: PCWSTR) -> u16 {
    *cell.get_or_init(|| {
        // SAFETY: `name` is one of the SDK's static NUL-terminated format names.
        let id = unsafe { RegisterClipboardFormatW(name) };
        // 0 means it failed, and stays 0 (matches no request).
        u16::try_from(id).unwrap_or(0)
    })
}

pub(super) fn descriptor_format() -> u16 {
    static FORMAT: OnceLock<u16> = OnceLock::new();
    registered(&FORMAT, CFSTR_FILEDESCRIPTORW)
}

pub(super) fn contents_format() -> u16 {
    static FORMAT: OnceLock<u16> = OnceLock::new();
    registered(&FORMAT, CFSTR_FILECONTENTS)
}

fn wants(format: &FORMATETC, tymed: i32) -> bool {
    format.tymed & tymed.cast_unsigned() != 0
}

/// A request for `format` in `tymed`, as the enumerator lists it.
fn listed(format: u16, tymed: i32) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: tymed.cast_unsigned(),
    }
}

/// `bytes` in a fresh global-memory block the receiver owns (and frees).
fn hglobal_medium(bytes: &[u8]) -> windows::core::Result<STGMEDIUM> {
    // SAFETY: a fresh block of at least `bytes.len()` bytes, written through its lock while
    // locked; ownership passes to the receiver with the medium (no `pUnkForRelease`).
    unsafe {
        let block: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1))?;
        let target = GlobalLock(block);
        if target.is_null() {
            let _freed = GlobalFree(Some(block));
            return Err(windows::core::Error::from_thread());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        // Unlocking to zero answers "false" with no error: nothing to act on either way.
        let _unlocked = GlobalUnlock(block);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0.cast_unsigned(),
            u: STGMEDIUM_0 { hGlobal: block },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

/// A copy of the global-memory block `block`.
fn copy_of(block: HGLOBAL) -> Option<Vec<u8>> {
    // SAFETY: `block` is the caller's live global handle; it's read only while locked.
    unsafe {
        let size = GlobalSize(block);
        let source = GlobalLock(block);
        if source.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(source.cast::<u8>(), size).to_vec();
        let _unlocked = GlobalUnlock(block);
        Some(bytes)
    }
}

impl IDataObject_Impl for VirtualDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        // SAFETY: COM's contract: a non-null `pformatetcin` points to a valid `FORMATETC`.
        let format = unsafe { pformatetcin.as_ref() }.ok_or(windows::core::Error::from(E_POINTER))?;
        if format.cfFormat == descriptor_format() {
            if !wants(format, TYMED_HGLOBAL.0) {
                return Err(DV_E_TYMED.into());
            }
            return hglobal_medium(&file_group_descriptor(&self.session.plan().entries));
        }
        if format.cfFormat == contents_format() {
            if !wants(format, TYMED_ISTREAM.0) {
                return Err(DV_E_TYMED.into());
            }
            let plan = self.session.plan();
            let index = usize::try_from(format.lindex).map_err(|_| windows::core::Error::from(DV_E_LINDEX))?;
            let entry = plan
                .entries
                .get(index)
                .filter(|entry| !entry.is_dir)
                .ok_or(windows::core::Error::from(DV_E_LINDEX))?;
            let stream: IStream = VirtualStream::new(Arc::clone(&self.session), index, entry).into();
            return Ok(STGMEDIUM {
                tymed: TYMED_ISTREAM.0.cast_unsigned(),
                u: STGMEDIUM_0 {
                    pstm: ManuallyDrop::new(Some(stream)),
                },
                pUnkForRelease: ManuallyDrop::new(None),
            });
        }
        match self.stored(format.cfFormat) {
            Some(_) if !wants(format, TYMED_HGLOBAL.0) => Err(DV_E_TYMED.into()),
            Some(bytes) => hglobal_medium(&bytes),
            None => Err(DV_E_FORMATETC.into()),
        }
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    /// Answers without walking: the descriptors and contents are always offered.
    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        // SAFETY: COM's contract: a non-null `pformatetc` points to a valid `FORMATETC`.
        let Some(format) = (unsafe { pformatetc.as_ref() }) else {
            return E_POINTER;
        };
        let tymed = if format.cfFormat == descriptor_format() {
            TYMED_HGLOBAL.0
        } else if format.cfFormat == contents_format() {
            TYMED_ISTREAM.0
        } else if self.stored(format.cfFormat).is_some() {
            TYMED_HGLOBAL.0
        } else {
            return DV_E_FORMATETC;
        };
        if wants(format, tymed) { S_OK } else { DV_E_TYMED }
    }

    fn GetCanonicalFormatEtc(&self, _pformatectin: *const FORMATETC, pformatetcout: *mut FORMATETC) -> HRESULT {
        if !pformatetcout.is_null() {
            // SAFETY: a non-null `pformatetcout` is the caller's writable `FORMATETC`; its `ptd`
            // must be null on return.
            unsafe { (*pformatetcout).ptd = std::ptr::null_mut() };
        }
        E_NOTIMPL
    }

    /// Keeps a copy of any global-memory block a source helper or target hands over.
    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> windows::core::Result<()> {
        // SAFETY: COM's contract: non-null pointers to a valid `FORMATETC` and `STGMEDIUM`.
        let (format, medium) = unsafe { (pformatetc.as_ref(), pmedium.as_ref()) };
        let (Some(format), Some(medium)) = (format, medium) else {
            return Err(E_POINTER.into());
        };
        if medium.tymed != TYMED_HGLOBAL.0.cast_unsigned() {
            return Err(E_NOTIMPL.into());
        }
        // SAFETY: the medium says it's global memory, so `hGlobal` is the live member.
        let bytes = copy_of(unsafe { medium.u.hGlobal }).ok_or(windows::core::Error::from(DV_E_FORMATETC))?;
        {
            let mut stored = self.stored.lock_ignore_poison();
            stored.retain(|(f, _)| *f != format.cfFormat);
            stored.push((format.cfFormat, bytes));
        }
        if frelease.as_bool() {
            // SAFETY: with `fRelease` the medium is ours to release, once; we kept a copy.
            unsafe { ReleaseStgMedium(pmedium.cast_mut()) };
        }
        Ok(())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows::core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0.cast_unsigned() {
            return Err(E_NOTIMPL.into());
        }
        let mut formats = vec![
            listed(descriptor_format(), TYMED_HGLOBAL.0),
            listed(contents_format(), TYMED_ISTREAM.0),
        ];
        formats.extend(
            self.stored
                .lock_ignore_poison()
                .iter()
                .map(|(format, _)| listed(*format, TYMED_HGLOBAL.0)),
        );
        // SAFETY: `formats` is a live slice the call copies.
        unsafe { SHCreateStdEnumFmtEtc(&formats) }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

impl IDataObjectAsyncCapability_Impl for VirtualDataObject_Impl {
    fn SetAsyncMode(&self, fdoopasync: BOOL) -> windows::core::Result<()> {
        self.async_mode.store(fdoopasync.as_bool(), Ordering::Relaxed);
        Ok(())
    }

    fn GetAsyncMode(&self) -> windows::core::Result<BOOL> {
        Ok(self.async_mode.load(Ordering::Relaxed).into())
    }

    fn StartOperation(&self, _pbcreserved: Ref<IBindCtx>) -> windows::core::Result<()> {
        self.in_operation.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn InOperation(&self) -> windows::core::Result<BOOL> {
        Ok(self.in_operation.load(Ordering::Relaxed).into())
    }

    fn EndOperation(&self, hresult: HRESULT, _pbcreserved: Ref<IBindCtx>, dweffects: u32) -> windows::core::Result<()> {
        self.in_operation.store(false, Ordering::Relaxed);
        log::debug!(target: "drag_out", "the drop target finished: {hresult:?}, effect {dweffects:#x}");
        Ok(())
    }
}
