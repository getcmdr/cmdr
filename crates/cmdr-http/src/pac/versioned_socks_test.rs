//! The dropped-SOCKS guard's rules (#1421), on every OS: which answers it refuses, and which
//! scripts count as naming a versioned SOCKS keyword.

use super::*;

const NAMES_SOCKS5: &str = r#"function FindProxyForURL(url, host) { return "SOCKS5 s.test:1081; DIRECT"; }"#;
const PLAIN: &str = r#"function FindProxyForURL(url, host) { return "PROXY p.test:8080; DIRECT"; }"#;

fn refused() -> Vec<Entry> {
    vec![Entry::Refused(Refusal::DroppedVersionedSocks)]
}

fn http(host: &str) -> Entry {
    Entry::Http {
        host: host.into(),
        port: 8080,
        credentials: None,
    }
}

/// The shape build 26100 answers `SOCKS5 s.test:1081; DIRECT` with: `DIRECT` alone. With the
/// script naming SOCKS5, that's refused, ❌ never direct around the user's proxy.
#[test]
fn a_direct_answer_from_a_pac_naming_socks5_is_refused() {
    assert_eq!(guard(vec![Entry::Direct], || Some(NAMES_SOCKS5.into())), refused());
}

/// The shape build 26100 answers `SOCKS4 s.test:1082` with: an empty list.
#[test]
fn an_empty_answer_from_a_pac_naming_socks4_is_refused() {
    let script = r#"function FindProxyForURL(url, host) { return "socks4 s.test:1082"; }"#;
    assert_eq!(guard(vec![], || Some(script.into())), refused());
}

/// Skipped entries don't count: an answer of only unusable ones goes direct, so it's refused too.
#[test]
fn an_answer_of_only_unusable_entries_counts_as_direct() {
    let answer = vec![Entry::Unsupported("ftp".into()), Entry::Direct];
    assert_eq!(guard(answer, || Some(NAMES_SOCKS5.into())), refused());
}

/// A proxy first is a proxy, whatever was dropped: no refusal, and the script isn't even read.
#[test]
fn an_answer_leading_with_a_proxy_stands_unread() {
    let answer = vec![http("p.test"), Entry::Direct];
    assert_eq!(guard(answer.clone(), || panic!("read the script")), answer);
}

/// A PAC that names no versioned SOCKS means its `DIRECT`.
#[test]
fn a_direct_answer_from_a_pac_naming_no_versioned_socks_stands() {
    assert_eq!(guard(vec![Entry::Direct], || Some(PLAIN.into())), vec![Entry::Direct]);
}

/// A script that couldn't be read is no evidence, so the answer stands (and is logged).
#[test]
fn an_unreadable_script_keeps_the_answer() {
    assert_eq!(guard(vec![Entry::Direct], || None), vec![Entry::Direct]);
}

#[test]
fn versioned_socks_keywords_are_found_in_any_case_as_whole_words() {
    for script in [
        NAMES_SOCKS5,
        "return 'SOCKS4 a:1';",
        "return \"socks5 a:1\";",
        "return \"PROXY a:1; Socks5 b:2\";",
        "var s = \"SOCKS5\";",
    ] {
        assert!(names_versioned_socks(script), "{script}");
    }
}

#[test]
fn other_socks_words_are_not_versioned_keywords() {
    for script in [
        PLAIN,
        "return \"SOCKS a:1080\";",
        "return \"SOCKS55 a:1\";",
        "var xsocks5 = 1;",
        "var socks5_host = 1;",
        "return \"SOCKS 5.test:1\";",
    ] {
        assert!(!names_versioned_socks(script), "{script}");
    }
}
