//! The default global Go to latest download shortcut, for the reads that happen before any window loads.

use cmdr_menu::spec::PerPlatform;

/// The binding a fresh install runs with, per OS, each in its own spelling: the same physical
/// chord everywhere for now. Mirrors the registry's `platformDefault` for
/// `behavior.fileSystemWatching.globalGoToLatestShortcut.binding` (`settings/definitions/behavior.ts`),
/// which a missing settings key falls back to before any window loads. Data, so no `cfg`:
/// [`default_binding`] picks this build's arm.
pub(crate) const DEFAULT_BINDINGS: PerPlatform<&str> = PerPlatform {
    macos: "\u{2303}\u{2325}\u{2318}J", // ⌃⌥⌘J
    windows: "Ctrl+Alt+Super+J",
    linux: "Ctrl+Alt+Super+J",
};

/// This OS's default binding ([`DEFAULT_BINDINGS`]).
pub(crate) fn default_binding() -> &'static str {
    DEFAULT_BINDINGS.current()
}
