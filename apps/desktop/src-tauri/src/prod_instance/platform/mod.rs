//! What an OS adds to "is this a real install". macOS only: our bundle identifier, which other apps
//! and the terminal find Cmdr by. Nothing on Windows or Linux asks for one.

#[cfg(target_os = "macos")]
pub(crate) mod macos;
