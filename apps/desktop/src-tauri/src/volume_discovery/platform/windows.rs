//! Windows: the icon each switcher row shows, without touching a drive that could hang or that Cmdr
//! shouldn't read. Only the system drive asks the Shell (its Windows logo), on a thread of its
//! own with a bounded wait; every other drive shows its kind's stock icon with no call to it,
//! and a favorite asks for its `special:` icon only when it sits on the system drive. Why:
//! `icons/DETAILS.md` § "Drive icons".

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::windows_volume_ids::WindowsDriveKind;

use crate::icons::platform::StockDriveIcon;
use crate::volumes::{DEFAULT_VOLUME_ID, LocationCategory, LocationInfo, RowIcons};

pub(crate) const ROW_ICONS: RowIcons = fill_icons;

/// How long the list waits for the system drive's and the favorites' Shell icons. A healthy
/// system drive answers in milliseconds; a late answer republishes the list when it lands.
const SHELL_ICON_WAIT: Duration = Duration::from_millis(400);

/// The system drive's Shell icon, once read this run.
static SYSTEM_DRIVE_ICON: Mutex<Option<String>> = Mutex::new(None);

/// Whether a lookup of the system drive's icon is running, so a burst of lists starts one.
static SYSTEM_LOOKUP_RUNNING: AtomicBool = AtomicBool::new(false);

/// A drive kind's stock icon, the only icon a drive other than the system drive gets. External
/// disks and mounted VHDXs report as fixed, and the Shell would read their `autorun.inf` or
/// root `desktop.ini`, which can name a share; a disc would spin up; a share can hang.
fn stock_icon_for(kind: WindowsDriveKind) -> StockDriveIcon {
    match kind {
        WindowsDriveKind::Fixed | WindowsDriveKind::Subst => StockDriveIcon::Fixed,
        WindowsDriveKind::Ram => StockDriveIcon::Ram,
        WindowsDriveKind::Removable => StockDriveIcon::Removable,
        WindowsDriveKind::Optical => StockDriveIcon::Optical,
        WindowsDriveKind::Network => StockDriveIcon::Network,
    }
}

/// Fills each row's `icon`. `kinds` holds each drive row's kind by its root.
fn fill_icons(rows: &mut [LocationInfo], kinds: &HashMap<String, WindowsDriveKind>) {
    let system_root = cmdr_fs::mount_layout::boot_volume_root();
    let favorite_ids: Vec<Option<FavoriteIcon>> = rows.iter().map(|row| favorite_icon(row, &system_root)).collect();
    let wanted: Vec<String> = favorite_ids
        .iter()
        .filter_map(|favorite| match favorite {
            Some(FavoriteIcon::Shell(id)) => Some(id.clone()),
            _ => None,
        })
        .collect();
    let favorites = if wanted.is_empty() {
        HashMap::new()
    } else {
        crate::icons::get_icons_within(wanted, false, SHELL_ICON_WAIT)
    };
    for (row, favorite) in rows.iter_mut().zip(favorite_ids) {
        let stock = kinds.get(&row.path).map(|&kind| stock_icon_for(kind));
        row.icon = if row.id.as_str() == DEFAULT_VOLUME_ID {
            system_drive_icon(SHELL_ICON_WAIT)
                .or_else(|| crate::icons::platform::stock_drive_icon(StockDriveIcon::Fixed))
        } else if let Some(stock) = stock {
            crate::icons::platform::stock_drive_icon(stock)
        } else {
            match favorite {
                Some(FavoriteIcon::Shell(id)) => favorites.get(&id).cloned(),
                Some(FavoriteIcon::Standard(name)) => crate::icons::platform::known_folder_icon(name),
                None => None,
            }
        };
    }
}

/// Where a favorite row's icon comes from.
#[derive(Debug, PartialEq, Eq)]
enum FavoriteIcon {
    /// On the system drive: the Shell's icon for its `special:` id, from the folder itself.
    Shell(String),
    /// Off it (a Desktop redirected to `D:` or a share): the standard icon of its kind, from the
    /// system's own `imageres.dll`, with no call to the folder's drive.
    Standard(&'static str),
}

/// A favorite row's icon source, or `None` for a row that isn't a special-folder favorite.
/// Pure: the special folder is matched by path text (`special_folders::classify`).
fn favorite_icon(row: &LocationInfo, system_root: &str) -> Option<FavoriteIcon> {
    if row.category != LocationCategory::Favorite {
        return None;
    }
    let name = crate::icons::special_folders::classify(crate::volumes::os_mount_path(&row.path))?;
    Some(if is_under_root(&row.path, system_root) {
        FavoriteIcon::Shell(format!("{}{name}", crate::icons::special_folders::SPECIAL_KEY_PREFIX))
    } else {
        FavoriteIcon::Standard(name)
    })
}

/// Whether app path `path` lies on the drive rooted at `root` (`C:/`).
fn is_under_root(path: &str, root: &str) -> bool {
    path.get(..root.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(root))
}

/// The system drive's Shell icon, waiting at most `wait` for a lookup this call starts. One
/// that lands later is kept and republishes the volume list, so the row picks it up.
fn system_drive_icon(wait: Duration) -> Option<String> {
    if let Some(icon) = SYSTEM_DRIVE_ICON.lock_ignore_poison().clone() {
        return Some(icon);
    }
    if SYSTEM_LOOKUP_RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    let (sender, receiver) = mpsc::channel();
    let gave_up = Arc::new(AtomicBool::new(false));
    let late = Arc::clone(&gave_up);
    let spawned = std::thread::Builder::new()
        .name("system_drive_icon".into())
        .stack_size(crate::icons::platform::PLACE_LOOKUP_STACK)
        .spawn(move || {
            let icon = crate::icons::platform::system_drive_icon();
            if let Some(icon) = &icon {
                *SYSTEM_DRIVE_ICON.lock_ignore_poison() = Some(icon.clone());
            }
            SYSTEM_LOOKUP_RUNNING.store(false, Ordering::SeqCst);
            if icon.is_some() && late.load(Ordering::SeqCst) {
                crate::volume_broadcast::emit_volumes_changed();
            }
            // The receiver is gone once the caller stopped waiting: the icon is kept anyway.
            let _ = sender.send(icon);
        });
    if let Err(e) = spawned {
        SYSTEM_LOOKUP_RUNNING.store(false, Ordering::SeqCst);
        log::warn!(target: "volumes", "Couldn't start the system drive's icon lookup: {e}");
        return None;
    }
    match receiver.recv_timeout(wait) {
        Ok(icon) => icon,
        Err(_) => {
            gave_up.store(true, Ordering::SeqCst);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::volume::VolumeId;
    use cmdr_fs::volume::path_grammar::{PathFlavor, app_spelling};
    use std::path::Path;

    fn row(id: VolumeId, name: &str, path: &Path, category: LocationCategory) -> LocationInfo {
        LocationInfo {
            id,
            name: name.to_string(),
            path: app_spelling(&path.to_string_lossy(), PathFlavor::Windows),
            category,
            icon: None,
            is_ejectable: false,
            fs_type: None,
            supports_trash: true,
            mount_is_read_only: false,
            is_disk_image: false,
            shares_disk_with_others: false,
            is_cloud_mount: false,
            case_sensitive: crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
            connection_state: None,
            pinned: None,
            landing_path: None,
            device_readiness: None,
            usb_speed: None,
            capabilities: None,
            favorite_target: None,
            root_label: None,
            mount_account: None,
            alias_roots: Vec::new(),
        }
    }

    #[test]
    fn every_drive_but_the_system_drive_gets_its_kinds_stock_icon() {
        for (kind, stock) in [
            (WindowsDriveKind::Fixed, StockDriveIcon::Fixed),
            (WindowsDriveKind::Subst, StockDriveIcon::Fixed),
            (WindowsDriveKind::Ram, StockDriveIcon::Ram),
            (WindowsDriveKind::Network, StockDriveIcon::Network),
            (WindowsDriveKind::Removable, StockDriveIcon::Removable),
            (WindowsDriveKind::Optical, StockDriveIcon::Optical),
        ] {
            assert_eq!(stock_icon_for(kind), stock, "{kind:?}");
        }
    }

    /// A share's row gets the network drive icon with no call to the server: the server name
    /// can't resolve, and the row still answers at once with the stock pixels.
    #[test]
    fn a_network_drive_gets_its_stock_icon_with_no_lookup() {
        let mut rows = vec![row(
            cmdr_fs::testing::test_volume_id("smb-test"),
            "share",
            Path::new("//cmdr-test.invalid/share/"),
            LocationCategory::Network,
        )];
        let kinds = HashMap::from([(rows[0].path.clone(), WindowsDriveKind::Network)]);
        let started = std::time::Instant::now();
        fill_icons(&mut rows, &kinds);
        assert!(started.elapsed() < SHELL_ICON_WAIT, "no wait on the share");
        assert!(rows[0].icon.is_some());
        assert_eq!(
            rows[0].icon,
            crate::icons::platform::stock_drive_icon(StockDriveIcon::Network)
        );
    }

    /// The system drive's row carries the Shell's own icon, not the stock fallback.
    #[test]
    fn the_system_drive_row_carries_the_shells_icon() {
        let shells = system_drive_icon(Duration::from_secs(30)).expect("the Shell draws the system drive");
        assert_ne!(
            Some(&shells),
            crate::icons::platform::stock_drive_icon(StockDriveIcon::Fixed).as_ref()
        );
        let locations = crate::volume_discovery::list_locations();
        let system = locations
            .iter()
            .find(|l| l.id.as_str() == DEFAULT_VOLUME_ID)
            .expect("the system drive is listed");
        assert_eq!(system.icon.as_ref(), Some(&shells));
    }

    /// A special-folder favorite on the system drive asks the Shell for its `special:` icon; the
    /// same folder off it (here: a system root it isn't under, as a Desktop redirected to `D:`
    /// is) takes its kind's standard icon, which draws with no call to the folder (#1489).
    #[test]
    fn a_favorite_off_the_system_drive_takes_its_kinds_standard_icon() {
        let desktop = dirs::desktop_dir().expect("a desktop folder");
        let row = row(
            cmdr_fs::testing::test_volume_id("desktop"),
            "Desktop",
            &desktop,
            LocationCategory::Favorite,
        );
        let system_root = cmdr_fs::mount_layout::boot_volume_root();
        assert_eq!(
            favorite_icon(&row, &system_root),
            Some(FavoriteIcon::Shell("special:desktop".to_string()))
        );
        assert_eq!(favorite_icon(&row, "Z:/"), Some(FavoriteIcon::Standard("desktop")));

        let icon = crate::icons::platform::known_folder_icon("desktop").expect("the standard Desktop icon");
        assert_ne!(
            Some(&icon),
            crate::icons::platform::known_folder_icon("public").as_ref(),
            "Desktop has its own icon, not the stock folder"
        );
    }

    #[test]
    fn a_non_favorite_or_a_plain_folder_has_no_favorite_icon() {
        let desktop = dirs::desktop_dir().expect("a desktop folder");
        let drive = row(
            cmdr_fs::testing::test_volume_id("desktop"),
            "Desktop",
            &desktop,
            LocationCategory::AttachedVolume,
        );
        assert_eq!(favorite_icon(&drive, "Z:/"), None);
        let plain = desktop.join("cmdr-not-special");
        let plain = row(
            cmdr_fs::testing::test_volume_id("plain"),
            "plain",
            &plain,
            LocationCategory::Favorite,
        );
        assert_eq!(favorite_icon(&plain, "Z:/"), None);
    }

    #[test]
    fn a_path_on_another_drive_isnt_under_the_system_root() {
        assert!(is_under_root("C:/Users/test_user_1/Desktop", "C:/"));
        assert!(is_under_root("c:/Users", "C:/"));
        assert!(!is_under_root("D:/Users/test_user_1/Desktop", "C:/"));
        assert!(!is_under_root("//testnas.local/home/Desktop", "C:/"));
    }
}
