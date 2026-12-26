//! macOS: `NSWorkspace` renders a path's icon (`workspace.rs`), the default app's bundle answers
//! an extension past Launch Services' cache (`cmdr_os_shell::platform::macos_icons`), and every call drains its
//! autoreleased objects.

mod workspace;

use std::path::Path;

use image::DynamicImage;
use objc2::rc::autoreleasepool;

use super::super::image_to_data_url;
use super::PathIcons;
pub(crate) use super::unix::{draws_own_folder_icon, extended_attribute, icon_source_modified};
use crate::config::ICON_SIZE;

/// Global-domain key behind Finder > Settings > Tags > "Tint folders based on tags". Absent (the
/// default) means tinting is on (verified on macOS 27.0.1: `defaults write -g … -bool true` turns
/// a red-tagged custom folder back to the accent color, 2026-10-29).
const TAG_TINTING_DISABLED_KEY: &str = "AppleDisableTagBasedIconTinting";

/// Fetches icon for a specific file path via the OS icon provider (macOS).
pub(crate) fn fetch_icon_for_path(path: &Path) -> Option<String> {
    let img = workspace::render_file_icon(path, ICON_SIZE as u16)?;
    image_to_data_url(&DynamicImage::ImageRgba8(img))
}

/// Fetches per-path folder icons, keyed `path:{path}`, on dedicated 8 MB-stack OS
/// threads (macOS) to survive `fileproviderd` XPC depth on cloud folders. The
/// `data_url` is `None` when the OS returned no icon.
pub(crate) fn fetch_path_icons(paths: Vec<String>) -> PathIcons {
    super::icon_threads::fetch_on_icon_threads(paths, |path| {
        // Drain autoreleased ObjC objects per path (NSWorkspace calls accumulate otherwise)
        // on these threads, which lack AppKit's autorelease pool.
        autoreleasepool(|_| crate::app_text::native_plain(path).and_then(|native| fetch_icon_for_path(&native)))
    })
}

/// Every place may be asked: only folders and packages reach a real-place lookup here, which
/// NSWorkspace draws from metadata, and a hung mount is the 8 MB thread's and the IPC
/// deadline's to absorb.
pub(crate) fn may_read_own_icon(_path: &str) -> bool {
    true
}

/// With app icons for documents on, an `ext:` id asks the default app's bundle first.
pub(crate) fn icon_for_id(icon_id: &str, use_app_icons_for_documents: bool) -> Option<String> {
    if !use_app_icons_for_documents {
        return None;
    }
    let ext = icon_id.strip_prefix("ext:")?;
    super::super::fetch_fresh_extension_icon(ext, true)
}

/// The icon `ext`'s default app declares for its documents, read from its bundle past the
/// Launch Services icon cache. With app icons for documents on, a type with no icon of its
/// own takes the app's main icon instead. `None` sends the caller to the sample path (the
/// Finder-style document icon).
///
/// Gotcha/Why: the app's main icon is rendered by `NSWorkspace`, ❌ never read from its
/// `CFBundleIconFile`: a modern app keeps the real icon in `Assets.car`, and Books ships a
/// fully transparent `AppIcon.icns` placeholder, which drew every `.epub` row blank
/// (verified on macOS 27.2, 2026-12-02). Every answer must also show a pixel, so the next
/// placeholder falls through to the document icon.
pub(crate) fn fresh_extension_icon(ext: &str, use_app_icons_for_documents: bool) -> Option<DynamicImage> {
    use cmdr_os_shell::platform::macos_icons::{default_app_icons_for_extension, has_visible_pixels, load_icns_icon};
    let icons = default_app_icons_for_extension(ext)?;
    let document = icons
        .document_icns
        .as_deref()
        .and_then(load_icns_icon)
        .filter(has_visible_pixels);
    if document.is_some() || !use_app_icons_for_documents {
        return document;
    }
    workspace::render_file_icon(&icons.app, ICON_SIZE as u16)
        .map(DynamicImage::ImageRgba8)
        .filter(has_visible_pixels)
}

/// Drains autoreleased ObjC objects per call (UTType, Launch Services, and NSWorkspace calls
/// accumulate otherwise, on rayon threads especially).
pub(crate) fn with_object_pool<T, F: FnOnce() -> T>(f: F) -> T {
    autoreleasepool(|_| f())
}

/// Reads Finder's "Tint folders based on tags" switch, re-syncing the global domain first so a
/// change made while Cmdr runs is seen. CFPreferences is thread-safe, so no main-thread hop.
pub(crate) fn tag_tinting_disabled() -> bool {
    use objc2_core_foundation::{CFPreferencesAppSynchronize, CFPreferencesGetAppBooleanValue, CFString};
    // SAFETY: `kCFPreferencesAnyApplication` is an immutable `'static` `CFStringRef` the framework
    // initialises before any Rust in this process runs; reading it is `unsafe` only because it
    // crosses the FFI boundary.
    let application = unsafe { objc2_core_foundation::kCFPreferencesAnyApplication };
    // A failed sync only means reading the cached value, still a valid answer.
    let _ = CFPreferencesAppSynchronize(application);
    let key = CFString::from_str(TAG_TINTING_DISABLED_KEY);
    // SAFETY: `key` and `application` are live `CFString`s for the whole call, and a null
    // out-pointer is documented as "don't report validity".
    unsafe { CFPreferencesGetAppBooleanValue(&key, application, std::ptr::null_mut()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression anchor: Books (the default epub app) ships a fully transparent
    /// `AppIcon.icns` placeholder and keeps its real icon in `Assets.car`, so reading the
    /// `.icns` drew every `.epub` row with no icon at all (verified on macOS 27.2,
    /// 2026-12-02). Only meaningful where Books opens epubs, which is the macOS default.
    #[test]
    fn an_epub_opened_by_books_gets_a_visible_app_icon() {
        if !epubs_open_in_books() {
            return;
        }
        let icon = fresh_extension_icon("epub", true).expect("Books has an app icon");
        assert!(
            icon.to_rgba8().pixels().any(|pixel| pixel[3] > 0),
            "the epub icon is fully transparent"
        );
    }

    /// Books names no icon for epubs, so with app icons off the Finder-style document
    /// icon (the caller's sample path) must take over.
    #[test]
    fn with_app_icons_off_an_epub_opened_by_books_falls_back_to_the_document_icon() {
        if !epubs_open_in_books() {
            return;
        }
        assert!(fresh_extension_icon("epub", false).is_none());
    }

    /// Any default app has an icon, whatever it is: `.txt` is always claimed.
    #[test]
    fn a_txt_file_gets_a_visible_icon_with_app_icons_on() {
        let icon = fresh_extension_icon("txt", true).expect("the .txt app has an icon");
        assert!(cmdr_os_shell::platform::macos_icons::has_visible_pixels(&icon));
    }

    fn epubs_open_in_books() -> bool {
        cmdr_os_shell::platform::macos_icons::default_app_path_for_extension("epub")
            .is_some_and(|app| app.file_name().is_some_and(|name| name == "Books.app"))
    }
}
