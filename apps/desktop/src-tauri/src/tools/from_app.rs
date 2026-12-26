//! Everything the tools need of the running app, as one plain set of functions connected once at launch
//! (`host_wiring/tools.rs`). `tools` names no app module for what's in here, so the tools can become a crate
//! (#2051, `docs/notes/tools-crate-ties.md`).
//!
//! ❌ No trait here, and nothing a tool decides: a function reports a fact or does one thing the app owns.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use cmdr_agent_tools::place::VolumeFacts;
use cmdr_agent_tools::{DiskAccess, LiveSearch};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{ResolvedVolume, SpaceInfo, Volume, VolumeId, VolumeReadStream};
use cmdr_index::Index;
use cmdr_listing::Listings;
use cmdr_operations::Operations;
use cmdr_operations::host::NameOrder;
use cmdr_search::{SearchQuery, SearchResult};
use cmdr_viewer::ViewerError;
use cmdr_viewer::preview_temp::{MaterializedFile, StreamedMember};
use futures_util::future::{BoxFuture, FutureExt};

/// What the app hands the tools at launch.
pub(crate) struct FromApp {
    /// Cmdr's data folder, made if it isn't there.
    pub(crate) data_dir: Box<dyn Fn() -> Result<PathBuf, String> + Send + Sync>,
    /// Where Cmdr's data folder is, touching nothing: what the content gate protects.
    pub(crate) data_dir_place: fn() -> Option<PathBuf>,
    /// The engines a tool reads from or starts work on.
    pub(crate) engines: Engines,
    /// The volumes Cmdr holds.
    pub(crate) volumes: Volumes,
    /// Filename search.
    pub(crate) search: Search,
    /// Temp copies of files the OS can't open where they are.
    pub(crate) previews: Previews,
    /// Whether macOS privacy stands between Cmdr and a place.
    pub(crate) disk_access: fn() -> Option<Arc<dyn DiskAccess>>,
}

/// The engines a tool reads from or starts work on.
#[derive(Clone, Copy)]
pub(crate) struct Engines {
    /// The drive, media, and importance indexes.
    pub(crate) index: fn() -> &'static Index,
    /// The open panes' listings.
    pub(crate) listings: fn() -> &'static Listings,
    /// The write engine, once it's up.
    pub(crate) operations: fn() -> Option<&'static Operations>,
    /// The order the panes sort names in.
    pub(crate) name_order: fn() -> Option<Arc<dyn NameOrder>>,
    /// What a volume built for one read runs on.
    pub(crate) volume_host: fn() -> VolumeHost,
}

/// The volumes Cmdr holds.
#[derive(Clone, Copy)]
pub(crate) struct Volumes {
    /// What the location resolver reads, from memory.
    pub(crate) facts: fn() -> BoxFuture<'static, VolumeFacts>,
    /// The volume registered under an id.
    pub(crate) get: fn(&str) -> Option<Arc<dyn Volume>>,
    /// The volume whose mount holds a path, the deepest one.
    pub(crate) holding: fn(&str) -> Option<VolumeId>,
    /// Whether a view into another volume (an archive, a repo's `.git`, a snapshot) serves a path.
    pub(crate) routes_over_its_parent: fn(&AppPath) -> bool,
    /// Which volume serves a path, for acting on it.
    pub(crate) resolve: for<'a> fn(&'a str, &'a AppPath) -> BoxFuture<'a, ResolvedVolume>,
    /// Which volume serves a path, for listing it.
    pub(crate) resolve_to_list: for<'a> fn(&'a str, &'a AppPath) -> BoxFuture<'a, ResolvedVolume>,
    /// A volume's last known room, never asking the volume.
    pub(crate) cached_space: fn(&str) -> Option<SpaceInfo>,
}

/// Filename search.
#[derive(Clone, Copy)]
pub(crate) struct Search {
    /// The live search the agents' `search` runs.
    pub(crate) live: fn() -> Option<Arc<dyn LiveSearch>>,
    /// One volume's index, asked alone. `None` when it has no index to ask.
    pub(crate) on_volume: fn(&SearchQuery, &str) -> Option<Result<SearchResult, String>>,
}

/// Temp copies of files the OS can't open where they are, each at most
/// [`PREVIEW_CAP_BYTES`](cmdr_viewer::preview_temp::PREVIEW_CAP_BYTES) unless the caller names a cap. All of them
/// block, and whoever receives a copy removes its folder.
#[derive(Clone, Copy)]
pub(crate) struct Previews {
    /// The folder they go in.
    pub(crate) dir: fn() -> PathBuf,
    /// A file on a volume, `None` when the OS opens it where it is.
    pub(crate) pull: Pull,
    /// A file only a route serves (an archive's member), `None` for any other.
    pub(crate) pull_routed: Pull,
    /// A member of the archive a volume of the caller's own serves.
    pub(crate) pull_member: fn(Arc<dyn Volume>, AppPathBuf, &AtomicBool) -> Result<MaterializedFile, ViewerError>,
    /// An open file, under this name.
    pub(crate) copy_open: fn(std::fs::File, &str) -> Result<MaterializedFile, ViewerError>,
    /// One member's bytes off a decode that's under way.
    pub(crate) write_member: WriteMember,
}

/// Pulls a path on a volume into a temp, stopped when the flag flips.
pub(crate) type Pull = fn(&AppPath, &str, &AtomicBool) -> Result<Option<MaterializedFile>, ViewerError>;

/// Writes a member's stream into a folder, at most so many bytes, stopped when the flag flips.
pub(crate) type WriteMember = for<'a> fn(
    Box<dyn VolumeReadStream>,
    StreamedMember<'a>,
    &'a Path,
    u64,
    &'a AtomicBool,
) -> Result<MaterializedFile, ViewerError>;

static FROM_APP: OnceLock<FromApp> = OnceLock::new();

/// Connects the app. Startup only, before anything can call a tool; the first call wins.
pub(crate) fn connect(app: FromApp) {
    if FROM_APP.set(app).is_err() {
        log::warn!(target: "agent::tools", "the tools were connected to the app twice; keeping the first");
    }
}

/// The app's functions.
///
/// In the app, a read before [`connect`] is a launch that forgot it: an error in the log each time, and answers as
/// from an app that holds nothing ([`unconnected`]). A test binary runs no launch, so there the app's own.
pub(crate) fn from_app() -> &'static FromApp {
    #[cfg(test)]
    let _ = FROM_APP.get_or_init(crate::host_wiring::tools::for_tests);
    connected(&FROM_APP)
}

/// [`from_app`] over a given slot, so a test can hand an empty one in.
fn connected(slot: &'static OnceLock<FromApp>) -> &'static FromApp {
    slot.get().unwrap_or_else(|| {
        log::error!(target: "agent::tools", "nothing connected the tools to the app at launch, so they see nothing and start nothing");
        unconnected()
    })
}

/// An app that holds nothing: no volume, no index, no running engine. Its data folder is the whole disk, so the
/// content gate refuses everything rather than reading what it can't tell apart.
fn unconnected() -> &'static FromApp {
    static NOTHING: OnceLock<FromApp> = OnceLock::new();
    fn nowhere<'a>(_: &'a str, path: &'a AppPath) -> BoxFuture<'a, ResolvedVolume> {
        let path = path.to_owned();
        async move {
            ResolvedVolume {
                volume: None,
                path,
                routed: None,
                unconfirmed: None,
            }
        }
        .boxed()
    }
    fn index() -> &'static Index {
        static INDEX: OnceLock<Index> = OnceLock::new();
        INDEX.get_or_init(|| Index::builder().build().expect("an index with no host always builds"))
    }
    fn listings() -> &'static Listings {
        static LISTINGS: OnceLock<Listings> = OnceLock::new();
        LISTINGS.get_or_init(Listings::detached)
    }
    fn no_preview() -> ViewerError {
        ViewerError::Io {
            message: "nothing pulls a copy before the app is connected".into(),
        }
    }
    fn whole_disk() -> Option<PathBuf> {
        let here = std::env::temp_dir();
        here.ancestors().last().map(Path::to_path_buf)
    }
    NOTHING.get_or_init(|| FromApp {
        data_dir: Box::new(|| Err("Cmdr's data folder isn't known yet".to_string())),
        data_dir_place: whole_disk,
        engines: Engines {
            index,
            listings,
            operations: || None,
            name_order: || None,
            volume_host: VolumeHost::detached,
        },
        volumes: Volumes {
            facts: || async { VolumeFacts::default() }.boxed(),
            get: |_| None,
            holding: |_| None,
            routes_over_its_parent: |_| false,
            resolve: nowhere,
            resolve_to_list: nowhere,
            cached_space: |_| None,
        },
        search: Search {
            live: || None,
            on_volume: |_, _| None,
        },
        previews: Previews {
            dir: std::env::temp_dir,
            pull: |_, _, _| Err(no_preview()),
            pull_routed: |_, _, _| Err(no_preview()),
            pull_member: |_, _, _| Err(no_preview()),
            copy_open: |_, _| Err(no_preview()),
            write_member: |_, _, _, _, _| Err(no_preview()),
        },
        disk_access: || None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A launch that forgot [`connect`]: the tools see nothing, and the content gate's protected folder is the
    /// whole disk, so it refuses rather than reading Cmdr's own data as any other file.
    #[test]
    fn a_missing_connect_is_an_error_in_the_log_and_reads_nothing() {
        static EMPTY: OnceLock<FromApp> = OnceLock::new();
        let (app, logged) = crate::test_support::capture_logs(|| connected(&EMPTY));

        assert!(
            logged
                .iter()
                .any(|line| line.level == log::Level::Error && line.message.contains("nothing connected the tools")),
            "a launch that forgot it must say so"
        );
        assert!((app.volumes.get)("root").is_none());
        assert!((app.engines.operations)().is_none());
        let dir = crate::test_support::TestDir::new("tools-unconnected");
        let place = (app.data_dir_place)().expect("a disk");
        assert!(dir.starts_with(&place), "{place:?} holds every folder");
    }

    /// A tool called before the app connects answers from nothing, so the connection comes before whatever calls one.
    #[test]
    fn the_app_connects_the_tools_before_anything_can_call_one() {
        use crate::test_support::place_in_lib_rs as place;
        let connected = place("host_wiring::tools::connect(app.handle()");
        for later in [
            "host_wiring::operations::install(",
            "agent::start(",
            "mcp::start_mcp_server_background(",
        ] {
            assert!(
                connected < place(later),
                "`{later}` comes before the tools are connected"
            );
        }
    }
}
