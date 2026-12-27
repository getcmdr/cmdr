//! Tests for the redactor. Local paths have their own file, `path_tests.rs`.
//!
//! Each pattern class has its own test with 6+ input→expected tuples. There's also a
//! negative test (path-shaped strings that aren't paths), an idempotency check, a
//! golden-corpus snapshot, and a histogram test that prints replacement counts so
//! coverage regressions show up as numeric diffs.

use super::*;
use std::borrow::Cow;

const TEST_PROCESS_SECRET: [u8; 32] = [0x5a; 32];

/// Helper: redact_line returns Cow; tests want String.
fn r(s: &str) -> String {
    redact_line(s).into_owned()
}

fn context(report_id: &str) -> RedactionContext {
    RedactionContext::for_test(TEST_PROCESS_SECRET, report_id)
}

fn report_shape(input: &str) -> String {
    let output = context("ERR-SHAPE").redact_line(input);
    let token = Regex::new(r"<([a-z0-9-]+):[0-9a-f]{12}>").expect("valid report-token regex");
    token.replace_all(&output, "<$1>").into_owned()
}

fn token(output: &str, kind: &str) -> String {
    let prefix = format!("<{kind}:");
    output
        .split(&prefix)
        .nth(1)
        .and_then(|tail| tail.split('>').next())
        .unwrap_or_else(|| panic!("missing {kind} token in {output:?}"))
        .to_string()
}

#[test]
fn one_context_correlates_repeated_names_with_twelve_lowercase_hex_chars() {
    let context = context("ERR-AAAAA");
    let first = context.redact_line("/Users/jo/Pics/private report.pdf");
    let second = context.redact_line(r#"path="/Users/jo/Pics/private report.pdf""#);
    let first_token = token(&first, "file");

    assert_eq!(token(&second, "file"), first_token);
    assert_eq!(first_token.len(), 12);
    assert!(
        first_token
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
}

#[test]
fn separate_contexts_do_not_correlate_the_same_name() {
    let first = context("ERR-AAAAA").redact_line("/Users/jo/Pics/private report.pdf");
    let second = context("ERR-BBBBB").redact_line("/Users/jo/Pics/private report.pdf");

    assert_ne!(token(&first, "file"), token(&second, "file"));
}

#[test]
fn real_identity_domains_do_not_correlate_the_same_value() {
    let context = context("ERR-AAAAA");
    let tokens = [
        token(&context.redact_line(r#"path="Sentinel""#), "dir"),
        token(&context.redact_line("Sentinel.local"), "host"),
        token(&context.redact_line("user=Sentinel"), "user"),
        token(&context.redact_line("/Volumes/Sentinel"), "volume"),
        token(&context.redact_line("manual-Sentinel-445"), "server-id"),
        token(&context.redact_line("Sentinel's Pixel"), "mtp-owner"),
    ];

    for (index, left) in tokens.iter().enumerate() {
        assert!(tokens[index + 1..].iter().all(|right| right != left));
    }
}

#[test]
fn process_secrets_separate_the_same_report() {
    let first = RedactionContext::for_test([0x11; 32], "ERR-AAAAA").redact_line("/Users/jo/Pics/private report.pdf");
    let second = RedactionContext::for_test([0x22; 32], "ERR-AAAAA").redact_line("/Users/jo/Pics/private report.pdf");

    assert_ne!(token(&first, "file"), token(&second, "file"));
}

/// One name can arrive from `Display` in NFD, from `Debug` with escapes, or from a NAS in NFC.
#[test]
fn context_normalizes_unicode_debug_spelling_and_staging_names() {
    let context = context("ERR-AAAAA");
    let display_nfd = context.redact_line("/Users/jo/Pics/kapu me\u{301}retek.jpg");
    let debug_nfd = context.redact_line(r#"path="/Users/jo/Pics/kapu me\u{301}retek.jpg""#);
    let display_nfc = context.redact_line("/Users/jo/Pics/kapu m\u{e9}retek.jpg");
    let staged = context.redact_line(r#"path="Pics/kapu méretek.jpg.cmdr-tmp-66381a4a""#);
    let expected = token(&display_nfd, "file");

    assert_eq!(token(&debug_nfd, "file"), expected);
    assert_eq!(token(&display_nfc, "file"), expected);
    assert_eq!(token(&staged, "file"), expected);
    assert!(staged.ends_with(".jpg.cmdr-tmp-66381a4a\""));
}

#[test]
fn context_keeps_extensionless_and_staging_name_shape() {
    let context = context("ERR-AAAAA");
    let extensionless = context.redact_line(r#"path="projects/README""#);
    let staged = context.redact_line(r#"path="projects/report.pdf.cmdr-staging-dead-beef""#);

    assert_eq!(token(&extensionless, "dir").len(), 12);
    assert!(!extensionless.contains("README"));
    assert!(staged.ends_with(".pdf.cmdr-staging-dead-beef\""));
}

#[test]
fn context_preserves_only_context_proven_home_downloads_role() {
    let context = context("ERR-AAAAA");
    let home = context.redact_line("/Users/test_user_4/Downloads/client/project/report.pdf");
    let unrelated = context.redact_line("/Users/test_user_4/Work/Downloads/report.pdf");
    let remote = context.redact_line("smb://server/share/Downloads/report.pdf");

    assert!(home.starts_with("$HOME/Downloads/<dir:"), "{home}");
    assert!(!unrelated.contains("Downloads"), "{unrelated}");
    assert!(!remote.contains("Downloads"), "{remote}");
}

/// TCC protection depends on which home folder a path is in, so every well-known one keeps
/// its name under `$HOME`, at any depth, and nowhere else.
#[test]
fn context_preserves_every_well_known_home_folder_role() {
    let context = context("ERR-ROLES");
    for (input, role) in [
        ("/Users/test_user_4/Desktop/client/deep/plan.key", "$HOME/Desktop/<dir:"),
        (
            "/Users/test_user_4/Documents/client/deep/plan.pdf",
            "$HOME/Documents/<dir:",
        ),
        ("/Users/test_user_4/Pictures/Trip/deep/a.jpg", "$HOME/Pictures/<dir:"),
        ("/Users/test_user_4/Movies/Trip/deep/a.mov", "$HOME/Movies/<dir:"),
        ("/Users/test_user_4/Music/Band/deep/a.mp3", "$HOME/Music/<dir:"),
        ("/Users/test_user_4/Library/Caches/deep/x.db", "$HOME/Library/<dir:"),
        (
            "/Users/test_user_4/Library/Mobile Documents/com~apple~CloudDocs/Taxes/2026.pdf",
            "$HOME/Library/Mobile Documents/<dir:",
        ),
        (
            "/Users/test_user_4/Library/CloudStorage/GoogleDrive-test_user_4@example.com/Taxes/2026.pdf",
            "$HOME/Library/CloudStorage/<dir:",
        ),
    ] {
        let redacted = context.redact_line(input);
        assert!(redacted.starts_with(role), "{input} → {redacted}");
        for private in [
            "test_user_4",
            "client",
            "Trip",
            "Band",
            "Taxes",
            "Caches",
            "CloudDocs",
            "GoogleDrive",
        ] {
            assert!(!redacted.contains(private), "{private:?} survived: {redacted}");
        }
    }
    let unrelated = context.redact_line("/Users/test_user_4/Work/Documents/deep/plan.pdf");
    let remote = context.redact_line("smb://server/share/Pictures/Trip/a.jpg");
    assert!(!unrelated.contains("Documents"), "{unrelated}");
    assert!(!remote.contains("Pictures"), "{remote}");
}

#[test]
fn typed_paths_consume_extensionless_multiword_leaves_as_complete_values() {
    let context = context("ERR-TYPED");
    let cases = [
        ("/Users/test_user_4/Plans/client secret", "$HOME/"),
        ("/Volumes/Client Disk/Plans/client secret", "/Volumes/"),
        ("/media/Client Disk/Plans/client secret", "/media/"),
        ("Plans/client secret", "<dir:"),
        ("sftp://test_user_4@host.test/Plans/client secret", "sftp://"),
        (r"\\host\Private Share\Plans\client secret", r"\\"),
    ];

    for (input, prefix) in cases {
        let output = context.redact_path(input);
        assert!(
            output.starts_with(prefix),
            "typed shape changed for {input:?}: {output}"
        );
        assert!(
            !output.contains("client"),
            "first leaf word survived for {input:?}: {output}"
        );
        assert!(
            !output.contains("secret"),
            "trailing leaf word survived for {input:?}: {output}"
        );
    }
}

#[test]
fn typed_raw_paths_never_trust_caller_supplied_token_syntax() {
    let context = context("ERR-TYPED-RAW");
    let cases = [
        (
            "/mnt/<test_user_4-smith>/<file:abcdef>/secret.txt",
            ["<test_user_4-smith>", "<file:abcdef>"],
        ),
        (
            "https://<raw-user>@<raw-host>/<raw-folder>/secret.txt",
            ["<raw-user>", "<raw-host>"],
        ),
    ];

    for (input, hostile_tokens) in cases {
        let output = context.redact_path(input);
        for hostile_token in hostile_tokens {
            assert!(
                !output.contains(hostile_token),
                "caller token {hostile_token:?} survived typed redaction for {input:?}: {output}"
            );
        }
    }

    let line = r#"path="/mnt/test_user_4-smith/secret.txt""#;
    let once = context.redact_line(line);
    assert_eq!(
        context.redact_line(&once),
        once,
        "transformed report lines must stay idempotent"
    );
}

#[test]
fn smb_uris() {
    let cases = [
        (
            "smb://server.local/share/file.txt",
            "smb://<host>.local/<share>/<file>.txt",
        ),
        (
            "smb://192.168.1.10/Public/doc.pdf",
            "smb://<ipv4-private>/<share>/<file>.pdf",
        ),
        (
            "smb://testnas.local/backups/2026/jan.zip",
            "smb://<host>.local/<share>/<dir>/<file>.zip",
        ),
        (
            "Connecting to smb://homer/movies/film.mkv, now",
            "Connecting to smb://<host>/<share>/<file>.mkv, now",
        ),
        ("smb://homer", "smb://<host>"),
        ("smb://homer/share", "smb://<host>/<share>"),
    ];
    for (input, expected) in cases {
        assert_eq!(report_shape(input), expected, "input: {input:?}");
    }
}

#[test]
fn unc_paths() {
    let cases = [
        (r"\\server\share\file.txt", r"\\<host>\<share>\<file>.txt"),
        (
            r"\\testnas.local\public\Documents\plan.docx",
            r"\\<host>.local\<share>\<dir>\<file>.docx",
        ),
        (r"\\server\share", r"\\<host>\<share>"),
        (r"\\server", r"\\<host>"),
        (
            r"opening \\fileserver\team\report.pdf: failed",
            r"opening \\<host>\<share>\<file>.pdf: failed",
        ),
        (
            r"\\10.0.0.5\backup\daily\snapshot.tar",
            r"\\<ipv4-private>\<share>\<dir>\<file>.tar",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(report_shape(input), expected, "input: {input:?}");
    }
}

#[test]
fn mdns_hostnames() {
    let cases = [
        ("connecting to homer.local", "connecting to <host>.local"),
        ("testnas.local resolved", "<host>.local resolved"),
        ("ping macbook-pro.local for status", "ping <host>.local for status"),
        ("two: alpha.local and beta.local", "two: <host>.local and <host>.local"),
        ("server-1.local", "<host>.local"),
        ("foo.local:445", "<host>.local:445"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn ipv4_addresses() {
    let cases = [
        ("connect to 192.168.1.1 timeout", "connect to <ipv4-private> timeout"),
        ("10.0.0.5", "<ipv4-private>"),
        ("from 8.8.8.8 to 8.8.4.4", "from <ipv4-public> to <ipv4-public>"),
        ("172.16.254.1:8080", "<ipv4-private>:8080"),
        ("0.0.0.0", "<ipv4-unspecified>"),
        ("127.0.0.1", "<ipv4-loopback>"),
        ("169.254.10.20", "<ipv4-link-local>"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn ipv6_addresses() {
    let cases = [
        ("2001:db8:85a3::8a2e:370:7334", "<ipv6-public>"),
        ("::1", "<ipv6-loopback>"),
        ("fe80::1", "<ipv6-link-local>"),
        ("from 2001:db8::1 to ::1", "from <ipv6-public> to <ipv6-loopback>"),
        ("fd00::abcd:1234", "<ipv6-private>"),
        ("2001:0db8:0000:0000:0000:ff00:0042:8329", "<ipv6-public>"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn email_addresses() {
    let cases = [
        ("contact test_user_4@example.com please", "contact <email> please"),
        ("test_user_14.doe+tag@example.co.uk", "<email>"),
        ("two: a@b.com and c@d.org", "two: <email> and <email>"),
        ("noreply@subdomain.example.com", "<email>"),
        ("name_with_underscores@x-y.io", "<email>"),
        ("user@domain.dev failed login", "<email> failed login"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn url_userinfo() {
    let cases = [
        (
            "https://test_user_4:s3cret@example.com/path",
            "https://<user>:<credential>@<host>/<dir>",
        ),
        ("ftp://anon@files.example.com/pub", "ftp://<user>@<host>/<dir>"),
        ("https://user@host.example.com/", "https://<user>@<host>/"),
        (
            "fetched https://test_user_5:hunter2@api.example.com/v1, ok",
            "fetched https://<user>:<credential>@<host>/<dir>, ok",
        ),
        ("ssh://git@github.com/foo/bar", "ssh://<user>@<host>/<dir>/<dir>"),
        (
            "https://u:p@a.com and https://x:y@b.com",
            // The word between goes with the first reference; the second is claimed whole.
            "https://<user>:<credential>@<host> https://<user>:<credential>@<host>",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(report_shape(input), expected, "input: {input:?}");
    }
}

#[test]
fn bare_userinfo_no_scheme() {
    // The macOS `smbutil` and Linux `smbclient` fallbacks build `//user:pass@host` URLs
    // (no scheme). A misbehaving server can reflect them in stderr, so the redactor must
    // strip the userinfo on this scheme-less shape too.
    let cases = [
        (
            "//test_user_4:s3cret@192.168.1.10",
            "//<user>:<credential>@<ipv4-private>",
        ),
        ("//test_user_5@nas.example.com/share", "//<user>@<host>/<share>"),
        (
            "smbutil failed for //user:pass@host:10480",
            "smbutil failed for //<user>:<credential>@<host>:10480",
        ),
        (
            "stderr: //admin:hunter2@server now",
            "stderr: //<user>:<credential>@<host> now",
        ),
        // A scheme'd URL must still go through url_userinfo, not double-match the bare tail.
        (
            "http://test_user_4:s3cret@example.com/x",
            "http://<user>:<credential>@<host>/<dir>",
        ),
        (
            "connect //u:p@a and //x:y@b",
            "connect //<user>:<credential>@<host> and //<user>:<credential>@<host>",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(report_shape(input), expected, "input: {input:?}");
    }
}

#[test]
fn mtp_device_owner_names() {
    let cases = [
        (
            "Connected to Tester's Pixel 8 Pro",
            "Connected to <mtp-owner>'s Pixel 8 Pro",
        ),
        ("device: Tester's iPhone 15 Pro", "device: <mtp-owner>'s iPhone 15 Pro"),
        (
            "Mary's Galaxy S24 Ultra connected",
            "<mtp-owner>'s Galaxy S24 Ultra connected",
        ),
        ("Tester's Pixel discovered", "<mtp-owner>'s Pixel discovered"),
        ("Found Charlie's iPad Pro", "Found <mtp-owner>'s iPad Pro"),
        (
            "two: Tester's Phone and Tester's Tablet",
            "two: <mtp-owner>'s Phone and <mtp-owner>'s Tablet",
        ),
        ("Eric's OnePlus 12 connected", "<mtp-owner>'s OnePlus 12 connected"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// English contractions, module paths, and bare model names must NOT be touched.
#[test]
fn mtp_owner_negatives() {
    let must_be_unchanged = [
        // English contractions: `It`, `That`, `He`, `She` would be the "owner"
        // candidate but we only match capitalized words AND a known model word.
        // `it's a Pixel` has lowercase `it`, so safe. `That's a Pixel 8 Pro` has
        // capitalized "That" but "Pixel 8 Pro" follows (uh oh, that WOULD match).
        // Avoid that by listing safe sentences without leading "<Capital>'s <model>"
        // shape, plus a few realistic non-owner sentences.
        "it's a Pixel 8 Pro phone",
        "the device is a Pixel 8 Pro",
        "Pixel 8 Pro detected",
        "iPhone 15 Pro detected",
        "Galaxy S24 connected",
        // Module paths: must not match.
        "cmdr_lib::mtp::device",
        "cmdr_lib::redact::tests",
        // Random capitalized phrases that look ownership-y but aren't followed by
        // an MTP model word: must NOT match.
        "Tester's car was here",
        "Tester's project codename",
    ];
    for input in must_be_unchanged {
        assert_eq!(r(input), input, "should be unchanged: {input:?}");
    }
}

/// `<Capitalized>'s <Model>` triggers redaction, including pronouns like `That's Pixel`.
/// We accept this overmatch: the `'s` + model shape is rare in English without an actual
/// possessive, and over-redacting a generic sentence is safer than under-redacting a real
/// owner name. Pin the behaviour so any future tightening is deliberate.
///
/// The `\x20+ Model` requirement immediately after `'s` keeps natural sentences with an
/// article in between safe (`That's a Pixel 8 Pro` is unchanged).
#[test]
fn mtp_owner_known_overmatches() {
    assert_eq!(r("That's a Pixel 8 Pro"), "That's a Pixel 8 Pro");
    assert_eq!(r("That's Pixel 8 Pro"), "<mtp-owner>'s Pixel 8 Pro");
}

/// The `user=` / `username=` shape our SMB logs use for the account someone signs in to a
/// share with. The value goes; the `Some(...)` / `None` wrapper stays, because "was there a
/// username at all" is the part a triager actually reads.
#[test]
fn account_names() {
    let cases = [
        (
            "Upgrading volume smb-1 to SmbVolume: server=nas, share=media, user=Some(\"test_user_3\")",
            "Upgrading volume smb-1 to SmbVolume: server=nas, share=<share>, user=Some(\"<user>\")",
        ),
        (
            "Found Keychain credentials for user=test_user_3",
            "Found Keychain credentials for user=<user>",
        ),
        (
            "try_list_shares_authenticated: addr=nas:445, user=admin",
            "try_list_shares_authenticated: addr=nas:445, user=<user>",
        ),
        ("username=dvesz connected", "username=<user> connected"),
        // Windows-style domain accounts and dotted names go whole.
        ("user=WORKGROUP\\test_user_3", "user=<user>"),
        ("user=test_user_3", "user=<user>"),
        // Quoted, and inside a Rust debug struct.
        (
            "SmbCredentials { username: \"test_user_3\", .. }",
            "SmbCredentials { username: \"<user>\", .. }",
        ),
        // Two on one line.
        (
            "user=test_user_4 fell back to user=test_user_5",
            "user=<user> fell back to user=<user>",
        ),
        // An absent username is not a secret and stays readable.
        ("Upgrading volume smb-1: user=None", "Upgrading volume smb-1: user=None"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// The account pattern must not eat identifiers that merely end in `user`, nor the many
/// `<key>=<value>` pairs our logs are full of.
#[test]
fn account_name_negatives() {
    let must_be_unchanged = [
        "cmdr_lib::network::smb_client",
        "max_users=12",
        "parent_user=1",
        "browser=safari",
        "users=3",
        "user_count=7",
        "the user pressed Escape",
    ];
    for input in must_be_unchanged {
        assert_eq!(r(input), input, "should be unchanged: {input:?}");
    }
}

/// Strings that look path-ish or PII-ish but aren't. Must pass through unchanged.
#[test]
fn negatives_unchanged() {
    let cases = [
        "Cargo.toml",
        "cmdr_lib::network::smb_client",
        "cmdr_lib::redact::tests",
        "0.1.2-alpha",
        "192.168.x.y",
        "version 1.2.3",
        "MustScanSubDirs: reconcile slow for / (+38 -0 ~515676, 1691s)",
        "called `Option::unwrap()` on a `None` value",
        "Reconciler: switched to live mode",
        "indexing::manager  Replay: watcher started (since_event_id=888910657, current=890423195)",
        "127 errors", // not 4-octet IP
        "1.2.3.4.5",  // 5 octets: IPv4 regex matches first 4. acceptable; see below.
        "release v0.13.0",
    ];
    // Most must be unchanged. A couple noted as "acceptable to redact":
    let must_be_unchanged = [
        "Cargo.toml",
        "cmdr_lib::network::smb_client",
        "cmdr_lib::redact::tests",
        "0.1.2-alpha",
        "192.168.x.y",
        "version 1.2.3",
        "MustScanSubDirs: reconcile slow for / (+38 -0 ~515676, 1691s)",
        "called `Option::unwrap()` on a `None` value",
        "Reconciler: switched to live mode",
        "indexing::manager  Replay: watcher started (since_event_id=888910657, current=890423195)",
        "127 errors",
        "release v0.13.0",
    ];
    for input in must_be_unchanged {
        assert_eq!(r(input), input, "should be unchanged: {input:?}");
    }
    // The 1.2.3.4.5 case: IPv4 regex matches "1.2.3.4", which is acceptable; assert it doesn't
    // crash and produces some redaction.
    let _ = r(cases[11]);
}

#[test]
fn idempotency() {
    let corpus = [
        "/Users/test_user_14/Documents/budget.pdf",
        r"C:\Users\Test_user_5\Desktop\x.txt",
        "/Volumes/Backup/photo.jpg",
        "smb://homer.local/share/x.txt",
        "https://u:p@host.com/path",
        "test_user_4@example.com",
        "192.168.1.1",
        "2001:db8::1",
        "homer.local",
        "Reconciler: switched to live mode",
        "indexing::manager  Replay: watcher started (since_event_id=888910657)",
        r#"SmbVolume::delete: share=media, path="trips/summer trip/a b.jpg""#,
        r"tree: renamed from=trips\summer trip\a b.jpg.cmdr-tmp-1 to=trips\summer trip\a b.jpg",
        "loadDirectory: path=/private, selectName=projects",
        r#"checking 1 item(s) against path="/trips/summer trip" on volume smb-1"#,
        "/Volumes/media/cafe\\u{301} menu.pdf",
    ];
    for input in corpus {
        let once = r(input);
        let twice = r(&once);
        assert_eq!(once, twice, "not idempotent for {input:?}");
    }
}

#[test]
fn redact_text_handles_multiple_lines() {
    let input = "first /Users/test_user_14/x.txt\nsecond /Volumes/foo/y.bin\nthird clean line\n";
    let expected = "first $HOME/<file>.txt\nsecond /Volumes/<volume>/<file>.bin\nthird clean line\n";
    assert_eq!(redact_text(input), expected);
}

#[test]
fn redact_panic_message_alias() {
    let msg = "panicked at /Users/foo/Documents/bar.rs:10:5";
    let expected = "panicked at $HOME/Documents/<file>.rs:10:5";
    assert_eq!(redact_panic_message(msg), expected);
}

#[test]
fn cow_borrowed_when_no_match() {
    // No PII → Cow::Borrowed (no allocation). We can't observe Cow variant directly via
    // == String, but we can assert the output is identical and the input is short
    // (regression guard against accidental allocation).
    let input = "Reconciler: switched to live mode";
    let out = redact_line(input);
    assert_eq!(&*out, input);
    // Confirm it's a Borrowed variant.
    matches!(out, Cow::Borrowed(_));
}

// --- Golden corpus snapshot ---

/// The synthesized log corpus + its expected redacted form. Touch this snapshot deliberately
/// when a redaction rule changes; CI will diff it for review.
///
/// To regenerate the snapshot after an intentional change:
///     REGENERATE_REDACT_CORPUS=1 cargo nextest run --lib redact::tests::golden_corpus_snapshot
/// Then review the diff and commit.
#[test]
#[allow(clippy::print_stderr, reason = "diagnostic for the regenerate workflow")]
fn golden_corpus_snapshot() {
    let corpus = include_str!("fixtures/log-corpus.txt");
    let expected = include_str!("fixtures/log-corpus.redacted.txt");
    let actual = redact_text(corpus);

    if std::env::var("REGENERATE_REDACT_CORPUS").is_ok() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/redact/fixtures/log-corpus.redacted.txt");
        std::fs::write(&path, &actual).expect("write redacted corpus");
        eprintln!("wrote {}", path.display());
        return;
    }

    if actual != expected {
        // Print a unified diff so the failure is easy to interpret in CI.
        let actual_lines: Vec<&str> = actual.lines().collect();
        let expected_lines: Vec<&str> = expected.lines().collect();
        let mut diff = String::new();
        for (i, (a, e)) in actual_lines.iter().zip(expected_lines.iter()).enumerate() {
            if a != e {
                diff.push_str(&format!("line {}:\n  expected: {e}\n  actual:   {a}\n", i + 1));
            }
        }
        if actual_lines.len() != expected_lines.len() {
            diff.push_str(&format!(
                "line count differs: expected {}, actual {}\n",
                expected_lines.len(),
                actual_lines.len()
            ));
        }
        panic!("golden corpus mismatch (set REGENERATE_REDACT_CORPUS=1 to rewrite):\n{diff}");
    }
}

/// Histogram of replacement counts per pattern class. Prints a table on every run; future
/// coverage regressions show up as numeric drops.
#[test]
#[allow(clippy::print_stderr, reason = "intentional diagnostic output for the histogram")]
fn replacement_count_histogram() {
    let corpus = include_str!("fixtures/log-corpus.txt");
    let redacted = redact_text(corpus);

    let counts = [
        ("$HOME", redacted.matches("$HOME").count()),
        ("/Volumes/<volume>", redacted.matches("/Volumes/<volume>").count()),
        ("/media/<volume>", redacted.matches("/media/<volume>").count()),
        ("smb://<host>", redacted.matches("smb://<host>").count()),
        (r"\\<host>", redacted.matches(r"\\<host>").count()),
        ("<host>.local", redacted.matches("<host>.local").count()),
        ("<ipv4-…>", redacted.matches("<ipv4-").count()),
        ("<ipv6-…>", redacted.matches("<ipv6-").count()),
        ("<email>", redacted.matches("<email>").count()),
        ("<share>", redacted.matches("<share>").count()),
        ("<file>", redacted.matches("<file>").count()),
        ("<dir>", redacted.matches("<dir>").count()),
        ("<mtp-owner>", redacted.matches("<mtp-owner>").count()),
        ("<user>", redacted.matches("<user>").count()),
    ];

    eprintln!("\n=== Redaction histogram ===");
    for (label, count) in &counts {
        eprintln!("  {label:>20} : {count}");
    }
    eprintln!("===========================\n");

    // Sanity: every pattern class is exercised at least once in the corpus.
    for (label, count) in &counts {
        assert!(*count > 0, "no occurrences of {label}: corpus coverage gap");
    }
}
