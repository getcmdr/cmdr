//! Path translation in both directions, for a share with no session behind it.
//!
//! Every case here is a pure function over the mount root, and each one pins a
//! way of guessing that once sent a real request to a real, wrong place.

use super::*;
use crate::volume::test_support::*;
use cmdr_fs::app_path;
use cmdr_fs::volume::Volume;

#[test]
fn to_smb_path_empty() {
    let vol = make_test_volume();
    assert_eq!(vol.smb_path_of("").unwrap(), "");
    assert_eq!(vol.smb_path_of("/").unwrap(), "");
    assert_eq!(vol.smb_path_of(".").unwrap(), "");
}

#[test]
fn to_smb_path_relative() {
    let vol = make_test_volume();
    assert_eq!(vol.smb_path_of("Documents").unwrap(), "Documents");
    assert_eq!(vol.smb_path_of("Documents/report.pdf").unwrap(), "Documents/report.pdf");
}

#[test]
fn to_smb_path_absolute_under_mount() {
    let vol = make_test_volume();
    assert_eq!(vol.smb_path_of("/Volumes/TestShare/Documents").unwrap(), "Documents");
    assert_eq!(
        vol.smb_path_of("/Volumes/TestShare/Documents/report.pdf").unwrap(),
        "Documents/report.pdf"
    );
}

#[test]
fn to_smb_path_mount_root() {
    let vol = make_test_volume();
    assert_eq!(vol.smb_path_of("/Volumes/TestShare").unwrap(), "");
}

#[test]
fn to_smb_path_rejects_a_sibling_mount_that_merely_shares_a_name_prefix() {
    // macOS mounts a second copy of a share at `/Volumes/TestShare-1`. A raw
    // string prefix compare strips `/Volumes/TestShare` off that path and sends
    // the server the share-relative `-1/Documents`, which is a real filename
    // on the share. Matching whole path components is the only safe compare.
    let vol = make_test_volume();
    assert!(matches!(
        vol.smb_path_of("/Volumes/TestShare-1/Documents"),
        Err(VolumeError::NotFound(_))
    ));
    assert!(matches!(
        vol.smb_path_of("/Volumes/TestShareX"),
        Err(VolumeError::NotFound(_))
    ));
}

#[test]
fn a_root_anchored_dialog_destination_reaches_the_share() {
    // The transfer dialog's destination box is volume-relative (`/test_photos`),
    // and this backend answers `NotFound` for an absolute path outside the
    // mount, on purpose. Anchoring at the IPC boundary is what closes that gap:
    // a move into an SMB subfolder died in 2 ms without it (ERR-XCP5Q).
    let vol = make_test_volume();
    let anchored = cmdr_fs::volume::anchor_at_root(vol.root(), "/test_photos/test footage").expect("on this volume");
    assert_eq!(
        vol.to_smb_path(&anchored).unwrap(),
        "test_photos/test footage",
        "an anchored destination converts to the share-relative wire path"
    );
}

#[test]
fn to_smb_path_rejects_a_path_outside_the_mount() {
    // Falling back to "strip the leading slash" turned `/Volumes/Other/x` into
    // the share-relative `Volumes/Other/x` and asked the server for it. A path
    // that isn't on this volume has to say so instead of guessing.
    let vol = make_test_volume();
    for outside in ["/Volumes/Other/x", "/Users/test_user_3/notes.txt", "/Volumes"] {
        assert!(
            matches!(vol.smb_path_of(outside), Err(VolumeError::NotFound(_))),
            "{outside} is not on this share"
        );
    }
}

#[test]
fn to_display_path_empty_is_mount_root() {
    let vol = make_test_volume();
    assert_eq!(vol.to_display_path(""), "/Volumes/TestShare");
}

#[test]
fn to_display_path_with_subpath() {
    let vol = make_test_volume();
    assert_eq!(
        vol.to_display_path("Documents/report.pdf"),
        "/Volumes/TestShare/Documents/report.pdf"
    );
}

// ── Mounts anchored INSIDE the share ──────────────────────────────────────────
//
// macOS follows a DFS referral by mounting the target underneath the namespace
// root, and a subdirectory mount looks the same: the mount is a directory inside
// the share, not the share root. The share is what TreeConnect gets; the anchor
// is what every path on the wire has to be joined onto. Getting this wrong is the
// "real request at a real, wrong place" failure this whole module guards against,
// so both directions are pinned. Reported as ERR-48RZX.

#[test]
fn an_anchored_mount_joins_its_share_root_onto_the_wire_path() {
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    assert_eq!(
        vol.smb_path_of("/Volumes/SYSVOL/example.com/Policies").unwrap(),
        "example.com/Policies"
    );
    assert_eq!(
        vol.smb_path_of("/Volumes/SYSVOL/example.com/Policies/GPT.INI").unwrap(),
        "example.com/Policies/GPT.INI"
    );
}

#[test]
fn an_anchored_mount_root_is_the_share_root_itself() {
    // The mount root is not the share root: asking for "" would list the whole
    // share instead of the directory the pane is actually showing.
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    assert_eq!(vol.smb_path_of("/Volumes/SYSVOL/example.com").unwrap(), "example.com");
    assert_eq!(vol.smb_path_of("/").unwrap(), "example.com");
    assert_eq!(vol.smb_path_of("").unwrap(), "example.com");
}

#[test]
fn an_anchored_mount_joins_relative_paths_too() {
    // The trait contract's relative form is relative to the VOLUME root, which on
    // an anchored mount is already inside the share.
    let vol = make_test_volume_anchored("photos/2026", "/Volumes/2026");
    assert_eq!(vol.smb_path_of("June/IMG_1.jpg").unwrap(), "photos/2026/June/IMG_1.jpg");
}

#[test]
fn an_anchored_mount_still_rejects_a_path_outside_its_mount() {
    // The anchor must not become a way to reach the rest of the share: a path
    // that isn't under this mount is still `NotFound`, not a join.
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    for outside in [
        "/Volumes/SYSVOL/other",
        "/Volumes/SYSVOL",
        "/Users/test_user_13/notes.txt",
    ] {
        assert!(
            matches!(vol.smb_path_of(outside), Err(VolumeError::NotFound(_))),
            "{outside} is not on this mount"
        );
    }
}

#[test]
fn an_anchored_mount_strips_its_share_root_back_off_for_display() {
    // The inverse of `to_smb_path`: a watcher event or an error message names a
    // share-relative path, and the pane only knows mount-relative ones.
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    assert_eq!(vol.to_display_path("example.com"), "/Volumes/SYSVOL/example.com");
    assert_eq!(
        vol.to_display_path("example.com/Policies/GPT.INI"),
        "/Volumes/SYSVOL/example.com/Policies/GPT.INI"
    );
}

#[test]
fn the_two_directions_round_trip_on_an_anchored_mount() {
    // The pair has to compose, or a mutation patches a listing-cache key nothing
    // is watching and the pane goes stale after a write that worked.
    let vol = make_test_volume_anchored("photos/2026", "/Volumes/2026");
    for display in ["/Volumes/2026", "/Volumes/2026/June", "/Volumes/2026/June/IMG_1.jpg"] {
        let wire = vol.smb_path_of(display).expect("on this mount");
        assert_eq!(vol.to_display_path(&wire), display, "round trip through {wire}");
    }
}

#[test]
fn a_share_root_anchor_never_matches_a_sibling_by_name_prefix() {
    // The same whole-component rule the mount root gets: `example.com.old` starts
    // with `example.com` as a string, and stripping it would name a path on a
    // directory the user never mounted.
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    assert_eq!(
        vol.to_display_path("example.com.old/GPT.INI"),
        "/Volumes/SYSVOL/example.com/example.com.old/GPT.INI",
        "an unrelated share-relative path stays under the mount rather than being mis-stripped"
    );
}

// ── Names reach the wire as spelled ──────────────────────────────────────────
//
// An SMB name is opaque bytes, and the server matches it exactly: a directory
// can hold its own name composed and its children's decomposed (ERR-VETBX). A
// path that came out of a listing already carries those bytes, so translation
// must not recompose any of it.

/// `fotók` composed, holding `retusált.jpg` decomposed: one path, both forms.
const MIXED_FORM: &str = "fot\u{f3}k/retusa\u{301}lt.jpg";

#[test]
fn a_mixed_form_path_reaches_the_wire_byte_for_byte() {
    let vol = make_test_volume();
    assert_eq!(vol.smb_path_of(MIXED_FORM).unwrap(), MIXED_FORM);
    assert_eq!(
        vol.smb_path_of(&format!("/Volumes/TestShare/{MIXED_FORM}")).unwrap(),
        MIXED_FORM
    );
}

#[test]
fn a_mixed_form_path_round_trips_through_display_unchanged() {
    let vol = make_test_volume();
    let display = vol.to_display_path(&vol.smb_path_of(MIXED_FORM).unwrap());
    assert_eq!(display, format!("/Volumes/TestShare/{MIXED_FORM}"));
}

#[test]
fn an_anchored_mount_keeps_the_bytes_below_its_anchor() {
    let vol = make_test_volume_anchored("team", "/Volumes/team");
    assert_eq!(
        vol.smb_path_of(&format!("/Volumes/team/{MIXED_FORM}")).unwrap(),
        format!("team/{MIXED_FORM}")
    );
}

// ── Names hold `\` and `:` on every host ──────────────────────────────────────
//
// smb2 maps the characters Windows forbids in a name into the private-use area and
// back, so a Finder-saved `a\b 12:00.txt` lists with them. `std::path` on Windows
// would split it at the `\` and read a `C:` name as a drive; the app path reads it
// by its own bytes, so these run the same on every OS.

#[test]
fn a_backslash_or_a_colon_stays_inside_one_share_name() {
    let vol = make_test_volume();
    assert_eq!(
        vol.to_smb_path(app_path!("/Volumes/TestShare/Notes/a\\b 12:00.txt"))
            .unwrap(),
        "Notes/a\\b 12:00.txt"
    );
    assert_eq!(smb_file_name("Notes/a\\b 12:00.txt"), Some("a\\b 12:00.txt"));
    let (parent, name) =
        parent_and_row_name(app_path!("/Volumes/TestShare/Notes/a\\b 12:00.txt")).expect("a parent and a name");
    assert_eq!(name, "a\\b 12:00.txt");
    assert_eq!(
        vol.display_path_for(parent).expect("on this share").as_str(),
        "/Volumes/TestShare/Notes"
    );
}

#[test]
fn a_share_paths_last_name_is_what_posix_reads() {
    // The answers `Path::file_name` gives on macOS and Linux, read by `/` alone.
    for (smb_path, want) in [
        ("a/b", Some("b")),
        ("a/b/", Some("b")),
        ("a/b/.", Some("b")),
        ("a/..", None),
        (".", None),
        ("", None),
        ("b", Some("b")),
    ] {
        assert_eq!(smb_file_name(smb_path), want, "{smb_path:?}");
    }
}

#[test]
fn a_patch_path_is_the_typed_place_under_the_mount_root() {
    let vol = make_test_volume_anchored("example.com", "/Volumes/SYSVOL/example.com");
    let typed = |smb: &str| vol.app_path_of(smb).map(|p| p.as_str().to_string());
    assert_eq!(typed("example.com").as_deref(), Some("/Volumes/SYSVOL/example.com"));
    assert_eq!(
        typed("example.com/Policies/GPT.INI").as_deref(),
        Some("/Volumes/SYSVOL/example.com/Policies/GPT.INI")
    );
    // `Path`'s components drop empty and `.` names; a `..` names no listing a pane holds.
    assert_eq!(
        typed("example.com/a//./b").as_deref(),
        Some("/Volumes/SYSVOL/example.com/a/b")
    );
    assert_eq!(typed("example.com/a/../b"), None);
}

/// #1310: a name the share lists with an escape-range code point reaches the server as
/// listed, whichever door the app's value came through: the app's for a row's text (the
/// listed-text door, which the wire and the bridge spell alike: `cmdr-fs`'s
/// `bridge_test.rs` pins it), or the volume's own `app_path_of` (a patch), and a walk child
/// of it too. Text no listed name escapes to (a live escape) is `NotFound`, ❌ never sent as
/// its code points' own bytes.
#[test]
fn a_listed_escape_range_name_reaches_the_server_as_listed_through_every_door() {
    use cmdr_fs::app_path::{ListedFolder, PathFlavor};
    let vol = make_test_volume();
    for name in ["caf\u{10FEC3}\u{10FEA9}", "x\u{10FEFF}", "\u{10E800}a"] {
        let row = vol.to_display_path(name);
        let sent = AppPathBuf::from_listed_text(&row, PathFlavor::Posix).expect("an app path");
        assert_eq!(vol.to_smb_path(&sent).unwrap(), name, "{name:?}: wire");
        let own = vol.app_path_of(name).expect("an app path");
        assert_eq!(own, sent, "{name:?}: the volume's own spelling is the wire's");
        let child = ListedFolder::new(&own)
            .join(&AppName::from_listed_text(name).expect("a name"))
            .expect("a child");
        assert_eq!(
            vol.to_smb_path(&child).unwrap(),
            format!("{name}/{name}"),
            "{name:?}: walk child"
        );
    }
    let live = app_path!("/Volumes/TestShare/x\u{10FEFF}");
    assert!(matches!(vol.to_smb_path(live), Err(VolumeError::NotFound(_))));
}

/// smb2#47: a Windows share can hold a name with an unpaired UTF-16 surrogate, which smb2
/// lists as NUL + U+10E800 + (unit − 0xD800). Cmdr's own spelling for that unit is the app
/// path's unit escape, but escapes aren't live (`cmdr_fs::app_path::ESCAPES_LIVE`, milestone
/// 10f), so the row keeps smb2's spelling: the folder lists, and the NUL makes every typed
/// door refuse the name (`NotAnAppPath::Nul`), so nothing the pane sends can reach a
/// look-alike, not even a file literally named `\u{10E800}` (pinned above, a different
/// name). A walk that acts on the row through its own listed path hands smb2 the exact
/// units back.
#[test]
fn a_name_that_isnt_utf16_lists_and_every_typed_door_refuses_it() {
    use cmdr_fs::app_path::{NotAnAppPath, PathFlavor};
    let vol = make_test_volume();
    let units: Vec<u16> = "x"
        .encode_utf16()
        .chain([0xD800])
        .chain(".txt".encode_utf16())
        .collect();
    let mut raw = smb2::client::tree::DirectoryEntry::default();
    raw.name = smb2::name::from_utf16(&units);

    let row = super::super::mapping::directory_entry_to_file_entry(&raw, &vol.to_display_path(""));
    assert_eq!(row.name, raw.name, "the row carries smb2's spelling");
    assert_eq!(row.path, format!("/Volumes/TestShare/{}", raw.name));

    // What the pane sends back, and what a patch or a destination name would be: refused, typed.
    assert_eq!(
        AppPathBuf::from_listed_text(&row.path, PathFlavor::Posix),
        Err(NotAnAppPath::Nul)
    );
    assert_eq!(AppPathBuf::from_wire(&row.path), Err(NotAnAppPath::Nul));
    assert!(AppName::from_listed_text(&row.name).is_err());
    assert_eq!(vol.app_path_of(&raw.name), None);

    // A walk's own row path reaches the wire with the exact units the server listed.
    let walked = AppPath::from_listed_row(&row.path).expect("a listed row");
    let wire = vol.to_smb_path(&walked).expect("a wire path");
    assert_eq!(smb2::name::to_utf16(&wire), units);
}

// ── A share mapped to a Windows drive letter ──────────────────────────────────

#[test]
fn a_drive_mapped_share_reads_the_pane_path_as_absolute() {
    // Windows mounts a share as a mapped drive (`Z:/`), and the pane stands on that root.
    // Read as relative, `Z:/` went to the server as the share path `Z:/`, which answered
    // "Path not found: Z://Z:/" (real-Windows check, 2026-12-08).
    let vol = make_test_volume_anchored("", "Z:/");
    assert_eq!(vol.root().as_str(), "Z:/", "the volume's root is the drive's app root");
    assert_eq!(vol.smb_path_of("Z:/").unwrap(), "");
    assert_eq!(vol.smb_path_of("Z:").unwrap(), "");
    assert_eq!(vol.smb_path_of("Z:/sub").unwrap(), "sub");
    assert_eq!(vol.smb_path_of("Z:/sub/report.pdf").unwrap(), "sub/report.pdf");
    assert_eq!(vol.smb_path_of("z:/sub").unwrap(), "sub", "a drive letter has no case");
    assert_eq!(vol.smb_path_of("sub").unwrap(), "sub", "a relative path stays relative");
}

#[test]
fn a_drive_mapped_share_rejects_another_drive() {
    let vol = make_test_volume_anchored("", "Z:/");
    for outside in ["Y:/sub", "C:/", "/sub", "Z:sub"] {
        assert!(
            matches!(vol.smb_path_of(outside), Err(VolumeError::NotFound(_))),
            "{outside} isn't on the Z: share"
        );
    }
}

#[test]
fn a_drive_mapped_share_spells_its_rows_under_the_drive_root() {
    let vol = make_test_volume_anchored("", "Z:/");
    assert_eq!(vol.to_display_path(""), "Z:/");
    assert_eq!(vol.to_display_path("sub"), "Z:/sub", "one separator after the root");
    assert_eq!(vol.to_display_path("sub/report.pdf"), "Z:/sub/report.pdf");
}
