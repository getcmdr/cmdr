//! Tests for the `cmdr://logs` builder: option parsing, line selection, the
//! `since` timestamp filter, and the mandatory PII redaction contract.

use crate::tools::resources::logs::{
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

/// Opening a folder logs its path, so a line that kept the folder's name would let an agent count
/// and date a person's visits to it. Every folder reads the same, a common name and home included.
#[test]
fn a_folder_someone_opened_reads_as_any_other_folder() {
    let opts = LogOptions {
        since_iso: None,
        filter: None,
        limit: LOG_DEFAULT_LIMIT,
    };
    // As the listing engine and the pane write it.
    let lines_about = |folder: &str| {
        select_log_lines(
            &format!(
                "2026-05-31T08:30:01.000+02:00 DEBUG read_directory_with_progress: listing_id=1, volume_id=root, path={folder}\n\
                 2026-05-31T08:30:02.000+02:00 DEBUG [FilePane] loadDirectory called: paneId=left, volumeId=root, path={folder}, selectName=undefined\n\
                 2026-05-31T08:30:03.000+02:00 INFO switching to root volume with path: {folder}\n\
                 2026-05-31T08:30:04.000+02:00 INFO listed \"{folder}\" ({folder})"
            ),
            false,
            &opts,
        )
    };

    let any = lines_about("/tmp");
    assert!(any.contains("volumeId=root, path=<dir>, selectName="), "{any}");
    for folder in [
        "/Users/test_user_8",
        "/Users/test_user_8/",
        "/Users/test_user_8/Documents",
        "/Users/test_user_8/Downloads/",
        "/Applications",
        "/",
    ] {
        assert_eq!(lines_about(folder), any, "{folder}");
    }
    let deep = lines_about("/Users/test_user_8/Library/Application Support");
    assert_eq!(deep, any);

    // What isn't an opened folder stays readable: a file's folder, a count, a module.
    let raw = "2026-05-31T08:30:05.000+02:00 INFO cmdr_lib::copy wrote 3 / 10 to /Users/test_user_8/Documents/plan.pdf";
    assert_eq!(
        select_log_lines(raw, false, &opts),
        "2026-05-31T08:30:05.000+02:00 INFO cmdr_lib::copy wrote 3 / 10 to $HOME/Documents/<file>.pdf"
    );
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
