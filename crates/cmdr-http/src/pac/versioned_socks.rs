//! Which answer stands where WinHTTP drops a PAC's `SOCKS5` and `SOCKS4` (#1421): on Windows build
//! 26100 and later it answers `SOCKS5 s.test:1081; DIRECT` as `DIRECT` alone and
//! `SOCKS4 s.test:1082` as an empty list, and has no call that hands over the PAC's raw answer
//! (WinINet's `jsproxy.dll` `InternetGetProxyInfo` did, and is unsupported as of Windows 11).
//!
//! So Cmdr runs a PAC that names a SOCKS proxy itself (#1813, `platform/own_runner/`), and where
//! that fails it refuses the connection ❌ rather than going direct around the user's proxy.
//!
//! Pure, so every OS's tests run its rules; only the Windows runner applies it.
#![allow(
    dead_code,
    reason = "only the Windows PAC runner applies it (every OS builds it, so every OS's tests run its rules)"
)]

use crate::Refusal;
use crate::entries::Entry;

/// The PAC's answer, from its `script` (`None` when it couldn't be read), Cmdr's own `run` of it
/// (`None` when that failed), and `windows`' answer (`None` when it couldn't run the PAC). Each is
/// asked only where it counts:
///
/// - The script names a SOCKS proxy: Cmdr's run, whole. Where that fails, a proxy WinHTTP leads
///   with still carries the request, and anything else is refused.
/// - It names none: WinHTTP dropped nothing, so its answer stands.
/// - It couldn't be read: WinHTTP's answer, but a direct one is refused, since what it dropped is
///   anyone's guess. When WinHTTP has none either, the PAC is out of reach for everyone, and that's
///   no answer, as on every OS.
pub(crate) fn settle(
    script: Option<&str>,
    run: impl FnOnce(&str) -> Option<Vec<Entry>>,
    windows: impl FnOnce() -> Option<Vec<Entry>>,
) -> Option<Vec<Entry>> {
    match script {
        Some(script) if names_socks(script) => Some(
            run(script)
                .or_else(|| windows().filter(|answer| leads_with_a_proxy(answer)))
                .unwrap_or_else(|| refuse(Refusal::DroppedVersionedSocks)),
        ),
        Some(_) => windows(),
        None => windows().map(|answer| {
            if leads_with_a_proxy(&answer) {
                answer
            } else {
                refuse(Refusal::UnreadPac)
            }
        }),
    }
}

/// Whether a PAC script mentions SOCKS at all, in any case. Broader than the two dropped keywords
/// on purpose: a script can put `"SOCKS"` and `"5 "` together itself. One that spells the word in
/// smaller pieces isn't seen, and a comment that names it only costs a run of our own.
pub(crate) fn names_socks(script: &str) -> bool {
    script
        .as_bytes()
        .windows(5)
        .any(|word| word.eq_ignore_ascii_case(b"socks"))
}

/// Whether the walk would take a proxy from `answer`: the first entry Cmdr can act on is one.
fn leads_with_a_proxy(answer: &[Entry]) -> bool {
    answer
        .iter()
        .find(|entry| !matches!(entry, Entry::Unsupported(_)))
        .is_some_and(|entry| !matches!(entry, Entry::Direct))
}

fn refuse(why: Refusal) -> Vec<Entry> {
    log::warn!(
        target: "cmdr_http",
        "refusing this connection rather than going direct, since this Windows build drops SOCKS5 and SOCKS4 proxies from a PAC's answer: {}",
        match why {
            Refusal::DroppedVersionedSocks => "the PAC names a SOCKS proxy, and Cmdr couldn't run it",
            Refusal::UnreadPac => "Cmdr couldn't read the PAC to check it for one",
        }
    );
    vec![Entry::Refused(why)]
}

#[cfg(test)]
#[path = "versioned_socks_test.rs"]
mod tests;
