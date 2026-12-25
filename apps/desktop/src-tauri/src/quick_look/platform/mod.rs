//! How each OS previews a file in a Quick Look panel. A platform seam
//! (`docs/guides/platform-seams.md`).

use std::future::Future;

use tauri::AppHandle;

use super::QuickLookOutcome;

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod unsupported;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> QuickLookState = init_state;
    let _: fn(u64) = set_size_limit_mb;
    let _: fn(Option<u64>) = apply_saved_limit;
    let _: fn(&AppHandle) = release_shown_copy;
    // An `async fn` doesn't coerce to a fn pointer, so these pins name each one's arguments and the
    // output its future resolves to.
    let _: fn(AppHandle) = |app| {
        fn resolves_to<T, F: Future<Output = T>>(_: F) {}
        resolves_to::<Result<QuickLookOutcome, String>, _>(open(app.clone(), String::new(), String::new()));
        resolves_to::<Result<QuickLookOutcome, String>, _>(set_path(app.clone(), String::new(), String::new()));
        resolves_to::<Result<(), String>, _>(close(app));
    };
}

/// The state the panel keeps between commands, managed once at setup: the controller on macOS,
/// `()` where there's no panel, so the same `app.manage(...)` call site compiles everywhere.
pub(crate) use imp::QuickLookState;

/// The empty state.
pub(crate) use imp::init_state;

/// Opens (or re-opens) the panel on `path`, copying a file the OS can't open out first. Answers what
/// came of it: shown, or why not (a file that couldn't be copied out, one over the size limit,
/// a newer request, or no panel on this OS).
pub(crate) use imp::open;

/// Points the open panel at `path`, with the same answers as `open`.
pub(crate) use imp::set_path;

/// Closes the panel.
pub(crate) use imp::close;

/// Sets the biggest file Quick Look copies out to preview, in decimal MB
/// (`advanced.quickLookSizeLimitMb`). A no-op where there's no panel.
pub(crate) use imp::set_size_limit_mb;

/// Seeds the size limit from `settings.json` at startup (`advanced.quickLookSizeLimitMb`, `None` when
/// unset). Read on every OS, so the setting's field is never dead where there's no panel.
pub(crate) use imp::apply_saved_limit;

/// Lets go of the copy the panel shows, on quit, so the kept copies (`file_viewer/copy_cache.rs`)
/// can all go. A no-op where there's no panel.
pub(crate) use imp::release_shown_copy;
