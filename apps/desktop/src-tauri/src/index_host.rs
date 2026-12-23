//! This app, acting as the index's host, and holding the handle it gets back.
//!
//! The mirror of `indexing/host/`: that directory declares everything the three
//! index subsystems need from the application around them, and this is the one
//! place that answers, at startup, before anything can start background work.
//!
//! Keeping it in one function rather than scattered through `setup()` is the
//! point. "What does the app owe the index?" has a single readable answer, and
//! adding a seam over there means adding a line here, not hunting for the right
//! spot in a 300-line closure.

use cmdr_fs::volume::VolumeId;
use std::sync::{Arc, OnceLock};

use tauri::AppHandle;

use cmdr_index::Index;
use cmdr_index::host::config::{IndexConfig, MediaConfig};
use cmdr_index::media_index::network::config::NetworkEnrichConfig;

/// The handle [`install`] built. Everything app-side reaches the index through
/// [`index`], never by calling into `indexing::` internals.
static INDEX: OnceLock<Index> = OnceLock::new();

/// Wire the index subsystems to this app and keep the handle: runtime, event
/// sink, config, volumes, priority policy, and the master switch.
///
/// Call once, early in `setup()`: right after the instance lock, before anything
/// can start background work. Every seam is best-effort and logs
/// rather than failing the launch: a missing data dir leaves the index
/// unconfigured rather than pointing it at a relative path.
pub fn install(app: &AppHandle) {
    let settings = crate::settings::load_settings(app);
    // The runtime first: everything below can start background work, and the
    // subsystems spawn through their own seam so they can be extracted into a
    // Tauri-free crate. Sharing OUR runtime rather than building their own is what
    // keeps a single thread pool, and with it the QoS story that lets indexing run
    // in-process at all.
    let mut builder = Index::builder()
        .runtime(tauri::async_runtime::handle().inner().clone())
        // Where the index reports. The typed `IndexEvent` becomes a Tauri payload
        // in `events/index_mapping.rs` and nowhere else, which is what keeps every
        // user-facing word app-side.
        .events(Arc::new(crate::events::index_mapping::TauriEventSink::new(app.clone())))
        // Which volumes exist. The index never touches `VolumeManager`, the
        // platform mount probes, or the MTP session layer directly — those are the
        // app's, and they can't follow the index into its own crate.
        .volumes(Arc::new(crate::file_system::index_provider::AppVolumeProvider))
        // Whose priority signals background work yields to. The ORDER (interactive
        // > transfers > indexing) is a product decision and stays in `priority/`.
        .host(Arc::new(crate::priority::host_policy::AppHostPolicy))
        .indexing_enabled(settings.indexing_enabled);

    // What the index is configured to do. It never reads a settings file or
    // resolves the data dir for itself: policy belongs to the product, and this is
    // the one place that turns stored settings into what the index acts on. The
    // media-policy IPC setters re-apply their own fields as the user changes them.
    //
    // The drive index and importance's weights go to the cache dir, which backups skip;
    // building the index moves a drive index an older build left in the data dir and splits
    // its importance store (`cmdr_index`'s `drive_index_relocation.rs`,
    // `importance/store/legacy_split.rs`). Those moves are why `lib.rs` claims the instance
    // lock BEFORE calling this.
    match crate::config::resolved_app_data_dir(app) {
        Ok(data_dir) => {
            let drive_index_dir = drive_index_dir(&data_dir);
            builder = builder.config(index_config_from(data_dir, drive_index_dir, &settings));
        }
        Err(e) => log::warn!(target: "indexing", "index not configured (no data dir): {e}"),
    }

    // A failure here means something read `index()` before this ran, so the app is
    // holding an index with no volumes, no event sink, and no data directory —
    // silent, and every drive would just never index. Worth reporting, not warning.
    match builder.build() {
        Ok(built) => {
            if INDEX.set(built).is_err() {
                crate::log_error!(target: "indexing", "the index handle was read before install(); it has no host wired");
            }
        }
        Err(e) => crate::log_error!(target: "indexing", "the index was built before install(): {e}"),
    }
}

/// Turn the app's stored settings into the index's [`IndexConfig`].
///
/// The one place settings become index policy. Every default and every migration
/// fallback lives here rather than inside the index, which is what "the crate never
/// reads settings" means in practice. [`install`] calls it at startup; when the user
/// changes one of these, the setters in `commands/media_index/policy.rs` apply that field live.
fn index_config_from(
    data_dir: std::path::PathBuf,
    drive_index_dir: std::path::PathBuf,
    settings: &crate::settings::loader::Settings,
) -> IndexConfig {
    use cmdr_index::media_index::gate;
    IndexConfig {
        data_dir,
        drive_index_dir,
        // Not a settings key: the escape hatch for the phased first index is a user
        // default, read once per launch (`phased_first_index`).
        phased_first_index: phased_first_index(),
        media: MediaConfig {
            enabled: settings.image_index_enabled == Some(true),
            // The scope, with the pre-setting fallback applied: an install that already
            // had image indexing on keeps the automatic behavior even on the launch
            // before the frontend migration writes the key.
            scope: gate::scope_from_settings(settings.media_index_scope.as_deref(), settings.image_index_enabled),
            importance_threshold: settings
                .media_index_importance_threshold
                .unwrap_or(gate::DEFAULT_IMPORTANCE_THRESHOLD),
            // Absent means the default 1; the index clamps to `1..=CPU count`, so a
            // persisted or hand-edited value can't over-provision.
            parallelism: settings
                .media_index_parallelism
                .map_or(gate::DEFAULT_PARALLELISM, usize::from),
            // ON unless explicitly turned off (absent means on — inert with no model
            // installed anyway). Gates both the CLIP write path and `search_semantic`.
            semantic_search_enabled: settings.media_index_semantic_search_enabled.unwrap_or(true),
            network: NetworkEnrichConfig {
                opted_in_volumes: settings.media_index_network_volumes.iter().cloned().collect(),
                always_index_volumes: settings.media_index_always_index_volumes.iter().cloned().collect(),
                always_index_folders: settings.media_index_always_index_folders.iter().cloned().collect(),
                excluded_folders: settings.media_index_excluded_folders.iter().cloned().collect(),
            },
        },
    }
}

/// Where the drive index lives, given the data dir: the cache dir's `drive-index/`
/// (`crate::config::drive_index_dir`), or the data dir itself on a system with no
/// cache dir. The index and search's direct reads both take it from here, so they
/// can't disagree.
pub fn drive_index_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    crate::config::drive_index_dir().unwrap_or_else(|| {
        log::warn!(target: "indexing", "no cache dir on this system; the drive index stays in the data dir");
        data_dir.to_path_buf()
    })
}

/// The user default that turns the phased first index off, read once per launch.
///
/// The escape hatch for the phased first index (`cmdr_index`'s
/// `lifecycle/phases/DETAILS.md` § "The escape hatch"). Flip it with
///
/// ```text
/// defaults write com.veszelovszki.cmdr PhasedFirstIndex -bool false
/// ```
///
/// and relaunch; `defaults delete com.veszelovszki.cmdr PhasedFirstIndex` puts it
/// back. It's a user default rather than a settings key on purpose: it's for a bad
/// week, so it has to be one line somebody can paste into Terminal without opening
/// a JSON file or launching the app, and it has to be flippable while the thing
/// it's guarding against is happening. Absent means on.
static PHASED_FIRST_INDEX: OnceLock<bool> = OnceLock::new();

/// Whether this launch covers a drive's first index in phases.
///
/// Read ONCE and cached: every media-policy setter re-pushes `IndexConfig`, and a
/// value that could change between those pushes would mean a volume half way
/// through being covered suddenly gets the other behavior.
pub(crate) fn phased_first_index() -> bool {
    *PHASED_FIRST_INDEX.get_or_init(read_phased_first_index_default)
}

#[cfg(target_os = "macos")]
fn read_phased_first_index_default() -> bool {
    use objc2_foundation::{NSString, NSUserDefaults};

    // `boolForKey:` can't tell "absent" from "false", so ask for the OBJECT and
    // treat only an explicit `false` as off. An absent key is the shipping default.
    let key = NSString::from_str("PhasedFirstIndex");
    let defaults = NSUserDefaults::standardUserDefaults();
    if defaults.objectForKey(&key).is_none() {
        return true;
    }
    let enabled = defaults.boolForKey(&key);
    if !enabled {
        log::warn!(
            target: "indexing",
            "PhasedFirstIndex is off in user defaults: a drive with no completed scan gets the bulk first scan",
        );
    }
    enabled
}

/// Nothing to read: the escape hatch is a macOS user default, and macOS is where
/// the beta this protects is running.
#[cfg(not(target_os = "macos"))]
fn read_phased_first_index_default() -> bool {
    true
}

/// This app's index.
///
/// Built by [`install`] at the top of `setup()`. A test binary, a bench, or a
/// tool never calls `install`, so the first read here builds a handle with no
/// host wired: every seam degrades (nothing mounted, nothing competing, events
/// dropped), which is exactly what those callers want.
///
/// ❌ In the app, nothing may read this before `install`. It would win the race,
/// and the app would run against an index that can never see a volume. `install`
/// reports it if it ever happens.
pub fn index() -> &'static Index {
    INDEX.get_or_init(|| {
        Index::builder()
            .build()
            .expect("nothing builds the index before `index_host::install`")
    })
}

/// What a storage backend owes the file index, answered from the handle above.
///
/// The other direction from [`install`]: there the app answers the index, here it
/// answers a BACKEND that must not depend on the index at all. A backend crate
/// could import `cmdr_index` (both are Tauri-free), and that's exactly what the
/// seam exists to stop — it would put a quarter of the codebase inside
/// `cargo check -p cmdr-ftp` for two method calls. So the backend speaks the
/// seam's own vocabulary and this maps it.
pub struct VolumeIndexNotifier;

/// The seam's reason, as the index spells it. The two enums are deliberately
/// separate: a backend crate names the seam's, and this is the only place the
/// two meet.
fn index_gap(gap: cmdr_fs::volume::host::indexing::WatchGap) -> cmdr_index::WatchGap {
    use cmdr_fs::volume::host::indexing::WatchGap as SeamGap;

    match gap {
        SeamGap::WatcherStopped => cmdr_index::WatchGap::WatcherStopped,
        SeamGap::EventsOverflowed => cmdr_index::WatchGap::EventsOverflowed,
        SeamGap::ConnectionReset => cmdr_index::WatchGap::ConnectionReset,
    }
}

impl cmdr_fs::volume::host::indexing::IndexNotifier for VolumeIndexNotifier {
    fn watch_gap(&self, volume_id: &VolumeId, gap: cmdr_fs::volume::host::indexing::WatchGap) {
        index().on_watch_gap(cmdr_index::WatchScope::Volume(volume_id.as_str()), index_gap(gap));
    }

    fn device_watch_gap(&self, device_id: &str, gap: cmdr_fs::volume::host::indexing::WatchGap) {
        index().on_watch_gap(cmdr_index::WatchScope::Device(device_id), index_gap(gap));
    }

    fn resume_after_reconnect(&self, volume_id: &VolumeId) {
        index().resume_after_reconnect(volume_id.to_string());
    }

    fn device_object_changed(&self, device_id: &str, handle: u32) {
        index().on_device_object_changed(device_id, handle);
    }

    fn device_object_removed(&self, device_id: &str, handle: u32) {
        index().on_device_object_removed(device_id, handle);
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::host::indexing::{IndexNotifier, WatchGap};

    use super::VolumeIndexNotifier;

    /// The seam promises a backend it can report every watcher exit blindly,
    /// including for a volume nobody indexed. If that weren't free, a backend
    /// would start deciding whether a gap is worth reporting, and the ones it
    /// decided against are exactly the ones that leave an index looking fresh
    /// forever.
    #[test]
    fn reporting_a_gap_for_an_unindexed_volume_costs_nothing() {
        let volume_id = "test://index-notifier/never-indexed";

        VolumeIndexNotifier.watch_gap(&test_volume_id(volume_id), WatchGap::WatcherStopped);
        VolumeIndexNotifier.watch_gap(&test_volume_id(volume_id), WatchGap::EventsOverflowed);
        VolumeIndexNotifier.watch_gap(&test_volume_id(volume_id), WatchGap::ConnectionReset);
        VolumeIndexNotifier.resume_after_reconnect(&test_volume_id(volume_id));
    }

    /// A dead device session takes every storage on the device stale at once,
    /// and the backend reports it without knowing which of them anyone indexed.
    /// A device with no index at all still has to be free to report, or the
    /// backend starts deciding.
    #[test]
    fn reporting_a_device_gap_for_an_unindexed_device_costs_nothing() {
        let device_id = "mtp-index-notifier-never-indexed";

        VolumeIndexNotifier.device_watch_gap(device_id, WatchGap::ConnectionReset);
        VolumeIndexNotifier.device_watch_gap(device_id, WatchGap::WatcherStopped);
    }

    /// A device backend reports every object event blindly, by bare handle, for a
    /// device nothing has ever indexed. If that cost anything the backend would
    /// start filtering, and the events it filtered out are the ones that leave a
    /// storage's index quietly wrong.
    #[test]
    fn reporting_object_changes_for_an_unindexed_device_costs_nothing() {
        let device_id = "mtp-index-notifier-never-indexed";

        VolumeIndexNotifier.device_object_changed(device_id, 1);
        VolumeIndexNotifier.device_object_removed(device_id, 1);
    }
}
