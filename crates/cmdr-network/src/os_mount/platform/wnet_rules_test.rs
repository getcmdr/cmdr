use super::*;

fn attempt(username: Option<&str>) -> ConnectAttempt<'_> {
    ConnectAttempt {
        server: "testnas.local",
        share: "public",
        username,
    }
}

fn refused(code: u32, username: Option<&str>) -> MountError {
    match read_connect_code(code, &attempt(username)) {
        ConnectAnswer::Refused(error) => error,
        other => panic!("code {code} read as {other:?}"),
    }
}

#[test]
fn a_taken_or_remembered_letter_moves_on_to_the_next() {
    assert_eq!(
        read_connect_code(code::ALREADY_ASSIGNED, &attempt(None)),
        ConnectAnswer::LetterTaken
    );
    assert_eq!(
        read_connect_code(code::DEVICE_ALREADY_REMEMBERED, &attempt(None)),
        ConnectAnswer::LetterTaken
    );
    assert_eq!(
        read_connect_code(code::SUCCESS, &attempt(None)),
        ConnectAnswer::Connected
    );
}

/// Windows' 1219: another account's connection to the server already stands, so no password
/// helps. Its own variant, ❌ never a sign-in question.
#[test]
fn another_accounts_connection_is_its_own_refusal() {
    assert_eq!(
        refused(code::SESSION_CREDENTIAL_CONFLICT, Some("test_user_1")),
        MountError::SignedInAsAnother {
            server: "testnas.local".into()
        }
    );
}

#[test]
fn a_wrong_password_is_auth_failed_and_a_blocked_guest_asks_for_a_sign_in() {
    for code in [code::LOGON_FAILURE, code::INVALID_PASSWORD, code::ACCOUNT_LOCKED_OUT] {
        assert_eq!(
            refused(code, Some("test_user_1")),
            MountError::AuthFailed {
                server: "testnas.local".into()
            }
        );
    }
    assert_eq!(
        refused(code::SMB_GUEST_LOGON_BLOCKED, None),
        MountError::AuthRequired {
            server: "testnas.local".into(),
            share: "public".into()
        }
    );
}

/// Access denied is the SHARE turning the account away, ❌ never a wrong password; with no
/// account offered, it's a sign-in the share wants.
#[test]
fn access_denied_names_the_account_or_asks_for_one() {
    assert_eq!(
        refused(code::ACCESS_DENIED, Some("test_user_1")),
        MountError::PermissionDenied {
            server: "testnas.local".into(),
            share: "public".into(),
            username: "test_user_1".into()
        }
    );
    assert_eq!(
        refused(code::ACCESS_DENIED, None),
        MountError::AuthRequired {
            server: "testnas.local".into(),
            share: "public".into()
        }
    );
}

#[test]
fn a_missing_share_and_an_unreachable_server_read_apart() {
    assert_eq!(
        refused(code::BAD_NET_NAME, None),
        MountError::ShareNotFound {
            server: "testnas.local".into(),
            share: "public".into()
        }
    );
    for code in [code::BAD_NETPATH, code::HOST_UNREACHABLE, code::CONNECTION_REFUSED] {
        assert_eq!(
            refused(code, None),
            MountError::HostUnreachable {
                server: "testnas.local".into()
            }
        );
    }
    assert_eq!(
        refused(code::SEM_TIMEOUT, None),
        MountError::Timeout {
            server: "testnas.local".into()
        }
    );
}

#[test]
fn an_unknown_code_is_unexpected_with_the_number_for_the_log() {
    let MountError::Unexpected { detail, .. } = refused(9999, None) else {
        panic!("not unexpected");
    };
    assert!(detail.contains("9999"));
}

#[test]
fn letters_go_from_z_down_and_skip_the_ones_in_use() {
    let c_and_z = (1 << 2) | (1 << 25);
    let letters = letters_to_try(c_and_z);
    assert_eq!(letters.first(), Some(&'Y'));
    assert_eq!(letters.last(), Some(&'D'));
    assert!(!letters.contains(&'Z'));
    assert!(!letters.contains(&'C'));
    assert_eq!(letters_to_try(u32::MAX), Vec::<char>::new());
}

#[test]
fn an_ipv6_literal_takes_its_unc_name() {
    assert_eq!(unc_host("fe80::1%4"), "fe80--1s4.ipv6-literal.net");
    assert_eq!(unc_host("[fe80::1]"), "fe80--1.ipv6-literal.net");
    assert_eq!(unc_host("192.168.1.20"), "192.168.1.20");
    assert_eq!(unc_root("testnas.local", "public"), r"\\testnas.local\public");
}

/// Off 445 there's nothing of Windows' to share a sign-in with: its SMB client never dials there.
#[test]
fn a_credential_target_is_the_host_on_445_only() {
    assert_eq!(credential_target("testnas.local"), Some("testnas.local".into()));
    assert_eq!(credential_target("testnas.local:445"), Some("testnas.local".into()));
    assert_eq!(credential_target("testnas.local.:445"), Some("testnas.local".into()));
    assert_eq!(credential_target("testnas.local:11481"), None);
    assert_eq!(credential_target("[fe80::1]:11481"), None);
    assert_eq!(credential_target("fe80::1"), Some("fe80--1.ipv6-literal.net".into()));
}

fn row(root: &str, source: &str, fs_type: &str) -> (String, String, String) {
    (root.into(), source.into(), fs_type.into())
}

#[test]
fn only_letters_mapped_to_a_whole_share_are_mapped_shares() {
    let rows = [
        row("C:/", "C:/", "NTFS"),
        row("Z:/", "//testnas.local/public/", "smbfs"),
        // The same share's UNC spelling, an alias root.
        row("//testnas.local/public/", "//testnas.local/public/", "smbfs"),
        // A drive mapped to a folder below a share.
        row("W:/", "//testnas.local/public/sub", "smbfs"),
    ];
    let mapped = mapped_shares(&rows, |fs| fs == "smbfs");
    assert_eq!(
        mapped,
        vec![MappedShare {
            root: "Z:/".into(),
            host: "testnas.local".into(),
            share: "public".into()
        }]
    );
    assert_eq!(mapped[0].device(), "Z:");
}

#[test]
fn only_a_drive_root_names_a_device_to_unmap() {
    // ⏏ on a mapped share hands the volume's root here; only a letter's root is one.
    assert_eq!(drive_device("Z:/").as_deref(), Some("Z:"));
    assert_eq!(drive_device("//testnas.local/public/"), None);
    assert_eq!(drive_device("Z:/sub"), None);
    assert_eq!(drive_device("Z:"), None);
}

#[test]
fn a_new_mapping_answers_the_drive_tables_own_root() {
    // The mount path a mapping answers is where the pane lands and the root the direct
    // `SmbVolume` reads its paths under, so it must be the drive table's canonical app root:
    // a `Z:` or `Z:\` spelling there put the pane on "Path not found: Z://Z:/" (2026-12-08).
    let root = drive_root('Z');
    assert_eq!(root, "Z:/");
    assert!(
        cmdr_fs::app_path::AppPath::from_normalized_as(&root, cmdr_fs::app_path::PathFlavor::Windows).is_ok(),
        "{root} is a canonical drive root"
    );
    let mapped = mapped_shares(&[row(&root, "//testnas.local/public/", "smbfs")], |fs| fs == "smbfs");
    assert_eq!(mapped[0].root, root, "Disconnect finds the drive by the same root");
    assert_eq!(mapped[0].device(), "Z:");
}

#[test]
fn share_names_fold_case_and_normalization() {
    assert!(same_share("Public", "public"));
    assert!(same_share("cafe\u{301}", "Café"));
    assert!(!same_share("public", "private"));
}
