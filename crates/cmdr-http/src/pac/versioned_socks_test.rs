//! Which answer stands on a Windows build that drops versioned SOCKS (#1421, #1813), on every OS:
//! Cmdr's own run, WinHTTP's, or none at all.

use std::cell::Cell;

use super::*;

const MIXED: &str =
    r#"function FindProxyForURL(url, host) { return host == "a.test" ? "SOCKS5 s.test:1081" : "DIRECT"; }"#;
const PLAIN: &str = r#"function FindProxyForURL(url, host) { return "PROXY p.test:8080; DIRECT"; }"#;

fn socks() -> Entry {
    Entry::Socks {
        host: "s.test".into(),
        port: 1081,
        credentials: None,
    }
}

fn http() -> Entry {
    Entry::Http {
        host: "p.test".into(),
        port: 8080,
        credentials: None,
    }
}

fn refused(why: Refusal) -> Option<Vec<Entry>> {
    Some(vec![Entry::Refused(why)])
}

/// [`settle`] with both runs' answers given.
fn settled(script: Option<&str>, own: Option<Vec<Entry>>, windows: Option<Vec<Entry>>) -> Option<Vec<Entry>> {
    settle(script, |_| own, || windows)
}

/// What #1813 is about: the PAC names a SOCKS proxy, Cmdr ran it, and its answer is the PAC's
/// own, SOCKS or direct, whatever WinHTTP made of it.
#[test]
fn a_pac_naming_socks_gets_cmdrs_own_answer() {
    for own in [vec![socks()], vec![Entry::Direct], vec![socks(), Entry::Direct]] {
        let answer = settle(
            Some(MIXED),
            |script| {
                assert_eq!(script, MIXED);
                Some(own.clone())
            },
            || panic!("asked WinHTTP"),
        );
        assert_eq!(answer, Some(own));
    }
}

/// The run failed, and WinHTTP's direct (or empty) answer may be a dropped SOCKS one: refused,
/// ❌ never direct around the user's proxy. The same when WinHTTP has no answer either.
#[test]
fn a_failed_run_is_refused_where_windows_would_go_direct() {
    for windows in [
        Some(vec![Entry::Direct]),
        Some(vec![]),
        Some(vec![Entry::Unsupported("ftp".into()), Entry::Direct]),
        None,
    ] {
        assert_eq!(
            settled(Some(MIXED), None, windows.clone()),
            refused(Refusal::DroppedVersionedSocks),
            "{windows:?}"
        );
    }
}

/// A proxy WinHTTP leads with is one the PAC names for this host, so it still carries the request.
#[test]
fn a_failed_run_keeps_a_proxy_windows_leads_with() {
    let windows = Some(vec![http(), Entry::Direct]);
    assert_eq!(settled(Some(MIXED), None, windows.clone()), windows);
}

/// A PAC that names no SOCKS proxy is WinHTTP's alone, its failures included.
#[test]
fn a_pac_naming_no_socks_is_left_to_windows() {
    for windows in [Some(vec![Entry::Direct]), Some(vec![http()]), None] {
        let ran = Cell::new(false);
        let answer = settle(
            Some(PLAIN),
            |_| {
                ran.set(true);
                None
            },
            || windows.clone(),
        );
        assert_eq!(answer, windows);
        assert!(!ran.get(), "ran a PAC that names no SOCKS proxy");
    }
}

/// A script nobody could read may name one, so WinHTTP's direct answer can't be trusted.
#[test]
fn an_unread_script_refuses_a_direct_answer_only() {
    assert_eq!(
        settled(None, None, Some(vec![Entry::Direct])),
        refused(Refusal::UnreadPac)
    );
    assert_eq!(settled(None, None, Some(vec![])), refused(Refusal::UnreadPac));
    assert_eq!(settled(None, None, Some(vec![http()])), Some(vec![http()]));
    // Neither Cmdr nor Windows can get the PAC at all (a laptop away from the office): the next
    // setting decides, as on every OS.
    assert_eq!(settled(None, None, None), None);
}

#[test]
fn any_mention_of_socks_counts() {
    for script in [
        MIXED,
        "return 'SOCKS4 a:1';",
        "return \"socks5 a:1\";",
        "return \"PROXY a:1; Socks b:2\";",
        "var v = 5; return 'SOCKS' + v + ' a:1';",
        "var socks5_host = 'a:1';",
        "// SOCKS",
    ] {
        assert!(names_socks(script), "{script}");
    }
    for script in [PLAIN, "", "return 'PROXY sock.test:1';"] {
        assert!(!names_socks(script), "{script}");
    }
}
