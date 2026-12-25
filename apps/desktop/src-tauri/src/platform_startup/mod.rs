//! Each OS's own startup installers: the observers, watchers, and native hooks the setup hook
//! starts once and that no other OS has, one arm per OS in `platform/`.
//!
//! Only order-free work goes here. A step whose position in the setup hook is part of its
//! contract stays on the spine in `lib.rs`, where its ordering comment can be read at the call.
//!
//! Apart from `crate::platform`, which every module may ask: the installers start the volume
//! watcher, the mouse, the Services menu, and more, which all build on it.

mod platform;

#[cfg(test)]
mod seams_test;

/// Starts this OS's installers. Call once, from the setup hook, on the main thread.
///
/// Its place in the hook is the strictest of what it starts: after `volume_broadcast::init`
/// (the volume watcher emits), before the MTP hotplug watcher (an earlier session may have left
/// `ptpcamerad` suppressed), before the first volume list goes out, and before the menu bar is
/// built (macOS decides the Services submenu from the send types registered by then).
pub(crate) use platform::install;

/// The live words of the app menu's "Install “cmdr” command" item, for the menu to refresh after it
/// built its bar (`menu::install::at_startup`), which doesn't know the `cmdr` command itself.
pub(crate) use platform::refresh_command_label;
