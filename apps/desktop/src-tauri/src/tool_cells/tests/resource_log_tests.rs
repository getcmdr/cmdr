//! Tests for the `cmdr://logs` builder: option parsing, line selection, the
//! `since` timestamp filter, and the mandatory PII redaction contract.

use cmdr_tools::testing::resources::logs::{
    LOG_DEFAULT_LIMIT, LOG_MAX_LIMIT, LogOptions, line_timestamp_passes_since, parse_log_options, select_log_lines,
};

/// The `cmdr://logs` resource must apply its compatibility sanitizer before returning. A
/// loopback caller with no filesystem read shouldn't be able to lift home paths, emails, or
/// SMB URIs out of the log.
#[test]
fn select_log_lines_redacts_pii() {
    let opts = LogOptions {
        since_iso: None,
        filter: None,
        limit: LOG_DEFAULT_LIMIT,
    };
    let raw = "2026-05-31T08:30:02.000+02:00 INFO listing /Users/test_user_8/SecretProject/budget.pdf\n\
               2026-05-31T08:30:03.000+02:00 WARN contact test_user_12.doe@example.com about smb://testnas.local/share/private/file.txt";

    let out = select_log_lines(raw, false, &opts);

    // Raw PII must be gone.
    assert!(!out.contains("/Users/test_user_8/"), "home path leaked: {out}");
    assert!(!out.contains("SecretProject"), "custom dir name leaked: {out}");
    assert!(!out.contains("test_user_12.doe@example.com"), "email leaked: {out}");
    assert!(!out.contains("/share/private/"), "SMB share tail leaked: {out}");
    // Redaction tokens present (path-shape preserved).
    assert!(out.contains("$HOME/"), "expected redacted home token: {out}");
    assert!(out.contains("<email>"), "expected redacted email token: {out}");
    // Non-PII log structure survives.
    assert!(out.contains("INFO listing"), "log structure dropped: {out}");
    assert!(out.contains("WARN contact"), "log structure dropped: {out}");
}

#[test]
fn select_log_lines_redact_remote_references_and_ids_with_bare_tokens() {
    let opts = LogOptions {
        since_iso: None,
        filter: None,
        limit: LOG_DEFAULT_LIMIT,
    };
    let raw = "2026-05-31T08:30:02.000+02:00 INFO sftp://test_user_1:secret@files.example.test:2222/home/test_user_1/report.pdf?token=secret#customer\n\
               2026-05-31T08:30:03.000+02:00 WARN webdav://testnas.local/dav/test_user_1/report.pdf?owner=test_user_1@example.test#customer\n\
               2026-05-31T08:30:04.000+02:00 INFO volume smb-nas-private-445-client-0123456789abcdef";

    assert_eq!(
        select_log_lines(raw, false, &opts),
        "2026-05-31T08:30:02.000+02:00 INFO sftp://<user>:<credential>@<host>:2222/<dir>/<dir>/<file>.pdf?<query>=<query>#<fragment>\n\
         2026-05-31T08:30:03.000+02:00 WARN webdav://<host>.local/<dir>/<dir>/<file>.pdf?<query>=<query>#<fragment>\n\
         2026-05-31T08:30:04.000+02:00 INFO volume smb-<volume-id>"
    );
}

/// The filter reads what the caller gets back, never the raw line: otherwise a caller could probe
/// whether a path appears in the log by watching the line count.
#[test]
fn select_log_lines_filters_the_redacted_text() {
    let raw = "2026-05-31T08:30:01.000+02:00 INFO listing /Users/test_user_8/SecretProject/budget.pdf\n\
               2026-05-31T08:30:02.000+02:00 INFO listing /Users/test_user_8/Documents/plan.pdf\n\
               2026-05-31T08:30:03.000+02:00 INFO listing /Users/test_user_8/Documents/other.pdf\n\
               2026-05-31T08:30:04.000+02:00 INFO listed 3 entries";
    let filtered = |filter: &str, limit: usize| {
        let opts = LogOptions {
            since_iso: None,
            filter: Some(filter.to_string()),
            limit,
        };
        select_log_lines(raw, false, &opts)
    };

    assert_eq!(filtered("SecretProject", 100), "", "a raw name matches nothing");
    assert_eq!(filtered("/Users/test_user_8", 100), "");
    // A filter on the redacted text works, and the limit keeps the newest matches.
    assert_eq!(
        filtered("$HOME/Documents", 1),
        "2026-05-31T08:30:03.000+02:00 INFO listing $HOME/Documents/<file>.pdf"
    );
    assert_eq!(filtered("$HOME/", 100).lines().count(), 3);
}

/// The log view's answer to one message.
fn viewed(message: &str) -> String {
    let opts = LogOptions {
        since_iso: None,
        filter: None,
        limit: LOG_DEFAULT_LIMIT,
    };
    let head = "2026-05-31T08:30:01.000+02:00 INFO cmdr_lib::pane  ";
    let line = select_log_lines(&format!("{head}{message}"), false, &opts);
    line.strip_prefix(head).expect("the head stays").to_string()
}

/// Opening a folder logs its path, so a line that kept anything of it would let an agent count and date
/// a person's visits to it. Every folder reads the same: one with a common name, home, a drive, and a
/// folder whose own name was a token already, since a drive can be the only one there.
#[test]
fn a_folder_someone_opened_reads_as_any_other_folder() {
    // As the listing engine and the pane write it.
    let lines_about = |folder: &str| {
        [
            format!("read_directory_with_progress: listing_id=1, volume_id=root, path={folder}"),
            format!("[FilePane] loadDirectory called: paneId=left, volumeId=root, path={folder}, selectName=undefined"),
            format!("switching to root volume with path: {folder}"),
            format!("listed \"{folder}\" ({folder})"),
            format!("{{\"path\":\"{folder}\",\"timedOut\":false}}"),
        ]
        .map(|message| viewed(&message))
    };

    let any = lines_about("/tmp");
    assert_eq!(
        any[0],
        "read_directory_with_progress: listing_id=1, volume_id=root, path=<dir>"
    );
    for folder in [
        "/Users/test_user_8",
        "/Users/test_user_8/",
        "/Users/test_user_8/Documents",
        "/Users/test_user_8/Downloads/",
        "/Users/test_user_8/Taxes \u{201c}2024\u{201d} archive",
        "/Users/test_user_8/Library/Application Support",
        "/Users/test_user_8/Library/Mobile Documents",
        "/Users/test_user_8/Library/Mobile Documents/com~apple~CloudDocs",
        "/Users/test_user_8/Library/CloudStorage/Dropbox",
        "/Users/test_user_8/.ssh",
        "/home/test_user_8/Pictures",
        "/Applications",
        "/Volumes/Backup",
        "/Volumes/My Backup Drive/2024",
        "/Volumes/Backup/.Trashes",
        "/media/stick",
        "/",
        "~",
        "~/Documents",
        // Windows: as the app spells a path, and as the OS does.
        "C:/Users/test_user_8/Documents",
        "C:/Users/test_user_8",
        "C:/",
        "D:/Photos",
        "//testnas/photos",
    ] {
        assert_eq!(lines_about(folder), any, "{folder}");
    }
    // Where the line's writer says it's a folder, one with a dot in its name too.
    let marked = cmdr_fs::log_private::LogPrivate::dir_path("/Users/test_user_8/code/old.git");
    assert_eq!(
        viewed(&format!("path={marked}, selectName=")),
        "path=<dir>, selectName="
    );
    for folder in ["D:\\", "\\\\testnas\\photos\\2024", "C:\\Users\\test_user_8"] {
        assert_eq!(viewed(&format!("opened {folder}")), "opened <dir>");
    }
    for folder in [
        "/Users/test_user_8/Documents",
        "C:/Users/test_user_8/Documents",
        "~/Documents",
    ] {
        assert_eq!(viewed(&format!("root:{folder}")), "root:<dir>", "{folder}");
        assert_eq!(
            viewed(&format!("moved {folder} -> {folder}")),
            "moved <dir> -> <dir>",
            "{folder}"
        );
    }
    assert_eq!(viewed("opened C:\\Users\\test_user_8\\Documents."), "opened <dir>.");
    assert_eq!(
        viewed("path=\"C:\\\\Users\\\\test_user_8\\\\Documents\""),
        "path=\"<dir>\""
    );
}

/// A folder on a server keeps only how it's reached.
#[test]
fn a_folder_on_a_server_reads_as_any_other_there() {
    for (folder, shown) in [
        ("smb://testnas.local/photos", "smb://<dir>"),
        ("smb://test_user_8@testnas.local:445/photos/2024", "smb://<dir>"),
        (
            "sftp://test_user_8@files.example.test:22/home/test_user_8",
            "sftp://<dir>",
        ),
        ("sftp://files.example.test/", "sftp://<dir>"),
        ("webdav://testnas.local/dav/Documents", "webdav://<dir>"),
        ("s3://bucket/prefix/", "s3://<dir>"),
    ] {
        assert_eq!(viewed(&format!("path={folder}, x=1")), format!("path={shown}, x=1"));
    }
    assert_eq!(
        viewed("opened file:///Users/test_user_8/Documents"),
        "opened file://<dir>"
    );
    // A phone's address loses its scheme to the redactor, and a relative path its root.
    assert_eq!(
        viewed("path=adb://emulator-5554/sdcard/Download, x=1"),
        "path=<dir>, x=1"
    );
    assert_eq!(viewed("smb_path=\"docs/2024\", x=1"), "smb_path=\"<dir>\", x=1");
    // A server by itself and a file on it are no folder someone opened.
    assert_eq!(
        viewed("connecting to smb://testnas.local"),
        "connecting to smb://<host>.local"
    );
    assert_eq!(
        viewed("reading sftp://files.example.test/home/a.pdf"),
        "reading sftp://<host>/<dir>/<file>.pdf"
    );
}

/// How many items a folder holds says which one it is, so a line about one only says roughly.
#[test]
fn a_listings_count_doesnt_say_which_folder_it_was() {
    let line = |entries: u32| {
        viewed(&format!(
            "listing_done path=/Users/test_user_8/Work entries={entries} read_dir_ms=1234"
        ))
    };
    assert_eq!(line(48_211), "listing_done path=<dir> entries=~10000 read_dir_ms=1234");
    assert_eq!(line(0), "listing_done path=<dir> entries=0 read_dir_ms=1234");
    assert_eq!(line(3), line(7));
    // A count beside no folder is only a count.
    assert_eq!(viewed("saved entries=48211"), "saved entries=48211");
}

/// What an agent needs to help with a problem stays: files with the folders around them, codes, counts,
/// modules, and anything that only looks like a path.
#[test]
fn a_line_that_names_no_folder_someone_opened_stays_as_it_was() {
    for (message, shown) in [
        (
            "wrote 3 / 10 to /Users/test_user_8/Documents/plan.pdf",
            "wrote 3 / 10 to $HOME/Documents/<file>.pdf",
        ),
        (
            "copied /Users/test_user_8/Library/Mobile Documents/com~apple~CloudDocs/a.pdf",
            "copied $HOME/Library/Mobile Documents/<dir>/<file>.pdf",
        ),
        (
            "copied C:/Users/test_user_8/Documents/a.pdf",
            "copied C:$HOME/Documents/<file>.pdf",
        ),
        (
            "12 MB/s and/or n/a, about ~ 5 or ~1000, size=~3",
            "12 MB/s and/or n/a, about ~ 5 or ~1000, size=~3",
        ),
        (
            "asked https://api.example.test/v1/models",
            "asked https://<host>/<dir>/<dir>",
        ),
        (
            "Listing of /Users/test_user_8/Documents refused access: code=13",
            "Listing of <dir>: code=13",
        ),
    ] {
        assert_eq!(viewed(message), shown);
    }
}

#[test]
fn parse_log_options_defaults_and_clamping() {
    let opts = parse_log_options(None);
    assert_eq!(opts.limit, LOG_DEFAULT_LIMIT);
    assert!(opts.since_iso.is_none());
    assert!(opts.filter.is_none());

    let opts = parse_log_options(Some("limit=99999"));
    assert_eq!(opts.limit, LOG_MAX_LIMIT, "limit should clamp to max");

    let opts = parse_log_options(Some("limit=0"));
    assert_eq!(opts.limit, 1, "limit should floor at 1 (zero is meaningless)");
}

#[test]
fn parse_log_options_decodes_percent() {
    let opts = parse_log_options(Some("filter=hello%20world&since=2026-05-19T08%3A30%3A00.000%2B02%3A00"));
    assert_eq!(opts.filter.as_deref(), Some("hello world"));
    assert_eq!(opts.since_iso.as_deref(), Some("2026-05-19T08:30:00.000+02:00"));
}

#[test]
fn line_timestamp_passes_since_basic() {
    let line = "2026-05-19T08:30:02.000+02:00 INFO foo";
    assert!(line_timestamp_passes_since(line, "2026-05-19T08:30:01.000+02:00"));
    assert!(!line_timestamp_passes_since(line, "2026-05-19T08:30:02.000+02:00"));
    assert!(!line_timestamp_passes_since(line, "2026-05-19T08:30:03.000+02:00"));
}

#[test]
fn line_timestamp_passes_since_keeps_lines_without_timestamp() {
    // A panic line that doesn't start with a timestamp must not be dropped.
    assert!(line_timestamp_passes_since(
        "thread main panicked at ...",
        "2026-05-19T08:30:00.000+02:00"
    ));
    // Empty line: keep.
    assert!(line_timestamp_passes_since("", "2026-05-19T08:30:00.000+02:00"));
}
