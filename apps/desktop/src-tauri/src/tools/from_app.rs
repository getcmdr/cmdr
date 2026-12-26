//! Everything the tools need of the running app, as one plain set of functions connected once at launch
//! (`host_wiring/tools.rs`). `tools` names no app module for what's in here, so the tools can become a crate
//! (#2051, `docs/notes/tools-crate-ties.md`).
//!
//! ❌ No trait here, and nothing a tool decides: a function reports a fact or does one thing the app owns.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cmdr_agent_tools::place::VolumeFacts;
use cmdr_agent_tools::{DiskAccess, LiveSearch};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::TagEdit;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{ResolvedVolume, SpaceInfo, UnlockError, UnlockOutcome, Volume, VolumeId, VolumeReadStream};
use cmdr_index::Index;
use cmdr_listing::Listings;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::host::NameOrder;
use cmdr_operations::{Operations, TagRenameConfig, WriteOperationError};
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
    /// Finder tags.
    #[allow(
        dead_code,
        reason = "off macOS only the seam is read: the pane `tag` tool is macOS's"
    )]
    pub(crate) tags: Tags,
    /// The apps files open in, by the names a person knows.
    pub(crate) apps: Apps,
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
    /// The app path sent text names, `None` for text that names none. A `..` in it is logged as the sender's bug.
    pub(crate) sent_path: fn(&str) -> Option<AppPathBuf>,
    /// Whether a path is in a repo's virtual `.git` portal, by its text.
    pub(crate) in_git_portal: fn(&AppPath) -> bool,
    /// Whether a path is in a confirmed restic repo's snapshots, from memory.
    pub(crate) in_restic_view: fn(&str, &AppPath) -> bool,
    /// Hands a password to the container it's for, never saving it.
    pub(crate) unlock: fn(UnlockAsk) -> BoxFuture<'static, Result<UnlockOutcome, UnlockError>>,
}

/// A password for the locked container a path leads into. ❌ No `Debug`: nothing may print it.
pub(crate) struct UnlockAsk {
    /// The drive the container is on.
    pub(crate) volume_id: String,
    /// The path the prompt was raised on.
    pub(crate) path: String,
    pub(crate) password: String,
    /// How long the check may take.
    pub(crate) budget: Duration,
}

/// Finder tags: macOS writes them, every other OS answers nothing.
#[derive(Clone, Copy)]
#[allow(
    dead_code,
    reason = "off macOS only the seam is read: the pane `tag` tool is macOS's"
)]
pub(crate) struct Tags {
    /// The agents' own tag write, `None` where there are no Finder tags.
    pub(crate) seam: fn() -> Option<Arc<dyn cmdr_agent_tools::Tags>>,
    /// Writes tags as one journaled operation.
    pub(crate) write: fn(TagWriteAsk) -> BoxFuture<'static, TagsWritten>,
    /// The color Finder's registry gives a tag, by its name.
    pub(crate) color_of: fn(&str) -> Option<u8>,
    /// What the write engine renames a tag by.
    pub(crate) rename_config: fn(TagRenameAsk) -> BoxFuture<'static, Result<TagRenameConfig, WriteOperationError>>,
}

/// One tag write.
pub(crate) struct TagWriteAsk {
    /// The volume the paths are on, `None` for the main drive.
    pub(crate) volume_id: Option<String>,
    pub(crate) paths: Vec<String>,
    pub(crate) edits: TagEdits,
    /// Who the history says did it.
    pub(crate) initiator: Initiator,
}

/// What a tag write does to each file. Colors are Finder's indexes, 1 to 7.
#[allow(dead_code, reason = "off macOS nothing builds one")]
pub(crate) enum TagEdits {
    /// Exactly these colors, keeping every colorless tag.
    Set(Vec<u8>),
    /// Each color off when every file has it, else on.
    Toggle(Vec<u8>),
    /// No tag at all.
    Clear,
    /// Named tags added or removed, every other tag kept.
    Named(Vec<TagEdit>),
}

/// What a tag write came to.
pub(crate) struct TagsWritten {
    /// What landed, or why it stopped.
    pub(crate) applied: Result<TagsApplied, String>,
    /// The operation that undoes what landed, which a stopped write has too.
    pub(crate) operation_id: Option<OperationId>,
}

impl TagsWritten {
    /// Where there are no Finder tags.
    pub(crate) fn unavailable() -> Self {
        Self {
            applied: Err("no Finder tags here".to_string()),
            operation_id: None,
        }
    }
}

/// The files a tag write covered.
pub(crate) struct TagsApplied {
    /// Each file's tags now, by path.
    pub(crate) updates: Vec<(String, Vec<TagRef>)>,
    pub(crate) skipped: Vec<TagsLeftAlone>,
}

/// A file whose own tags couldn't be read, so they weren't replaced.
pub(crate) struct TagsLeftAlone {
    pub(crate) path: String,
    pub(crate) why: String,
}

/// A tag renamed across a folder.
pub(crate) struct TagRenameAsk {
    pub(crate) volume_id: String,
    pub(crate) from: String,
    pub(crate) to: String,
    /// The color a merge takes, when `to` is a tag already.
    pub(crate) merge_color: Option<u8>,
    pub(crate) scope: TagRenameWhere,
    pub(crate) folder: String,
}

impl TagRenameAsk {
    /// Where there are no Finder tags.
    pub(crate) fn unavailable(self) -> WriteOperationError {
        WriteOperationError::AttributesUnavailable {
            path: self.folder,
            reason: cmdr_fs::metadata::AttributesUnavailable::NotSupportedHere,
        }
    }
}

/// Which files a tag rename looks at.
#[allow(dead_code, reason = "off macOS nothing builds one")]
pub(crate) enum TagRenameWhere {
    ThisFolder,
    FolderAndInside,
    Spotlight,
}

/// The apps files open in, by the names a person knows. Off macOS none has one.
#[derive(Clone, Copy)]
pub(crate) struct Apps {
    /// The app a file opens in by default.
    pub(crate) default_for: fn(String) -> BoxFuture<'static, Option<String>>,
    /// The app an app-picker setting's stored value names.
    pub(crate) display_name: fn(&str) -> Option<String>,
    /// The stored value that means "the system's default app".
    pub(crate) system_default_choice: &'static str,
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
        crate::log_error!(target: "agent::tools", "nothing connected the tools to the app at launch, so they see nothing and start nothing");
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
            sent_path: |_| None,
            in_git_portal: |_| false,
            in_restic_view: |_, _| false,
            unlock: |ask| {
                async move {
                    Err(UnlockError::VolumeNotFound {
                        volume_id: ask.volume_id,
                    })
                }
                .boxed()
            },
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
        tags: Tags {
            seam: || None,
            write: |_| async { TagsWritten::unavailable() }.boxed(),
            color_of: |_| None,
            rename_config: |ask| async move { Err(ask.unavailable()) }.boxed(),
        },
        apps: Apps {
            default_for: |_| async { None }.boxed(),
            display_name: |_| None,
            system_default_choice: "system",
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
                .any(|line| line.level == log::Level::Error && line.target == "agent::tools"),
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
