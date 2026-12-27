//! Tests for `manual_servers_address.rs`: every input format, and every refusal.

use super::*;

// -- parse_server_address: all input formats --

#[test]
fn parse_bare_ip() {
    let r = parse_server_address("192.168.1.100").unwrap();
    assert_eq!(r.host, "192.168.1.100");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_ip_with_port() {
    let r = parse_server_address("192.168.1.100:9445").unwrap();
    assert_eq!(r.host, "192.168.1.100");
    assert_eq!(r.port, 9445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_bare_hostname() {
    let r = parse_server_address("mynas").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_hostname_with_underscore() {
    let r = parse_server_address("my_nas").unwrap();
    assert_eq!(r.host, "my_nas");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_hostname_with_domain() {
    let r = parse_server_address("mynas.local").unwrap();
    assert_eq!(r.host, "mynas.local");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_smb_url_basic() {
    let r = parse_server_address("smb://mynas").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_smb_url_with_port() {
    let r = parse_server_address("smb://mynas:9445").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 9445);
    assert_eq!(r.share_path, None);
}

#[test]
fn parse_smb_url_with_share() {
    let r = parse_server_address("smb://mynas/docs").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, Some("docs".to_string()));
}

#[test]
fn parse_smb_url_with_user() {
    let r = parse_server_address("smb://user@mynas/docs").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 445);
    assert_eq!(r.share_path, Some("docs".to_string()));
}

#[test]
fn parse_smb_url_with_port_and_share() {
    let r = parse_server_address("smb://mynas:9445/docs").unwrap();
    assert_eq!(r.host, "mynas");
    assert_eq!(r.port, 9445);
    assert_eq!(r.share_path, Some("docs".to_string()));
}

#[test]
fn parse_smb_url_trailing_slash() {
    let r = parse_server_address("smb://mynas/docs/").unwrap();
    assert_eq!(r.share_path, Some("docs".to_string()));
}

/// A Finder-style address escapes what a URL can't carry bare (`$` in an admin share),
/// and the share and path read decoded, as URL rules say.
#[test]
fn an_smb_url_decodes_its_share_and_path() {
    let r = parse_server_address("smb://mynas/C%24/Users%20Shared").unwrap();
    assert_eq!(r.share_path, Some("C$/Users Shared".to_string()));
    assert_eq!(r.share_path_as_typed, Some("C%24/Users%20Shared".to_string()));
}

/// An escape that doesn't read is a literal `%` in a name, so it stays as typed.
#[test]
fn an_smb_url_keeps_an_invalid_escape_raw() {
    let r = parse_server_address("smb://mynas/50%ZZ").unwrap();
    assert_eq!(r.share_path, Some("50%ZZ".to_string()));
    assert_eq!(r.share_path_as_typed, None);
}

/// An address with nothing escaped has no second spelling.
#[test]
fn an_smb_url_without_escapes_has_no_typed_spelling() {
    let r = parse_server_address("smb://mynas/docs").unwrap();
    assert_eq!(r.share_path_as_typed, None);
}

#[test]
fn parse_with_whitespace() {
    let r = parse_server_address("  192.168.1.100  ").unwrap();
    assert_eq!(r.host, "192.168.1.100");
}

#[test]
fn parse_uppercase_smb() {
    let r = parse_server_address("SMB://MyNas").unwrap();
    assert_eq!(r.host, "MyNas");
    assert_eq!(r.port, 445);
}

// -- parse_server_address: error cases --

#[test]
fn parse_empty() {
    assert_eq!(parse_server_address(""), Err(ParseError::Empty));
    assert_eq!(parse_server_address("  "), Err(ParseError::Empty));
}

#[test]
fn parse_unsupported_protocols() {
    assert!(matches!(parse_server_address("afp://mynas"), Err(ParseError::UnsupportedProtocol(p)) if p == "afp"));
    assert!(matches!(parse_server_address("nfs://mynas"), Err(ParseError::UnsupportedProtocol(p)) if p == "nfs"));
    assert!(matches!(parse_server_address("ftp://mynas"), Err(ParseError::UnsupportedProtocol(p)) if p == "ftp"));
    assert!(matches!(parse_server_address("vnc://mynas"), Err(ParseError::UnsupportedProtocol(p)) if p == "vnc"));
}

#[test]
fn parse_ipv6_rejected() {
    assert_eq!(parse_server_address("[::1]:9445"), Err(ParseError::Ipv6NotSupported));
    assert_eq!(parse_server_address("fe80::1"), Err(ParseError::Ipv6NotSupported));
    assert_eq!(parse_server_address("::1"), Err(ParseError::Ipv6NotSupported));
}

#[test]
fn parse_port_out_of_range() {
    assert!(matches!(
        parse_server_address("mynas:0"),
        Err(ParseError::InvalidPort(_))
    ));
    assert!(matches!(
        parse_server_address("mynas:65536"),
        Err(ParseError::InvalidPort(_))
    ));
    assert!(matches!(
        parse_server_address("mynas:99999"),
        Err(ParseError::InvalidPort(_))
    ));
}

#[test]
fn parse_port_not_a_number() {
    assert!(matches!(
        parse_server_address("mynas:abc"),
        Err(ParseError::InvalidPort(_))
    ));
}

#[test]
fn parse_malformed_smb_url() {
    assert!(matches!(parse_server_address("smb://"), Err(ParseError::Malformed(_))));
}

#[test]
fn parse_invalid_characters() {
    assert!(matches!(parse_server_address("my nas"), Err(ParseError::Malformed(_))));
    assert!(matches!(parse_server_address("my@nas"), Err(ParseError::Malformed(_))));
}
