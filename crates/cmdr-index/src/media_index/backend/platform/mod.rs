//! Reading a local original for an engine that opens files itself. macOS has the only such engine, so
//! a shipped build elsewhere holds none of this; the tests run its rules on every OS.

#[cfg(test)]
pub(crate) mod cloud_folder;
#[cfg(any(test, target_os = "macos"))]
pub(crate) mod local_read;
