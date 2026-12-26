//! What each system is asked. ❗ These aren't arms of one seam: each OS has questions the others don't, so a caller
//! names the module it wants from its own OS arm. What only reads text compiles everywhere, so its tests run on
//! every OS.

/// The path the Windows Shell takes for an app path. Pure text.
pub mod windows_shell_path;

/// Which handler is a type's default on Windows, for "Open with" and F4's editors. Pure text.
pub mod windows_assoc_rules;

/// Which app the freedesktop MIME database opens a file with. Plain file reads.
#[cfg(unix)]
pub mod xdg_mime;

/// Where `user-dirs.dirs` puts the person's standard folders. Plain file reads.
#[cfg(unix)]
pub mod xdg_user_dirs;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos_version;

#[cfg(target_os = "macos")]
mod apple_languages;
#[cfg(target_os = "macos")]
pub use apple_languages::apple_languages;

/// Core Foundation property lists as plain values.
#[cfg(target_os = "macos")]
pub mod cf_plist;

/// Which app Launch Services opens an extension with, and where its icons live.
#[cfg(target_os = "macos")]
pub mod macos_icons;
