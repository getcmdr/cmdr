//! What only WinHTTP's runner does, against a PAC file on loopback: its typed answers and its
//! cancellation. The cache, budget, and timeout cells every PAC runner shares are `crate::pac`'s
//! `pac_test.rs`.

use std::time::Instant;

use super::*;
use crate::pac::test_server::pac_server;
use crate::pac::{ANSWER_BUDGET, OsPac};

/// What WinHTTP makes of a PAC that answers `answer` for every URL.
fn pac_answer(script: &'static str) -> Option<Vec<Entry>> {
    use crate::entries::Pac;
    let pac = pac_server(Some(script));
    OsPac::new(ANSWER_BUDGET).evaluate(
        &PacSource::Url(pac),
        &crate::pac::test_server::url("https://example.com"),
    )
}

fn socks(host: &str, port: u16) -> Entry {
    Entry::Socks {
        host: host.into(),
        port,
        credentials: None,
    }
}

/// A PAC that says SOCKS gets a SOCKS proxy, ❌ never direct (the older synchronous WinHTTP call
/// reported "no proxy" for it, which sent the request around the tunnel the PAC asked for).
#[test]
fn a_socks_answer_is_a_socks_entry() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "SOCKS s.test:1080"; }"#),
        Some(vec![socks("s.test", 1080)])
    );
}

/// This Windows build (`10.0.<build>`), from `ver`: WinHTTP's PAC keywords differ by build.
fn ver_build() -> u32 {
    let out = std::process::Command::new("cmd")
        .args(["/c", "ver"])
        .output()
        .expect("`ver` runs");
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text
        .rsplit("Version ")
        .next()
        .and_then(|rest| rest.split(']').next())
        .expect("`ver` prints `[Version 10.0.<build>.<rev>]`");
    version
        .split('.')
        .nth(2)
        .and_then(|build| build.parse().ok())
        .expect("a numeric build")
}

/// The kernel's build number (what the runner gates on) is the one `ver` prints.
#[test]
fn the_build_number_is_the_kernels() {
    assert_eq!(windows_build(), Some(ver_build()));
}

fn refused() -> Vec<Entry> {
    vec![Entry::Refused(crate::Refusal::DroppedVersionedSocks)]
}

/// `SOCKS5` is read up to build 26100, whose WinHTTP drops it and answers `DIRECT` alone; there
/// Cmdr refuses the connection, ❌ never direct around the user's SOCKS proxy (#1421). A change
/// either way (WinHTTP keeping it again, or an older build dropping it too) turns this red.
#[test]
fn a_socks5_answer_is_read_or_refused_on_the_build_that_drops_it() {
    let five = pac_answer(r#"function FindProxyForURL(url, host) { return "SOCKS5 s.test:1081; DIRECT"; }"#);
    let expected = if ver_build() >= DROPS_VERSIONED_SOCKS {
        refused()
    } else {
        vec![socks("s.test", 1081), Entry::Direct]
    };
    assert_eq!(five, Some(expected), "build {}", ver_build());
}

/// `SOCKS4` comes through as SOCKS4 (❌ never a SOCKS5 entry it can't speak) up to build 26100,
/// which drops it (an empty answer); there it's refused, pinned the same way.
#[test]
fn a_socks4_answer_is_a_socks4_entry_or_refused_on_the_build_that_drops_it() {
    let four = pac_answer(r#"function FindProxyForURL(url, host) { return "SOCKS4 s.test:1082"; }"#);
    let expected = if ver_build() >= DROPS_VERSIONED_SOCKS {
        refused()
    } else {
        vec![Entry::Socks4 {
            host: "s.test".into(),
            port: 1082,
        }]
    };
    assert_eq!(four, Some(expected), "build {}", ver_build());
}

/// A PAC that names no versioned SOCKS means its `DIRECT`, on every build: the guard reads the
/// script and lets it stand.
#[test]
fn a_direct_answer_from_a_pac_without_versioned_socks_stays_direct() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "DIRECT"; }"#),
        Some(vec![Entry::Direct])
    );
}

/// A proxy ahead of a dropped `SOCKS5` still carries the request: whatever WinHTTP dropped, the
/// walk never reaches direct.
#[test]
fn a_proxy_behind_a_socks5_answer_never_goes_direct() {
    let answer = pac_answer(
        r#"function FindProxyForURL(url, host) { return "SOCKS5 s.test:1081; PROXY p.test:8080; DIRECT"; }"#,
    )
    .expect("an answer");
    let first = answer
        .iter()
        .find(|entry| !matches!(entry, Entry::Unsupported(_)))
        .expect("a usable entry");
    assert_ne!(first, &Entry::Direct, "build {}: {answer:?}", ver_build());
}

/// `HTTPS host:port` is a TLS proxy, ❌ never a plain HTTP one on its TLS port.
#[test]
fn an_https_answer_is_a_tls_proxy() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "HTTPS h.test:443"; }"#),
        Some(vec![Entry::Https {
            host: "h.test".into(),
            port: 443
        }])
    );
}

/// Every proxy the PAC lists comes through, in order, its trailing `DIRECT` too.
#[test]
fn a_list_keeps_its_order_and_its_trailing_direct() {
    let http = |host: &str, port| Entry::Http {
        host: host.into(),
        port,
        credentials: None,
    };
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "PROXY a.test:1; PROXY b.test:2; DIRECT"; }"#),
        Some(vec![http("a.test", 1), http("b.test", 2), Entry::Direct])
    );
}

/// A PAC server that accepts and never answers costs the evaluation its budget, then the
/// resolver's close cancels it.
#[test]
fn a_stalling_pac_server_is_given_up_on_within_the_budget() {
    let pac = pac_server(None);
    let budget = Duration::from_millis(500);
    let started = Instant::now();
    assert_eq!(execute(&PacSource::Url(pac), "https://example.com", budget), None);
    let took = started.elapsed();
    assert!(took >= budget && took < budget * 3, "took {took:?}");
}

/// Windows' settings never name an inline script, so it has no runner.
#[test]
fn an_inline_script_has_no_runner() {
    assert_eq!(
        execute(
            &PacSource::Script("function FindProxyForURL() {}".into()),
            "https://example.com",
            Duration::from_secs(1)
        ),
        None
    );
}
