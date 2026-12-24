//! How much room a local volume has: NSURL's important-usage figure on macOS
//! (purgeable space counted, so it matches Finder), `statvfs` on Linux and as the
//! fallback, and the live readout's cheaper derivation of the same figure
//! (`live_space`). `DETAILS.md` § "Local volume space".

use std::path::Path;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{SpaceInfo, VolumeError};

mod budget;
mod platform;

pub use budget::budget_at;

/// Gets space information for a path.
///
/// On macOS, uses `NSURLVolumeAvailableCapacityForImportantUsageKey` which includes purgeable
/// space (APFS snapshots, iCloud caches), matching what Finder reports. Falls back to `statvfs`
/// if the NSURL query fails. On Linux, uses `statvfs` directly (no purgeable space concept).
pub fn get_space_info_for_path(path: &Path) -> Result<SpaceInfo, VolumeError> {
    // On macOS, prefer the NSURL API that accounts for purgeable space.
    // A test build answers from `statvfs` (#357), as `get_volume_space` does.
    #[cfg(target_os = "macos")]
    if !crate::TEST_FAST_PATHS
        && let Some(space) = nsurl_volume_space(&path.to_string_lossy())
    {
        return Ok(space);
    }

    // Fallback (and Linux primary path): statvfs
    get_space_info_statvfs(path)
}

/// [`get_space_info_for_path`] for the nearest folder at or above `path` that exists: the
/// filesystem a copy into `path` lands on, which below a mount inside the volume (a folder
/// mount on Windows, a share's second mount on macOS) isn't the root's (#1385). A copy
/// creates the rest of the path. `NotSupported` ("can't tell") when no ancestor is a folder.
pub(crate) fn space_info_at_nearest_folder(path: &Path) -> Result<SpaceInfo, VolumeError> {
    let folder = path
        .ancestors()
        .find(|ancestor| ancestor.is_dir())
        .ok_or(VolumeError::NotSupported)?;
    get_space_info_for_path(folder)
}

/// [`get_space_info_for_path`] for a readout that polls: on macOS the same figure, mostly at
/// `statfs` cost (`live_space::live_volume_space`). Linux's `statvfs` is already that cheap.
pub(crate) fn live_space_info_for_path(path: &Path) -> Result<SpaceInfo, VolumeError> {
    #[cfg(target_os = "macos")]
    {
        if let Some(space) = super::live_space::live_volume_space(&path.to_string_lossy()) {
            return Ok(space);
        }
    }

    get_space_info_statvfs(path)
}

/// Gets space information from the filesystem itself: `statvfs` on macOS and Linux,
/// `GetDiskFreeSpaceExW` on Windows (`space/platform/`). Used as the primary method on Linux
/// and Windows, as a fallback on macOS, and as macOS's whole answer in a test build
/// (`get_volume_space`).
pub(crate) fn get_space_info_statvfs(path: &Path) -> Result<SpaceInfo, VolumeError> {
    platform::filesystem_space(path)
}

/// Get space information for a volume containing the given path, `None` when the
/// path can't be asked (missing, or holding a NUL).
///
/// A mounted filesystem always has a capacity, so this is always
/// [`SpaceInfo::Bounded`]. On macOS it's NSURL's figure, which reports no used figure
/// of its own, so [`SpaceInfo::bounded`] derives it. On Linux it's `statvfs`, the one
/// `unsafe` call every Linux space reader (the switcher's IPC command, the space
/// poller, a local `Volume`) goes through, so they can't disagree on one disk (#465).
///
/// ❗ A macOS test build (`crate::TEST_FAST_PATHS`) answers from `statvfs` instead (the
/// same figure minus purgeable space): the first NSURL call in a process `readdir`s the
/// test binary's own directory, which stalled parallel tests for seconds on a bloated
/// `target/debug/deps` (#357). Tests of NSURL itself call `nsurl_volume_space`.
///
/// `path` is app text (the switcher's and the poller's volume path, as the frontend
/// sent it), crossed to the OS once through `to_native_plain`: on macOS and Linux the
/// same bytes, on Windows the plain `C:\` form `GetDiskFreeSpaceExW` took before. Text
/// naming no local path (relative, a `..`, a scheme) has no space to ask.
pub fn get_volume_space(path: &str) -> Option<SpaceInfo> {
    let native = AppPathBuf::from_wire(path).ok()?.to_native_plain().ok()?;
    #[cfg(target_os = "macos")]
    if !crate::TEST_FAST_PATHS {
        return nsurl_volume_space(&native.to_string_lossy());
    }
    get_space_info_statvfs(&native).ok()
}

/// [`get_volume_space`]'s real answer, from NSURL.
#[cfg(target_os = "macos")]
fn nsurl_volume_space(path: &str) -> Option<SpaceInfo> {
    #[cfg(test)]
    NSURL_SPACE_QUERIES.with(|n| n.set(n.get() + 1));
    use objc2::rc::autoreleasepool;
    use objc2_foundation::NSURL;

    // Drain autoreleased ObjC objects (NSURL, NSString, NSNumber).
    // Called from spawn_blocking threads that lack AppKit's autorelease pool.
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&objc2_foundation::NSString::from_str(path));

        let total = super::nsurl::get_u64_resource(&url, "NSURLVolumeTotalCapacityKey")?;
        let available = super::nsurl::get_u64_resource(&url, "NSURLVolumeAvailableCapacityForImportantUsageKey")
            .filter(|&v| v > 0)
            .or_else(|| super::nsurl::get_u64_resource(&url, "NSURLVolumeAvailableCapacityKey"))?;

        Some(SpaceInfo::bounded(total, available))
    })
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    /// How many NSURL space queries this thread made, so a test can prove it made none.
    static NSURL_SPACE_QUERIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What every OS answers for a space query (a macOS test build through `statvfs`, #357).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_volume_reports_a_bounded_capacity_it_has_not_filled() {
        let root = if cfg!(target_os = "windows") { "C:/" } else { "/" };
        let space = get_volume_space(root).expect("the filesystem answers for the root");

        let SpaceInfo::Bounded {
            total_bytes,
            available_bytes,
            used_bytes,
        } = space
        else {
            panic!("a mounted filesystem always has a capacity, got {space:?}");
        };
        assert!(total_bytes > 0);
        assert!(available_bytes <= total_bytes);
        assert!(used_bytes <= total_bytes);
    }

    #[test]
    fn a_missing_path_has_no_space() {
        let missing = if cfg!(target_os = "windows") {
            "C:/nonexistent/path/does/not/exist"
        } else {
            "/nonexistent/path/does/not/exist"
        };
        assert!(get_volume_space(missing).is_none());
    }
}

#[cfg(all(test, target_os = "macos"))] // NSURL's important-usage figure is macOS-only
mod nsurl_tests {
    use super::*;

    // Regression anchor for #357: the first NSURL call in a test process `readdir`s the test
    // binary's own directory, which stalled parallel tests for seconds on a bloated
    // `target/debug/deps`. A space query in a test build must never get that far.
    #[test]
    fn a_test_build_answers_a_space_query_without_nsurl() {
        let space = get_volume_space("/").expect("the boot volume has a size");

        assert!(space.total_bytes().is_some_and(|total| total > 0), "got {space:?}");
        assert_eq!(NSURL_SPACE_QUERIES.with(std::cell::Cell::get), 0);
    }

    #[test]
    fn the_boot_volume_reports_a_bounded_capacity_it_has_not_filled() {
        let space = nsurl_volume_space("/").expect("macOS reports space for the boot volume");

        let SpaceInfo::Bounded {
            total_bytes,
            available_bytes,
            ..
        } = space
        else {
            panic!("a mounted filesystem always has a capacity, got {space:?}");
        };
        assert!(total_bytes > 0, "total should be positive");
        assert!(available_bytes > 0, "available should be positive");
        assert!(available_bytes <= total_bytes, "available should be at most total");
    }

    #[test]
    fn test_get_volume_space_home() {
        let home = dirs::home_dir().expect("Should have home dir");
        let space = nsurl_volume_space(home.to_str().unwrap());
        assert!(space.is_some(), "Should get space info for home directory");
    }

    #[test]
    fn test_get_volume_space_nonexistent() {
        // Nonexistent paths return None - the NSURL resource API doesn't resolve to ancestor volumes
        let space = nsurl_volume_space("/nonexistent/path/that/does/not/exist");
        assert!(space.is_none(), "Nonexistent paths should return None");
    }
}
