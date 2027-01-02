#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "elsewhere.rs")]
#[cfg_attr(target_os = "windows", path = "elsewhere.rs")]
mod imp;

// The Unix arms use it, and the signal handler's tests pin it on every OS.
#[cfg(any(unix, test))]
mod image;
#[cfg(any(unix, test))]
pub(crate) use image::MainImage;
#[cfg(unix)]
pub(crate) use image::own_image_name;

/// The symbol file a stripped app ships.
#[cfg(target_os = "macos")]
mod symbol_names;

#[cfg(all(test, target_os = "macos"))] // Reads the running test binary's Mach-O image
mod macos_test;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() = open_symbol_names;
    let _: fn() -> Option<Vec<String>> = frames_std_cannot_name;
    let _: fn() -> Option<Vec<u64>> = addresses_std_cannot_name;
    let _: fn(&[Vec<u64>]) -> Vec<Vec<String>> = name_stacks;
    let _: fn(&[u64]) -> Vec<String> = bare_frames;
    let _: fn(&std::path::Path) = keep_symbols_in;
}

/// Opens what the functions below read, while the bundle on disk is still this build's. Call it
/// first thing at launch.
pub(crate) use imp::open_symbol_names;

/// The calling thread's frames, named by us, when `std::backtrace` can't name them from the
/// executable on disk (a shipped Mac app is stripped, or an update replaced the file); `None` when
/// it can. For the panic hook: ❌ it may not panic, and it takes about 0.1 s.
pub(crate) use imp::frames_std_cannot_name;

/// The calling thread's return addresses, in a stripped build; `None` where `std::backtrace` names
/// frames itself. A stack walk and nothing else, so any thread may call it.
pub(crate) use imp::addresses_std_cannot_name;

/// Names stacks [`addresses_std_cannot_name`] captured, in this process. Slow (about 0.1 s for any
/// number of them), so call it from a background thread.
pub(crate) use imp::name_stacks;

/// Those stacks without names, for when nobody can name them: `Cmdr+0x…`, which the release's
/// unstripped binary resolves whatever address this process was loaded at. Cheap.
pub(crate) use imp::bare_frames;

/// Keeps a copy of this build's symbol file in the data dir, and drops every other build's. An update
/// takes the one in the bundle with it, and the next launch may still have to name a native crash of
/// this build. About 1.4 MB, written once per version. Slow enough for a background thread.
pub(crate) use imp::keep_symbols_in;

/// The functions at these offsets into the image with this `LC_UUID`, from the open symbol file or the
/// one the last build kept in the data dir: for macOS's own crash report of a stripped app.
#[cfg(target_os = "macos")]
pub(crate) use imp::names_in_image;
