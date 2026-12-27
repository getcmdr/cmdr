//! Everything the file tools need of the running app, as one plain set of functions connected once at
//! launch (its `host_wiring/file_tools.rs`).
//!
//! ❗ [`from_app`] is read where the app comes in: in a function the app calls, which hands on what the
//! ones below it need as arguments. ❌ No trait here, and nothing a tool decides: a function reports a
//! fact or does one thing the app owns.

use std::path::PathBuf;
use std::sync::OnceLock;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_listing::Listings;
use cmdr_operation_log::OperationLog;
use cmdr_volumes::VolumeManager;

/// What the app hands the file tools at launch.
#[derive(Clone, Copy)]
pub struct FromApp {
    /// The volumes Cmdr holds.
    pub volumes: fn() -> &'static VolumeManager,
    /// The open panes' listings.
    pub listings: fn() -> &'static Listings,
    /// The history a tag write goes into.
    pub operation_log: fn() -> &'static OperationLog,
    /// The runtime work goes on from a thread that isn't one of its own.
    pub runtime: fn() -> tokio::runtime::Handle,
    /// Cmdr's data folder, `None` when it can't be resolved: where the known tag names are kept.
    pub data_dir: fn() -> Option<PathBuf>,
    /// Whether this OS offers Cmdr's own open rules.
    pub offers_open_rules: fn() -> bool,
    /// Whether the person still has to answer about Full Disk Access, so a probe could prompt.
    pub is_fda_pending: fn() -> bool,
    /// The language Cmdr speaks now.
    pub locale: fn() -> String,
    /// How a path the frontend sent is read.
    pub sent_paths: SentPaths,
    /// Icons, as the frontend and the menus take them.
    pub icons: Icons,
    /// Hears that a tag toggle ended, for the usage counts.
    pub tags_toggled: fn(TagsToggled),
    /// Hears which rows' Finder tags may read differently on disk now, as the text those rows carry:
    /// a write of Cmdr's own, landed or refused partway, or a change a backend reported (an undo,
    /// another client of a share). For rows no listing holds: a search results pane's.
    pub tags_may_have_changed: fn(Vec<String>),
}

/// How a path the frontend sent is read. `None` is a path nothing here acts on; the app logs why.
#[derive(Clone, Copy)]
pub struct SentPaths {
    /// As the native path this OS's files and frameworks open.
    pub native: fn(&str) -> Option<PathBuf>,
    /// As the app path it names.
    pub app_path: fn(&str) -> Option<AppPathBuf>,
}

/// Draws the icon at a Shell icon location (a file and an index, or a packaged app's logo) at a
/// pixel size.
pub type IconAtLocation = fn(&str, i32, u32) -> Option<image::RgbaImage>;

/// Icons, as the frontend and the menus take them.
#[derive(Clone, Copy)]
pub struct Icons {
    /// An RGBA buffer of a width and a height, as a data URL at the size the app's lists show.
    pub data_url: fn(&[u8], u32, u32) -> Option<String>,
    /// Each program's own icon as a data URL, asked on the icon threads. Windows', like the next one.
    pub of_programs: fn(Vec<PathBuf>) -> Vec<Option<String>>,
    /// The icon a Shell handler names.
    pub at_location: IconAtLocation,
}

/// One tag toggle that ended. Carries no name a person typed and no path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagsToggled {
    /// Whether the toggle added the color (`false`: took it off).
    pub applied: bool,
    /// The color's own name, one of Finder's seven.
    pub color: &'static str,
    /// How many files it was asked for.
    pub item_count: usize,
    /// Whether every one of them took it.
    pub succeeded: bool,
}

/// What [`connect`] was handed.
static FROM_APP: OnceLock<FromApp> = OnceLock::new();

/// Keeps what the app hands over. The app calls this before anything can ask for a file tool; the
/// first one stays.
pub fn connect(app: FromApp) {
    let _ = FROM_APP.set(app);
}

/// What the app handed over. Asked before [`connect`] is a bug, and it ends the app.
/// ❌ Never answer it from an empty registry: a tag write would then miss the route a path goes
/// through, and an open would go ahead on a volume no other app can read.
pub(crate) fn from_app() -> &'static FromApp {
    #[cfg(test)]
    {
        FROM_APP.get_or_init(crate::test_support::app)
    }
    #[cfg(not(test))]
    FROM_APP
        .get()
        .expect("a file tool was used before the app connected them (`cmdr_file_tools::from_app::connect`)")
}
