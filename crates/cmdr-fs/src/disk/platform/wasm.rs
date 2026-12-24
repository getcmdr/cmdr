//! The browser build has no local disk, and `std` says so.

pub(crate) fn remove_file(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}
