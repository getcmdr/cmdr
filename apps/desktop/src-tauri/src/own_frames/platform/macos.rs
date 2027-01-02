//! macOS: the symbol file a stripped app ships, and the running image's own symbol table.

use std::fs::File;
use std::path::Path;
use std::sync::OnceLock;

use super::image::{MainImage, own_image_name};
use super::symbol_names;
pub(crate) use super::symbol_names::{names_in_image, open as open_symbol_names};

unsafe extern "C" {
    /// Mach header of the image at `image_index`. Index 0 is the main executable.
    fn _dyld_get_image_header(image_index: u32) -> *const libc::c_void;
}

/// The panicking thread's frames, named without `std::backtrace`, whenever the executable FILE
/// `std` reads can't name them: a shipped build is stripped, and an update may have replaced the
/// file under this process (CRASH-6AUVK). `None` for an unstripped build still on disk, so the
/// caller keeps `std`'s names. `own_frames/DETAILS.md`.
pub(crate) fn frames_std_cannot_name() -> Option<Vec<String>> {
    frames_std_cannot_name_from(std::env::current_exe().ok().as_deref(), symbol_names::opened())
}

/// `frames_std_cannot_name` against the executable at `exe` (`None`: unknown, which counts as replaced)
/// and the symbol file `symbols`. The seam lets a test point both at its own files in-process:
/// launching a copy of the 0.5 GB test binary to replace its own file cost 3–5 s of macOS
/// first-launch assessment per run.
pub(super) fn frames_std_cannot_name_from(exe: Option<&Path>, symbols: Option<&File>) -> Option<Vec<String>> {
    let main = MainExecutable::running()?;
    let symbols = symbols.and_then(|file| symbol_names::read_for(file, main.uuid));
    if symbols.is_none() && main.names_itself() {
        let on_disk = exe.and_then(|exe| cmdr_symbols::uuid_on_disk(exe, main.cputype));
        // Unreadable counts as replaced too: `std` reads the same file, so it can't name anything.
        if on_disk == Some(main.uuid) {
            return None;
        }
    }

    let addresses = return_addresses();
    Some(from_the_caller(main.name_frames(&addresses, symbols.as_deref())))
}

/// The calling thread's stack as bare return addresses, in a build whose own file can't name them;
/// `None` where `std::backtrace` can. Cheap: a walk, and no lookup.
pub(crate) fn addresses_std_cannot_name() -> Option<Vec<u64>> {
    /// Fixed for the process: the image in memory never changes.
    static STRIPPED: OnceLock<bool> = OnceLock::new();
    STRIPPED
        .get_or_init(|| MainExecutable::running().is_some_and(|main| !main.names_itself()))
        .then(return_addresses)
}

/// Each stack's frames by name, with one pass over the symbol file for all of them. About 0.1 s, so
/// ❌ never on a thread someone waits for.
pub(crate) fn name_stacks(stacks: &[Vec<u64>]) -> Vec<Vec<String>> {
    let all: Vec<u64> = stacks.iter().flatten().copied().collect();
    let Some(main) = MainExecutable::running() else {
        return stacks.iter().map(|stack| bare_frames(stack)).collect();
    };
    let symbols = symbol_names::opened().and_then(|file| symbol_names::read_for(file, main.uuid));
    let mut lines = main.name_frames(&all, symbols.as_deref()).into_iter();
    stacks
        .iter()
        .map(|stack| from_the_caller(lines.by_ref().take(stack.len()).collect()))
        .collect()
}

pub(crate) fn bare_frames(addresses: &[u64]) -> Vec<String> {
    let name = own_image_name();
    let main = MainExecutable::running();
    // No image: nothing is in it, so every address stays as it is.
    let image = MainImage {
        name: &name,
        base: main.as_ref().map_or(0, |main| main.image.as_ptr() as u64),
        size: main.as_ref().map_or(0, |main| main.text_size),
    };
    addresses.iter().map(|&address| image.render(address)).collect()
}

pub(crate) fn keep_symbols_in(data_dir: &Path) {
    if let Some(main) = MainExecutable::running() {
        symbol_names::keep_in(data_dir, main.uuid);
    }
}

/// A stack without the frames that walked it. The server groups a panic by its first `cmdr_lib::`
/// frame, so one of these in front would put every panic in one group.
fn from_the_caller(frames: Vec<String>) -> Vec<String> {
    let ours = concat!(module_path!(), "::");
    frames.into_iter().skip_while(|frame| frame.starts_with(ours)).collect()
}

fn return_addresses() -> Vec<u64> {
    const MAX_FRAMES: usize = 256;
    let mut frames = [std::ptr::null_mut::<libc::c_void>(); MAX_FRAMES];
    // SAFETY: `frames` holds exactly `MAX_FRAMES` writable slots and we pass that count.
    let count = unsafe { libc::backtrace(frames.as_mut_ptr(), MAX_FRAMES as libc::c_int) };
    frames
        .iter()
        .take(usize::try_from(count).unwrap_or(0))
        .map(|&frame| frame as u64)
        .collect()
}

/// The running main executable, as dyld mapped it.
struct MainExecutable {
    /// Its mach header and load commands.
    image: &'static [u8],
    uuid: [u8; 16],
    cputype: u32,
    /// The size of its `__TEXT`, which starts at the header.
    text_size: u64,
}

impl MainExecutable {
    fn running() -> Option<Self> {
        // SAFETY: an image index in, a borrowed pointer (or null) out. Index 0 is the main
        // executable, always loaded.
        let header = unsafe { _dyld_get_image_header(0) }.cast::<u8>();
        if header.is_null() {
            return None;
        }
        // SAFETY: `header` is the live main image's mach header (non-null, checked above), which
        // dyld keeps mapped for the process's life and which is at least a header long.
        let head = unsafe { std::slice::from_raw_parts(header, cmdr_symbols::HEADER_LEN) };
        let running = cmdr_symbols::header(head)?;
        let len = cmdr_symbols::HEADER_LEN.checked_add(usize::try_from(running.sizeofcmds).ok()?)?;
        // SAFETY: dyld maps the header and its `sizeofcmds` bytes of load commands contiguously at
        // the start of `__TEXT`, for the process's life.
        let image = unsafe { std::slice::from_raw_parts(header, len) };
        Some(Self {
            image,
            uuid: cmdr_symbols::image_uuid(image)?,
            cputype: running.cputype,
            text_size: cmdr_symbols::text_segment_size(image)?,
        })
    }

    /// Whether its own symbol table still names its functions: not in a stripped build.
    fn names_itself(&self) -> bool {
        // SAFETY: `image` starts at the main executable's header, which dyld never unloads.
        unsafe { cmdr_symbols::has_function_names(self.image) }
    }

    /// Names `addresses` from the symbol file's bytes, else from the symbol table in memory.
    fn name_frames(&self, addresses: &[u64], symbols: Option<&[u8]>) -> Vec<String> {
        let name = own_image_name();
        let main = MainImage {
            name: &name,
            base: self.image.as_ptr() as u64,
            size: self.text_size,
        };
        let own_names = symbols
            .and_then(|file| names_from_file(file, self.uuid, addresses, &main))
            // Not on a stripped image: its table would name every frame after the one symbol left,
            // and a wrong name is worse than the offset, which `atos` can still resolve.
            .or_else(|| {
                self.names_itself()
                    .then(|| names_from_memory(self.image, addresses))
                    .flatten()
            })
            .unwrap_or_else(|| vec![None; addresses.len()]);
        name_frames(addresses, &main, own_names, system_symbol)
    }
}

/// Each address's name from the symbol file's bytes, `None` for one outside our image.
fn names_from_file(
    file: &[u8],
    uuid: [u8; 16],
    addresses: &[u64],
    main: &MainImage<'_>,
) -> Option<Vec<Option<String>>> {
    // A return address minus one, so a call that ends its function doesn't name the next. Anything
    // outside our image asks for an offset no function holds.
    let offsets: Vec<u64> = addresses
        .iter()
        .map(|&address| {
            if main.holds(address) {
                (address - main.base).saturating_sub(1)
            } else {
                u64::MAX
            }
        })
        .collect();
    let names = cmdr_symbols::names_at(file, uuid, &offsets)?;
    Some(names.into_iter().map(|name| name.map(|name| name.name)).collect())
}

/// Each address's name from the symbol table dyld keeps mapped for the running image.
fn names_from_memory(image: &[u8], addresses: &[u64]) -> Option<Vec<Option<String>>> {
    // SAFETY: `image` is the main executable's header and load commands, which dyld never unloads.
    let table = unsafe { cmdr_symbols::symbol_table_in_memory(image) }?;
    Some(addresses.iter().map(|&address| table.name(address)).collect())
}

/// One line per return address: a frame in our image by its name when there is one, else as
/// `Cmdr+0x…`; a system library's by what `system` calls it, else bare.
pub(super) fn name_frames(
    addresses: &[u64],
    main: &MainImage<'_>,
    own_names: Vec<Option<String>>,
    system: impl Fn(u64) -> Option<String>,
) -> Vec<String> {
    addresses
        .iter()
        .zip(own_names)
        .map(|(&address, own_name)| {
            let name = if main.holds(address) { own_name } else { system(address) };
            name.unwrap_or_else(|| main.render(address))
        })
        .collect()
}

/// The exported function of a system library holding return address `address`: the name alone,
/// ❌ never `dli_fname`, a path.
fn system_symbol(address: u64) -> Option<String> {
    let mut info = libc::Dl_info {
        dli_fname: std::ptr::null(),
        dli_fbase: std::ptr::null_mut(),
        dli_sname: std::ptr::null(),
        dli_saddr: std::ptr::null_mut(),
    };
    // SAFETY: `dladdr` takes any address, reads dyld's own tables, and fills `info`, a live local.
    let found = unsafe { libc::dladdr(address.checked_sub(1)? as *const libc::c_void, &raw mut info) };
    if found == 0 || info.dli_sname.is_null() {
        return None;
    }
    // SAFETY: on success a non-null `dli_sname` is a NUL-terminated string in the library's own
    // string table, which stays mapped while the library is loaded, and it's on this stack.
    let name = unsafe { std::ffi::CStr::from_ptr(info.dli_sname) };
    Some(name.to_string_lossy().into_owned())
}
