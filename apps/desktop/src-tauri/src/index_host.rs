//! The app's one [`Index`]: the drive, media, and importance indexes behind one
//! handle.
//!
//! This is what everyone calls. What the index asks of the app (runtime, events,
//! settings, volumes, priority), and the launch step that builds it, is
//! `host_wiring/index.rs`, which knows the rest of the app so this module doesn't.

use std::sync::OnceLock;

use cmdr_index::Index;

/// The handle [`install`] was given. Everything app-side reaches the index through
/// [`index`], never by calling into `indexing::` internals.
static INDEX: OnceLock<Index> = OnceLock::new();

/// Keeps the index `host_wiring::index::install` built, the only caller.
pub(crate) fn install(built: Index) {
    if INDEX.set(built).is_err() {
        crate::log_error!(target: "indexing", "the index handle was read before install(); it has no host wired");
    }
}

/// This app's index.
///
/// Built by `host_wiring::index::install` at the top of `setup()`. A test binary, a bench, or a
/// tool never calls `install`, so the first read here builds a handle with no
/// host wired: every seam degrades (nothing mounted, nothing competing, events
/// dropped), which is exactly what those callers want.
///
/// ❌ In the app, nothing may read this before the install. It would win the race,
/// and the app would run against an index that can never see a volume. `install`
/// reports it if it ever happens.
pub fn index() -> &'static Index {
    INDEX.get_or_init(|| {
        Index::builder()
            .build()
            .expect("nothing builds the index before `host_wiring::index::install`")
    })
}
