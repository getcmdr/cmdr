//! The menu item. Explorer waits on every method but `Invoke` while it draws the menu, so those
//! read nothing but this process's memory and the language list: ❌ no file, network, or
//! selection access there, whatever is selected.

use std::cell::RefCell;
use std::ffi::c_void;

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER};
use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows::Win32::System::Com::{CoTaskMemFree, IBindCtx, IServiceProvider};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
use windows::Win32::UI::Shell::{
    ECF_DEFAULT, ECS_ENABLED, IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl, IFolderView, IShellItem,
    IShellItemArray, SHStrDupW, SIGDN_FILESYSPATH,
};
use windows_core::{BOOL, GUID, HSTRING, IUnknown, Interface, PWSTR, Ref, Result, implement};

use super::{Alive, CLSID_OPEN_IN_CMDR, guarded, launch};
use crate::{MAX_PATHS, command_line, label_for};

/// Not agile: COM then keeps every call on the one apartment thread the object was made on, which
/// is what lets `site` be a plain `RefCell`.
#[implement(IExplorerCommand, IObjectWithSite, Agile = false)]
pub(super) struct OpenInCmdr {
    /// Explorer's window, from `SetSite`. ❗ Never call out to COM with this borrowed: an outgoing
    /// call from an apartment thread lets other calls in, `SetSite` among them.
    site: RefCell<Option<IUnknown>>,
    _alive: Alive,
}

impl OpenInCmdr {
    pub(super) fn new() -> Self {
        Self {
            site: RefCell::new(None),
            _alive: Alive::new(),
        }
    }
}

impl IExplorerCommand_Impl for OpenInCmdr_Impl {
    fn GetTitle(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        guarded(|| shell_string(&HSTRING::from(label_for(&display_languages()))))
    }

    /// Cmdr's own icon, the exe's first.
    fn GetIcon(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        guarded(|| {
            let mut icon = launch::cmdr_exe()?;
            icon.extend(",0".encode_utf16());
            shell_string(&HSTRING::from_wide(&icon))
        })
    }

    fn GetToolTip(&self, _items: Ref<IShellItemArray>) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        Ok(CLSID_OPEN_IN_CMDR)
    }

    /// Always on: looking at the selection would make Explorer wait on it (`DETAILS.md` § always
    /// enabled).
    fn GetState(&self, _items: Ref<IShellItemArray>, _ok_to_be_slow: BOOL) -> Result<u32> {
        Ok(ECS_ENABLED.0.cast_unsigned())
    }

    fn Invoke(&self, items: Ref<IShellItemArray>, _context: Ref<IBindCtx>) -> Result<()> {
        guarded(|| {
            // Cloned out of the `RefCell`, which the calls below must not find borrowed.
            let site = self.site.borrow().clone();
            let paths = chosen_folders(items.as_ref(), site.as_ref());
            let exe = launch::cmdr_exe()?;
            // With no folder to name (This PC, a path past Windows' limit), Cmdr still comes
            // forward: a click that does nothing reads as broken.
            launch::start(&exe, command_line(&exe, &paths))
        })
    }

    fn GetFlags(&self) -> Result<u32> {
        Ok(ECF_DEFAULT.0.cast_unsigned())
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        Err(E_NOTIMPL.into())
    }
}

impl IObjectWithSite_Impl for OpenInCmdr_Impl {
    fn SetSite(&self, site: Ref<IUnknown>) -> Result<()> {
        guarded(|| {
            let old = self.site.replace(site.cloned());
            // Released only now, with the `RefCell` free again: a release can call out too.
            drop(old);
            Ok(())
        })
    }

    fn GetSite(&self, interface: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if interface.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        // SAFETY: not null, and the caller passes a writable pointer. Cleared first, so a failure
        // leaves the caller a null pointer.
        unsafe { out.write(std::ptr::null_mut()) };
        guarded(|| {
            let site = self.site.borrow().clone().ok_or(E_FAIL)?;
            // SAFETY: both pointers were checked above. `query` adds the reference `out` hands
            // over; `site`'s own goes when it drops here.
            unsafe { site.query(interface, out) }.ok()
        })
    }
}

/// The folders the click was about: the selection, or for a click on a folder's background with
/// no selection handed over (Windows 10 does that), the folder the window shows.
fn chosen_folders(items: Option<&IShellItemArray>, site: Option<&IUnknown>) -> Vec<Vec<u16>> {
    // SAFETY: a plain count query on a live array.
    let count = items.map_or(0, |items| unsafe { items.GetCount() }.unwrap_or(0));
    match (items, site) {
        // Bounded, so a selection of thousands costs what `MAX_PATHS` folders cost.
        (Some(items), _) if count > 0 => (0..count)
            .take(MAX_PATHS)
            // SAFETY: `index` is below the array's count.
            .filter_map(|index| unsafe { items.GetItemAt(index) }.ok())
            .filter_map(|item| file_system_path(&item))
            .collect(),
        (_, Some(site)) => folder_shown_in(site)
            .ok()
            .and_then(|item| file_system_path(&item))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// The shell's `SID_SFolderView` (`ShlGuid.h`), which is `IFolderView`'s own id: the service a
/// folder window answers with its view.
const SID_SFOLDERVIEW: GUID = IFolderView::IID;

/// The folder an Explorer window shows.
fn folder_shown_in(site: &IUnknown) -> Result<IShellItem> {
    let services: IServiceProvider = site.cast()?;
    // SAFETY: a live service provider, asked for the shell's documented folder view service.
    let view: IFolderView = unsafe { services.QueryService(&SID_SFOLDERVIEW) }?;
    // SAFETY: a live view; the answer is a new reference this fn returns.
    unsafe { view.GetFolder() }
}

/// An item's own path, or `None` for one with no place in the file system (This PC, a phone).
fn file_system_path(item: &IShellItem) -> Option<Vec<u16>> {
    // SAFETY: a name query on a live item; on success it returns a NUL-terminated string this
    // side frees.
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
    if name.is_null() {
        return None;
    }
    // SAFETY: not null, and NUL-terminated by the call's contract. Copied before the free below.
    let path = unsafe { name.as_wide() }.to_vec();
    // SAFETY: the shell allocated `name` with the COM task allocator and handed it over; nothing
    // reads it after this.
    unsafe { CoTaskMemFree(Some(name.as_ptr().cast())) };
    Some(path)
}

/// A copy in the COM task allocator, which the caller of the COM method frees.
fn shell_string(text: &HSTRING) -> Result<PWSTR> {
    // SAFETY: an `HSTRING` is NUL-terminated and lives through the call.
    unsafe { SHStrDupW(text) }
}

/// The person's Windows display languages in order (`de-DE`), or none when Windows won't say,
/// which reads as English.
fn display_languages() -> Vec<String> {
    let (mut count, mut length) = (0, 0);
    // SAFETY: the sizing call: with no buffer it only writes the two live counters.
    let sized = unsafe { GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &raw mut count, None, &raw mut length) };
    if sized.is_err() {
        return Vec::new();
    }
    let mut buffer = vec![0u16; length as usize];
    // SAFETY: `buffer` holds the `length` units the call is told it may write.
    let read = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &raw mut count,
            Some(PWSTR(buffer.as_mut_ptr())),
            &raw mut length,
        )
    };
    if read.is_err() {
        return Vec::new();
    }
    // Names separated by NULs, the list ended by one more.
    buffer
        .split(|&unit| unit == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}
