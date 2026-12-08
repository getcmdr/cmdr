//! The pure half of Windows' SMB OS mount (a mapped drive, `WNetAddConnection2W`): which letter
//! to map, how a server is spelled in a UNC path and in Credential Manager, which mapped drives
//! are a server's, and what each Win32 answer means. The Windows arm (`windows/`) makes the calls;
//! this compiles on every OS's tests too, so the rules are pinned everywhere.

use super::super::MountError;

/// The Win32 codes `WNetAddConnection2W` answers that this reads, as literals so the rules
/// compile off Windows; the Windows build pins each to `windows-sys`' constant.
pub(crate) mod code {
    pub(crate) const SUCCESS: u32 = 0;
    pub(crate) const ACCESS_DENIED: u32 = 5;
    pub(crate) const BAD_NETPATH: u32 = 53;
    pub(crate) const REM_NOT_LIST: u32 = 51;
    pub(crate) const NETNAME_DELETED: u32 = 64;
    pub(crate) const BAD_NET_NAME: u32 = 67;
    pub(crate) const ALREADY_ASSIGNED: u32 = 85;
    pub(crate) const INVALID_PASSWORD: u32 = 86;
    pub(crate) const SEM_TIMEOUT: u32 = 121;
    pub(crate) const DEVICE_ALREADY_REMEMBERED: u32 = 1202;
    pub(crate) const NO_NET_OR_BAD_PATH: u32 = 1203;
    pub(crate) const SESSION_CREDENTIAL_CONFLICT: u32 = 1219;
    pub(crate) const NO_NETWORK: u32 = 1222;
    pub(crate) const CANCELLED: u32 = 1223;
    pub(crate) const CONNECTION_REFUSED: u32 = 1225;
    pub(crate) const NETWORK_UNREACHABLE: u32 = 1231;
    pub(crate) const HOST_UNREACHABLE: u32 = 1232;
    pub(crate) const SMB_GUEST_LOGON_BLOCKED: u32 = 1272;
    pub(crate) const LOGON_FAILURE: u32 = 1326;
    pub(crate) const ACCOUNT_RESTRICTION: u32 = 1327;
    pub(crate) const PASSWORD_EXPIRED: u32 = 1330;
    pub(crate) const ACCOUNT_DISABLED: u32 = 1331;
    pub(crate) const TIMEOUT: u32 = 1460;
    pub(crate) const ACCOUNT_LOCKED_OUT: u32 = 1909;
    pub(crate) const BAD_USERNAME: u32 = 2202;
}

/// The one port Windows' SMB client dials.
pub(crate) const SMB_PORT: u16 = 445;

/// What one `WNetAddConnection2W` on one letter came back as.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConnectAnswer {
    Connected,
    /// The letter is in use, or remembered for another mapping that isn't connected now: the
    /// next free letter is tried.
    LetterTaken,
    Refused(MountError),
}

/// Who a mount asked for, for reading its answer.
pub(crate) struct ConnectAttempt<'a> {
    pub(crate) server: &'a str,
    pub(crate) share: &'a str,
    /// `None` for a mount that offered no account (Windows then signs in with what Credential
    /// Manager saved for the server, else as the signed-in Windows user, else as a guest).
    pub(crate) username: Option<&'a str>,
}

/// Reads `code`, by number, ❌ never by its message text.
pub(crate) fn read_connect_code(code: u32, attempt: &ConnectAttempt<'_>) -> ConnectAnswer {
    let server = attempt.server.to_string();
    let share = attempt.share.to_string();
    let refused = match code {
        code::SUCCESS => return ConnectAnswer::Connected,
        code::ALREADY_ASSIGNED | code::DEVICE_ALREADY_REMEMBERED => return ConnectAnswer::LetterTaken,
        code::BAD_NET_NAME => MountError::ShareNotFound { server, share },
        code::BAD_NETPATH
        | code::REM_NOT_LIST
        | code::NETNAME_DELETED
        | code::NO_NET_OR_BAD_PATH
        | code::NO_NETWORK
        | code::CONNECTION_REFUSED
        | code::NETWORK_UNREACHABLE
        | code::HOST_UNREACHABLE => MountError::HostUnreachable { server },
        code::SEM_TIMEOUT | code::TIMEOUT => MountError::Timeout { server },
        // Windows turns guests away by default (`AllowInsecureGuestAuth` off): a sign-in opens it.
        code::SMB_GUEST_LOGON_BLOCKED => MountError::AuthRequired { server, share },
        code::SESSION_CREDENTIAL_CONFLICT => MountError::SignedInAsAnother { server },
        code::CANCELLED => MountError::Cancelled { share },
        // The sign-in reached the share, which doesn't let this account in.
        code::ACCESS_DENIED => match attempt.username {
            Some(username) => MountError::PermissionDenied {
                server,
                share,
                username: username.to_string(),
            },
            None => MountError::AuthRequired { server, share },
        },
        // A guest's `AuthFailed` reads as the sign-in it wants (`share_access::refusal_for_identity`).
        code::LOGON_FAILURE
        | code::INVALID_PASSWORD
        | code::BAD_USERNAME
        | code::ACCOUNT_RESTRICTION
        | code::PASSWORD_EXPIRED
        | code::ACCOUNT_DISABLED
        | code::ACCOUNT_LOCKED_OUT => MountError::AuthFailed { server },
        other => MountError::Unexpected {
            server,
            share,
            detail: format!("WNetAddConnection2W answered Win32 error {other}"),
        },
    };
    ConnectAnswer::Refused(refused)
}

/// The letters a new mapping tries, in order: every one `GetLogicalDrives` (`in_use`, bit 0 is
/// `A:`) doesn't list, from `Z:` down to `D:`, the way Explorer's "Map network drive" and
/// `net use *` pick. `A:` to `C:` stay out: floppy letters and the usual system drive.
pub(crate) fn letters_to_try(in_use: u32) -> Vec<char> {
    (b'D'..=b'Z')
        .rev()
        .filter(|letter| in_use & (1 << (letter - b'A')) == 0)
        .map(char::from)
        .collect()
}

/// The app root of the drive `letter` maps: `Z:/`, the mount path a mapping answers and the
/// root the drive table and the direct `SmbVolume` on top of it share, so the pane's path
/// (`Z:/sub`) is one the volume reads as its own.
pub(crate) fn drive_root(letter: char) -> String {
    format!("{letter}:/")
}

/// The host as a UNC path spells it: an IPv6 literal becomes its `ipv6-literal.net` name
/// (`fe80::1%4` is `fe80--1s4.ipv6-literal.net`), since a UNC path can't carry its colons.
pub(crate) fn unc_host(host: &str) -> String {
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    if bare.contains(':') {
        format!("{}.ipv6-literal.net", bare.replace(':', "-").replace('%', "s"))
    } else {
        bare.to_string()
    }
}

/// `\\host\share`, what a mapping connects to.
pub(crate) fn unc_root(host: &str, share: &str) -> String {
    format!(r"\\{}\{}", unc_host(host), share)
}

/// The Credential Manager target Windows keys a server's saved SMB sign-in by: the host as the
/// UNC path names it (what `cmdkey /add:<host>` and Explorer's "Remember my credentials" write).
/// `server` is any of Cmdr's spellings (`host`, `host:port`, `[v6]:port`); `None` off port 445,
/// which Windows' SMB client never dials, so nothing of Windows' could use it.
pub(crate) fn credential_target(server: &str) -> Option<String> {
    let named = crate::network::server_identity::SmbServer::from_name(server.trim());
    if named.port() != SMB_PORT || named.host().is_empty() {
        return None;
    }
    Some(unc_host(named.host().trim_end_matches('.')))
}

/// A drive letter mapped to a whole share.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MappedShare {
    /// Its app root, `Z:/`.
    pub(crate) root: String,
    pub(crate) host: String,
    pub(crate) share: String,
}

impl MappedShare {
    /// `Z:`, what `WNetCancelConnection2W` takes.
    pub(crate) fn device(&self) -> String {
        self.root.trim_end_matches('/').to_string()
    }
}

/// The drive letters mapped to a whole share, from the volume table's `(root, source, fs type)`
/// rows (`volumes::mount_rows`: a share's source is `//server/share/`). A share's UNC alias row
/// and a drive mapped to a folder below a share aren't letters of a whole share, so neither is
/// listed.
pub(crate) fn mapped_shares(rows: &[(String, String, String)], is_smb: impl Fn(&str) -> bool) -> Vec<MappedShare> {
    rows.iter()
        .filter(|(root, _, fs_type)| is_smb(fs_type) && is_letter_root(root))
        .filter_map(|(root, source, _)| {
            let rest = source.strip_prefix("//")?;
            let mut parts = rest.trim_end_matches('/').split('/');
            let host = parts.next().filter(|h| !h.is_empty())?;
            let share = parts.next().filter(|s| !s.is_empty())?;
            if parts.next().is_some() {
                return None;
            }
            Some(MappedShare {
                root: root.clone(),
                host: host.to_string(),
                share: share.to_string(),
            })
        })
        .collect()
}

/// Whether two share names are one share to Windows' SMB client: folded like the server does
/// (case-insensitive, NFC).
pub(crate) fn same_share(a: &str, b: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let fold = |s: &str| s.nfc().collect::<String>().to_lowercase();
    fold(a) == fold(b)
}

/// `Z:` for the drive root `Z:/`, what `WNetCancelConnection2W` takes; `None` for any other
/// root (a UNC share, a folder), which no letter maps.
pub(crate) fn drive_device(root: &str) -> Option<String> {
    is_letter_root(root).then(|| root.trim_end_matches('/').to_string())
}

fn is_letter_root(root: &str) -> bool {
    let bytes = root.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..] == b":/"
}

#[cfg(test)]
#[path = "wnet_rules_test.rs"]
mod tests;
