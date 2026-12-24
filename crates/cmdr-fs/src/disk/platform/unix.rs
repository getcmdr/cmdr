//! macOS and Linux: `unlink` takes any link as itself.

pub(crate) fn remove_file(path: &std::path::Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}
