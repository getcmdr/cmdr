//! The PAC's own text: fetched, kept per URL, and answered from, with WinHTTP played by a closure
//! that drops SOCKS the way build 26100 does. The PAC server is a real one on loopback.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::*;
use crate::Refusal;
use crate::pac::test_server::{SCRIPT, counting_pac_server, pac_server, pac_server_after};

const PLENTY: Duration = Duration::from_secs(6);
const LONG: Duration = Duration::from_secs(3600);

const MIXED: &str = r#"function FindProxyForURL(url, host) {
  return host == "example.com" ? "SOCKS5 s.test:1081; DIRECT" : "DIRECT";
}"#;
const HOSTILE: &str = "/* SOCKS5 */ for (;;) {}";

struct Offline;

impl Surroundings for Offline {
    fn lookup(&self, _: &str) -> Vec<std::net::IpAddr> {
        Vec::new()
    }
    fn own_address(&self) -> std::net::Ipv4Addr {
        std::net::Ipv4Addr::LOCALHOST
    }
    fn now(&self) -> jiff::ZonedDateTime {
        "2026-12-23T14:30:15+02:00[+02:00]".parse().expect("a time")
    }
}

fn scripts() -> Scripts {
    Scripts::new(LONG, LONG, || 0)
}

fn ask_within(
    scripts: &Scripts,
    pac: &str,
    url: &str,
    timeout: Duration,
    windows: Option<Vec<Entry>>,
) -> Option<Vec<Entry>> {
    scripts.answer(pac, url, timeout, Arc::new(Offline), move |_| windows)
}

/// What a PAC comes to when WinHTTP says direct.
fn ask(scripts: &Scripts, pac: &str, url: &str) -> Option<Vec<Entry>> {
    ask_within(scripts, pac, url, PLENTY, Some(vec![Entry::Direct]))
}

fn socks() -> Entry {
    Entry::Socks {
        host: "s.test".into(),
        port: 1081,
        credentials: None,
    }
}

fn refused(why: Refusal) -> Option<Vec<Entry>> {
    Some(vec![Entry::Refused(why)])
}

/// #1813, end to end but for WinHTTP: the SOCKS host tunnels, the direct one goes direct.
#[test]
fn a_mixed_pac_routes_its_socks_hosts_and_its_direct_ones() {
    let pac = pac_server(Some(MIXED));
    let scripts = scripts();
    assert_eq!(
        ask(&scripts, &pac, "https://example.com/"),
        Some(vec![socks(), Entry::Direct])
    );
    assert_eq!(ask(&scripts, &pac, "https://other.test/"), Some(vec![Entry::Direct]));
}

#[test]
fn a_pac_without_socks_keeps_windows_answer() {
    let pac = pac_server(Some(SCRIPT));
    // `SCRIPT` sends this host to a proxy, so an answer of `Direct` can only be WinHTTP's.
    assert_eq!(ask(&scripts(), &pac, "https://example.com/"), Some(vec![Entry::Direct]));
}

/// A script that hangs its reader is refused, about when the budget runs out, ❌ never direct,
/// whether WinHTTP answered, gave up on it, or is still stuck in it.
#[test]
fn a_hostile_pac_naming_socks_is_refused_within_its_budget() {
    let pac = pac_server(Some(HOSTILE));
    let scripts = scripts();
    let budget = Duration::from_millis(400);
    for windows in [Some(vec![Entry::Direct]), None] {
        let started = Instant::now();
        assert_eq!(
            ask_within(&scripts, &pac, "https://example.com/", budget, windows),
            refused(Refusal::DroppedVersionedSocks)
        );
        let took = started.elapsed();
        assert!(took < budget + Duration::from_secs(1), "took {took:?}");
    }
    let stuck = self::scripts();
    let answer = stuck.answer(&pac, "https://example.com/", budget, Arc::new(Offline), |_| {
        loop {
            std::thread::park();
        }
    });
    assert_eq!(answer, refused(Refusal::DroppedVersionedSocks));
}

/// The outer wait can run out too (a starved machine): what's known of the script still decides.
#[test]
fn an_overrun_is_refused_for_a_pac_known_to_name_socks() {
    let (mixed, plain) = (pac_server(Some(MIXED)), pac_server(Some(SCRIPT)));
    let scripts = scripts();
    assert_eq!(scripts.after_overrun(&mixed), None, "nothing known yet");
    ask(&scripts, &mixed, "https://example.com/");
    ask(&scripts, &plain, "https://example.com/");
    assert_eq!(scripts.after_overrun(&mixed), refused(Refusal::DroppedVersionedSocks));
    assert_eq!(scripts.after_overrun(&plain), None);
}

#[test]
fn a_script_is_fetched_once_for_every_host() {
    let hits = Arc::new(AtomicUsize::new(0));
    let pac = counting_pac_server(MIXED, hits.clone());
    let scripts = scripts();
    for host in ["https://example.com/", "https://other.test/", "https://third.test/"] {
        ask(&scripts, &pac, host).expect("an answer");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[test]
fn a_script_is_fetched_again_once_it_expires_or_the_network_changes() {
    static NETWORK: AtomicU64 = AtomicU64::new(0);
    let hits = Arc::new(AtomicUsize::new(0));
    let pac = counting_pac_server(MIXED, hits.clone());
    let short_lived = Scripts::new(Duration::ZERO, LONG, || 0);
    ask(&short_lived, &pac, "https://example.com/");
    ask(&short_lived, &pac, "https://example.com/");
    assert_eq!(hits.load(Ordering::SeqCst), 2, "expired");

    let roaming = Scripts::new(LONG, LONG, || NETWORK.load(Ordering::SeqCst));
    ask(&roaming, &pac, "https://example.com/");
    NETWORK.fetch_add(1, Ordering::SeqCst);
    ask(&roaming, &pac, "https://example.com/");
    assert_eq!(hits.load(Ordering::SeqCst), 4, "a new network");
}

/// Nobody could read the script, so nobody knows what WinHTTP dropped. The failure is remembered,
/// so a PAC server that hangs costs one budget, not one per host.
#[test]
fn an_unreadable_script_refuses_direct_and_isnt_retried_at_once() {
    let hanging = pac_server(None);
    let scripts = scripts();
    let budget = Duration::from_millis(400);
    let ask = |url: &str| ask_within(&scripts, &hanging, url, budget, Some(vec![Entry::Direct]));
    assert_eq!(ask("https://example.com/"), refused(Refusal::UnreadPac));
    let started = Instant::now();
    assert_eq!(ask("https://other.test/"), refused(Refusal::UnreadPac));
    let took = started.elapsed();
    assert!(took < budget, "asked the hanging server again: {took:?}");
}

/// Neither reader can get it: the PAC is out of reach, and the next setting decides.
#[test]
fn an_unreachable_pac_has_no_answer() {
    let gone = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a loopback port");
    let answer = ask_within(
        &scripts(),
        &format!("http://{gone}/proxy.pac"),
        "https://example.com/",
        PLENTY,
        None,
    );
    assert_eq!(answer, None);
}

/// A PAC server that goes away after a good fetch leaves its last script standing.
#[test]
fn a_failed_refetch_keeps_the_script_it_had() {
    let hits = Arc::new(AtomicUsize::new(0));
    let pac = crate::pac::test_server::pac_server_once(MIXED, hits.clone());
    let scripts = Scripts::new(Duration::ZERO, LONG, || 0);
    for _ in 0..2 {
        assert_eq!(
            ask_within(&scripts, &pac, "https://example.com/", PLENTY, None),
            Some(vec![socks(), Entry::Direct])
        );
    }
    assert!(hits.load(Ordering::SeqCst) >= 2, "the second ask tried again");
}

#[test]
fn an_oversized_script_is_unreadable() {
    let huge: &'static str = Box::leak(format!("{MIXED}//{}", "x".repeat(SCRIPT_CAP)).into_boxed_str());
    assert_eq!(
        ask(&scripts(), &pac_server(Some(huge)), "https://example.com/"),
        refused(Refusal::UnreadPac)
    );
}

/// WinHTTP and the fetch share one budget rather than taking turns, so a slow PAC server leaves
/// WinHTTP as long as it ever had.
#[test]
fn windows_gets_the_whole_budget_while_the_script_loads() {
    let slow = pac_server_after(Some(SCRIPT), Duration::from_millis(500));
    let asked = Instant::now();
    let answer = scripts().answer(
        &slow,
        "https://example.com/",
        PLENTY,
        Arc::new(Offline),
        move |timeout| {
            assert_eq!(timeout, PLENTY);
            assert!(asked.elapsed() < Duration::from_millis(400), "waited for the fetch");
            Some(vec![Entry::Direct])
        },
    );
    assert_eq!(answer, Some(vec![Entry::Direct]));
}
