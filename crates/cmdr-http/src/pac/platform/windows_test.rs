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

fn socks4(host: &str, port: u16) -> Entry {
    Entry::Socks4 {
        host: host.into(),
        port,
    }
}

fn http(host: &str, port: u16) -> Entry {
    Entry::Http {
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

/// What WinHTTP alone makes of a PAC that answers `answer` for every URL.
fn winhttp_answer(script: &'static str) -> Option<Vec<Entry>> {
    ask_winhttp(&pac_server(Some(script)), "https://example.com/", ANSWER_BUDGET)
}

/// Why Cmdr runs a PAC itself: WinHTTP reads `SOCKS5` and `SOCKS4` up to build 26100, which drops
/// both. A change either way (WinHTTP keeping them again, or an older build dropping them too)
/// turns this red.
#[test]
fn winhttp_keeps_versioned_socks_or_drops_it_from_26100_on() {
    let five = winhttp_answer(r#"function FindProxyForURL(url, host) { return "SOCKS5 s.test:1081; DIRECT"; }"#);
    let four = winhttp_answer(r#"function FindProxyForURL(url, host) { return "SOCKS4 s.test:1082"; }"#);
    let expected = if ver_build() >= DROPS_VERSIONED_SOCKS {
        (Some(vec![Entry::Direct]), Some(vec![]))
    } else {
        (
            Some(vec![socks("s.test", 1081), Entry::Direct]),
            Some(vec![socks4("s.test", 1082)]),
        )
    };
    assert_eq!((five, four), expected, "build {}", ver_build());
}

/// `SOCKS5` is honored on every build: WinHTTP's reading of it, or Cmdr's own from build 26100 on
/// (#1813).
#[test]
fn a_socks5_answer_is_a_socks5_entry_on_every_build() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "SOCKS5 s.test:1081; DIRECT"; }"#),
        Some(vec![socks("s.test", 1081), Entry::Direct]),
        "build {}",
        ver_build()
    );
}

/// `SOCKS4` comes through as SOCKS4, ❌ never a SOCKS5 entry it can't speak.
#[test]
fn a_socks4_answer_is_a_socks4_entry_on_every_build() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "SOCKS4 s.test:1082"; }"#),
        Some(vec![socks4("s.test", 1082)]),
        "build {}",
        ver_build()
    );
}

/// The direct hosts of a PAC that names SOCKS for others go direct (#1813), where #1421 had to
/// refuse them.
#[test]
fn a_pac_mixing_socks_and_direct_routes_each_host_its_own_way() {
    use crate::entries::Pac;
    let pac = PacSource::Url(pac_server(Some(
        r#"function FindProxyForURL(url, host) {
            if (shExpMatch(host, "*.corp.test")) return "SOCKS5 s.test:1081";
            if (host == "web.test") return "PROXY p.test:8080; SOCKS5 s.test:1081";
            return "DIRECT";
        }"#,
    )));
    let evaluator = OsPac::new(ANSWER_BUDGET);
    let ask = |url: &str| evaluator.evaluate(&pac, &crate::pac::test_server::url(url));
    assert_eq!(ask("https://git.corp.test"), Some(vec![socks("s.test", 1081)]));
    assert_eq!(
        ask("https://web.test"),
        Some(vec![http("p.test", 8080), socks("s.test", 1081)])
    );
    assert_eq!(ask("https://example.com"), Some(vec![Entry::Direct]));
}

/// A script that hangs whoever runs it, naming a SOCKS proxy: refused from build 26100 on, ❌
/// never direct, and given up on within its budget. An older build has WinHTTP's word alone.
#[test]
fn a_hostile_pac_naming_socks_never_goes_direct() {
    let pac = pac_server(Some(
        r#"function FindProxyForURL(url, host) { for (;;) {} return "SOCKS5 s.test:1081"; }"#,
    ));
    let budget = Duration::from_secs(1);
    let started = Instant::now();
    let answer = execute(&PacSource::Url(pac), "https://example.com/", budget);
    let took = started.elapsed();
    let expected =
        (ver_build() >= DROPS_VERSIONED_SOCKS).then(|| vec![Entry::Refused(crate::Refusal::DroppedVersionedSocks)]);
    assert_eq!(answer, expected, "build {}", ver_build());
    assert!(took < budget + Duration::from_secs(1), "took {took:?}");
}

/// A PAC that names no SOCKS proxy means its `DIRECT`, on every build.
#[test]
fn a_direct_answer_from_a_pac_without_versioned_socks_stays_direct() {
    assert_eq!(
        pac_answer(r#"function FindProxyForURL(url, host) { return "DIRECT"; }"#),
        Some(vec![Entry::Direct])
    );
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
