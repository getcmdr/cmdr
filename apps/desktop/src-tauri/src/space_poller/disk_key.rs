//! Which disk a pane's folder is on, for the space readout (#1392).
//!
//! A local volume's folder can sit below ANOTHER mount: a folder mount of `D:` on `C:`
//! (Windows, `C:/x/dmount`), a share's second mount reached on the boot disk, a separate
//! `/home` partition (Linux). There the volume's figure is another disk's, so the poller watches
//! that mount instead, under its own key. Everywhere else the key stays the volume id, so the
//! common case polls, caches, and emits exactly as a per-volume poller did.

use serde::Serialize;

/// What a pane's space watch is keyed by, and what to ask for its first figure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SpaceWatch {
    /// The volume id, or `mount:<root>` for a mount inside the volume. `volume-space-changed`
    /// carries the same key, so a pane takes only its own disk's figures.
    pub key: String,
    /// The path whose space this key reads: the volume's root, or the inner mount's root.
    pub root: String,
}

/// The key prefix of a mount inside a volume. A volume id never starts with it.
const MOUNT_KEY_PREFIX: &str = "mount:";

/// The watch for `folder` on the volume `volume_id` rooted at `volume_root`: the innermost
/// mount in `mounts` (app paths) holding `folder` when that mount sits strictly below the
/// volume's root, else the volume itself. `fold_case`: compare as Windows does.
pub(crate) fn watch_for(
    volume_id: &str,
    volume_root: &str,
    folder: &str,
    mounts: &[String],
    fold_case: bool,
) -> SpaceWatch {
    match innermost_mount_below_root(volume_root, folder, mounts, fold_case) {
        Some(mount) => SpaceWatch {
            key: format!("{MOUNT_KEY_PREFIX}{mount}"),
            root: mount.to_string(),
        },
        None => SpaceWatch {
            key: volume_id.to_string(),
            root: volume_root.to_string(),
        },
    }
}

/// Whether `key` names a mount inside a volume rather than a volume.
pub(crate) fn is_mount_key(key: &str) -> bool {
    key.starts_with(MOUNT_KEY_PREFIX)
}

fn innermost_mount_below_root<'a>(
    volume_root: &str,
    folder: &str,
    mounts: &'a [String],
    fold_case: bool,
) -> Option<&'a str> {
    mounts
        .iter()
        .filter(|mount| holds(mount, folder, fold_case))
        .filter(|mount| holds(volume_root, mount, fold_case) && !same(volume_root, mount, fold_case))
        .max_by_key(|mount| components(mount).count())
        .map(String::as_str)
}

fn components(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|part| !part.is_empty())
}

fn component_eq(a: &str, b: &str, fold_case: bool) -> bool {
    if fold_case {
        a.to_lowercase() == b.to_lowercase()
    } else {
        a == b
    }
}

/// Whether `outer` is `inner` or one of its ancestors, by whole components. A UNC root's
/// leading `//` and a drive's `C:` read as components, so `C:/x` never holds `D:/x`.
fn holds(outer: &str, inner: &str, fold_case: bool) -> bool {
    let unc = |p: &str| p.starts_with("//");
    if unc(outer) != unc(inner) {
        return false;
    }
    let mut inner_parts = components(inner);
    components(outer).all(|part| {
        inner_parts
            .next()
            .is_some_and(|other| component_eq(part, other, fold_case))
    })
}

fn same(a: &str, b: &str, fold_case: bool) -> bool {
    holds(a, b, fold_case) && holds(b, a, fold_case)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mounts(list: &[&str]) -> Vec<String> {
        list.iter().map(|m| (*m).to_string()).collect()
    }

    /// #1392: below a folder mount of `D:` on `C:`, the pane reads `D:`'s disk, keyed by the
    /// mount; everywhere else on `C:` it stays the volume's own key.
    #[test]
    fn a_folder_below_a_folder_mount_is_keyed_by_that_mount() {
        let table = mounts(&["C:/", "D:/", "C:/x/dmount"]);
        let w = watch_for("root", "C:/", "C:/x/dmount/photos", &table, true);
        assert_eq!(
            w,
            SpaceWatch {
                key: "mount:C:/x/dmount".to_string(),
                root: "C:/x/dmount".to_string()
            }
        );
        assert_eq!(
            watch_for("root", "C:/", "c:/X/DMount", &table, true).root,
            "C:/x/dmount"
        );
        assert_eq!(watch_for("root", "C:/", "C:/x", &table, true).key, "root");
        assert_eq!(
            watch_for("root", "C:/", "C:/x/dmount2", &table, true).key,
            "root",
            "whole names only"
        );
        assert_eq!(watch_for("local-d", "D:/", "D:/x/dmount", &table, true).key, "local-d");
    }

    #[test]
    fn a_share_mount_on_the_boot_disk_and_a_home_partition_are_their_own_disks() {
        let mac = mounts(&[
            "/",
            "/Volumes/testshare",
            "/Volumes/testshare-1",
            "/System/Volumes/Data",
        ]);
        assert_eq!(
            watch_for("root", "/", "/Volumes/testshare-1/docs", &mac, false).key,
            "mount:/Volumes/testshare-1"
        );
        assert_eq!(watch_for("root", "/", "/Users/me", &mac, false).key, "root");
        assert_eq!(
            watch_for(
                "smb-testshare",
                "/Volumes/testshare",
                "/Volumes/testshare/docs",
                &mac,
                false
            )
            .key,
            "smb-testshare",
            "a volume's own mount is the volume's key"
        );
        let linux = mounts(&["/", "/home", "/mnt/data"]);
        assert_eq!(watch_for("root", "/", "/home/me/x", &linux, false).root, "/home");
        assert_eq!(watch_for("root", "/", "/home", &linux, false).root, "/home");
    }

    #[test]
    fn the_innermost_mount_wins_and_a_unc_path_is_no_drive_path() {
        let table = mounts(&["C:/", "C:/a", "C:/a/b"]);
        assert_eq!(watch_for("root", "C:/", "C:/a/b/c", &table, true).root, "C:/a/b");
        let unc = mounts(&["C:/", "//server/share/"]);
        assert_eq!(watch_for("root", "C:/", "//server/share/x", &unc, true).key, "root");
        assert!(is_mount_key("mount:C:/a") && !is_mount_key("root"));
    }
}
