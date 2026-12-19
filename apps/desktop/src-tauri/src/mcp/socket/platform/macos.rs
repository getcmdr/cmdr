//! macOS: the peer's audit token (`LOCAL_PEERTOKEN`), pinned at accept and compared after every
//! read; its code signature, checked against our own `cmdr`'s requirement; and, when it's `cmdr`,
//! its parent's signature, which decides the level.
//!
//! The token isn't a snapshot: reading it later reads the CURRENT process, so an ad hoc client
//! that sends and then `exec`s a signed binary would pass a late check. A token pinned at accept
//! and looked up after the `exec` resolves to nothing (`-67065`), and the pid version inside it
//! changes, which is what [`TokenPin`] compares (verified on macOS 27.2.1, the spike's race run,
//! 2026-12-19: `socket-peer-identity-macos.md` § The exec race).

use std::ffi::c_void;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::Arc;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecRequirement};

use tauri::{AppHandle, Runtime};
use tokio_util::sync::CancellationToken;

use crate::mcp::socket::peer::{AgentLabel, PeerIdentity, PeerPin};
use crate::mcp::socket::platform::signing::{SigningFacts, level_from};

pub(crate) use super::unix::{Bound, bind, socket_file};

pub(crate) async fn serve<R: Runtime + 'static>(app: AppHandle<R>, bound: Bound, stop: CancellationToken) {
    super::unix::serve(app, bound, stop, identify).await;
}

/// What our own `cmdr` is signed as: the Developer ID identity and the identifier the release
/// workflow signs `Contents/Helpers/cmdr` with (`.github/workflows/release-pipeline.yml`, "Sign
/// the cmdr command"). A dev build's `cmdr` is ad hoc, so there it never matches; that only
/// changes what's recorded.
const CMDR_REQUIREMENT: &str = concat!(
    "identifier \"com.veszelovszki.cmdr.cli\" and anchor apple generic and ",
    "certificate leaf[subject.OU] = \"83H6YAQMNP\""
);

/// A signature chaining to Apple's root: Developer ID, the Mac App Store, and Apple's own.
const TRUSTED_REQUIREMENT: &str = "anchor apple generic";

/// `kSecCodeSignatureRuntime`: the hardened runtime.
const HARDENED_RUNTIME: u32 = 0x10000;

/// Entitlements that let same-user code into a process, so its identity carries no weight.
const WEAK_ENTITLEMENTS: [&str; 3] = [
    "com.apple.security.get-task-allow",
    "com.apple.security.cs.allow-dyld-environment-variables",
    "com.apple.security.cs.disable-library-validation",
];

/// `kSecCSSigningInformation | kSecCSRequirementInformation | kSecCSDynamicInformation`.
const SIGNING_INFO_FLAGS: u32 = (1 << 1) | (1 << 2) | (1 << 3);

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoTeamIdentifier: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    fn SecCodeCopySigningInformation(code: *const c_void, flags: u32, information: *mut CFDictionaryRef)
    -> libc::c_int;
}

/// An audit token: eight 32-bit words. Word 5 is the pid, word 7 the pid version.
type AuditToken = [u32; 8];

/// The connection's peer, worked out once. `None` when the kernel won't say who it is: the
/// caller closes the connection (fail closed).
fn identify(stream: &tokio::net::UnixStream) -> Option<(PeerIdentity, Arc<dyn PeerPin>)> {
    let fd = stream.as_raw_fd();
    let token = peer_token(fd)?;
    // SAFETY: `fd` is the stream's live socket; `dup` returns a new descriptor we own, or -1.
    let pinned = unsafe { libc::dup(fd) };
    if pinned < 0 {
        return None;
    }
    // SAFETY: `pinned` is a fresh descriptor nothing else owns.
    let pinned = unsafe { OwnedFd::from_raw_fd(pinned) };
    let pin = Arc::new(TokenPin { fd: pinned, token });
    Some((identity_for(&token), pin))
}

/// Compares the peer's audit token with the one pinned at accept, every byte.
struct TokenPin {
    fd: OwnedFd,
    token: AuditToken,
}

impl PeerPin for TokenPin {
    fn still_the_same(&self) -> bool {
        peer_token(self.fd.as_raw_fd()) == Some(self.token)
    }
}

fn peer_token(fd: RawFd) -> Option<AuditToken> {
    let mut token: AuditToken = [0; 8];
    let mut len = libc::socklen_t::try_from(size_of::<AuditToken>()).ok()?;
    // SAFETY: `token` is writable for `len` bytes, and `len` is a valid in/out pointer.
    let got = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast::<c_void>(),
            &raw mut len,
        )
    };
    (got == 0 && usize::try_from(len).ok() == Some(size_of::<AuditToken>())).then_some(token)
}

fn identity_for(token: &AuditToken) -> PeerIdentity {
    let Some(peer) = code_for_token(token) else {
        return PeerIdentity::unknown();
    };
    let peer_is_cmdr = satisfies(&peer, CMDR_REQUIREMENT);
    let Ok(peer_pid) = libc::pid_t::try_from(token[5]) else {
        return PeerIdentity::unknown();
    };
    let (agent_pid, agent) = if peer_is_cmdr {
        match parent_code(peer_pid) {
            Some(parent) => parent,
            None => {
                return PeerIdentity {
                    peer_is_cmdr,
                    ..PeerIdentity::unknown()
                };
            }
        }
    } else {
        (peer_pid, peer)
    };
    let launched_as_an_app = parent_pid(agent_pid) == Some(1);
    let info = signing_info(&agent);
    let facts = SigningFacts {
        trusted_signature: satisfies(&agent, TRUSTED_REQUIREMENT),
        named_publisher: info.team.is_some(),
        resists_injection: info.hardened_runtime && !info.weak_entitlement,
        launched_as_an_app,
    };
    PeerIdentity {
        peer_is_cmdr,
        level: level_from(facts),
        agent: AgentLabel {
            path: path_of(&agent),
            identifier: info.identifier,
            signer: info.team,
        },
    }
}

/// `cmdr`'s parent and its code, confirmed race-free: the parent link by unique ids (which never
/// repeat), the code by pid, then the unique id again, so a pid reused in between is caught. An
/// `exec` in the parent keeps its pid and unique id; no API closes that, which is why the level is
/// a label (`socket-peer-identity-macos.md` § The parent can be swapped).
fn parent_code(child: libc::pid_t) -> Option<(libc::pid_t, SecCode)> {
    let parent = parent_pid(child)?;
    let before = unique_ids(parent)?;
    if unique_ids(child)?.parent != before.own {
        return None;
    }
    let code = code_for_pid(parent)?;
    (unique_ids(parent)?.own == before.own).then_some((parent, code))
}

fn code_for_token(token: &AuditToken) -> Option<SecCode> {
    let bytes: Vec<u8> = token.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let data = CFData::from_buffer(&bytes);
    let mut attributes = GuestAttributes::new();
    attributes.set_audit_token(data.as_concrete_TypeRef());
    SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()
}

fn code_for_pid(pid: libc::pid_t) -> Option<SecCode> {
    let mut attributes = GuestAttributes::new();
    attributes.set_pid(pid);
    SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()
}

fn satisfies(code: &SecCode, requirement: &str) -> bool {
    requirement
        .parse::<SecRequirement>()
        .is_ok_and(|requirement| code.check_validity(Flags::NONE, &requirement).is_ok())
}

fn path_of(code: &SecCode) -> Option<PathBuf> {
    code.path(Flags::NONE).ok()?.to_path()
}

#[derive(Debug, Default)]
struct SigningInfo {
    identifier: Option<String>,
    team: Option<String>,
    hardened_runtime: bool,
    weak_entitlement: bool,
}

fn signing_info(code: &SecCode) -> SigningInfo {
    let mut raw: CFDictionaryRef = std::ptr::null();
    // SAFETY: `code` is a live SecCode, `raw` a valid out pointer; on success we own the dictionary.
    let status = unsafe {
        SecCodeCopySigningInformation(
            code.as_concrete_TypeRef().cast_const().cast(),
            SIGNING_INFO_FLAGS,
            &raw mut raw,
        )
    };
    if status != 0 || raw.is_null() {
        return SigningInfo::default();
    }
    // SAFETY: the copy above returned a dictionary we own (the create rule).
    let info: CFDictionary<CFString, CFType> = unsafe { CFDictionary::wrap_under_create_rule(raw) };
    // SAFETY: the `kSecCodeInfo*` keys are immutable framework constants.
    let key = |name: CFStringRef| unsafe { CFString::wrap_under_get_rule(name) };
    let text = |name: CFStringRef| {
        info.find(key(name))
            .and_then(|value| value.downcast::<CFString>())
            .map(|value| value.to_string())
    };
    // SAFETY: as above.
    let flags = info
        .find(key(unsafe { kSecCodeInfoFlags }))
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|value| value.to_i64())
        .unwrap_or(0);
    // SAFETY: as above.
    let entitlements = info
        .find(key(unsafe { kSecCodeInfoEntitlementsDict }))
        .and_then(|value| value.downcast::<CFDictionary>());
    let weak_entitlement = entitlements.is_some_and(|entitlements| {
        WEAK_ENTITLEMENTS
            .iter()
            .any(|name| entitlements.contains_key(&CFString::new(name).as_CFTypeRef().cast()))
    });
    SigningInfo {
        // SAFETY: as above.
        identifier: text(unsafe { kSecCodeInfoIdentifier }),
        // SAFETY: as above.
        team: text(unsafe { kSecCodeInfoTeamIdentifier }),
        hardened_runtime: flags & i64::from(HARDENED_RUNTIME) != 0,
        weak_entitlement,
    }
}

/// `PROC_PIDUNIQIDENTIFIERINFO` (`sys/proc_info.h`), which `libc` doesn't carry.
const PROC_PIDUNIQIDENTIFIERINFO: libc::c_int = 17;

#[repr(C)]
#[derive(Default)]
struct ProcUniqIdentifierInfo {
    p_uuid: [u8; 16],
    p_uniqueid: u64,
    p_puniqueid: u64,
    p_idversion: i32,
    p_orig_ppidversion: i32,
    p_reserve2: u64,
    p_reserve3: u64,
}

struct UniqueIds {
    own: u64,
    parent: u64,
}

fn unique_ids(pid: libc::pid_t) -> Option<UniqueIds> {
    let mut info = ProcUniqIdentifierInfo::default();
    let size = libc::c_int::try_from(size_of::<ProcUniqIdentifierInfo>()).ok()?;
    // SAFETY: `info` is writable for `size` bytes, the size this flavor fills.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            PROC_PIDUNIQIDENTIFIERINFO,
            0,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    (got == size).then_some(UniqueIds {
        own: info.p_uniqueid,
        parent: info.p_puniqueid,
    })
}

fn parent_pid(pid: libc::pid_t) -> Option<libc::pid_t> {
    // SAFETY: a plain C struct of integers and byte arrays, valid when zeroed.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: `info` is writable for `size` bytes, the size this flavor fills.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast::<c_void>(), size) };
    (got == size)
        .then(|| libc::pid_t::try_from(info.pbi_ppid).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::socket::peer::IdentityLevel;
    use tokio::net::UnixStream;

    /// Both ends in this test process: the pin holds while nothing changes, and the identity reads
    /// this test binary, which is ad hoc or unsigned, so it's no `cmdr` and no app.
    #[tokio::test]
    async fn a_peer_in_this_process_is_pinned_and_reads_as_no_cmdr() {
        let (server, _client) = UnixStream::pair().expect("pair");
        let (identity, pin) = identify(&server).expect("the kernel names the peer");
        assert!(pin.still_the_same());
        assert!(!identity.peer_is_cmdr);
        assert_ne!(identity.level, IdentityLevel::App);
        assert!(identity.agent.path.is_some(), "{identity:?}");
    }

    #[test]
    fn this_process_links_to_its_parent_by_unique_id() {
        // SAFETY: plain calls with no arguments.
        let (me, parent) = unsafe { (libc::getpid(), libc::getppid()) };
        assert_eq!(parent_pid(me), Some(parent));
        let ids = unique_ids(me).expect("ids");
        assert_eq!(ids.parent, unique_ids(parent).expect("parent ids").own);
    }

    #[test]
    fn the_requirements_parse() {
        for text in [CMDR_REQUIREMENT, TRUSTED_REQUIREMENT] {
            assert!(text.parse::<SecRequirement>().is_ok(), "{text}");
        }
    }
}
