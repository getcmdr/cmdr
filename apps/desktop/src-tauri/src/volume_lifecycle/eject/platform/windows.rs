//! Windows: a drive ejects through `drive_flight` (task 39b), by the route
//! `cmdr_fs::volume::windows_eject` picks for it; this file holds the calls each route makes and
//! the [`DriveSide`] the flight drives. The "unmount tool" is an SMB share's: a mapped drive's
//! letter taken away (`run_tool_blocking`). Device providers (MTP, ADB) and remote sessions
//! (SFTP, WebDAV) never reach this seam, so their ejects work as on every OS.
//!
//! Every call here runs on the flight's own `drive-eject` thread, ❌ never the main thread, and
//! the flight bounds it (`drive_flight::REQUEST_DEADLINE`).
//!
//! - **`RemoveDevice`**: `CM_Request_Device_EjectW` on the unit's removable device node
//!   (`crates/cmdr-volumes/src/discovery/platform/windows/device_tree.rs` finds it and every volume under it), with a veto
//!   buffer, which tells Windows not to show its own message (learn.microsoft.com
//!   `CM_Request_Device_EjectW`, read 2026-11-25): Cmdr words the outcome itself.
//! - **`EjectMedia`** (a disc): `FSCTL_LOCK_VOLUME` (refused while anyone holds a file there,
//!   retried over `REFUSAL_RETRY_BACKOFF`, which is what keeps it honest), `FSCTL_DISMOUNT_VOLUME`,
//!   `IOCTL_STORAGE_MEDIA_REMOVAL` off, `IOCTL_STORAGE_EJECT_MEDIA` (KB 165721's sequence).
//! - **`DetachImage`** (a mounted VHD, VHDX, or ISO): the same lock, then the backing file from
//!   `GetStorageDependencyInformation` asked for the volume's HOST ([`BACKING_FILE_QUERY`]) while
//!   it's still mounted, then the dismount and `DetachVirtualDisk` on the file, with the lock
//!   held until the detach returns. A denied open, lock, or detach is `NeedsRights`, ❌ never a
//!   holder's veto. A detach refused for a missing privilege (1314: an unelevated VHD or VHDX)
//!   goes to File Explorer's own Eject (`windows_shell_eject.rs`), which needs none.
//! - **A veto** names no program, so the flight asks who holds the unit's volumes
//!   (`holders/platform/windows/`).
//! - **`NotPossible`** from any route reaches the person as `EjectError::OsDeclined` ("try again,
//!   or eject it from File Explorer"), ❌ never the catch-all `Unexpected`.

use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::sync::Arc;

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::windows_eject::{EjectRoute, LetterCheck, RequestVerdict, request_verdict};
use cmdr_fs::volume::{VolumeId, VolumeScheme};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::CM_Request_Device_EjectW;
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_PRIVILEGE_NOT_HELD, ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, HANDLE,
    MAX_PATH,
};
use windows_sys::Win32::Storage::Vhd::{
    DETACH_VIRTUAL_DISK_FLAG_NONE, DetachVirtualDisk, GET_STORAGE_DEPENDENCY_FLAG,
    GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES, GetStorageDependencyInformation, OPEN_VIRTUAL_DISK_FLAG_NONE,
    OpenVirtualDisk, STORAGE_DEPENDENCY_INFO, STORAGE_DEPENDENCY_INFO_VERSION_2, VIRTUAL_DISK_ACCESS_DETACH,
};
use windows_sys::Win32::System::Ioctl::{
    FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_STORAGE_EJECT_MEDIA, IOCTL_STORAGE_MEDIA_REMOVAL,
    PREVENT_MEDIA_REMOVAL,
};

use super::super::deadlines::HOLDER_BUDGET;
use super::super::holders::{self, HolderScan};
use super::super::unmount_tool::{ToolOutcome, UnmountVerb};
use super::super::{EjectError, EjectOutcome};
use super::drive_flight::{DriveSide, RequestAnswer};
use crate::volumes::UnitKey;
use crate::volumes::storage::{ioctl, open_volume, volume_device};

/// A disconnect (the reconnect view's, the unreachable banner's) drops the direct session and
/// leaves a mapped drive mapped. ⏏ and a server's Disconnect take the letter away
/// (`run_tool_blocking`, `network::os_mount`'s Windows arm).
pub(crate) fn disconnect_unmounts(_mount_path: Option<&str>) -> bool {
    false
}

pub(crate) fn is_mounted(mount_path: &str) -> Option<bool> {
    cmdr_local::mounts::is_mount_point(crate::volumes::os_mount_path(mount_path))
}

pub(crate) fn only_root_may_unmount(_mount_path: &str) -> bool {
    false
}

pub(crate) fn tool_command(verb: UnmountVerb) -> &'static str {
    match verb {
        UnmountVerb::ForceUnmount => "WNetCancelConnection2W (forced)",
        UnmountVerb::Eject | UnmountVerb::Unmount => "WNetCancelConnection2W",
    }
}

/// The drive letter the pressed control showed, else the letter the drive table lists as the
/// share's row, else its UNC root (`cmdr_fs::volume::windows_eject::share_root_to_eject`): ❌ never
/// the registry's active root alone, which can be another of the share's roots (#1905). The table
/// read is off-thread, under a deadline.
pub(crate) async fn share_root_to_unmount(
    volume_id: &str,
    active: String,
    shown_root: Option<String>,
) -> Result<String, EjectError> {
    use super::super::{EjectStep, deadlines};

    let id = volume_id.to_string();
    deadlines::within_deadline(
        EjectStep::DiskResolve,
        volume_id,
        deadlines::DISK_RESOLVE_DEADLINE,
        async move {
            tokio::task::spawn_blocking(move || crate::volumes::share_eject_root(&id, &active, shown_root.as_deref()))
                .await
        },
    )
    .await?
    .map_err(|join_err| EjectError::Unexpected {
        detail: format!("{}: {join_err}", EjectStep::DiskResolve),
    })
}

/// Asks what the letter at `mount_path` maps this moment, ❗ right before it's taken away: mapped
/// to another share since the click, it stays, and the share being ejected has left it already.
pub(crate) fn settled_before_the_tool(volume_id: &str, mount_path: &str) -> Option<ToolOutcome> {
    // A mount nobody registered is ejected by its path, with no id to compare.
    if VolumeScheme::of(volume_id) != VolumeScheme::Smb {
        return None;
    }
    match crate::volumes::check_share_letter(volume_id, mount_path)? {
        LetterCheck::Unmap => None,
        LetterCheck::MapsAnother => {
            log::info!(
                target: "eject",
                "{} maps something else than {volume_id} now, so it stays",
                LogPrivate::dir_path(mount_path)
            );
            Some(ToolOutcome::Succeeded)
        }
        LetterCheck::Unknown => Some(ToolOutcome::TaskFailed {
            detail: "Windows didn't say which share the drive letter maps".to_string(),
        }),
    }
}

/// A share's unmount, which only an SMB volume reaches here (`is_network_mount` is `false`):
///
/// - On a drive letter (`Z:/`, one Cmdr or `net use` mapped): takes the letter away, as
///   Explorer's Disconnect does. Unforced, a file open there keeps it (`ERROR_OPEN_FILES`), which
///   settles as `UnmountRefused` ("close any open files"), and the escalation's force closes
///   them. The drive watcher then hears the letter go; the share's UNC root stays while it
///   answers (`volume_lifecycle/DETAILS.md` § "A whole-share letter leaving keeps its share").
/// - On a UNC root (a share Cmdr reaches over its own session, no letter): no OS mount to take
///   away, so Cmdr lets go of the root, which drops the session and sends panes home.
///
/// ❌ Never answers "couldn't start": that settled as `Unexpected`, and ⏏ on a mapped share
/// read "Something went wrong" (real-Windows check, 2026-12-08).
pub(crate) fn run_tool_blocking(verb: UnmountVerb, mount_path: &str) -> ToolOutcome {
    let force = verb == UnmountVerb::ForceUnmount;
    match crate::network::os_mount::platform::unmap_drive(mount_path, force) {
        Some(code) => unmap_outcome(code),
        None => {
            crate::volume_lifecycle::let_go_of_share_root(mount_path);
            ToolOutcome::Succeeded
        }
    }
}

/// What `WNetCancelConnection2W`'s answer means to the tool's settle: 0 is done, any other code
/// a refusal, which `settle` reads as done when the letter left anyway (`ERROR_NOT_CONNECTED`).
fn unmap_outcome(code: u32) -> ToolOutcome {
    if code == 0 {
        return ToolOutcome::Succeeded;
    }
    ToolOutcome::Exited {
        code: Some(i32::try_from(code).unwrap_or(i32::MAX)),
        stderr: format!("Windows error {code}"),
    }
}

/// The switcher row's own answer (`volumes::eject_target` behind both), so the eject never
/// refuses a drive its row offered to eject.
pub(crate) fn is_ejectable(mount_path: &str) -> bool {
    crate::volume_discovery::resolve_path_volume_fast(mount_path).is_some_and(|v| v.is_ejectable)
}

/// Always `false`: Windows has no unmount tool, and a mapped share is an SMB volume, which goes
/// by its backend kind.
pub(crate) fn is_network_mount(_mount_path: &str) -> bool {
    false
}

/// An ejectable drive's eject: its unit, then its drive flight, both on the blocking pool.
///
/// 1. The unit (`volumes::eject_target`: every volume the request takes down) is read under
///    `DISK_RESOLVE_DEADLINE`: it opens devices, and a wedged one answers `NotResponding`.
/// 2. The unit claims its device like a macOS disk flight claims its disk
///    (`in_flight::disk::join_or_own_disk`): its other volumes join this flight in the ejecting
///    set, so their own ejects join it and no transfer starts on them, and a unit another flight
///    already owns is joined instead.
/// 3. The flight runs; a timeout keeps the ownership (and the asked volume, `hold_past_landing`)
///    until the request truly ends.
pub(in crate::volume_lifecycle::eject) async fn eject_ejectable(
    volume_id: &str,
    mount_path: &str,
) -> Result<EjectOutcome, EjectError> {
    use super::super::in_flight::{DiskKey, disk};
    use super::super::{EjectStep, deadlines};

    let path = mount_path.to_string();
    let target = deadlines::within_deadline(
        EjectStep::DiskResolve,
        volume_id,
        deadlines::DISK_RESOLVE_DEADLINE,
        async move { tokio::task::spawn_blocking(move || crate::volumes::eject_target(&path)).await },
    )
    .await?
    .map_err(|join_err| EjectError::Unexpected {
        detail: format!("{}: {join_err}", EjectStep::DiskResolve),
    })?;
    let Some(target) = target else {
        return Err(EjectError::NotEjectable {
            volume_id: VolumeId::from_wire(volume_id),
        });
    };
    // The registry's id leads, whatever the table spelled: it's the one in the ejecting set.
    let mut unit: Vec<(VolumeId, String)> = target.unit;
    if let Some(first) = unit.first_mut() {
        first.0 = VolumeId::from_wire(volume_id);
    }
    let ids: Vec<String> = unit.iter().map(|(id, _)| id.to_string()).collect();
    let Some(key) = target.key else {
        return Err(EjectError::Unexpected {
            detail: "no removable device above the disk".to_owned(),
        });
    };
    let mut ownership = match disk::join_or_own_disk(DiskKey(key.as_u64()), volume_id, &ids) {
        disk::DiskFlight::Owner(ownership) => ownership,
        // Another flight is taking this unit down: its answer is this one's.
        disk::DiskFlight::Joined(flight) | disk::DiskFlight::DecideAgainAfter(flight) => return flight.await,
    };
    if !ownership.adopted().is_empty() {
        log::info!(target: "eject", "Ejecting {volume_id} also takes down: {:?}", ownership.adopted());
    }
    let side = Arc::new(WindowsDriveSide {
        unit,
        route: target.route,
        key,
        locks_for_writing: target.locks_for_writing,
    });
    let asked = volume_id.to_string();
    let ended = tokio::task::spawn_blocking(move || {
        super::drive_flight::eject_drive(
            crate::volume_lifecycle::drive_release::gate(),
            &ids,
            side,
            super::super::is_busy,
            super::super::stop_removable_index,
            super::drive_flight::REQUEST_DEADLINE,
            // The ownership lives as long as the flight, or, past a timeout, as long as the request.
            Box::new(move || {
                ownership.hold_past_landing(&asked);
                Box::new(move || drop(ownership))
            }),
        )
        .answer
    })
    .await;
    ended.unwrap_or_else(|join_err| {
        Err(EjectError::Unexpected {
            detail: format!("the drive eject ended without an answer: {join_err}"),
        })
    })
}

/// One unit Cmdr's eject takes away, as the flight sees it.
struct WindowsDriveSide {
    /// `(volume id, app root)` of every volume the request takes down, the one asked about first.
    unit: Vec<(VolumeId, String)>,
    route: EjectRoute,
    key: UnitKey,
    locks_for_writing: bool,
}

impl DriveSide for WindowsDriveSide {
    fn let_go(&self) {
        for (volume_id, root) in &self.unit {
            crate::volume_lifecycle::let_go_for_eject(volume_id.as_str(), root);
        }
    }

    fn request(&self) -> RequestAnswer {
        let Some((volume_id, root)) = self.unit.first() else {
            return not_possible("an eject with no volume");
        };
        log::info!(target: "eject", "Asking Windows to eject {volume_id} ({:?})", self.route);
        match self.route {
            EjectRoute::RemoveDevice => match self.key {
                UnitKey::Device(node) => remove_device(node),
                UnitKey::Disk { .. } => not_possible("no removable device above the disk"),
            },
            EjectRoute::EjectMedia | EjectRoute::DetachImage => {
                let Some(device) = volume_device(root) else {
                    return not_possible("the drive has no volume device any more");
                };
                if self.route == EjectRoute::EjectMedia {
                    eject_media(&device)
                } else {
                    detach_image(root, &device, self.locks_for_writing)
                }
            }
        }
    }

    fn holders(&self) -> HolderScan {
        let mounts = self
            .unit
            .iter()
            .map(|(_, root)| crate::volumes::os_mount_path(root).to_path_buf())
            .collect();
        // The flight runs on the blocking pool, or on a thread of its own past a timeout, so
        // waiting here holds up no async work.
        tauri::async_runtime::block_on(holders::scan(mounts, HOLDER_BUDGET))
    }

    fn take_back(&self) {
        for (volume_id, root) in &self.unit {
            crate::volume_lifecycle::take_back_after_eject(volume_id.as_str(), root);
        }
    }

    fn is_listed(&self, volume_id: &str) -> bool {
        self.unit
            .iter()
            .find(|(id, _)| id.as_str() == volume_id)
            .is_some_and(|(_, root)| super::super::is_still_mounted(root))
    }
}

fn not_possible(detail: impl Into<String>) -> RequestAnswer {
    RequestAnswer::NotPossible { detail: detail.into() }
}

// ── RemoveDevice ──────────────────────────────────────────────────────

/// Asks Windows to remove the device at `node` (the unit's removable ancestor,
/// `crates/cmdr-volumes/src/discovery/platform/windows/device_tree.rs`).
fn remove_device(node: u32) -> RequestAnswer {
    let mut veto_type = 0;
    let mut veto_name = [0u16; MAX_PATH as usize];
    // SAFETY: `node` is a device node the configuration manager gave for a device still present;
    // the veto outputs are valid for the call, the name holding `MAX_PATH` units as the docs ask.
    let configret = unsafe { CM_Request_Device_EjectW(node, &mut veto_type, veto_name.as_mut_ptr(), MAX_PATH, 0) };
    let name = from_wide(&veto_name);
    let detail = format!("CONFIGRET {configret}, veto type {veto_type} {name}");
    match request_verdict(configret, veto_type) {
        RequestVerdict::Ejected => RequestAnswer::Ejected,
        RequestVerdict::Vetoed => RequestAnswer::Vetoed { detail },
        RequestVerdict::NeedsRights => RequestAnswer::NeedsRights { detail },
        RequestVerdict::NotPossible => not_possible(detail),
    }
}

// ── EjectMedia and DetachImage ────────────────────────────────────────

/// A volume Cmdr locked: nobody holds a file there, and nobody opens one until the handle closes.
struct Locked(OwnedHandle);

/// A volume Cmdr locked and dismounted: nothing reads it until the handle closes.
struct Dismounted(OwnedHandle);

/// Opens the volume and locks it, retrying a transient holder. A refused lock is a holder's veto:
/// ❌ never forced.
fn lock(device: &[u16], access: u32) -> Result<Locked, RequestAnswer> {
    let volume = open_volume(device, access).map_err(|code| match code {
        // The open asks no holder anything: a denial is about rights (a fixed volume opened for
        // writing needs an administrator), ❌ never a veto.
        ERROR_ACCESS_DENIED => RequestAnswer::NeedsRights {
            detail: format!("opening the volume for its lock was denied (error {code})"),
        },
        _ => not_possible(format!("couldn't open the volume (error {code})")),
    })?;
    let mut pauses = super::super::unmount_tool::REFUSAL_RETRY_BACKOFF.iter();
    loop {
        // SAFETY: `FSCTL_LOCK_VOLUME` takes no input and no output.
        match unsafe { ioctl::<(), ()>(&volume, FSCTL_LOCK_VOLUME, None, None) } {
            Ok(_) => return Ok(Locked(volume)),
            Err(code @ (ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)) => match pauses.next() {
                Some(pause) => std::thread::sleep(*pause),
                None => {
                    return Err(RequestAnswer::Vetoed {
                        detail: format!("the volume lock was refused (error {code}): a file there is open"),
                    });
                }
            },
            Err(code) => return Err(not_possible(format!("the volume lock wasn't possible (error {code})"))),
        }
    }
}

/// Dismounts a locked volume.
fn dismount(Locked(volume): Locked) -> Result<Dismounted, RequestAnswer> {
    // SAFETY: `FSCTL_DISMOUNT_VOLUME` takes no input and no output.
    unsafe { ioctl::<(), ()>(&volume, FSCTL_DISMOUNT_VOLUME, None, None) }
        .map_err(|code| not_possible(format!("the dismount wasn't possible (error {code})")))?;
    Ok(Dismounted(volume))
}

fn eject_media(device: &[u16]) -> RequestAnswer {
    // KB 165721 opens a CD-ROM volume for reading: a disc has nothing to write.
    let Dismounted(volume) = match lock(device, GENERIC_READ).and_then(dismount) {
        Ok(dismounted) => dismounted,
        Err(answer) => return answer,
    };
    let allow = PREVENT_MEDIA_REMOVAL {
        PreventMediaRemoval: false,
    };
    // SAFETY: `IOCTL_STORAGE_MEDIA_REMOVAL` takes a `PREVENT_MEDIA_REMOVAL`, no output.
    if let Err(code) = unsafe { ioctl::<_, ()>(&volume, IOCTL_STORAGE_MEDIA_REMOVAL, Some(&allow), None) } {
        return not_possible(format!("the drive kept its media locked (error {code})"));
    }
    // SAFETY: `IOCTL_STORAGE_EJECT_MEDIA` takes no input and no output.
    match unsafe { ioctl::<(), ()>(&volume, IOCTL_STORAGE_EJECT_MEDIA, None, None) } {
        Ok(_) => RequestAnswer::Ejected,
        Err(code) => not_possible(format!("the drive wouldn't eject its media (error {code})")),
    }
}

fn detach_image(root: &str, device: &[u16], locks_for_writing: bool) -> RequestAnswer {
    // A VHD's volume locks for writing (an administrator's right on a fixed volume); an ISO's is
    // read-only. ❌ No second try with less access: after a veto it would rerun the whole backoff,
    // and after a denial it would lock nothing a VHD's writers respect.
    let access = if locks_for_writing {
        GENERIC_READ | GENERIC_WRITE
    } else {
        GENERIC_READ
    };
    // ❗ Held until the detach returns: closed earlier, another app could reopen the volume and
    // write between the dismount and the detach.
    let locked = match lock(device, access) {
        Ok(locked) => locked,
        Err(answer) => return answer,
    };
    // ❗ Asked while the volume is still mounted, before anything is dismounted: a query that
    // names nothing leaves the drive as it was.
    let (storage_type, backing) = match backing_file(&locked.0) {
        Ok(found) => found,
        Err(why) => return not_possible(format!("Windows named no image file behind the volume: {why}")),
    };
    let Dismounted(volume) = match dismount(locked) {
        Ok(dismounted) => dismounted,
        Err(answer) => return answer,
    };
    let mut image: HANDLE = std::ptr::null_mut();
    // SAFETY: `storage_type` and `backing` (NUL-terminated) outlive the call; no parameters is
    // the documented default for a detach.
    let opened = unsafe {
        OpenVirtualDisk(
            &storage_type,
            backing.as_ptr(),
            VIRTUAL_DISK_ACCESS_DETACH,
            OPEN_VIRTUAL_DISK_FLAG_NONE,
            std::ptr::null(),
            &mut image,
        )
    };
    match opened {
        0 => {}
        ERROR_ACCESS_DENIED => {
            return RequestAnswer::NeedsRights {
                detail: format!("opening the image file for its detach was denied (error {opened})"),
            };
        }
        other => return not_possible(format!("couldn't open the image file (error {other})")),
    }
    // SAFETY: `image` is the handle `OpenVirtualDisk` just gave, owned here.
    let image = unsafe { <OwnedHandle as std::os::windows::io::FromRawHandle>::from_raw_handle(image) };
    // SAFETY: a virtual disk handle opened for detaching.
    let detached = unsafe { DetachVirtualDisk(image.as_raw_handle() as HANDLE, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
    // ❗ Both go before the Shell is asked: another open handle on the image keeps a detach from
    // succeeding, and the Shell's Eject takes its own lock on the volume.
    drop(image);
    drop(volume);
    match after_detach(detached) {
        AfterDetach::Answer(answer) => answer,
        AfterDetach::AskTheShell => {
            log::info!(target: "eject", "The image's detach needs a privilege Cmdr doesn't hold (error {detached}); asking the Shell's Eject");
            // A drive the Shell left in place is asked about holders with Cmdr's own lock, so a
            // file opened in the gap still reads as "in use"; a lock taken here closes at once.
            super::windows_shell_eject::eject(root, device, || lock(device, access).err())
        }
    }
}

/// What a `DetachVirtualDisk` return code leads to.
#[derive(Debug, PartialEq, Eq)]
enum AfterDetach {
    Answer(RequestAnswer),
    /// `ERROR_PRIVILEGE_NOT_HELD`: an unelevated process can't detach a VHD or VHDX itself
    /// (`SE_MANAGE_VOLUME_NAME`), but File Explorer's Eject can, with the same token
    /// (`windows_shell_eject.rs`).
    AskTheShell,
}

fn after_detach(code: u32) -> AfterDetach {
    AfterDetach::Answer(match code {
        0 => RequestAnswer::Ejected,
        ERROR_PRIVILEGE_NOT_HELD => return AfterDetach::AskTheShell,
        ERROR_ACCESS_DENIED => RequestAnswer::NeedsRights {
            detail: format!("the image's detach was denied (error {code})"),
        },
        ERROR_SHARING_VIOLATION => RequestAnswer::Vetoed {
            detail: format!("the image's detach was refused (error {code})"),
        },
        other => not_possible(format!("the image wouldn't detach (error {other})")),
    })
}

/// How the backing-file query asks: for what HOSTS the volume. ❗ Without
/// `GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES` Windows answers the opposite question (the images
/// stored ON the volume: none, for a VHD's own volume), which is how Cmdr's eject of a VHD said
/// "Windows named no image file" while `Get-DiskImage` named it (real-Windows check 2026-12-07).
/// learn.microsoft.com `GET_STORAGE_DEPENDENCY_FLAG`, read 2026-12-07: "if the VHD file
/// C:\file.vhd defines the virtual drive D, setting [it] will retrieve information about the C:
/// volume".
const BACKING_FILE_QUERY: GET_STORAGE_DEPENDENCY_FLAG = GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES;

/// The image file a virtual disk's volume is backed by, and its storage type. The `Err` says why
/// not, for the log and the details line.
fn backing_file(
    volume: &OwnedHandle,
) -> Result<(windows_sys::Win32::Storage::Vhd::VIRTUAL_STORAGE_TYPE, Vec<u16>), String> {
    // The structure is followed by the strings its entries point into.
    let mut buffer = vec![0u64; 512];
    let size = u32::try_from(buffer.len() * size_of::<u64>()).map_err(|_| "the query buffer is too big".to_owned())?;
    let info = buffer.as_mut_ptr().cast::<STORAGE_DEPENDENCY_INFO>();
    // SAFETY: `buffer` is 8-byte aligned and larger than a `STORAGE_DEPENDENCY_INFO`; its
    // version is set before the call reads it.
    unsafe { (*info).Version = STORAGE_DEPENDENCY_INFO_VERSION_2 };
    let mut used = 0u32;
    // SAFETY: `volume` is an open volume handle; `info` is valid for `size` bytes.
    let status = unsafe {
        GetStorageDependencyInformation(
            volume.as_raw_handle() as HANDLE,
            BACKING_FILE_QUERY,
            size,
            info,
            &mut used,
        )
    };
    if status != 0 {
        return Err(format!("the dependency query answered error {status}"));
    }
    // SAFETY: the call succeeded, so it filled the header; an entry is read only when it says
    // there is one.
    let entries = unsafe { (*info).NumberEntries };
    if entries == 0 {
        return Err("the dependency query listed no host".to_owned());
    }
    // Entry 0 is the volume's own host (the image it was attached from); a chain behind it (a
    // differencing disk's parents) follows and isn't what detaches.
    // SAFETY: entry 0 exists (above), in the version-2 layout asked for; its strings point into
    // `buffer`, which is alive.
    let entry = unsafe { (*info).Anonymous.Version2Entries[0] };
    // SAFETY: both are NUL-terminated strings inside `buffer`, or null.
    let host = unsafe { wide_at(entry.HostVolumeName) }.ok_or_else(|| "the host has no volume name".to_owned())?;
    // SAFETY: as above.
    let relative = unsafe { wide_at(entry.DependentVolumeRelativePath) }
        .ok_or_else(|| "the host names no image path".to_owned())?;
    let path = image_path(&host, &relative);
    Ok((entry.VirtualStorageType, path.encode_utf16().chain(Some(0)).collect()))
}

/// The image file's full path, from its host volume's name (`\\?\Volume{…}\`) and its path there.
fn image_path(host: &str, relative: &str) -> String {
    let mut path = host.to_owned();
    if !path.ends_with('\\') {
        path.push('\\');
    }
    path.push_str(relative.trim_start_matches('\\'));
    path
}

/// The NUL-terminated wide string at `ptr`, or `None` for null.
///
/// # Safety
///
/// `ptr` is null or points at a NUL-terminated UTF-16 string that stays alive for the call.
unsafe fn wide_at(ptr: windows_sys::core::PWSTR) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut len = 0;
    // SAFETY: the caller promises a NUL-terminated string; reading stops at its NUL.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `len` units before the NUL are readable (above).
    let units = unsafe { std::slice::from_raw_parts(ptr, len) };
    Some(std::ffi::OsString::from_wide(units).to_string_lossy().into_owned())
}

fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_fs::testing::test_volume_id;

    #[test]
    fn the_backing_file_query_asks_for_the_volumes_host() {
        // Regression anchor (real-Windows check 2026-12-07): with no flag, Windows lists the images
        // stored ON the volume, so a VHD's eject named no image file and never detached.
        assert_eq!(BACKING_FILE_QUERY, GET_STORAGE_DEPENDENCY_FLAG_HOST_VOLUMES);
    }

    /// The flight asks from the blocking pool, where a runtime is entered and a wrong wait panics.
    #[tokio::test]
    async fn the_flights_thread_can_wait_for_who_holds_the_drive() {
        let side = WindowsDriveSide {
            unit: vec![(
                test_volume_id("vol-test-stick"),
                "B:/cmdr-test-never-mounted/".to_owned(),
            )],
            route: EjectRoute::RemoveDevice,
            key: UnitKey::Device(0),
            locks_for_writing: false,
        };
        let scanned = tokio::task::spawn_blocking(move || side.holders())
            .await
            .expect("the wait doesn't panic");
        assert_eq!(scanned, HolderScan::not_scanned());
    }

    /// Real-Windows check 2026-12-08: an unelevated Cmdr's VHD and VHDX detach answered 1314 and
    /// the image stayed, while File Explorer's Eject detached it with the same token.
    #[test]
    fn a_detach_that_needs_a_privilege_asks_the_shell() {
        assert_eq!(after_detach(ERROR_PRIVILEGE_NOT_HELD), AfterDetach::AskTheShell);
        assert_eq!(after_detach(0), AfterDetach::Answer(RequestAnswer::Ejected));
        assert!(matches!(
            after_detach(ERROR_SHARING_VIOLATION),
            AfterDetach::Answer(RequestAnswer::Vetoed { .. })
        ));
        assert!(matches!(
            after_detach(ERROR_ACCESS_DENIED),
            AfterDetach::Answer(RequestAnswer::NeedsRights { .. })
        ));
        assert!(matches!(
            after_detach(87),
            AfterDetach::Answer(RequestAnswer::NotPossible { .. })
        ));
    }

    #[test]
    fn an_image_path_joins_its_host_and_its_path_there_with_one_separator() {
        let host = r"\\?\Volume{12345678-0000-0000-0000-000000000000}\";
        assert_eq!(
            image_path(host, r"\w1207\fat.vhd"),
            r"\\?\Volume{12345678-0000-0000-0000-000000000000}\w1207\fat.vhd"
        );
        assert_eq!(image_path(r"\\?\Volume{1}", "a.iso"), r"\\?\Volume{1}\a.iso");
    }

    #[test]
    fn a_mapped_drive_unmap_settles_as_done_or_a_refusal_never_as_unexpected() {
        // Regression anchor (real-Windows check 2026-12-08): ⏏ on a mapped share ran a tool that
        // "couldn't start", which settled as `Unexpected`: "Something went wrong".
        use super::super::super::unmount_tool::{Settled, settle};
        assert_eq!(unmap_outcome(0), ToolOutcome::Succeeded);
        let open_files = unmap_outcome(windows_sys::Win32::Foundation::ERROR_OPEN_FILES);
        assert!(matches!(
            settle(&open_files, UnmountVerb::Unmount, || true),
            Settled::Refused(EjectError::UnmountRefused { .. })
        ));
        // A letter that left anyway (`ERROR_NOT_CONNECTED`) is the goal met.
        let gone = unmap_outcome(windows_sys::Win32::Foundation::ERROR_NOT_CONNECTED);
        assert!(matches!(
            settle(&gone, UnmountVerb::Unmount, || false),
            Settled::AlreadyGone
        ));
    }

    /// ❗ #1905: the click named a share, and the letter is something else by the time it's
    /// taken away. The system drive stands in for "something else": every machine has it.
    #[test]
    fn a_letter_that_is_not_the_shares_is_never_taken_away() {
        let id = cmdr_fs::volume::smb_volume_id("testnas.local", 445, "public");
        let system = cmdr_fs::mount_layout::boot_volume_root();
        assert_eq!(
            settled_before_the_tool(id.as_str(), &system),
            Some(ToolOutcome::Succeeded)
        );
        assert_eq!(settled_before_the_tool(id.as_str(), "//testnas.local/public/"), None);
    }

    #[test]
    fn a_root_no_letter_maps_has_no_drive_to_unmap() {
        assert_eq!(
            crate::network::os_mount::platform::unmap_drive("//testnas.local/public/", false),
            None
        );
        assert_eq!(crate::network::os_mount::platform::unmap_drive("Z:/sub", false), None);
    }
}
