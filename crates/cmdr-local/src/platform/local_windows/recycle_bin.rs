//! Whether a Windows drive keeps a Recycle Bin: the ONE answer the volume's `has_trash`, the
//! volume list's `supports_trash`, and the Recycle Bin arm's refusal all read
//! (`cmdr-operations`' `delete/trash/platform/windows/bin.rs`), so the three can't disagree
//! (#1332).
//!
//! A drive keeps one when it's a fixed disk Windows names a volume for (a `subst` letter has
//! none, and the Shell deletes through it for good) and neither Explorer's per-drive "Don't
//! move files to the Recycle Bin" (`NukeOnDelete`) nor the `NoRecycleFiles` policy turned it
//! off. Read live each time: a few calls and registry reads, no disk I/O, so a setting the user
//! changes counts at the next question. What a bin takes, its size limit, is per item:
//! [`DriveBin::limit_bytes`]. Whether its folders on the disk still work: [`DriveBin::opens`].
//! ❗ A public module of a capped crate (`DETAILS.md` § "The public surface is capped"): its two
//! items are all a caller gets.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPath;
use cmdr_fs::disk as fs;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, GetDiskFreeSpaceExW,
    GetDriveTypeW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `GetDriveTypeW`'s `DRIVE_FIXED` (`WindowsProgramming`'s constant, a feature this crate
/// doesn't otherwise need).
const DRIVE_FIXED: u32 = 3;

/// The Recycle Bin of one drive, found by [`drive_bin`].
pub struct DriveBin {
    /// The volume root (`C:\`), NUL-terminated in a longer buffer.
    root: Vec<u16>,
    /// Explorer's per-drive bin settings key.
    settings: String,
}

/// Whether the drive holding the app path `path` (`C:/x`) keeps a Recycle Bin: what the
/// volume's `has_trash` asks.
pub(crate) fn has_recycle_bin_at(path: &AppPath) -> bool {
    bin_of(path.wire().encode_utf16()).is_some()
}

/// The Recycle Bin of the drive holding `path`, a plain Win32 path in either spelling (`C:\x`
/// or `C:/x`, `\\server\share\x`; ❌ not the verbatim `\\?\` form), or `None`
/// when no bin would keep anything there: not a fixed disk, a drive Windows names no volume for
/// (a `subst` letter), a bin turned off, or a path Windows can't place on a volume at all.
pub fn drive_bin(path: &Path) -> Option<DriveBin> {
    bin_of(path.as_os_str().encode_wide())
}

fn bin_of(path: impl Iterator<Item = u16>) -> Option<DriveBin> {
    let root = volume_root(path)?;
    // SAFETY: `root` is the NUL-terminated root `GetVolumePathNameW` wrote.
    if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_FIXED {
        return None;
    }
    let guid = volume_guid(&root)?;
    let settings = format!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\BitBucket\Volume\{guid}");
    if dword(HKEY_CURRENT_USER, &settings, "NukeOnDelete") == Some(1) || policies("NoRecycleFiles").any(|off| off == 1)
    {
        return None;
    }
    Some(DriveBin { root, settings })
}

impl DriveBin {
    /// The bin's size limit ([`strictest_limit`]), or `None` when the drive's size can't be read.
    pub fn limit_bytes(&self) -> Option<u64> {
        let total = drive_bytes(&self.root)?;
        let max_capacity = dword(HKEY_CURRENT_USER, &self.settings, "MaxCapacity");
        Some(strictest_limit(total, max_capacity, policies("RecycleBinSize")))
    }

    /// Whether this person can put items in the bin, as far as its folders say: `false` only for
    /// one that's damaged on the disk, where Windows asks a question of its own instead of
    /// answering ([`folders_open`]). A little disk I/O.
    pub fn opens(&self) -> bool {
        user_sid().is_none_or(|sid| folders_open(&self.folder(), &sid))
    }

    /// The bin's own folder, `<drive>\$RECYCLE.BIN`, whether it's there or not.
    fn folder(&self) -> PathBuf {
        let end = self.root.iter().position(|&unit| unit == 0).unwrap_or(self.root.len());
        // allowed-std-join: the Recycle Bin's native folder
        PathBuf::from(OsString::from_wide(&self.root[..end])).join("$RECYCLE.BIN")
    }
}

/// What a folder of the bin answers when it's opened to put something in it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BinFolder {
    Opens,
    Missing,
    /// A file in its place, or a folder this person has no right to use.
    Broken,
    /// Any other answer. ❌ Never read as broken: the item would stay though the bin works.
    Unclear,
}

/// Whether `bin` (`<drive>\$RECYCLE.BIN`) can take items from the person with `sid`: through
/// their own folder in it, or where that isn't made yet, by making it. Nothing is written: each
/// folder is opened with the rights a recycle needs.
fn folders_open(bin: &Path, sid: &str) -> bool {
    // allowed-std-join: the Recycle Bin's native folder
    let own = bin.join(sid);
    let answer = match open_bin_folder(&own, FILE_LIST_DIRECTORY | FILE_ADD_FILE | FILE_ADD_SUBDIRECTORY) {
        BinFolder::Missing => open_bin_folder(bin, FILE_ADD_SUBDIRECTORY),
        answer => answer,
    };
    answer != BinFolder::Broken
}

fn open_bin_folder(folder: &Path, rights: u32) -> BinFolder {
    let opened = fs::OpenOptions::new()
        .access_mode(rights)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .and_then(|handle| handle.metadata());
    match opened {
        Ok(meta) if meta.is_dir() => BinFolder::Opens,
        Ok(_) => BinFolder::Broken,
        Err(e) => match e.kind() {
            ErrorKind::NotFound => BinFolder::Missing,
            ErrorKind::PermissionDenied => BinFolder::Broken,
            _ => BinFolder::Unclear,
        },
    }
}

/// The SID of the person this process runs as (`S-1-5-21-…`), which names their folder in every
/// drive's bin.
fn user_sid() -> Option<String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing, and `token` outlives the call.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    // A `TOKEN_USER` and the SID it points at (68 bytes at most), aligned for its pointer.
    let mut buffer = [0u64; 32];
    let mut written = 0u32;
    // SAFETY: `buffer` holds the byte length it's passed with, and `token` is the one opened above,
    // closed right after its only use.
    let read = unsafe {
        let read = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            u32::try_from(size_of_val(&buffer)).ok()?,
            &mut written,
        );
        CloseHandle(token);
        read
    };
    if read == 0 {
        return None;
    }
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: the call above filled `buffer` with a `TOKEN_USER` whose SID lies in `buffer` too.
    // The string it makes is NUL-terminated and ours to free, once it's copied.
    unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return None;
        }
        let len = (0..).take_while(|&at| *text.add(at) != 0).count();
        let sid = String::from_utf16(std::slice::from_raw_parts(text, len)).ok();
        LocalFree(text.cast());
        sid
    }
}

/// The smallest limit set on the bin of a drive of `total` bytes: Explorer's per-drive
/// `MaxCapacity` (MB) and each policy's percentage of the drive. With none written yet, 5% of the
/// drive, at or below what Windows starts a drive's bin at.
fn strictest_limit(total: u64, max_capacity: Option<u32>, percents: impl Iterator<Item = u32>) -> u64 {
    const MIB: u64 = 1 << 20;
    percents
        .map(|percent| total / 100 * u64::from(percent.min(100)))
        .chain(max_capacity.map(|mb| u64::from(mb) * MIB))
        .min()
        .unwrap_or(total / 20)
}

/// The NUL-terminated root of the volume holding the path spelled `path` (`C:\`,
/// `\\server\share\`).
fn volume_root(path: impl Iterator<Item = u16>) -> Option<Vec<u16>> {
    // The app spelling's `/` as `\`, so a share's `//server/share/` reads as the UNC root too.
    let wide: Vec<u16> = path
        .map(|unit| {
            if unit == u16::from(b'/') {
                u16::from(b'\\')
            } else {
                unit
            }
        })
        .chain(Some(0))
        .collect();
    // The volume root is never longer than the path itself (plus its trailing `\`).
    let mut root = vec![0u16; wide.len().max(261) + 1];
    let root_len = u32::try_from(root.len()).ok()?;
    // SAFETY: `wide` is NUL-terminated and `root` holds `root_len` units.
    if unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root_len) } == 0 {
        return None;
    }
    Some(root)
}

/// A Recycle Bin policy (`NoRecycleFiles`, `RecycleBinSize`) wherever it's set: the user's value,
/// the machine's, or both. ❗ Callers take the strictest: where the two differ Windows goes by the
/// machine's, and a looser reading would let the Shell delete a file for good.
fn policies(value: &str) -> impl Iterator<Item = u32> {
    const POLICIES: &str = r"Software\Microsoft\Windows\CurrentVersion\Policies\Explorer";
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
        .into_iter()
        .filter_map(move |hive| dword(hive, POLICIES, value))
}

/// The `{GUID}` of the volume at `root`, as the bin's settings key names it.
fn volume_guid(root: &[u16]) -> Option<String> {
    let mut name = [0u16; 64];
    let name_len = u32::try_from(name.len()).ok()?;
    // SAFETY: `root` is NUL-terminated (it ends in `\`, as the call wants) and `name` holds
    // `name_len` units.
    if unsafe { GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name_len) } == 0 {
        return None;
    }
    let end = name.iter().position(|&unit| unit == 0)?;
    // `\\?\Volume{7ee27290-…}\`
    let text = String::from_utf16(&name[..end]).ok()?;
    let start = text.find('{')?;
    let close = text.find('}')?;
    (start < close).then(|| text[start..=close].to_string())
}

/// The drive's size in bytes.
fn drive_bytes(root: &[u16]) -> Option<u64> {
    let mut total = 0u64;
    // SAFETY: `root` is NUL-terminated; the two out pointers we don't want are null, which
    // the call allows, and `total` outlives it.
    let ok = unsafe { GetDiskFreeSpaceExW(root.as_ptr(), std::ptr::null_mut(), &mut total, std::ptr::null_mut()) };
    (ok != 0 && total > 0).then_some(total)
}

/// A `REG_DWORD` value, or `None` when it isn't there.
fn dword(hive: HKEY, key: &str, value: &str) -> Option<u32> {
    let key: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut data = 0u32;
    let mut size = u32::try_from(size_of::<u32>()).ok()?;
    // SAFETY: both names are NUL-terminated; `data` holds `size` bytes, and the type out
    // pointer we don't want is null, which the call allows.
    let status = unsafe {
        RegGetValueW(
            hive,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &mut size,
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

#[cfg(test)]
#[path = "recycle_bin_test.rs"]
mod tests;
