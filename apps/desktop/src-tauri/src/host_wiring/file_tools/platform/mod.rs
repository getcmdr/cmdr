//! Whose own icon a program or a Shell handler has: Windows' Shell answers. macOS reads an app's
//! icon out of its bundle, and Linux shows none, so nothing asks there.

#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(any(target_os = "macos", target_os = "linux"), path = "elsewhere.rs")]
mod imp;

pub(super) use imp::{at_location, of_programs};
