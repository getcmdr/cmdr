//! The Win32 calls behind a mapped drive: `WNetAddConnection2W` to map one, and
//! `WNetCancelConnection2W` to take one away. The rules for reading them are
//! `super::super::wnet_rules`.

use windows_sys::Win32::NetworkManagement::WNet::{
    NETRESOURCEW, RESOURCETYPE_DISK, WNetAddConnection2W, WNetCancelConnection2W,
};
use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;

use super::super::wnet_rules::code;

// The rules read codes as literals so they compile off Windows; these keep them honest.
const _: () = {
    use windows_sys::Win32::Foundation as f;
    assert!(code::ACCESS_DENIED == f::ERROR_ACCESS_DENIED);
    assert!(code::BAD_NETPATH == f::ERROR_BAD_NETPATH);
    assert!(code::REM_NOT_LIST == f::ERROR_REM_NOT_LIST);
    assert!(code::NETNAME_DELETED == f::ERROR_NETNAME_DELETED);
    assert!(code::BAD_NET_NAME == f::ERROR_BAD_NET_NAME);
    assert!(code::ALREADY_ASSIGNED == f::ERROR_ALREADY_ASSIGNED);
    assert!(code::INVALID_PASSWORD == f::ERROR_INVALID_PASSWORD);
    assert!(code::SEM_TIMEOUT == f::ERROR_SEM_TIMEOUT);
    assert!(code::DEVICE_ALREADY_REMEMBERED == f::ERROR_DEVICE_ALREADY_REMEMBERED);
    assert!(code::NO_NET_OR_BAD_PATH == f::ERROR_NO_NET_OR_BAD_PATH);
    assert!(code::SESSION_CREDENTIAL_CONFLICT == f::ERROR_SESSION_CREDENTIAL_CONFLICT);
    assert!(code::NO_NETWORK == f::ERROR_NO_NETWORK);
    assert!(code::CANCELLED == f::ERROR_CANCELLED);
    assert!(code::CONNECTION_REFUSED == f::ERROR_CONNECTION_REFUSED);
    assert!(code::NETWORK_UNREACHABLE == f::ERROR_NETWORK_UNREACHABLE);
    assert!(code::HOST_UNREACHABLE == f::ERROR_HOST_UNREACHABLE);
    assert!(code::SMB_GUEST_LOGON_BLOCKED == f::ERROR_SMB_GUEST_LOGON_BLOCKED);
    assert!(code::LOGON_FAILURE == f::ERROR_LOGON_FAILURE);
    assert!(code::ACCOUNT_RESTRICTION == f::ERROR_ACCOUNT_RESTRICTION);
    assert!(code::PASSWORD_EXPIRED == f::ERROR_PASSWORD_EXPIRED);
    assert!(code::ACCOUNT_DISABLED == f::ERROR_ACCOUNT_DISABLED);
    assert!(code::TIMEOUT == f::ERROR_TIMEOUT);
    assert!(code::ACCOUNT_LOCKED_OUT == f::ERROR_ACCOUNT_LOCKED_OUT);
    assert!(code::BAD_USERNAME == f::ERROR_BAD_USERNAME);
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The letters `GetLogicalDrives` lists, bit 0 for `A:`.
pub(super) fn letters_in_use() -> u32 {
    // SAFETY: no arguments; answers a bitmask (0 on failure, which reads as "none in use", and
    // a taken letter then answers `ERROR_ALREADY_ASSIGNED`, which moves on to the next).
    unsafe { GetLogicalDrives() }
}

/// Maps `device` (`Z:`) to `remote` (`\\host\share`), answering the Win32 code.
///
/// Flags `0`: not remembered for the next sign-in (Explorer's "Reconnect at sign-in" off, the
/// lifetime of a macOS mount) and ❌ never `CONNECT_INTERACTIVE`, so Windows shows no dialog of
/// its own; a refusal comes back as a code Cmdr words. No account means Windows signs in with
/// what Credential Manager saved for the host, else as the signed-in user, else as a guest.
pub(super) fn add_connection(device: &str, remote: &str, username: Option<&str>, password: Option<&str>) -> u32 {
    let mut local_w = wide(device);
    let mut remote_w = wide(remote);
    let username_w = username.map(wide);
    let mut password_w = password.map(wide);
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpLocalName: local_w.as_mut_ptr(),
        lpRemoteName: remote_w.as_mut_ptr(),
        ..Default::default()
    };
    let as_ptr = |w: &Option<Vec<u16>>| w.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
    // SAFETY: `resource` points at NUL-terminated `local_w` and `remote_w`; the password and
    // username are NULL or NUL-terminated buffers. All outlive this blocking call, which copies
    // what it keeps.
    let answer = unsafe { WNetAddConnection2W(&resource, as_ptr(&password_w), as_ptr(&username_w), 0) };
    if let Some(password) = password_w.as_mut() {
        password.fill(0);
    }
    answer
}

/// Takes `device` (`Z:`) away. Unforced, open files keep it (`ERROR_OPEN_FILES`), the answer
/// an unmount with files in use gets on every OS; `force` closes them, as a force unmount does.
/// Flags `0` leave a mapping Explorer remembers for the next sign-in remembered.
pub(super) fn cancel_connection(device: &str, force: bool) -> u32 {
    let device_w = wide(device);
    // SAFETY: `device_w` is NUL-terminated and alive for the call.
    unsafe { WNetCancelConnection2W(device_w.as_ptr(), 0, i32::from(force)) }
}
