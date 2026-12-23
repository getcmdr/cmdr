//! The COM half, on the one OS that has Explorer. Nothing to answer elsewhere, so there's no
//! other arm: the crate is then its pure half alone.

#[cfg(target_os = "windows")]
mod windows;
