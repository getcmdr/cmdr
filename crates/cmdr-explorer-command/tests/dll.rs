//! The built DLL, driven the way Explorer's surrogate drives it: loaded, asked for its class
//! factory, clicked with real shell items, and unloaded once it says it may be. A stand-in
//! `Cmdr.exe` beside it writes down what it was started with.

#![cfg(target_os = "windows")] // It loads the DLL Explorer loads, which only Windows builds.
#![allow(
    clippy::unwrap_used,
    reason = "every helper here runs inside a test, where a panic is the failure"
)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cmdr_fs::testing::{TestDir, wait_until};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOINTERFACE, E_NOTIMPL, E_POINTER, FreeLibrary, HMODULE, POINT,
    S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, IAgileObject, IBindCtx, IClassFactory, IServiceProvider,
    IServiceProvider_Impl,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::IObjectWithSite;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    _SVGIO, ECS_ENABLED, IExplorerCommand, IFolderView, IFolderView_Impl, IShellItem, IShellItemArray,
    SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHGetIDListFromObject,
};
use windows_core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PWSTR, Result, implement, s};

const CLSID: GUID = GUID::from_u128(0x2a727818_6e26_41d3_ad9c_90380fc9e147);

/// What `GetProcAddress` answers: a function of no particular shape.
type Export = unsafe extern "system" fn() -> isize;
type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type CanUnloadNow = extern "system" fn() -> HRESULT;

/// The DLL in a folder of its own beside the stand-in, loaded from there.
struct Loaded {
    folder: TestDir,
    module: HMODULE,
    get_class_object: GetClassObject,
    can_unload_now: CanUnloadNow,
}

impl Loaded {
    fn new() -> Self {
        // SAFETY: the first COM call on this test's own thread, whose apartment ends with it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
        let folder = TestDir::new("explorer command");
        let dll = built_dll();
        let copy = folder.join("cmdr_explorer_command.dll");
        std::fs::copy(&dll, &copy).unwrap_or_else(|err| panic!("{}: {err}", dll.display()));
        std::fs::copy(env!("CARGO_BIN_EXE_stand-in-cmdr"), folder.join("Cmdr.exe")).unwrap();
        // SAFETY: our own DLL, whose load runs no code beyond the Rust runtime's.
        let module = unsafe { LoadLibraryW(&HSTRING::from(copy.as_os_str())) }.unwrap();
        // SAFETY: a live module and static names; the types are the ones COM documents for the
        // two exports.
        let (get_class_object, can_unload_now) = unsafe {
            (
                std::mem::transmute::<Export, GetClassObject>(GetProcAddress(module, s!("DllGetClassObject")).unwrap()),
                std::mem::transmute::<Export, CanUnloadNow>(GetProcAddress(module, s!("DllCanUnloadNow")).unwrap()),
            )
        };
        Self {
            folder,
            module,
            get_class_object,
            can_unload_now,
        }
    }

    fn factory(&self) -> IClassFactory {
        let mut out = std::ptr::null_mut();
        // SAFETY: live GUIDs and a writable pointer.
        unsafe { (self.get_class_object)(&CLSID, &IClassFactory::IID, &mut out) }.unwrap();
        // SAFETY: on success `out` is an `IClassFactory` reference handed to us.
        unsafe { IClassFactory::from_raw(out) }
    }

    /// The folder as the shell spells it: long names, where a temp path may hold `RUNNER~1`.
    fn folder(&self) -> PathBuf {
        let full = self.folder.canonicalize().unwrap();
        PathBuf::from(full.to_str().unwrap().trim_start_matches(r"\\?\"))
    }

    fn command(&self) -> IExplorerCommand {
        // SAFETY: a live factory, no outer object.
        unsafe { self.factory().CreateInstance(None::<&IUnknown>) }.unwrap()
    }

    /// The arguments the stand-in was started with; it's a process of its own, so this waits.
    fn started_with(&self) -> Vec<String> {
        let file = self.folder.join("arguments.txt");
        wait_until(Duration::from_secs(6), "the stand-in to start", || file.exists());
        let text = std::fs::read_to_string(file).unwrap();
        text.lines().map(str::to_string).collect()
    }

    /// Everything handed out is released: the DLL says so, and goes.
    fn unload(self) {
        assert_eq!((self.can_unload_now)(), S_OK, "something still holds the DLL");
        // SAFETY: loaded once in `new`, and nothing of it is alive.
        unsafe { FreeLibrary(self.module) }.unwrap();
    }
}

/// The DLL cargo built for this test run. Cargo gives a test no path to it, only to binaries, so
/// this looks where cargo puts it: `build/<package>/<hash>/out/`, one folder per way of building
/// it, beside this test's own. The newest is this run's.
fn built_dll() -> PathBuf {
    let own = std::env::current_exe().unwrap();
    let package = own.ancestors().nth(3).unwrap();
    cmdr_fs::dir_read::read_dir(package)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("out").join("cmdr_explorer_command.dll"))
        .filter(|dll| dll.is_file())
        .max_by_key(|dll| dll.metadata().unwrap().modified().unwrap())
        .unwrap_or_else(|| panic!("no built DLL under {}", package.display()))
}

fn shell_item(path: &Path) -> IShellItem {
    // SAFETY: a live string; the call returns a new reference.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None::<&IBindCtx>) }.unwrap()
}

/// The selection Explorer would hand over.
fn selection(paths: &[PathBuf]) -> IShellItemArray {
    let lists: Vec<_> = paths
        .iter()
        .map(|path| {
            // SAFETY: a live item; the answer is an ID list this side frees below.
            let list = unsafe { SHGetIDListFromObject(&shell_item(path)) };
            list.unwrap().cast_const()
        })
        .collect();
    // SAFETY: live absolute ID lists, which the call copies.
    let array = unsafe { SHCreateShellItemArrayFromIDLists(&lists) }.unwrap();
    for list in lists {
        // SAFETY: each is a task allocation handed to us above, used no more.
        unsafe { CoTaskMemFree(Some(list.cast())) };
    }
    array
}

/// A string the handler returned, freed the way Explorer frees it.
fn text(returned: PWSTR) -> String {
    // SAFETY: a NUL-terminated string in the COM task allocator, handed to us.
    unsafe {
        let text = returned.to_string().unwrap();
        CoTaskMemFree(Some(returned.as_ptr().cast()));
        text
    }
}

fn opens(paths: &[&str]) -> Vec<String> {
    paths
        .iter()
        .flat_map(|path| ["--open", path])
        .map(str::to_string)
        .collect()
}

/// Folders inside `parent`, as the shell spells them.
fn folders(parent: &Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let path = parent.join(name);
            std::fs::create_dir_all(&path).unwrap();
            path
        })
        .collect()
}

#[test]
fn a_click_starts_cmdr_with_each_chosen_folder_and_lets_the_dll_go() {
    let dll = Loaded::new();
    let chosen = folders(
        &dll.folder(),
        &["plain", "two  spaces", "árvíztűrő 日本語", "100% & 'q' ^x"],
    );
    {
        let command = dll.command();
        // SAFETY: a live handler and selection.
        unsafe { command.Invoke(&selection(&chosen), None) }.unwrap();
    }
    let chosen: Vec<&str> = chosen.iter().map(|path| path.to_str().unwrap()).collect();
    assert_eq!(dll.started_with(), opens(&chosen));
    dll.unload();
}

/// `C:\` ends in the backslash that would swallow a careless closing quote.
#[test]
fn a_drive_root_arrives_whole() {
    let dll = Loaded::new();
    // SAFETY: a live handler and selection.
    unsafe { dll.command().Invoke(&selection(&[PathBuf::from(r"C:\")]), None) }.unwrap();
    assert_eq!(dll.started_with(), opens(&[r"C:\"]));
    dll.unload();
}

#[test]
fn the_item_shows_its_name_and_cmdrs_icon_with_nothing_selected() {
    let dll = Loaded::new();
    {
        let command = dll.command();
        // SAFETY: a live handler; Explorer may pass no selection to any of these.
        unsafe {
            assert!(text(command.GetTitle(None).unwrap()).contains("Cmdr"));
            let icon = text(command.GetIcon(None).unwrap());
            let exe = icon.strip_suffix(",0").unwrap();
            assert!(
                Path::new(exe).ends_with("Cmdr.exe") && Path::new(exe).is_file(),
                "{icon}"
            );
            assert_eq!(command.GetState(None, false).unwrap(), ECS_ENABLED.0.cast_unsigned());
            assert_eq!(command.GetCanonicalName().unwrap(), CLSID);
            assert_eq!(command.GetToolTip(None).unwrap_err().code(), E_NOTIMPL);
            assert!(command.EnumSubCommands().is_err());
        }
    }
    dll.unload();
}

/// Explorer shows a background item on This PC too, which is no folder on a disk. A click there
/// brings Cmdr up as a plain launch would; a menu item that does nothing reads as broken.
#[test]
fn a_click_on_this_pc_starts_cmdr_with_no_folder() {
    let dll = Loaded::new();
    let this_pc = selection(&[PathBuf::from("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")]);
    // SAFETY: a live handler and selection.
    unsafe { dll.command().Invoke(&this_pc, None) }.unwrap();
    assert_eq!(dll.started_with(), opens(&[]));
    drop(this_pc);
    dll.unload();
}

#[test]
fn a_click_that_names_nothing_starts_cmdr_with_no_folder() {
    let dll = Loaded::new();
    // SAFETY: a live handler; no selection and no site.
    unsafe { dll.command().Invoke(None, None) }.unwrap();
    assert_eq!(dll.started_with(), opens(&[]));
    dll.unload();
}

/// Explorer's window, as the handler sees it: a service provider whose folder view shows one
/// folder, or, with none, a window that has no folder view.
#[implement(IServiceProvider)]
struct Window {
    shows: Option<PathBuf>,
}

impl IServiceProvider_Impl for Window_Impl {
    fn QueryService(&self, service: *const GUID, interface: *const GUID, out: *mut *mut c_void) -> Result<()> {
        // SAFETY: the shell's contract: readable GUIDs and a writable pointer.
        unsafe {
            // The shell's `SID_SFolderView`.
            assert_eq!(service.read(), GUID::from_u128(0xcde725b0_ccc9_4519_917e_325d72fab4ce));
            let path = self.shows.clone().ok_or(E_NOINTERFACE)?;
            let view: IFolderView = View { path }.into();
            view.query(interface, out).ok()
        }
    }
}

#[implement(IFolderView)]
struct View {
    path: PathBuf,
}

/// Only `GetFolder` answers; the handler has no business with the rest.
impl IFolderView_Impl for View_Impl {
    fn GetFolder(&self, interface: *const GUID, out: *mut *mut c_void) -> Result<()> {
        // SAFETY: the shell's contract: a readable GUID and a writable pointer.
        unsafe { shell_item(&self.path).query(interface, out) }.ok()
    }
    fn GetCurrentViewMode(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn SetCurrentViewMode(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn Item(&self, _: i32) -> Result<*mut ITEMIDLIST> {
        Err(E_NOTIMPL.into())
    }
    fn ItemCount(&self, _: &_SVGIO) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn Items(&self, _: &_SVGIO, _: *const GUID, _: *mut *mut c_void) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSelectionMarkedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetFocusedItem(&self) -> Result<i32> {
        Err(E_NOTIMPL.into())
    }
    fn GetItemPosition(&self, _: *const ITEMIDLIST) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetSpacing(&self, _: *mut POINT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetDefaultSpacing(&self) -> Result<POINT> {
        Err(E_NOTIMPL.into())
    }
    fn GetAutoArrange(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectItem(&self, _: i32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SelectAndPositionItems(&self, _: u32, _: *const *const ITEMIDLIST, _: *const POINT, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// A click on a folder's background can come with no selection; the window says which folder.
#[test]
fn a_click_on_the_background_opens_the_folder_the_window_shows() {
    let dll = Loaded::new();
    let shown = folders(&dll.folder(), &["shown here"]).remove(0);
    {
        let command = dll.command();
        let window: IServiceProvider = Window {
            shows: Some(shown.clone()),
        }
        .into();
        // SAFETY: live objects; the site is taken back, as Explorer does.
        unsafe {
            let site: IObjectWithSite = command.cast().unwrap();
            site.SetSite(&window).unwrap();
            command.Invoke(None, None).unwrap();
            site.SetSite(None::<&IUnknown>).unwrap();
        }
    }
    assert_eq!(dll.started_with(), opens(&[shown.to_str().unwrap()]));
    dll.unload();
}

/// A window that takes its site back in the middle of a click, as a closing one may: COM lets
/// Explorer's calls in while the handler waits on one of its own.
#[implement(IServiceProvider)]
struct ClosingWindow {
    shows: PathBuf,
    handler: RefCell<Option<IObjectWithSite>>,
}

impl IServiceProvider_Impl for ClosingWindow_Impl {
    fn QueryService(&self, _: *const GUID, interface: *const GUID, out: *mut *mut c_void) -> Result<()> {
        let handler = self.handler.take().ok_or(E_NOINTERFACE)?;
        let view: IFolderView = View {
            path: self.shows.clone(),
        }
        .into();
        // SAFETY: a live handler, and the shell's contract: a readable GUID and a writable pointer.
        unsafe {
            handler.SetSite(None::<&IUnknown>)?;
            view.query(interface, out).ok()
        }
    }
}

#[test]
fn a_window_that_closes_during_a_click_still_opens_its_folder() {
    let dll = Loaded::new();
    let shown = folders(&dll.folder(), &["closing"]).remove(0);
    {
        let command = dll.command();
        let site: IObjectWithSite = command.cast().unwrap();
        let window: IServiceProvider = ClosingWindow {
            shows: shown.clone(),
            handler: RefCell::new(Some(site.clone())),
        }
        .into();
        // SAFETY: live objects throughout.
        unsafe {
            site.SetSite(&window).unwrap();
            command.Invoke(None, None).unwrap();
            assert!(site.GetSite::<IUnknown>().is_err(), "the window took its site back");
        }
    }
    assert_eq!(dll.started_with(), opens(&[shown.to_str().unwrap()]));
    dll.unload();
}

/// A selection wins over the window: a click on a folder opens that folder, not the one around it.
#[test]
fn a_selection_wins_over_the_window() {
    let dll = Loaded::new();
    let folder = dll.folder();
    let chosen = folders(&folder, &["chosen"]);
    {
        let command = dll.command();
        let window: IServiceProvider = Window { shows: Some(folder) }.into();
        // SAFETY: live objects throughout.
        unsafe {
            command.cast::<IObjectWithSite>().unwrap().SetSite(&window).unwrap();
            command.Invoke(&selection(&chosen), None).unwrap();
        }
    }
    assert_eq!(dll.started_with(), opens(&[chosen[0].to_str().unwrap()]));
    dll.unload();
}

/// The site is the one reference the handler keeps, so it must take one, give out ones that
/// count, and let the old one go.
#[test]
fn the_site_is_held_once_and_released() {
    let dll = Loaded::new();
    let window = windows_core::ComObject::new(Window { shows: None });
    let references = || {
        let unknown: IUnknown = window.to_interface();
        // SAFETY: balanced: one reference added and the same one released, whose answer is the
        // count left.
        unsafe {
            let _ = (Interface::vtable(&unknown).AddRef)(unknown.as_raw());
            (Interface::vtable(&unknown).Release)(unknown.as_raw()) - 1
        }
    };
    assert_eq!(references(), 1);
    {
        let site: IObjectWithSite = dll.command().cast().unwrap();
        // SAFETY: live objects throughout; a null site is how Explorer takes it back.
        unsafe {
            assert!(site.GetSite::<IUnknown>().is_err());
            site.SetSite(&window.to_interface::<IServiceProvider>()).unwrap();
            assert_eq!(references(), 2);
            let given: IServiceProvider = site.GetSite().unwrap();
            assert_eq!(references(), 3);
            drop(given);
            site.SetSite(&window.to_interface::<IServiceProvider>()).unwrap();
            assert_eq!(references(), 2);
            // A window with no folder view: no folder to name, and no crash.
            site.cast::<IExplorerCommand>().unwrap().Invoke(None, None).unwrap();
            assert_eq!(references(), 2);
            site.SetSite(None::<&IUnknown>).unwrap();
            assert_eq!(references(), 1);
            // Dropping the handler with a site still set releases it too.
            site.SetSite(&window.to_interface::<IServiceProvider>()).unwrap();
        }
    }
    assert_eq!(references(), 1);
    dll.unload();
}

#[test]
fn com_gets_the_answers_it_expects_from_a_server() {
    let dll = Loaded::new();
    let mut out = std::ptr::dangling_mut::<c_void>();
    // SAFETY: live GUIDs and writable pointers, except the nulls the calls must refuse.
    unsafe {
        let other = GUID::from_u128(1);
        assert_eq!(
            (dll.get_class_object)(&other, &IClassFactory::IID, &mut out),
            CLASS_E_CLASSNOTAVAILABLE
        );
        assert!(out.is_null());
        assert_eq!(
            (dll.get_class_object)(&CLSID, &IShellItem::IID, &mut out),
            E_NOINTERFACE
        );
        assert!(out.is_null());
        assert_eq!(
            (dll.get_class_object)(&CLSID, &IClassFactory::IID, std::ptr::null_mut()),
            E_POINTER
        );
    }
    assert_eq!((dll.can_unload_now)(), S_OK);
    {
        let factory = dll.factory();
        assert_eq!((dll.can_unload_now)(), S_FALSE);
        // SAFETY: a live factory; an outer object is refused.
        unsafe {
            let outer: IUnknown = factory.cast().unwrap();
            let refused = factory.CreateInstance::<_, IExplorerCommand>(&outer);
            assert_eq!(refused.unwrap_err().code(), CLASS_E_NOAGGREGATION);
            // Not agile, so COM keeps its calls on one thread.
            let command: IExplorerCommand = factory.CreateInstance(None::<&IUnknown>).unwrap();
            assert!(command.cast::<IAgileObject>().is_err());
            factory.LockServer(true).unwrap();
        }
    }
    assert_eq!((dll.can_unload_now)(), S_FALSE, "a lock outlives every object");
    // SAFETY: a live factory; the second unlock has no lock to undo.
    unsafe {
        let factory = dll.factory();
        factory.LockServer(false).unwrap();
        factory.LockServer(false).unwrap();
    }
    dll.unload();
}

/// An unlock with no lock to undo must not eat into the objects' own count: that would call the DLL
/// free with an object still alive, and once the last one goes, busy for good.
#[test]
fn an_unlock_without_a_lock_leaves_the_object_count_alone() {
    let dll = Loaded::new();
    {
        let factory = dll.factory();
        // SAFETY: a live factory, no outer object.
        let command: IExplorerCommand = unsafe { factory.CreateInstance(None::<&IUnknown>) }.unwrap();
        // SAFETY: a live factory.
        unsafe { factory.LockServer(false) }.unwrap();
        drop(command);
        assert_eq!((dll.can_unload_now)(), S_FALSE, "the factory is still alive");
    }
    dll.unload();
}
