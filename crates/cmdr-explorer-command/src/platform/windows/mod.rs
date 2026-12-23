//! The COM server: the two functions a DLL server exports, and what every entry point shares.
//! `command.rs` is the menu item, `factory.rs` makes it, `launch.rs` starts Cmdr.
//!
//! Who owns what: `windows-core`'s `#[implement]` writes each object's vtables and its
//! `AddRef`/`Release`, and an interface value releases on drop. So no reference is counted by
//! hand here. Two counts are kept: [`Alive`], how many objects still need this DLL, and the
//! server locks COM asks for ([`LOCKS`]).

mod command;
mod factory;
mod launch;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, E_UNEXPECTED, S_FALSE, S_OK};
use windows::Win32::System::Com::IClassFactory;
use windows_core::{GUID, HRESULT, Interface, Result};

/// The handler's class id. The MSIX manifest names the same one, held together by
/// `scripts/windows-package`'s tests. ❌ Never reuse it for a different interface contract.
pub(crate) const CLSID_OPEN_IN_CMDR: GUID = GUID::from_u128(0x2a727818_6e26_41d3_ad9c_90380fc9e147);

/// How many objects are alive. `DllCanUnloadNow` answers from this and [`LOCKS`].
static ALIVE: AtomicUsize = AtomicUsize::new(0);

/// How many `LockServer` locks are held. ❌ Not part of [`ALIVE`]: the caller balances these, so an
/// unlock too many would free the DLL under a live object.
static LOCKS: AtomicUsize = AtomicUsize::new(0);

/// Held as a field by every COM object here: the DLL stays loaded while one exists. Counting in
/// `new` and `Drop` alone is what keeps the count right.
struct Alive(());

impl Alive {
    fn new() -> Self {
        ALIVE.fetch_add(1, Ordering::SeqCst);
        Self(())
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        ALIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Runs an entry point's work, turning a panic into an ordinary COM failure: unwinding out of a
/// COM method aborts the process, and Explorer would wait on a surrogate that's gone.
fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(E_UNEXPECTED.into()))
}

/// COM asks for the class factory here.
///
/// # Safety
///
/// COM's contract: `class` and `interface` point to readable GUIDs, and `out` is null or points
/// to a writable pointer.
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    interface: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if class.is_null() || interface.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: not null, and writable by the contract above. Cleared first, so every way out but
    // success leaves the caller a null pointer.
    unsafe { out.write(std::ptr::null_mut()) };
    // SAFETY: not null, and readable by the contract above.
    if unsafe { class.read() } != CLSID_OPEN_IN_CMDR {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    guarded(|| {
        let factory: IClassFactory = factory::Factory::new().into();
        // SAFETY: both pointers were checked above. `query` adds the reference `out` hands over;
        // `factory`'s own goes when it drops here.
        unsafe { factory.query(interface, out) }.ok()
    })
    .into()
}

/// COM asks whether the surrogate may drop the DLL (and, with nothing else loaded, exit).
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if ALIVE.load(Ordering::SeqCst) == 0 && LOCKS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
