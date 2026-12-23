//! Windows: a vectored exception handler that swaps a dead view for zeros.
//!
//! Windows can't replace one page of a mapped view, and unmapping a view to map something else
//! there frees the addresses for a moment, which another thread's allocation can take. A view that
//! REPLACED A PLACEHOLDER (Windows 10 1803) has no such moment: unmapping it can leave the
//! placeholder behind, and an allocation can then take the placeholder's place. So only views made
//! here, that way, are recovered, and [`prepare`] has `memmap2`, which `gix` maps with, make its
//! read-only maps here (`vendor/memmap2/CMDR-PATCH.md`).
//!
//! The handler runs on the faulting thread, which may hold any lock. It loads atomics and makes
//! three memory calls, each a thin wrapper over one syscall. It answers only a READ that failed
//! inside one of our views, and hands every other exception on untouched.

use std::ffi::c_void;
use std::os::windows::io::RawHandle;
use std::ptr::{NonNull, null, null_mut};
use std::sync::{Once, OnceLock};

use windows_sys::Win32::Foundation::{
    CloseHandle, EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR, GetLastError, HANDLE, SetLastError,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MEM_COMMIT, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE,
    MEM_RESERVE_PLACEHOLDER, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_NOACCESS, PAGE_READONLY, UnmapViewOfFile, VirtualAlloc,
    VirtualFree,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, SwitchToThread};

use super::view_table::{Backing, ReadFault, Swap, ViewMemory, ViewTable};

/// Every view that can be recovered. A repo maps two files per pack and a few more; one past the last
/// slot is mapped the ordinary way, and crashes as it would have.
static VIEWS: ViewTable<4096> = ViewTable::new();

/// Set once Windows has every call a recovery needs.
static PLACEHOLDER_CALLS: OnceLock<PlaceholderCalls> = OnceLock::new();

type VirtualAlloc2 = unsafe extern "system" fn(HANDLE, *const c_void, usize, u32, u32, *mut c_void, u32) -> *mut c_void;
type MapViewOfFile3 =
    unsafe extern "system" fn(HANDLE, HANDLE, *const c_void, u64, usize, u32, u32, *mut c_void, u32) -> *mut c_void;
type UnmapViewOfFile2 = unsafe extern "system" fn(HANDLE, *mut c_void, u32) -> i32;

/// The placeholder calls, looked up at run time: linked, a Windows without them would refuse to
/// start the app.
struct PlaceholderCalls {
    virtual_alloc2: VirtualAlloc2,
    map_view_of_file3: MapViewOfFile3,
    unmap_view_of_file2: UnmapViewOfFile2,
    page_size: usize,
}

impl PlaceholderCalls {
    fn load() -> Option<Self> {
        let library: Vec<u16> = "kernelbase.dll\0".encode_utf16().collect();
        // SAFETY: a NUL-terminated name. `kernelbase.dll` is part of every process, so the handle
        // stays valid without holding it open.
        let library = unsafe { GetModuleHandleW(library.as_ptr()) };
        if library.is_null() {
            return None;
        }
        let mut system = SYSTEM_INFO::default();
        // SAFETY: writes the struct it's given.
        unsafe { GetSystemInfo(&raw mut system) };
        // SAFETY: a live module and NUL-terminated names. Each address is only ever called with the
        // signature `memoryapi.h` declares for that name.
        unsafe {
            Some(Self {
                virtual_alloc2: std::mem::transmute::<unsafe extern "system" fn() -> isize, VirtualAlloc2>(
                    GetProcAddress(library, c"VirtualAlloc2".as_ptr().cast())?,
                ),
                map_view_of_file3: std::mem::transmute::<unsafe extern "system" fn() -> isize, MapViewOfFile3>(
                    GetProcAddress(library, c"MapViewOfFile3".as_ptr().cast())?,
                ),
                unmap_view_of_file2: std::mem::transmute::<unsafe extern "system" fn() -> isize, UnmapViewOfFile2>(
                    GetProcAddress(library, c"UnmapViewOfFile2".as_ptr().cast())?,
                ),
                page_size: system.dwPageSize as usize,
            })
        }
    }
}

/// Finds the placeholder calls, installs the handler, and has `memmap2` map through here. On a
/// Windows without the calls nothing changes: a dead view stays a crash.
pub(crate) fn prepare() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(calls) = PlaceholderCalls::load() else {
            log::warn!("This Windows has no placeholder views, so a pulled drive can still end the app");
            return;
        };
        // SAFETY: `on_exception` has the handler signature and lives as long as the process. First in
        // line, so no other handler sees a fault that isn't a crash.
        if unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) }.is_null() {
            log::warn!("Windows took no exception handler, so a pulled drive can still end the app");
            return;
        }
        if PLACEHOLDER_CALLS.set(calls).is_err() {
            return;
        }
        // SAFETY: `map_view` and `unmap_view` keep the promises the source's fields ask for.
        let ours = unsafe {
            memmap2::set_read_only_view_source(memmap2::ReadOnlyViewSource {
                map: map_view,
                unmap: unmap_view,
            })
        };
        debug_assert!(ours, "nothing else gives memmap2 its views");
    });
}

/// The same handler the app has: nothing about it needs a crash reporter.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn install_test_handler() {
    prepare();
}

/// Maps the first `len` bytes of `file`, read-only, in a view [`on_exception`] can recover.
///
/// # Safety
///
/// `file` is an open file handle, for this call.
unsafe fn map_view(file: RawHandle, len: usize) -> Option<NonNull<c_void>> {
    let calls = PLACEHOLDER_CALLS.get()?;
    let reserved = len.checked_next_multiple_of(calls.page_size)?;
    // SAFETY: `file` is open; no name and no security attributes; size 0 is the file's own.
    let section = unsafe { CreateFileMappingW(file, null(), PAGE_READONLY, 0, 0, null()) };
    if section.is_null() {
        return None;
    }
    // SAFETY: reserves fresh addresses in this process, wherever Windows likes.
    let start = unsafe {
        (calls.virtual_alloc2)(
            GetCurrentProcess(),
            null(),
            reserved,
            MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
            PAGE_NOACCESS,
            null_mut(),
            0,
        )
    };
    if start.is_null() {
        // SAFETY: the section made above, closed once.
        unsafe { CloseHandle(section) };
        return None;
    }
    // ❗ `len` as it is. Microsoft documents a multiple of the page size, or 0 for the whole file, and
    // Windows refuses both here when the file ends inside a page (DETAILS § "Mapped-file faults").
    // SAFETY: `start` is the placeholder made above, of `len` rounded up to whole pages, and nothing
    // else knows about it.
    let view = unsafe {
        (calls.map_view_of_file3)(
            section,
            GetCurrentProcess(),
            start,
            0,
            len,
            MEM_REPLACE_PLACEHOLDER,
            PAGE_READONLY,
            null_mut(),
            0,
        )
    };
    if view.is_null() {
        // SAFETY: still the placeholder made above; and the section, closed once.
        unsafe {
            VirtualFree(start, 0, MEM_RELEASE);
            CloseHandle(section);
        }
        return None;
    }
    // The section stays open as long as the view: a recovery's unmap is then never what lets go of
    // the file, which can wait on a drive that's gone.
    if !VIEWS.add(view as usize, reserved, section as usize) {
        // SAFETY: the view mapped above, which nothing reads yet; and the section, closed once.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view });
            CloseHandle(section);
        }
        return None;
    }
    NonNull::new(view)
}

/// Frees a view [`map_view`] made, recovered or not.
///
/// # Safety
///
/// `view` came from [`map_view`], wasn't freed yet, and nothing reads it any more.
unsafe fn unmap_view(view: NonNull<c_void>) {
    let Some(removed) = VIEWS.remove(view.as_ptr() as usize) else {
        return;
    };
    // SAFETY: the caller's contract, and out of the table, so no handler touches the range again.
    // What's there decides the call: a view, or a reservation the recovery put in its place.
    unsafe {
        match removed.backing {
            Backing::File => {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: view.as_ptr() });
            }
            Backing::Swapping | Backing::Zeros | Backing::Placeholder => {
                VirtualFree(view.as_ptr(), 0, MEM_RELEASE);
            }
        }
        CloseHandle(removed.section as HANDLE);
    }
}

/// The real memory calls. Each is one syscall, with nothing from the heap and no lock of ours.
struct ProcessMemory<'a>(&'a PlaceholderCalls);

impl ViewMemory for ProcessMemory<'_> {
    fn swap_file_for_reservation(&self, start: usize, len: usize) -> Swap {
        // SAFETY: `start` is a live view of ours, which this handler alone is swapping. The
        // placeholder keeps the addresses, so what a reader sees meanwhile is a fault, never
        // someone else's memory.
        let unmapped = unsafe {
            (self.0.unmap_view_of_file2)(GetCurrentProcess(), start as *mut c_void, MEM_PRESERVE_PLACEHOLDER)
        };
        if unmapped == 0 {
            return Swap::StillTheFile;
        }
        // Reserved, not committed: a pack can be gigabytes, and only what's read needs memory.
        // SAFETY: exactly the placeholder the unmap left.
        let reserved = unsafe {
            (self.0.virtual_alloc2)(
                GetCurrentProcess(),
                start as *const c_void,
                len,
                MEM_RESERVE | MEM_REPLACE_PLACEHOLDER,
                PAGE_READONLY,
                null_mut(),
                0,
            )
        };
        if reserved.is_null() {
            Swap::Placeholder
        } else {
            Swap::Reserved
        }
    }

    fn commit_zeros(&self, start: usize, len: usize) -> bool {
        // SAFETY: inside our own reservation, whose slot this handler has pinned. Committing a page
        // that's committed already leaves it as it is.
        !unsafe { VirtualAlloc(start as *const c_void, len, MEM_COMMIT, PAGE_READONLY) }.is_null()
    }

    fn announce_zeros(&self) {
        super::super::announce_zeros();
    }

    fn yield_now(&self) {
        // SAFETY: gives up the rest of this thread's time slice.
        unsafe { SwitchToThread() };
    }
}

/// The vectored handler: runs the faulting read again when it was ours to recover, and otherwise lets
/// Windows go on looking for a handler as if this one weren't there.
unsafe extern "system" fn on_exception(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes live pointers to the exception's record.
    let record = unsafe { &*(*info).ExceptionRecord };
    let fault = match record.ExceptionCode {
        EXCEPTION_IN_PAGE_ERROR => ReadFault::PageIn,
        EXCEPTION_ACCESS_VIOLATION => ReadFault::NoAccess,
        _ => return EXCEPTION_CONTINUE_SEARCH,
    };
    /// `ExceptionInformation[0]`: 0 is a read, 1 a write, 8 an attempt to execute.
    const READ: usize = 0;
    if record.NumberParameters < 2 || record.ExceptionInformation[0] != READ {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let Some(calls) = PLACEHOLDER_CALLS.get() else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    // The interrupted code may be about to ask for its own last error.
    // SAFETY: both only touch this thread's own block.
    let last_error = unsafe { GetLastError() };
    let recovered = VIEWS.recover(record.ExceptionInformation[1], fault, &ProcessMemory(calls));
    // SAFETY: as above.
    unsafe { SetLastError(last_error) };
    if recovered {
        EXCEPTION_CONTINUE_EXECUTION
    } else {
        EXCEPTION_CONTINUE_SEARCH
    }
}

#[cfg(test)]
#[path = "windows_test.rs"]
mod tests;
