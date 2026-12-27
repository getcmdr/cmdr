//! Paths in a log line, one case table per shape: homes on each OS, mounted volumes and media, system
//! folders, names with spaces, numbers, or temp suffixes in them, and `key=` path fields.

use super::*;

fn r(s: &str) -> String {
    redact_line(s).into_owned()
}

#[test]
fn unix_home_paths() {
    let cases = [
        ("/Users/test_user_14/Documents/budget.pdf", "$HOME/Documents/<file>.pdf"),
        (
            "/Users/test_user_4/Downloads/installer.dmg",
            "$HOME/Downloads/<file>.dmg",
        ),
        // `id_rsa` has no extension-like suffix → labeled `<dir>` under the post-fix-7
        // heuristic. Acceptable trade-off: extensionless files (id_rsa, README, Makefile)
        // are rare in our log corpus, while extensionless directories are common, so
        // defaulting to `<dir>` reads more accurately on real triage data.
        ("/home/test_user_5/.ssh/id_rsa", "$HOME/<dir>/<dir>"),
        ("/Users/test_user_3/SecretProject/notes.md", "$HOME/<dir>/<file>.md"),
        (
            "Error reading /Users/foo/Desktop/screenshot.png: retrying",
            "Error reading $HOME/Desktop/<file>.png: retrying",
        ),
        (
            "two paths: /Users/a/Documents/x.txt, /Users/b/Downloads/y.zip; done",
            "two paths: $HOME/Documents/<file>.txt, $HOME/Downloads/<file>.zip; done",
        ),
        ("/Users/test_user_14", "$HOME"),
        (
            "/Users/test_user_3/Library/Application Support/com.veszelovszki.cmdr-dev",
            // `Library/Application Support` is a home role, kept whole under `$HOME`. The leaf
            // `com.veszelovszki.cmdr-dev` has dots but the trailing segment `cmdr-dev` contains
            // a `-` (not alnum), so `has_extension_like_suffix` returns false → leaf labeled
            // `<dir>` (correct: it IS a directory).
            "$HOME/Library/Application Support/<dir>",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn windows_home_paths() {
    let cases = [
        (
            r"C:\Users\Test_user_5\Desktop\passwords.txt",
            r"$HOME\Desktop\<file>.txt",
        ),
        (
            r"D:\Users\test_user_4\Documents\report.docx",
            r"$HOME\Documents\<file>.docx",
        ),
        (
            r"C:\Users\test_user_5\AppData\Roaming\config.json",
            // "Roaming" not safe → <dir>; "AppData" is safe but it's the GRANDPARENT.
            r"$HOME\<dir>\<dir>\<file>.json",
        ),
        (
            r"file at C:\Users\test_user_15\Music\song.mp3, found",
            r"file at $HOME\Music\<file>.mp3, found",
        ),
        (
            r"C:\Users\test_user_10\SecretFolder\thing.exe",
            r"$HOME\<dir>\<file>.exe",
        ),
        (r"C:\Users\eve", r"$HOME"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn volumes_paths() {
    let cases = [
        ("/Volumes/MyDrive/file.txt", "/Volumes/<volume>/<file>.txt"),
        (
            // A home role name off `$HOME` is the user's own naming.
            "/Volumes/My Backup Drive/Documents/photo.jpg",
            "/Volumes/<volume>/<dir>/<file>.jpg",
        ),
        (
            "/Volumes/Backup/2026/january/data.csv",
            "/Volumes/<volume>/<dir>/<dir>/<file>.csv",
        ),
        ("/Volumes/Untitled", "/Volumes/<volume>"),
        (
            "mounted at /Volumes/External SSD/work/project.tar.gz; now",
            // .gz keeps as ext (3 alnum chars)
            "mounted at /Volumes/<volume>/<dir>/<file>.gz; now",
        ),
        ("/Volumes/Time Machine Backups/foo.bak", "/Volumes/<volume>/<file>.bak"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn media_paths() {
    let cases = [
        ("/media/usb0/file.txt", "/media/<volume>/<file>.txt"),
        (
            "/media/test_user_4/External/Documents/x.pdf",
            "/media/<volume>/<dir>/<dir>/<file>.pdf",
        ),
        ("/media/cdrom", "/media/<volume>"),
        ("/media/My Stick/data.bin", "/media/<volume>/<file>.bin"),
        (
            "mounted /media/sdcard/dcim/photo.jpg, ok",
            "mounted /media/<volume>/<dir>/<file>.jpg, ok",
        ),
        // Non-role allowlisted parents survive anywhere.
        ("/media/usb1/src/main.rs", "/media/<volume>/src/<file>.rs"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// Prose after an unkeyed path goes with it, up to the next hard delimiter: nothing local
/// tells a label's or a name's own words from the sentence after it, and guessing shipped names.
///
/// This is the known cost, pinned so it stays deliberate: `VolumeManager::report_identity_conflict`
/// logs two roots and keeps talking, so its line loses the volume ID up to the `; `. Logging
/// the paths as keyed fields is what gives it back.
#[test]
fn prose_after_an_unkeyed_path_goes_with_it() {
    let cases = [
        (
            "Two different mount roots (/Volumes/testshare and /Volumes/testshare-1) claim volume ID \
             smb-192-168-50-10-445-testshare; the earlier root stays recorded, so the two share \
             per-volume state. Expected only for a cloned volume or a doubly-mounted filesystem.",
            "Two different mount roots (/Volumes/<volume> /Volumes/<volume>; the earlier root stays \
             recorded, so the two share per-volume state. Expected only for a cloned volume or a \
             doubly-mounted filesystem.",
        ),
        (
            "/Volumes/Untitled is not the volume we wanted here",
            "/Volumes/<volume>",
        ),
        (
            "/media/usb0 could not be read because the device went away.",
            "/media/<volume>.",
        ),
        ("/Volumes/My Backup Drive is full", "/Volumes/<volume>"),
        (
            "Wrote /Users/test_user_1/Documents/state. Then we moved on",
            "Wrote $HOME/Documents/<dir>",
        ),
        // The leaf's extension goes with it: `report.pdf. Next up` is one name to the redactor.
        (
            "Saved to /Volumes/testshare/Photos/report.pdf. Next up",
            "Saved to /Volumes/<volume>/<dir>/<dir>",
        ),
        ("/Users/jo/Documents/notes.md failed to open", "$HOME/Documents/<dir>"),
        // A hard delimiter ends it: the seam, `, `, `; `, a ` key=` field, and an arrow.
        (
            "/Volumes/testshare/report.pdf: next up, then more",
            "/Volumes/<volume>/<file>.pdf: next up, then more",
        ),
        (
            "/Volumes/testshare/a b, then more",
            "/Volumes/<volume>/<dir>, then more",
        ),
        (
            "/Volumes/testshare/a b; then more",
            "/Volumes/<volume>/<dir>; then more",
        ),
        ("/Volumes/testshare/a b entries=3", "/Volumes/<volume>/<dir> entries=3"),
        (
            "/Volumes/testshare/a b -> /Volumes/x/c d",
            "/Volumes/<volume>/<dir> -> /Volumes/<volume>/<dir>",
        ),
        // Only characters with no name in them go back: sentence punctuation, an unbalanced
        // closing bracket, a source location.
        ("(see /Volumes/testshare/a b.)", "(see /Volumes/<volume>/<dir>.)"),
        ("at /srv/app/src/main.rs:42:5", "at /<dir>/<dir>/src/<file>.rs:42:5"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// A delimiter before the last separator doesn't end the path: the deeper segment proves the
/// path goes on, and cutting there would ship everything after it (no `\B/` anchor claims
/// `Test_user_14/x.pdf`).
#[test]
fn a_delimiter_inside_a_folder_name_never_ends_the_path() {
    for (input, private) in [
        (
            "Reading /Users/test_user_1/Smith, Test_user_14/x.pdf now",
            "Test_user_14",
        ),
        ("Reading /srv/a/Plans; Q3/x.pdf now", "Q3"),
        ("Reading /srv/a/Plans mode=draft/x.pdf now", "draft"),
    ] {
        let out = r(input);
        assert!(!out.contains(private), "{private:?} shipped: {out}");
    }
}

/// A filename whose own words are lowercase must be redacted WHOLE.
///
/// Real incident: a trash failure logged `.../Screenshot 2026-09-04 at 01.13.03 PM-2.jpeg: …`
/// and the capture stopped dead at ` at`, so ` 01.13.03 PM-2.jpeg` shipped verbatim in an
/// uploaded bundle. Any filename with two or more words leaked its tail the same way, and
/// `Invoice for Acme Corp.pdf` is the shape that actually hurts.
#[test]
fn multi_word_filenames_are_redacted_whole() {
    let cases = [
        // The reported line. The `: ` is the `{path}: {message}` seam, so the message survives.
        (
            "/Users/test_user_9/Pics/Screenshot 2026-09-04 at 01.13.03 PM-2.jpeg: the Trash refused it",
            "$HOME/<dir>/<file>.jpeg: the Trash refused it",
        ),
        // A folder whose last word is lowercase, right up to the seam. The seam says where the
        // path ends, so `trip` is part of the name, not prose.
        (
            "/Users/jo/Pics/summer trip: it timed out",
            "$HOME/<dir>/<dir>: it timed out",
        ),
        // A lowercase word mid-filename, nothing after it.
        ("/Users/jo/Docs/my secret notes.txt", "$HOME/<dir>/<file>.txt"),
        // The shape with real exposure in it.
        ("/Users/jo/Work/Invoice for Acme Corp.pdf", "$HOME/<dir>/<file>.pdf"),
        // A dotted word mid-name doesn't end it either.
        ("/Users/jo/Work/Summer.Trip 2026 photos", "$HOME/<dir>/<dir>"),
        // A digit-led "extension" inside a timestamp must NOT end the name early. This is
        // the exact shape that leaked: cutting at `01.13.03` ships ` PM-2.jpeg`.
        (
            "/Users/jo/Shots/Screenshot 2026-09-15 at 11.10.35 AM-2.jpeg",
            "$HOME/<dir>/<file>.jpeg",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// A folder named like a numbered list item (`12. Summer trip`) is redacted WHOLE.
///
/// Real incident (ERR-UK5NH): its `12.` read as the end of a sentence, so only `12.` became a
/// token and ` Summer trip/beach.jpg` shipped verbatim in `move`, `scan_preview`, and
/// `FE:transferProgress` lines. A path can't end before its last separator, and a bare number
/// with a dot opens a name rather than closing a sentence.
#[test]
fn a_numbered_folder_is_redacted_whole() {
    let cases = [
        // Mid-path, in each path flavor, followed by the `: ` seam.
        (
            "source sweep: couldn't remove /Users/test_user_1/Pictures/12. Summer trip/beach.jpg: NotFound",
            "source sweep: couldn't remove $HOME/Pictures/<dir>/<file>.jpg: NotFound",
        ),
        (
            "Move error: Path: /Volumes/testshare/Photos/3. Invoices 2024/scan.pdf; Error type: io_error",
            "Move error: Path: /Volumes/<volume>/<dir>/<dir>/<file>.pdf; Error type: io_error",
        ),
        (
            "Cover: can't walk /srv/clients/12. Summer trip/beach.jpg: permission denied",
            "Cover: can't walk /<dir>/<dir>/<dir>/<file>.jpg: permission denied",
        ),
        (
            "Reading /tmp/stage/12. Summer trip/beach.jpg: failed",
            "Reading /tmp/<dir>/<dir>/<file>.jpg: failed",
        ),
        (
            "Opening smb://192.168.1.20/photos/12. Summer trip/beach.jpg: failed",
            "Opening smb://<ipv4-private>/<share>/<dir>/<file>.jpg: failed",
        ),
        // Backslash-separated: a Windows home, and an `smb2` share-relative field.
        (
            r"Wrote C:\Users\Test_user_5\Pictures\12. Summer trip\beach.jpg: failed",
            r"Wrote $HOME\Pictures\<dir>\<file>.jpg: failed",
        ),
        (
            r"tree: deleted file=trips\12. Summer trip\beach.jpg",
            r"tree: deleted file=<dir>\<dir>\<file>.jpg",
        ),
        (
            r#"SmbVolume::delete: share=media, path="trips/12. Summer trip/beach.jpg""#,
            r#"SmbVolume::delete: share=<share>, path="<dir>/<dir>/<file>.jpg""#,
        ),
        // The `move` line's three paths, two of them leaf folders before ` ->` and `)`. The
        // first one's ` (under` goes with it: the regex can't continue into ` /Users`.
        (
            "move_between_volumes: copy phase failed for /Users/test_user_1/Pictures/12. Summer trip/beach.jpg \
             (under /Users/test_user_1/Pictures/12. Summer trip -> /Volumes/testshare/Photos/12. Summer Trip): disk full",
            "move_between_volumes: copy phase failed for $HOME/Pictures/<dir>/<dir> \
             $HOME/Pictures/<dir> -> /Volumes/<volume>/<dir>/<dir>): disk full",
        ),
        // As the leaf, followed by a seam, a comma, a quote, `;`, and the end of the line.
        (
            "/Volumes/testshare/Photos/12. Summer Trip: it timed out",
            "/Volumes/<volume>/<dir>/<dir>: it timed out",
        ),
        (
            "Copied /Volumes/testshare/Photos/12. Summer Trip, retrying",
            "Copied /Volumes/<volume>/<dir>/<dir>, retrying",
        ),
        (
            "Copied \"/Users/test_user_1/Pictures/3. Invoices 2024\" ok",
            "Copied \"$HOME/Pictures/<dir>\" ok",
        ),
        (
            "Move error: Path: /Volumes/testshare/Photos/3. Invoices 2024; Error type: io_error",
            "Move error: Path: /Volumes/<volume>/<dir>/<dir>; Error type: io_error",
        ),
        (
            "Copied /Users/test_user_1/Pictures/12. Summer Trip",
            "Copied $HOME/Pictures/<dir>",
        ),
        // The `scan_preview` label: the source, then ` on volume <id>`, which goes with it.
        (
            "scan preview 3 started: /Users/test_user_1/Pictures/12. Summer Trip on volume root",
            "scan preview 3 started: $HOME/Pictures/<dir>",
        ),
        // Neighbors: a number mid-name, a digit-led dot, and several numbered segments.
        (
            "Reading /Users/test_user_1/Books/Chapter 1. Intro/v1.2 notes/draft.md",
            "Reading $HOME/<dir>/<dir>/<dir>/<file>.md",
        ),
        (
            "Copied '/Users/test_user_1/Work/1. Plans/2. Budget/3. Final' failed",
            "Copied '$HOME/<dir>/<dir>/<dir>/<dir>' failed",
        ),
        // Any word ending in sentence punctuation before a deeper segment: an abbreviation,
        // a comma, a closing paren, or an extension-looking word.
        (
            "Reading /Users/test_user_1/Music/Dr. Dre, Snoop (live) Mr.Big/track.mp3",
            "Reading $HOME/Music/<dir>/<file>.mp3",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// Closing brackets between a path and the `: ` seam go back, and the leaf before them stays
/// whole. The `move` line's `(under {src} -> {dest}): {error}` once shipped `trip` of
/// `Summer trip` there.
#[test]
fn closing_brackets_before_the_seam_keep_a_lowercase_leaf() {
    let cases = [
        (
            "move: (under /Users/test_user_1/Pictures/Summer trip -> /Volumes/testshare/Photos/Summer trip): disk full",
            "move: (under $HOME/Pictures/<dir> -> /Volumes/<volume>/<dir>/<dir>): disk full",
        ),
        (
            "Skipped [/srv/data/summer trip]: busy",
            "Skipped [/<dir>/<dir>/<dir>]: busy",
        ),
        // A bracket the path didn't open, and only that, goes back at the end of the line too.
        ("(/Volumes/testshare/summer trip)", "(/Volumes/<volume>/<dir>)"),
        ("/Volumes/testshare/Summer (Lake House)", "/Volumes/<volume>/<dir>"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// The reported line, end to end.
///
/// ⚠️ Known gap, deliberately pinned here: macOS repeats the filename inside its own error
/// prose, in curly quotes and with no path around it. No path pattern claims a bare name, so
/// that copy still ships. Closing it needs a separate pass that redacts verbatim repeats of a
/// segment already recognized on the same line; the path itself is what this test covers.
#[test]
fn trash_refusal_line_redacts_its_path() {
    let input = "op 01a0 (Trash) failed: /Users/test_user_9/Library/CloudStorage/Dropbox/Shots/\
                 Screenshot 2026-09-04 at 01.13.03 PM-2.jpeg: the Trash refused it";
    let out = r(input);
    assert!(
        out.starts_with("op 01a0 (Trash) failed: $HOME/Library/CloudStorage/<dir>/<dir>/<file>.jpeg"),
        "path not fully redacted: {out}"
    );
    assert!(
        !out.contains("01.13.03") && !out.contains("PM-2"),
        "filename fragments survived: {out}"
    );
    assert!(out.ends_with(": the Trash refused it"), "message lost: {out}");
}

/// A share-relative path in a `key=value` log field is redacted like any other path.
///
/// Real incident: every SMB log line printed its share-relative path in full (30 lines in one
/// bundle), because no path branch matches a path with no mount prefix in front of it. The
/// `smb2` crate's own lines print it unquoted and backslash-separated, with spaces in it.
#[test]
fn share_relative_paths_in_fields() {
    let cases = [
        // `cmdr-smb`'s Debug-quoted shape.
        (
            r#"SmbVolume::delete: share=media, path="trips/2023/summer trip/kapu méretek.jpg""#,
            r#"SmbVolume::delete: share=<share>, path="<dir>/<dir>/<dir>/<file>.jpg""#,
        ),
        (
            r#"SmbVolume::rename: share=media, from="trips/a b.jpg.cmdr-tmp-66381a4a-7bff", to="trips/a b.jpg", force=false"#,
            // Cmdr's own temp suffix carries no PII and survives, so the temp and the final
            // name visibly belong together.
            r#"SmbVolume::rename: share=<share>, from="<dir>/<file>.jpg.cmdr-tmp-66381a4a-7bff", to="<dir>/<file>.jpg", force=false"#,
        ),
        // Both fields on one line: the absolute one goes to the `/Volumes/` branch.
        (
            r#"SmbVolume::get_metadata: share=media, input="/Volumes/media/trips/x y.jpg", smb_path="trips/x y.jpg""#,
            r#"SmbVolume::get_metadata: share=<share>, input="/Volumes/<volume>/<dir>/<file>.jpg", smb_path="<dir>/<file>.jpg""#,
        ),
        // `smb2`'s unquoted, backslash-separated shapes. The value ends at the next field.
        (
            r"tree: renamed from=trips\2023\summer trip\kapu méretek.jpg.cmdr-tmp-6638 to=trips\2023\summer trip\kapu méretek.jpg",
            r"tree: renamed from=<dir>\<dir>\<dir>\<file>.jpg.cmdr-tmp-6638 to=<dir>\<dir>\<dir>\<file>.jpg",
        ),
        (
            r"tree: deleted file=trips\2023\summer trip\kapu méretek.jpg",
            r"tree: deleted file=<dir>\<dir>\<dir>\<file>.jpg",
        ),
        (
            r"tree: created directory=trips\2021\rotate script",
            r"tree: created directory=<dir>\<dir>\<dir>",
        ),
        (
            r"tree: watch path=trips\2021, recursive=false, tree_id=5",
            r"tree: watch path=<dir>\<dir>, recursive=false, tree_id=5",
        ),
        // The `{path}: {message}` seam and a closing paren end an unquoted value too.
        (
            "SmbVolume::download(share=media, path=trips/a b.jpg): cancelled after 5 bytes",
            "SmbVolume::download(share=<share>, path=<dir>/<file>.jpg): cancelled after 5 bytes",
        ),
        // A bare name, and a volume-relative path with a leading slash.
        (
            "loadDirectory called: paneId=right, path=/private, selectName=-Users-test_user_4-projects-cmdr, currentLoading=false",
            "loadDirectory called: paneId=right, path=/private, selectName=<dir>, currentLoading=false",
        ),
        (
            r#"checking 1 item(s) against path="/trips/2023/summer trip" on volume smb-1"#,
            r#"checking 1 item(s) against path="/<dir>/<dir>/<dir>" on volume smb-1"#,
        ),
        // Allowlisted parents survive, like in every other path shape, but a home role name
        // proves nothing off `$HOME`.
        (
            r#"write_from_stream: share=media, path="src/report.pdf", size=12"#,
            r#"write_from_stream: share=<share>, path="src/<file>.pdf", size=12"#,
        ),
        (
            r#"write_from_stream: share=media, path="Documents/report.pdf", size=12"#,
            r#"write_from_stream: share=<share>, path="<dir>/<file>.pdf", size=12"#,
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

/// Keys that merely end in a path key, and values that aren't paths, stay put.
#[test]
fn path_fields_leave_non_paths_alone() {
    let unchanged = [
        "enrich parent_id=12 new_parent_id=13",
        "path=None",
        "ByteSeekBackend::get_lines: target=Line(5) -> byte 0",
        "refresh_listing: path=/Volumes/<volume>/<dir:dae7a7>/<dir:ee4032>",
        "list_directory_core: path=$HOME/<dir:b36d39>/<dir:7e85ce>, entries=1",
    ];
    for input in unchanged {
        assert_eq!(r(input), input, "should be unchanged: {input:?}");
    }
}

/// A temp-suffixed filename with a space in it must be redacted whole.
///
/// Real incident: `…/boldogságkapu me\u{301}retek.jpg.cmdr-tmp-<uuid>` (a `{:?}`-printed NFD
/// name) was split at the space. The tail carries no extension the backward trim recognizes
/// (`cmdr-tmp-…` has dashes), so it read as prose and shipped verbatim.
#[test]
fn temp_suffixed_filename_with_a_space_is_redacted_whole() {
    let cases = [
        (
            r#"input="/Volumes/media/trips/2023/kapu me\u{301}retek.jpg.cmdr-tmp-66381a4a-7bff-45c7", smb_path="x""#,
            r#"input="/Volumes/<volume>/<dir>/<dir>/<file>.jpg.cmdr-tmp-66381a4a-7bff-45c7", smb_path="<dir>""#,
        ),
        (
            "/Users/jo/Pics/kapu méretek.jpg.cmdr-tmp-66381a4a-7bff-45c7",
            "$HOME/<dir>/<file>.jpg.cmdr-tmp-66381a4a-7bff-45c7",
        ),
        // A Debug escape closing a word is not the end of a sentence.
        (
            r#"path="/Volumes/media/cafe\u{301} menu.pdf""#,
            r#"path="/Volumes/<volume>/<file>.pdf""#,
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}

#[test]
fn unix_system_paths() {
    let cases = [
        (
            "error at /tmp/build-abc123/src/main.rs:42:5",
            "error at /tmp/<dir>/src/<file>.rs:42:5",
        ),
        ("/tmp/foo.txt", "/tmp/<file>.txt"),
        // `zeb_def_ipc_93056` has no extension-like suffix → `<dir>` (post-fix-7 default).
        ("/private/tmp/zeb_def_ipc_93056", "/private/<dir>/<dir>"),
        (
            "/var/folders/xy/abcdef/T/cache.bin",
            "/var/<dir>/<dir>/<dir>/<dir>/<file>.bin",
        ),
        // `something` has no extension-like suffix → `<dir>` (post-fix-7 default).
        ("/opt/homebrew/bin/something", "/opt/<dir>/<dir>/<dir>"),
        ("/tmp/", "/tmp/"),
    ];
    for (input, expected) in cases {
        assert_eq!(r(input), expected, "input: {input:?}");
    }
}
