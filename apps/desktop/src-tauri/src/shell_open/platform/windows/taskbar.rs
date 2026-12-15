//! Hands a `JumpList` to the shell: `ICustomDestinationList`, one shell link per item; `clear`
//! takes it all back for "Delete all Cmdr data".
//!
//! ❗ No `SetAppID`: the list then belongs to the process's own AppUserModelID, which is the
//! one its taskbar button groups under (the NSIS shortcut's, or the MSIX package's), so the two
//! can't disagree.

use std::path::Path;

use windows::Win32::Foundation::{E_FAIL, E_OUTOFMEMORY};
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemAlloc};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink,
};
use windows::core::{HSTRING, Interface, PWSTR};

use super::jump_list::{JumpItem, JumpList, without_removed};

/// The longest argument line read back from a removed item; ours are a flag and one path.
const ARGUMENTS_LEN: usize = 32 * 1024;

/// Replaces the jump list with `list`. Call inside a single-threaded apartment.
pub(super) fn apply(list: &JumpList) -> windows::core::Result<()> {
    let exe = std::env::current_exe().map_err(|_| windows::core::Error::from_hresult(E_FAIL))?;
    // SAFETY: creating the Shell's own in-process destination list; no outer object.
    let destinations: ICustomDestinationList =
        unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER) }?;
    let mut slots = 0u32;
    // SAFETY: `slots` is a writable `u32`; the call starts a list session on this object.
    let removed: IObjectArray = unsafe { destinations.BeginList(&raw mut slots) }?;
    let list = without_removed(list.clone(), &arguments_of(&removed));

    if !list.recent.is_empty() {
        let recent = collection(&exe, &list.recent)?;
        // SAFETY: the title is a live `HSTRING` and `recent` a live object array for the call.
        // A refusal (the person turned off "Show recently opened items", which hides custom
        // categories too) still leaves the tasks to commit.
        if let Err(err) = unsafe { destinations.AppendCategory(&HSTRING::from(&list.recent_title), &recent) } {
            log::debug!(target: "shell_open", "The shell refused the recent paths category: {err}");
        }
    }
    let tasks = collection(&exe, &list.tasks)?;
    // SAFETY: `tasks` is a live object array for the call.
    unsafe { destinations.AddUserTasks(&tasks) }?;
    // SAFETY: ends the session `BeginList` started on this same object.
    unsafe { destinations.CommitList() }
}

/// Removes the whole list, tasks included: the recent paths in it are Cmdr data the shell
/// keeps. `None` means the process's own AppUserModelID, the one `apply` draws under. Call
/// inside a single-threaded apartment.
pub(super) fn clear() -> windows::core::Result<()> {
    // SAFETY: creating the Shell's own in-process destination list; no outer object.
    let destinations: ICustomDestinationList =
        unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: a null app id is documented to mean the calling process's own.
    unsafe { destinations.DeleteList(None) }
}

/// The items as one object array of shell links.
fn collection(exe: &Path, items: &[JumpItem]) -> windows::core::Result<IObjectArray> {
    // SAFETY: creating the Shell's own in-process collection; no outer object.
    let objects: IObjectCollection =
        unsafe { CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER) }?;
    for item in items {
        let link = shell_link(exe, item)?;
        // SAFETY: `link` is a live COM object the collection takes its own reference to.
        unsafe { objects.AddObject(&link) }?;
    }
    objects.cast()
}

/// One link back to `exe` with the item's argument line, title, and tooltip.
fn shell_link(exe: &Path, item: &JumpItem) -> windows::core::Result<IShellLinkW> {
    // SAFETY: creating the Shell's own in-process `ShellLink` object; no outer object.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: each argument is a live NUL-terminated `HSTRING` for its call.
    unsafe {
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.SetArguments(&HSTRING::from(&item.arguments))?;
        link.SetDescription(&HSTRING::from(&item.tooltip))?;
        link.SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)?;
    }
    set_title(&link.cast::<IPropertyStore>()?, &item.title)?;
    Ok(link)
}

/// Sets `PKEY_Title`, the text a jump list row shows, and commits it.
fn set_title(store: &IPropertyStore, title: &str) -> windows::core::Result<()> {
    let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = size_of_val(wide.as_slice());
    // SAFETY: a plain allocation `PropVariantClear` frees below.
    let buffer = unsafe { CoTaskMemAlloc(bytes) }.cast::<u16>();
    if buffer.is_null() {
        return Err(windows::core::Error::from_hresult(E_OUTOFMEMORY));
    }
    // SAFETY: `buffer` holds `wide.len()` units, just allocated, and doesn't overlap `wide`.
    unsafe { std::ptr::copy_nonoverlapping(wide.as_ptr(), buffer, wide.len()) };
    let mut value = PROPVARIANT::default();
    // SAFETY: writing the `VT_LPWSTR` arm of a zeroed `PROPVARIANT`: its type tag and the
    // string pointer it then owns (freed by `PropVariantClear`).
    unsafe {
        (*value.Anonymous.Anonymous).vt = VT_LPWSTR;
        (*value.Anonymous.Anonymous).Anonymous.pwszVal = PWSTR(buffer);
    }
    // SAFETY: `value` is a valid `VT_LPWSTR` variant; the store copies it.
    let set = unsafe { store.SetValue(&PKEY_Title, &raw const value) };
    // SAFETY: `value` owns its `CoTaskMemAlloc`ed string; this frees it once.
    let cleared = unsafe { PropVariantClear(&raw mut value) };
    set?;
    cleared?;
    // SAFETY: commits the value set above on this live store.
    unsafe { store.Commit() }
}

/// The argument lines of the items the person removed from the jump list.
fn arguments_of(removed: &IObjectArray) -> Vec<String> {
    // SAFETY: plain count query on a live array.
    let count = unsafe { removed.GetCount() }.unwrap_or(0);
    (0..count)
        .filter_map(|index| {
            // SAFETY: `index` is below the array's count; a non-link item is skipped.
            let link: IShellLinkW = unsafe { removed.GetAt(index) }.ok()?;
            let mut buffer = vec![0u16; ARGUMENTS_LEN];
            // SAFETY: `buffer` is a live buffer the call writes at most its length into.
            unsafe { link.GetArguments(&mut buffer) }.ok()?;
            let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
            Some(String::from_utf16_lossy(&buffer[..len]))
        })
        .collect()
}
