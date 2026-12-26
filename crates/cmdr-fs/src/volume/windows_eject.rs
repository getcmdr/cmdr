//! Which Windows drives Cmdr can eject, and how (task 39b). Pure, so it's tested on every OS;
//! the device reads that feed it and the calls that carry an eject out live in the app
//! (`crates/cmdr-volumes/src/discovery/platform/windows/storage.rs`, `volume_lifecycle/eject/platform/windows/`).
//!
//! The decision reads two facts: the drive table's kind (`GetDriveTypeW`) and the storage bus
//! the volume's device reports (`IOCTL_STORAGE_QUERY_PROPERTY`, `StorageDeviceProperty`,
//! `STORAGE_DEVICE_DESCRIPTOR::BusType`). Both are answered from what Windows already holds:
//! neither touches the media, so neither can wake or hang a disk.
//!
//! - **The whole device goes** ([`EjectRoute::RemoveDevice`]) for a disk on a hot-plug bus: USB,
//!   FireWire, SD, MMC, and any `DRIVE_REMOVABLE` drive. That's `CM_Request_Device_EjectW` on the
//!   disk's removable ancestor, what the tray's "Safely remove hardware" does, so every volume
//!   of the stick goes with it, as on Windows itself.
//! - **The disc comes out** ([`EjectRoute::EjectMedia`]) for an optical drive: lock, dismount,
//!   `IOCTL_STORAGE_EJECT_MEDIA`, which opens the tray and leaves the drive, as Explorer's Eject
//!   does (a USB DVD drive included: a person ejecting a disc means the disc).
//! - **The image detaches** ([`EjectRoute::DetachImage`]) for a mounted VHD, VHDX, or ISO
//!   (`BusTypeFileBackedVirtual`, whatever drive type it reports): lock, dismount, `DetachVirtualDisk`, the parity of a macOS
//!   disk image's eject. ❗ `CM_Request_Device_EjectW` doesn't detach one (Uwe Sieber's
//!   RemoveDrive needs a separate `-vhd` switch for it, uwe-sieber.de/drivetools_e.html, read
//!   2026-11-25).
//! - **Nothing** for the system drive, an internal disk (SATA, NVMe, SAS, RAID, Storage
//!   Spaces), a share, a `subst` drive, a RAM disk, or an alias root. ❗ An internal disk on a
//!   hot-plug SATA port also shows in the tray's list, and stays non-ejectable here: Explorer
//!   offers no Eject for one either, and a misclick there takes a working disk offline.

use super::DEFAULT_VOLUME_ID;
use super::windows_volume_ids::{WindowsDrive, WindowsDriveKind, is_letter_root};
use crate::volume::VolumeId;

/// `STORAGE_BUS_TYPE` values from `winioctl.h` (Windows SDK 10.0.26100) that the decision reads.
pub mod bus {
    /// `BusType1394`.
    pub const IEEE_1394: i32 = 4;
    /// `BusTypeUsb`.
    pub const USB: i32 = 7;
    /// `BusTypeFileBackedVirtual`: a mounted VHD, VHDX, or ISO.
    pub const FILE_BACKED_VIRTUAL: i32 = 15;
    /// `BusTypeSd`.
    pub const SD: i32 = 12;
    /// `BusTypeMmc`.
    pub const MMC: i32 = 13;
}

/// What the volume's storage device says about itself, or nothing when it wouldn't answer (a
/// volume spanning disks, a device that refuses the query).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StorageFacts {
    /// `STORAGE_DEVICE_DESCRIPTOR::BusType`.
    pub bus_type: i32,
}

/// How an eject of a drive goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EjectRoute {
    /// `CM_Request_Device_EjectW` on the disk's removable ancestor: the whole device.
    RemoveDevice,
    /// Lock, dismount, and `IOCTL_STORAGE_EJECT_MEDIA`: the disc, the drive stays.
    EjectMedia,
    /// Lock, dismount, and `DetachVirtualDisk`: a mounted VHD, VHDX, or ISO.
    DetachImage,
}

/// How `drive` ejects, or `None` when it doesn't (module docs).
pub fn eject_route(drive: &WindowsDrive, facts: Option<StorageFacts>) -> Option<EjectRoute> {
    if drive.is_alias || drive.id.as_str() == DEFAULT_VOLUME_ID {
        return None;
    }
    let bus_type = facts.map(|facts| facts.bus_type);
    if bus_type == Some(bus::FILE_BACKED_VIRTUAL)
        && matches!(
            drive.kind,
            WindowsDriveKind::Fixed | WindowsDriveKind::Removable | WindowsDriveKind::Optical
        )
    {
        return Some(EjectRoute::DetachImage);
    }
    match drive.kind {
        WindowsDriveKind::Optical => Some(EjectRoute::EjectMedia),
        WindowsDriveKind::Removable => Some(EjectRoute::RemoveDevice),
        WindowsDriveKind::Fixed => bus_type
            .filter(|bus| is_hot_plug(*bus))
            .map(|_| EjectRoute::RemoveDevice),
        WindowsDriveKind::Ram | WindowsDriveKind::Network | WindowsDriveKind::Subst => None,
    }
}

fn is_hot_plug(bus_type: i32) -> bool {
    matches!(bus_type, bus::USB | bus::IEEE_1394 | bus::SD | bus::MMC)
}

/// How Windows answered an eject request, decided from its return code and veto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestVerdict {
    /// The device or media went.
    Ejected,
    /// Something holds the drive: an open file, an app, a service. ❌ Never forced.
    Vetoed,
    /// Windows wants rights Cmdr's account doesn't have (an administrator's). Nobody holds the
    /// drive, so ❌ never "close what's using it".
    NeedsRights,
    /// The request couldn't be made, or Windows turned it down for another reason (a device that
    /// can't be ejected).
    NotPossible,
}

/// `PNP_VETO_TYPE` values from `cfg.h` that mean someone holds the device.
pub mod veto {
    /// `PNP_VetoTypeUnknown`: no veto was given.
    pub const UNKNOWN: i32 = 0;
    /// `PNP_VetoPendingClose`.
    pub const PENDING_CLOSE: i32 = 2;
    /// `PNP_VetoWindowsApp`: an app answered the query with a refusal.
    pub const WINDOWS_APP: i32 = 3;
    /// `PNP_VetoWindowsService`.
    pub const WINDOWS_SERVICE: i32 = 4;
    /// `PNP_VetoOutstandingOpen`: a handle is open on the device (a file on the stick).
    pub const OUTSTANDING_OPEN: i32 = 5;
    /// `PNP_VetoDevice`: a driver of the device (the file system with files open) refused.
    pub const DEVICE: i32 = 6;
    /// `PNP_VetoDriver`.
    pub const DRIVER: i32 = 7;
    /// `PNP_VetoInsufficientRights`.
    pub const INSUFFICIENT_RIGHTS: i32 = 12;
    /// `PNP_VetoAlreadyRemoved`.
    pub const ALREADY_REMOVED: i32 = 13;
}

/// `CR_SUCCESS` and `CR_REMOVE_VETOED` from `cfgmgr32.h`.
pub mod configret {
    /// `CR_SUCCESS`.
    pub const SUCCESS: u32 = 0;
    /// `CR_REMOVE_VETOED`.
    pub const REMOVE_VETOED: u32 = 23;
    /// `CR_ACCESS_DENIED`.
    pub const ACCESS_DENIED: u32 = 51;
}

/// What `CM_Request_Device_EjectW` answering `configret` with `veto_type` means.
///
/// ❗ The veto is read before the return code: the docs fill it "if the removal request fails",
/// and a success that still names a veto must never read as ejected (the stick would stay
/// mounted under a "safe to unplug"). A device already removed is the goal met.
pub fn request_verdict(configret: u32, veto_type: i32) -> RequestVerdict {
    match veto_type {
        veto::ALREADY_REMOVED => RequestVerdict::Ejected,
        veto::INSUFFICIENT_RIGHTS => RequestVerdict::NeedsRights,
        veto::PENDING_CLOSE
        | veto::WINDOWS_APP
        | veto::WINDOWS_SERVICE
        | veto::OUTSTANDING_OPEN
        | veto::DEVICE
        | veto::DRIVER => RequestVerdict::Vetoed,
        veto::UNKNOWN if configret == configret::SUCCESS => RequestVerdict::Ejected,
        _ if configret == configret::REMOVE_VETOED => RequestVerdict::Vetoed,
        _ if configret == configret::ACCESS_DENIED => RequestVerdict::NeedsRights,
        _ => RequestVerdict::NotPossible,
    }
}

/// The root an eject of the mapped share `volume_id` takes away.
///
/// `shown` is the root the control the person pressed showed, and it wins: a share can be on two
/// letters under one id, and only the one they saw may go. With none (an agent names the id
/// alone), it's the letter `table` lists as the share's row, and for a share no letter maps, the
/// registry's `active` root.
pub fn share_root_to_eject(table: &[WindowsDrive], volume_id: &VolumeId, active: &str, shown: Option<&str>) -> String {
    if let Some(shown) = shown.filter(|root| is_letter_root(root) || root.starts_with("//")) {
        return shown.to_string();
    }
    table
        .iter()
        .find(|drive| !drive.is_alias && drive.letter().is_some() && drive.id.as_str() == volume_id.as_str())
        .map_or_else(|| active.to_string(), |row| row.root.clone())
}

/// Whether a letter may be taken away for a share's eject, asked right before the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetterCheck {
    /// It maps the share being ejected, or nothing any more, which the call itself answers.
    Unmap,
    /// It maps something else now: the share being ejected left it, and ❌ never touch it.
    MapsAnother,
    /// Windows wouldn't say what it maps, so nothing may be taken away.
    Unknown,
}

/// What the letter's row right now (`now`, `None` for a letter nothing is on) means for an eject
/// of `volume_id`.
pub fn check_letter(volume_id: &VolumeId, now: Option<&WindowsDrive>) -> LetterCheck {
    match now {
        None => LetterCheck::Unmap,
        Some(drive) if drive.id.as_str() == volume_id.as_str() => LetterCheck::Unmap,
        Some(drive) if drive.kind == WindowsDriveKind::Network && drive.remote.is_none() => LetterCheck::Unknown,
        Some(_) => LetterCheck::MapsAnother,
    }
}

#[cfg(test)]
mod tests {
    use super::super::windows_volume_ids::{mapped_drive, with_aliases};
    use super::*;
    use crate::testing::test_volume_id;

    fn drive(id: &str, kind: WindowsDriveKind) -> WindowsDrive {
        WindowsDrive {
            root: "E:/".to_string(),
            id: test_volume_id(id),
            kind,
            label: None,
            share_root: None,
            remote: None,
            is_alias: false,
            fs_type: None,
            read_only: false,
        }
    }

    fn on(bus_type: i32) -> Option<StorageFacts> {
        Some(StorageFacts { bus_type })
    }

    /// `BusTypeSata` and `BusTypeNvme`, an internal disk's.
    const SATA: i32 = 11;
    const NVME: i32 = 17;

    #[test]
    fn a_stick_or_card_takes_its_whole_device_whatever_its_bus_says() {
        let stick = drive("local-stick", WindowsDriveKind::Removable);
        assert_eq!(eject_route(&stick, on(bus::USB)), Some(EjectRoute::RemoveDevice));
        assert_eq!(eject_route(&stick, on(bus::SD)), Some(EjectRoute::RemoveDevice));
        assert_eq!(
            eject_route(&stick, None),
            Some(EjectRoute::RemoveDevice),
            "a DRIVE_REMOVABLE drive is removable even when its device wouldn't say more"
        );
    }

    #[test]
    fn a_fixed_disk_ejects_only_on_a_hot_plug_bus() {
        let disk = drive("local-ssd", WindowsDriveKind::Fixed);
        for bus_type in [bus::USB, bus::IEEE_1394, bus::SD, bus::MMC] {
            assert_eq!(
                eject_route(&disk, on(bus_type)),
                Some(EjectRoute::RemoveDevice),
                "bus {bus_type}"
            );
        }
        for bus_type in [SATA, NVME] {
            assert_eq!(
                eject_route(&disk, on(bus_type)),
                None,
                "an internal disk, bus {bus_type}"
            );
        }
        assert_eq!(
            eject_route(&disk, None),
            None,
            "a fixed disk whose bus nobody could read stays put"
        );
    }

    #[test]
    fn a_disc_comes_out_and_its_drive_stays() {
        let dvd = drive("local-dvd", WindowsDriveKind::Optical);
        assert_eq!(eject_route(&dvd, on(SATA)), Some(EjectRoute::EjectMedia));
        assert_eq!(
            eject_route(&dvd, on(bus::USB)),
            Some(EjectRoute::EjectMedia),
            "a USB DVD drive ejects its disc, not itself"
        );
        assert_eq!(eject_route(&dvd, None), Some(EjectRoute::EjectMedia));
    }

    #[test]
    fn a_mounted_vhd_or_iso_detaches() {
        assert_eq!(
            eject_route(
                &drive("local-vhd", WindowsDriveKind::Fixed),
                on(bus::FILE_BACKED_VIRTUAL)
            ),
            Some(EjectRoute::DetachImage)
        );
        assert_eq!(
            eject_route(
                &drive("local-iso", WindowsDriveKind::Optical),
                on(bus::FILE_BACKED_VIRTUAL)
            ),
            Some(EjectRoute::DetachImage)
        );
        assert_eq!(
            eject_route(
                &drive("local-vhd-removable", WindowsDriveKind::Removable),
                on(bus::FILE_BACKED_VIRTUAL)
            ),
            Some(EjectRoute::DetachImage),
            "a virtual disk that reports removable media still detaches: its device can't be ejected"
        );
    }

    #[test]
    fn the_system_drive_an_alias_and_every_non_disk_never_eject() {
        assert_eq!(
            eject_route(&drive(DEFAULT_VOLUME_ID, WindowsDriveKind::Fixed), on(bus::USB)),
            None,
            "the system drive, even booted from USB"
        );
        let mut alias = drive("local-stick", WindowsDriveKind::Removable);
        alias.is_alias = true;
        assert_eq!(eject_route(&alias, on(bus::USB)), None);
        for kind in [
            WindowsDriveKind::Ram,
            WindowsDriveKind::Network,
            WindowsDriveKind::Subst,
        ] {
            assert_eq!(eject_route(&drive("other", kind), on(bus::USB)), None, "{kind:?}");
        }
    }

    #[test]
    fn a_veto_is_a_refusal_even_when_the_call_reports_success() {
        assert_eq!(
            request_verdict(configret::SUCCESS, veto::UNKNOWN),
            RequestVerdict::Ejected
        );
        for veto_type in [
            veto::OUTSTANDING_OPEN,
            veto::WINDOWS_APP,
            veto::WINDOWS_SERVICE,
            veto::DEVICE,
            veto::DRIVER,
            veto::PENDING_CLOSE,
        ] {
            assert_eq!(
                request_verdict(configret::REMOVE_VETOED, veto_type),
                RequestVerdict::Vetoed,
                "veto {veto_type}"
            );
            assert_eq!(
                request_verdict(configret::SUCCESS, veto_type),
                RequestVerdict::Vetoed,
                "veto {veto_type} with a success code"
            );
        }
        assert_eq!(
            request_verdict(configret::REMOVE_VETOED, veto::UNKNOWN),
            RequestVerdict::Vetoed
        );
        assert_eq!(
            request_verdict(configret::REMOVE_VETOED, veto::ALREADY_REMOVED),
            RequestVerdict::Ejected,
            "a device already gone is the goal met"
        );
        assert_eq!(
            request_verdict(configret::ACCESS_DENIED, veto::UNKNOWN),
            RequestVerdict::NeedsRights,
            "no rights, and nobody holds it: ❌ never 'close your files'"
        );
        assert_eq!(
            request_verdict(configret::REMOVE_VETOED, veto::INSUFFICIENT_RIGHTS),
            RequestVerdict::NeedsRights
        );
        // `CR_NO_SUCH_DEVNODE` with no veto: the request wasn't possible.
        assert_eq!(request_verdict(13, veto::UNKNOWN), RequestVerdict::NotPossible);
    }

    const SYSTEM: &str = "C:/";

    /// `//testnas/<share>` mapped to each of `letters`, as the drive table lists it.
    fn mapped(letters: &[(&str, &str)]) -> Vec<WindowsDrive> {
        let drives = letters
            .iter()
            .map(|(root, share)| mapped_drive(root, Some(&format!(r"\\testnas\{share}")), SYSTEM));
        with_aliases(drives.collect())
    }

    /// #1905: the share's volume can sit on its UNC root, or on another letter, while the pane
    /// shows `Z:`. What goes is what the pane shows.
    #[test]
    fn a_share_gives_up_the_letter_the_pane_shows() {
        let table = mapped(&[("V:/", "public"), ("Z:/", "public"), ("Y:/", "other")]);
        let id = table.iter().find(|d| d.root == "Z:/").expect("mapped").id.clone();
        for active in ["//testnas/public/", "V:/", "Z:/"] {
            assert_eq!(share_root_to_eject(&table, &id, active, Some("Z:/")), "Z:/");
            assert_eq!(share_root_to_eject(&table, &id, active, Some("V:/")), "V:/");
            assert_eq!(
                share_root_to_eject(&table, &id, active, Some("//testnas/public/")),
                "//testnas/public/",
                "a pane that shows no letter costs none"
            );
        }
    }

    #[test]
    fn an_eject_by_id_alone_takes_the_letter_of_the_shares_row() {
        let table = mapped(&[("Z:/", "public"), ("V:/", "public"), ("D:/", "other")]);
        let id = table.iter().find(|d| d.root == "Z:/").expect("mapped").id.clone();
        for shown in [None, Some(""), Some("/")] {
            assert_eq!(share_root_to_eject(&table, &id, "//testnas/public/", shown), "V:/");
        }
        let unmapped = mapped(&[("D:/", "other")]);
        assert_eq!(
            share_root_to_eject(&unmapped, &id, "//testnas/public/", None),
            "//testnas/public/",
            "another share's letter is never a stand-in"
        );
    }

    /// ❗ Between the click and the call, the letter can be mapped to another share.
    #[test]
    fn a_letter_that_maps_something_else_now_is_never_taken_away() {
        let ours = mapped_drive("Z:/", Some(r"\\testnas\public"), SYSTEM);
        let id = ours.id.as_str();
        assert_eq!(check_letter(&test_volume_id(id), Some(&ours)), LetterCheck::Unmap);
        assert_eq!(check_letter(&test_volume_id(id), None), LetterCheck::Unmap);
        for unc in [r"\\testnas\other", r"\\othernas\public", r"\\testnas\public\sub"] {
            let now = mapped_drive("Z:/", Some(unc), SYSTEM);
            assert_eq!(
                check_letter(&test_volume_id(id), Some(&now)),
                LetterCheck::MapsAnother,
                "{unc}"
            );
        }
        let untold = mapped_drive("Z:/", None, SYSTEM);
        assert_eq!(check_letter(&test_volume_id(id), Some(&untold)), LetterCheck::Unknown);
    }
}
