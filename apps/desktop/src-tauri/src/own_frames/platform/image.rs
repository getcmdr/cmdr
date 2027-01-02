//! The running executable's extent, and how a frame in it reads without a name. Shared by macOS's
//! naming and by what the Unix signal handler captured (`crash_reporter/platform/symbolicate.rs`).

/// What our own frames are called: the executable's file stem (`Cmdr` in a shipped build), the
/// same name macOS files its reports under.
#[cfg(unix)]
pub(crate) fn own_image_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "Cmdr".to_string())
}

/// The main executable's extent in the crashed process: `[base, base + size)`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MainImage<'a> {
    /// What a frame in it is called: the executable's file name (`Cmdr`).
    pub(crate) name: &'a str,
    pub(crate) base: u64,
    pub(crate) size: u64,
}

impl MainImage<'_> {
    pub(crate) fn holds(&self, address: u64) -> bool {
        self.size > 0 && address >= self.base && address - self.base < self.size
    }

    /// `Cmdr+0x2b160b3` for a frame in our image, the bare address for anything else. The offset
    /// is stable per build and resolves with `atos -o Cmdr -l 0x100000000 <offset + 0x100000000>`
    /// (`crash_reporter/DETAILS.md` § Image base). A system library's frame stays bare: without each image's load
    /// address (a path list we never ship) nothing here can say whose it is.
    pub(crate) fn render(&self, address: u64) -> String {
        if self.holds(address) {
            format!("{}+0x{:x}", self.name, address - self.base)
        } else {
            format!("0x{address:016x}")
        }
    }
}
