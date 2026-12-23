//! The class factory COM makes the menu item through.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use windows::Win32::Foundation::{CLASS_E_NOAGGREGATION, E_POINTER};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::IExplorerCommand;
use windows_core::{BOOL, GUID, IUnknown, Interface, Ref, Result, implement};

use super::command::OpenInCmdr;
use super::{ALIVE, Alive, guarded};

#[implement(IClassFactory, Agile = false)]
pub(super) struct Factory {
    _alive: Alive,
}

impl Factory {
    pub(super) fn new() -> Self {
        Self { _alive: Alive::new() }
    }
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, interface: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if interface.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null, and COM passes a writable pointer here. Cleared first, so a failure
        // leaves the caller a null pointer.
        unsafe { out.write(std::ptr::null_mut()) };
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        guarded(|| {
            let command: IExplorerCommand = OpenInCmdr::new().into();
            // SAFETY: both pointers were checked above. `query` adds the reference `out` hands
            // over; `command`'s own goes when it drops here.
            unsafe { command.query(interface, out) }.ok()
        })
    }

    /// Keeps the DLL loaded with no object alive. An unlock without its lock changes nothing,
    /// where wrapping below zero would pin the DLL for good.
    fn LockServer(&self, lock: BOOL) -> Result<()> {
        if lock.as_bool() {
            ALIVE.fetch_add(1, Ordering::SeqCst);
        } else {
            // This factory holds one itself, so an honest count is at least two here.
            let _ = ALIVE.try_update(Ordering::SeqCst, Ordering::SeqCst, |count| {
                (count > 1).then(|| count - 1)
            });
        }
        Ok(())
    }
}
