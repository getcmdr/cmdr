//! The guard for a PAC runner that drops `SOCKS5` and `SOCKS4` from its answer (#1421): WinHTTP
//! on Windows build 26100 and later answers `SOCKS5 s.test:1081; DIRECT` as `DIRECT` alone and
//! `SOCKS4 s.test:1082` as an empty list, so Cmdr would go direct around the user's proxy.
//! WinHTTP has no call that hands over the PAC's raw answer string (WinINet's `jsproxy.dll`
//! `InternetGetProxyInfo` did, and is unsupported as of Windows 11), so Cmdr can't recover the
//! dropped entry. It refuses instead: an answer that would go direct, from a PAC whose script
//! names a versioned SOCKS keyword, becomes [`Entry::Refused`].
//!
//! Pure, so every OS's tests run its rules; only the Windows runner applies it.
#![allow(
    dead_code,
    reason = "only the Windows PAC runner applies it (macOS builds it too, so every OS's tests run its rules)"
)]

use crate::Refusal;
use crate::entries::Entry;

/// `answer`, unless it may be a versioned SOCKS answer with the SOCKS dropped: it would go direct
/// (its first entry Cmdr can act on is `DIRECT`, or it has none), and the PAC's script names
/// `SOCKS5` or `SOCKS4`. `script` reads the PAC's text, only when that's in question; `None`
/// (it couldn't be read) keeps the answer, logged, since nothing says the PAC names one.
pub(crate) fn guard(answer: Vec<Entry>, script: impl FnOnce() -> Option<String>) -> Vec<Entry> {
    if !goes_direct(&answer) {
        return answer;
    }
    match script() {
        Some(text) if names_versioned_socks(&text) => {
            log::warn!(
                target: "cmdr_http",
                "the PAC names a SOCKS5 or SOCKS4 proxy, which this Windows build's WinHTTP drops from its answer, so Cmdr refuses this connection rather than going direct around the proxy"
            );
            vec![Entry::Refused(Refusal::DroppedVersionedSocks)]
        }
        Some(_) => answer,
        None => {
            log::warn!(
                target: "cmdr_http",
                "couldn't read the PAC to check it for SOCKS5 or SOCKS4 proxies (which this Windows build drops), so its direct answer stands"
            );
            answer
        }
    }
}

/// Whether the walk would go direct on `answer`: its first entry Cmdr can act on is `DIRECT`,
/// or it has none. A proxy first means a proxy, whatever the runner dropped behind it.
fn goes_direct(answer: &[Entry]) -> bool {
    answer
        .iter()
        .find(|entry| !matches!(entry, Entry::Unsupported(_)))
        .is_none_or(|entry| matches!(entry, Entry::Direct))
}

/// Whether a PAC script names a `SOCKS5` or `SOCKS4` proxy: the keyword (any case) as a whole
/// word, so `xSOCKS5` or `SOCKS55` doesn't count. A comment naming one counts too, which only
/// errs toward refusing. A keyword the script assembles from pieces (`"SOCKS" + v`) isn't seen.
pub(crate) fn names_versioned_socks(script: &str) -> bool {
    let lower = script.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    lower.match_indices("socks").any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let version = bytes.get(at + 5).copied();
        let after = bytes.get(at + 6).copied();
        !before.is_some_and(is_word_byte) && matches!(version, Some(b'4' | b'5')) && !after.is_some_and(is_word_byte)
    })
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
#[path = "versioned_socks_test.rs"]
mod tests;
