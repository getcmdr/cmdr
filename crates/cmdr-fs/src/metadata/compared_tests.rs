//! What counts as different metadata, over scripted attributes (so macOS's names are held to
//! on every OS), then over real files where this machine's disk keeps attributes.

use std::collections::BTreeMap;

use super::*;
use crate::finder_tags::{TagRef, encode};

const APP: &str = "com.example.app";

/// One side of a comparison: its attributes, and what goes wrong reading them.
#[derive(Default)]
struct Scripted {
    attributes: BTreeMap<&'static str, Vec<u8>>,
    /// Listing the names is refused.
    unlisted: bool,
    /// Reading this one is refused.
    unreadable: Option<&'static str>,
    /// The most one read of the fork hands back.
    fork_read_limit: Option<usize>,
}

impl Scripted {
    fn with(attributes: &[(&'static str, &[u8])]) -> Self {
        Self {
            attributes: attributes.iter().map(|(name, value)| (*name, value.to_vec())).collect(),
            ..Self::default()
        }
    }

    fn refused(&self, name: &OsStr) -> io::Result<()> {
        if self.unreadable.is_some_and(|unreadable| name == unreadable) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(())
    }

    fn fork(&self) -> io::Result<&[u8]> {
        self.refused(OsStr::new(RESOURCE_FORK_XATTR))?;
        self.attributes
            .get(RESOURCE_FORK_XATTR)
            .map(Vec::as_slice)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
}

impl AttributeReader for Scripted {
    fn names(&self) -> io::Result<Vec<OsString>> {
        if self.unlisted {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        }
        // allowed-native-text: an attribute's name, never a path
        Ok(self.attributes.keys().map(OsString::from).collect())
    }

    fn value(&self, name: &OsStr) -> io::Result<Option<Vec<u8>>> {
        assert_ne!(name, RESOURCE_FORK_XATTR, "a fork is read in slices");
        self.refused(name)?;
        Ok(name.to_str().and_then(|name| self.attributes.get(name)).cloned())
    }

    fn fork_len(&self) -> io::Result<u64> {
        Ok(self.fork()?.len() as u64)
    }

    fn read_fork(&self, buf: &mut [u8], position: usize) -> io::Result<usize> {
        let rest = self.fork()?.get(position..).unwrap_or_default();
        let len = rest
            .len()
            .min(buf.len())
            .min(self.fork_read_limit.unwrap_or(usize::MAX));
        buf[..len].copy_from_slice(&rest[..len]);
        Ok(len)
    }
}

fn compare(left: &Scripted, right: &Scripted) -> MetadataComparison {
    let found = compare_attributes(left, right, &|| false);
    assert_eq!(
        compare_attributes(right, left, &|| false),
        found,
        "the same answer either way round"
    );
    found
}

fn compare_values(left: &[(&'static str, &[u8])], right: &[(&'static str, &[u8])]) -> MetadataComparison {
    compare(&Scripted::with(left), &Scripted::with(right))
}

fn tags(tags: &[(&str, u8)]) -> Vec<u8> {
    let tags: Vec<TagRef> = tags
        .iter()
        .map(|(name, color)| TagRef {
            name: (*name).to_owned(),
            color: *color,
        })
        .collect();
    encode(&tags).expect("tags encode")
}

fn comment(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    plist::Value::String(text.to_owned())
        .to_writer_binary(&mut bytes)
        .expect("a comment encodes");
    bytes
}

/// A FinderInfo holding `flags` where Finder keeps its flags.
fn finder_info(flags: u16) -> [u8; 32] {
    let mut info = [0u8; 32];
    info[8..10].copy_from_slice(&flags.to_be_bytes());
    info
}

// ---------------------------------------------------------------------------
// What counts
// ---------------------------------------------------------------------------

#[test]
fn equal_attributes_and_no_attributes_are_the_same() {
    assert_eq!(compare_values(&[], &[]), MetadataComparison::Same);
    let red = tags(&[("Red", 6)]);
    let worn: &[(&'static str, &[u8])] = &[
        (FINDER_TAGS_XATTR, &red),
        (FINDER_COMMENT_XATTR, b"any bytes"),
        (FINDER_INFO_XATTR, &finder_info(0x0400)),
        (RESOURCE_FORK_XATTR, b"an icon"),
        (APP, b"value"),
    ];
    assert_eq!(compare_values(worn, worn), MetadataComparison::Same);
}

#[test]
fn different_tags_are_named_as_tags() {
    let (red, blue) = (tags(&[("Red", 6)]), tags(&[("Blue", 4)]));
    let both = tags(&[("Red", 6), ("Blue", 4)]);
    let recolored = tags(&[("Red", 4)]);
    for (why, other) in [
        ("another tag", &blue),
        ("one more tag", &both),
        ("another color", &recolored),
    ] {
        assert_eq!(
            compare_values(&[(FINDER_TAGS_XATTR, &red)], &[(FINDER_TAGS_XATTR, other)]),
            MetadataComparison::TagsDiffer,
            "{why}"
        );
    }
    assert_eq!(
        compare_values(&[(FINDER_TAGS_XATTR, &red)], &[]),
        MetadataComparison::TagsDiffer,
        "tagged and untagged"
    );
}

/// Finder's rule for one tag (`finder_tags::tag_key`), and an order nobody chose.
#[test]
fn the_same_tags_written_another_way_are_the_same() {
    let ours = tags(&[("Work", 0), ("Red", 6)]);
    let theirs = tags(&[("Red", 6), ("work", 0)]);
    assert_eq!(
        compare_values(&[(FINDER_TAGS_XATTR, &ours)], &[(FINDER_TAGS_XATTR, &theirs)]),
        MetadataComparison::Same
    );
}

/// Finder clears tags by writing an empty list, and a comment by writing an empty one.
#[test]
fn what_was_cleared_equals_what_was_never_there() {
    let (no_tags, no_comment) = (tags(&[]), comment(""));
    let cleared: &[(&'static str, &[u8])] = &[
        (FINDER_TAGS_XATTR, &no_tags),
        (FINDER_COMMENT_XATTR, &no_comment),
        (FINDER_INFO_XATTR, &[0; 32]),
        (RESOURCE_FORK_XATTR, b""),
    ];
    assert_eq!(compare_values(cleared, &[]), MetadataComparison::Same);
}

/// Tags nobody can decode still differ from other tags, and equal themselves.
#[test]
fn tags_that_dont_decode_are_compared_as_bytes() {
    let red = tags(&[("Red", 6)]);
    let garbled: &[(&'static str, &[u8])] = &[(FINDER_TAGS_XATTR, b"garbled")];
    assert_eq!(compare_values(garbled, garbled), MetadataComparison::Same);
    assert_eq!(
        compare_values(garbled, &[(FINDER_TAGS_XATTR, &red)]),
        MetadataComparison::TagsDiffer
    );
}

#[test]
fn a_comment_a_custom_icon_and_an_apps_attribute_are_other_metadata() {
    let (note, other_note) = (comment("draft"), comment("final"));
    let icon = finder_info(0x0400);
    let differing: [(&str, &'static str, &[u8], &[u8]); 3] = [
        ("a comment", FINDER_COMMENT_XATTR, &note, &other_note),
        ("Finder's custom icon mark", FINDER_INFO_XATTR, &icon, &[0; 32]),
        ("an app's own", APP, b"one", b"two"),
    ];
    for (why, name, ours, theirs) in differing {
        assert_eq!(
            compare_values(&[(name, ours)], &[(name, theirs)]),
            MetadataComparison::OthersDiffer,
            "{why}: another value"
        );
        assert_eq!(
            compare_values(&[(name, ours)], &[]),
            MetadataComparison::OthersDiffer,
            "{why}: one side only"
        );
    }
}

/// "Different tags" is only said when it's the whole difference.
#[test]
fn tags_and_something_else_are_other_metadata() {
    let red = tags(&[("Red", 6)]);
    assert_eq!(
        compare_values(&[(FINDER_TAGS_XATTR, &red), (APP, b"value")], &[]),
        MetadataComparison::OthersDiffer
    );
    assert_eq!(
        compare_values(&[(FINDER_TAGS_XATTR, &red), (RESOURCE_FORK_XATTR, b"an icon")], &[]),
        MetadataComparison::OthersDiffer
    );
}

/// Finder mirrors a tag's color into FinderInfo and marks each file it has seen there, so
/// neither may turn different tags into "different metadata", or an ordinary pair into a
/// different one.
#[test]
fn what_finder_notes_for_itself_in_finder_info_never_counts() {
    let red = tags(&[("Red", 6)]);
    let mirrored = finder_info(0x000C);
    assert_eq!(
        compare_values(&[(FINDER_TAGS_XATTR, &red), (FINDER_INFO_XATTR, &mirrored)], &[]),
        MetadataComparison::TagsDiffer
    );
    // 0x0010 is "Hide extension", which a save panel sets by itself.
    let mut seen = finder_info(0x0100 | 0x0010 | 0x0001);
    // The window position, and the fields the kernel fills in (dates, counters, IDs).
    seen[10..24].fill(7);
    seen[26..32].fill(7);
    assert_eq!(
        compare_values(&[(FINDER_INFO_XATTR, &seen)], &[]),
        MetadataComparison::Same
    );
    let mut typed = [0u8; 32];
    typed[..4].copy_from_slice(b"TEXT");
    assert_eq!(
        compare_values(&[(FINDER_INFO_XATTR, &typed)], &[]),
        MetadataComparison::OthersDiffer,
        "a classic file type counts"
    );
}

/// Ordinary pairs still read "Same contents": two downloads, or a download and its copy.
#[test]
fn what_the_system_keeps_for_itself_never_counts() {
    let system: &[(&'static str, &[u8])] = &[
        ("com.apple.quarantine", b"0083;5f000000;Safari;"),
        ("com.apple.provenance", b"\x01\x02"),
        ("com.apple.macl", b"\x04"),
        ("com.apple.lastuseddate#PS", b"\x05"),
        ("com.apple.metadata:kMDItemWhereFroms", b"bplist00"),
        ("com.apple.metadata:kMDItemDownloadedDate", b"bplist00"),
        ("com.apple.metadata:kMDLabel_abcdefgh", b"\x06"),
        ("com.apple.diskimages.recentcksum", b"i:1 on"),
        ("com.apple.file-provider-domain-id", b"com.example"),
        // iCloud Drive's own spelling of it, and what else the file providers write.
        ("com.apple.file-provider-domain-id#PN", b"com.example"),
        ("com.apple.clouddocs.private.share-bookmark#X", b"\x0A"),
        ("com.apple.icloud.itemName", b"a.txt"),
        ("com.apple.fileprovider.fpfs#P", b"\x07"),
        ("com.apple.system.Security", b"\x08"),
        ("com.apple.last-used.time#PS", b"\x05"),
        ("com.apple.trash.put-back.path#PS", b"folder"),
        ("com.apple.TextEncoding", b"utf-8;134217984"),
        ("com.apple.rootless", b""),
        ("com.apple.metadata:kMDItemIsScreenCapture", b"bplist00"),
        ("com.apple.metadata:kMDItemScreenCaptureType", b"bplist00"),
        ("com.apple.assetsd.UUID", b"12345678"),
        ("com.dropbox.attrs", b"\x09"),
        ("com.dropbox.internal", b"\x09"),
        ("com.dropbox.attributes", b"\x09"),
        ("user.com.dropbox.attributes", b"\x09"),
        ("com.apple.fileprovider.dir#N", b"1"),
        ("com.google.drivefs.item-id#S", b"12345678"),
        ("user.xdg.origin.url", b"https://example.com/a"),
        ("user.xdg.referrer.url", b"https://example.com/"),
    ];
    for attribute in system {
        assert_eq!(
            compare_values(&[*attribute], &[]),
            MetadataComparison::Same,
            "{} on one side",
            attribute.0
        );
        assert_eq!(
            compare_values(&[*attribute], &[(attribute.0, b"another value")]),
            MetadataComparison::Same,
            "{} with two values",
            attribute.0
        );
    }
    assert_eq!(compare_values(system, &[]), MetadataComparison::Same, "all of them");
    let red = tags(&[("Red", 6)]);
    let mut tagged = system.to_vec();
    tagged.push((FINDER_TAGS_XATTR, &red));
    assert_eq!(
        compare_values(&tagged, &[]),
        MetadataComparison::TagsDiffer,
        "and they never hide what does count"
    );
}

/// An attribute whose name asks not to follow a copy (`xattr_flags.h`) is missing from an
/// ordinary copy by design. The other flags say nothing of the kind.
#[test]
fn an_attribute_that_never_follows_a_copy_never_counts() {
    for (name, found) in [
        ("com.example.app#N", MetadataComparison::Same),
        ("com.example.app#PN", MetadataComparison::Same),
        ("com.example.app#CB", MetadataComparison::Same),
        ("com.example.app#X", MetadataComparison::Same),
        ("com.example.app#PS", MetadataComparison::OthersDiffer),
        ("com.example.app#C", MetadataComparison::OthersDiffer),
        ("com.example.app#", MetadataComparison::OthersDiffer),
        ("com.example.app#Notes", MetadataComparison::OthersDiffer),
        ("com.example.app#NEW", MetadataComparison::OthersDiffer),
    ] {
        assert_eq!(compare_values(&[(name, b"value")], &[]), found, "{name}");
    }
}

// ---------------------------------------------------------------------------
// The resource fork
// ---------------------------------------------------------------------------

#[test]
fn a_different_resource_fork_is_other_metadata() {
    let fork = |bytes: &'static [u8]| [(RESOURCE_FORK_XATTR, bytes)];
    for (why, other) in [
        ("another byte", &b"an ICON"[..]),
        ("a longer one", b"an icon and more"),
        ("none that says anything", b""),
    ] {
        assert_eq!(
            compare_values(&fork(b"an icon"), &fork(other)),
            MetadataComparison::OthersDiffer,
            "{why}"
        );
    }
    assert_eq!(
        compare_values(&fork(b"an icon"), &[]),
        MetadataComparison::OthersDiffer,
        "one side only"
    );
}

/// Read slice by slice, to its last byte, whatever a read hands back at once.
#[test]
fn a_large_resource_fork_is_compared_to_its_end() {
    let bytes: Vec<u8> = (0..FORK_SLICE * 2 + 123)
        .map(|at| u8::try_from((at * 31 + at / 4096) % 251).expect("< 251"))
        .collect();
    let mut last_differs = bytes.clone();
    *last_differs.last_mut().expect("a byte") ^= 1;
    let short_reads = || Scripted {
        fork_read_limit: Some(100_000),
        ..Scripted::with(&[(RESOURCE_FORK_XATTR, &bytes)])
    };
    assert_eq!(
        compare(&short_reads(), &Scripted::with(&[(RESOURCE_FORK_XATTR, &bytes)])),
        MetadataComparison::Same
    );
    assert_eq!(
        compare(&short_reads(), &Scripted::with(&[(RESOURCE_FORK_XATTR, &last_differs)])),
        MetadataComparison::OthersDiffer
    );
}

// ---------------------------------------------------------------------------
// Nothing known, nothing claimed
// ---------------------------------------------------------------------------

#[test]
fn a_side_that_cant_report_is_unknown() {
    let red = tags(&[("Red", 6)]);
    let tagged = || Scripted::with(&[(FINDER_TAGS_XATTR, &red)]);
    let unlisted = Scripted {
        unlisted: true,
        ..Scripted::default()
    };
    assert_eq!(compare(&tagged(), &unlisted), MetadataComparison::Unknown);
    let unreadable = |name, attributes: &[(&'static str, &[u8])]| Scripted {
        unreadable: Some(name),
        ..Scripted::with(attributes)
    };
    assert_eq!(
        compare(&tagged(), &unreadable(FINDER_TAGS_XATTR, &[(FINDER_TAGS_XATTR, &red)])),
        MetadataComparison::Unknown,
        "its tags are there and nobody may read them"
    );
    let forked = Scripted::with(&[(RESOURCE_FORK_XATTR, b"an icon")]);
    assert_eq!(
        compare(
            &forked,
            &unreadable(RESOURCE_FORK_XATTR, &[(RESOURCE_FORK_XATTR, b"an icon")])
        ),
        MetadataComparison::Unknown
    );
    assert_eq!(
        compare(
            &Scripted::default(),
            &unreadable("com.apple.macl", &[("com.apple.macl", b"\x04")])
        ),
        MetadataComparison::Same,
        "an attribute that never counts is never read"
    );
}

/// A clash answered mid-read stops the reading, between two slices of a fork too.
#[test]
fn a_stopped_comparison_knows_nothing() {
    let fork = vec![7u8; FORK_SLICE * 3];
    let side = Scripted::with(&[(RESOURCE_FORK_XATTR, &fork)]);
    assert_eq!(compare_attributes(&side, &side, &|| true), MetadataComparison::Unknown);
    let asked = std::cell::Cell::new(0);
    let after_two = || {
        asked.set(asked.get() + 1);
        asked.get() > 2
    };
    assert_eq!(
        compare_attributes(&side, &side, &after_two),
        MetadataComparison::Unknown
    );
    assert_eq!(asked.get(), 3, "asked before each slice, and not again");
}

// ---------------------------------------------------------------------------
// Real files
// ---------------------------------------------------------------------------

#[cfg(cmdr_host)]
mod on_disk {
    use super::*;
    use crate::testing::TestDir;

    /// Two files of the same bytes.
    fn pair(dir: &TestDir) -> (std::path::PathBuf, std::path::PathBuf) {
        let (left, right) = (dir.join("left.txt"), dir.join("right.txt"));
        for path in [&left, &right] {
            std::fs::write(path, b"same bytes").expect("a test file");
        }
        (left, right)
    }

    fn compare(left: &Path, right: &Path) -> MetadataComparison {
        compare_local_metadata(left, right, &|| false)
    }

    /// `false` where the scratch disk keeps no attributes, so there's nothing to test.
    fn wear(path: &Path, name: &str, value: &[u8]) -> bool {
        crate::metadata::set_xattr_at(path, name.as_ref(), value).is_ok()
    }

    #[test]
    fn a_file_that_is_gone_is_unknown() {
        let dir = TestDir::new("metadata_compared_gone");
        let (left, _) = pair(&dir);
        assert_eq!(compare(&left, &dir.join("gone.txt")), MetadataComparison::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn an_apps_attribute_on_one_of_two_files_is_found() {
        let dir = TestDir::new("metadata_compared_app");
        let (left, right) = pair(&dir);
        if !wear(&left, "user.cmdr-test", b"one") {
            return;
        }
        assert_eq!(compare(&left, &right), MetadataComparison::OthersDiffer);
        assert!(wear(&right, "user.cmdr-test", b"one"));
        assert_eq!(compare(&left, &right), MetadataComparison::Same);
        assert!(wear(&right, "user.cmdr-test", b"two"));
        assert_eq!(compare(&left, &right), MetadataComparison::OthersDiffer);
    }

    #[cfg(unix)]
    #[test]
    fn a_download_record_on_one_of_two_files_is_not_a_difference() {
        let dir = TestDir::new("metadata_compared_download");
        let (left, right) = pair(&dir);
        if !wear(&left, "user.xdg.origin.url", b"https://example.com/a") {
            return;
        }
        assert_eq!(compare(&left, &right), MetadataComparison::Same);
    }

    /// A Mac's attributes in NTFS streams. Another program's stream is none, so it doesn't count.
    #[cfg(windows)]
    #[test]
    fn windows_reads_them_off_the_streams() {
        let dir = TestDir::new("metadata_compared_windows");
        let (left, right) = pair(&dir);
        std::fs::write(format!("{}:theirs", left.display()), "x").expect("a stream");
        assert_eq!(compare(&left, &right), MetadataComparison::Same);
        assert!(wear(&left, FINDER_TAGS_XATTR, &tags(&[("Red", 6)])));
        assert_eq!(compare(&left, &right), MetadataComparison::TagsDiffer);
        for path in [&left, &right] {
            assert!(wear(path, FINDER_TAGS_XATTR, &tags(&[("Red", 6)])));
            assert!(wear(path, RESOURCE_FORK_XATTR, b"a fork"));
        }
        assert_eq!(compare(&left, &right), MetadataComparison::Same);
        assert!(wear(&right, RESOURCE_FORK_XATTR, b"b fork"));
        assert_eq!(compare(&left, &right), MetadataComparison::OthersDiffer);
    }

    #[cfg(target_os = "macos")]
    mod macos {
        use super::*;
        use crate::testing::metadata_fixture::{MetadataFixture, set_xattr};

        /// Everything a Mac file can wear at once, then each part changed on one side.
        #[test]
        fn a_macs_own_attributes_are_read_whole() {
            let fixture = MetadataFixture::new("metadata_compared_rich");
            let (left, right) = (fixture.rich_file("left.txt"), fixture.rich_file("right.txt"));
            assert_eq!(compare(&left, &right), MetadataComparison::Same);

            set_xattr(&right, "com.apple.quarantine", b"0083;5f000001;Chrome;");
            assert_eq!(compare(&left, &right), MetadataComparison::Same, "quarantine");

            set_xattr(&right, FINDER_TAGS_XATTR, &tags(&[("Blue", 4)]));
            assert_eq!(compare(&left, &right), MetadataComparison::TagsDiffer, "tags");

            set_xattr(&right, RESOURCE_FORK_XATTR, b"another fork bytes!");
            assert_eq!(compare(&left, &right), MetadataComparison::OthersDiffer, "the fork");
        }

        /// `cp` stands in for every copy that goes through macOS's own copier.
        #[test]
        fn a_file_and_its_copy_wear_the_same() {
            let fixture = MetadataFixture::new("metadata_compared_cp");
            let (left, right) = (fixture.rich_file("left.txt"), fixture.join("right.txt"));
            let copied = std::process::Command::new("/bin/cp").arg(&left).arg(&right).status();
            assert!(copied.expect("cp runs").success());
            assert_eq!(compare(&left, &right), MetadataComparison::Same);
        }

        /// Past one slice, the difference in the last byte.
        #[test]
        fn a_large_fork_is_compared_to_its_last_byte() {
            let fixture = MetadataFixture::new("metadata_compared_fork");
            let (left, right) = (fixture.join("left.bin"), fixture.join("right.bin"));
            let mut fork = vec![7u8; FORK_SLICE + 123];
            for path in [&left, &right] {
                std::fs::write(path, b"same bytes").expect("a test file");
                set_xattr(path, RESOURCE_FORK_XATTR, &fork);
            }
            assert_eq!(compare(&left, &right), MetadataComparison::Same);
            *fork.last_mut().expect("a byte") = 8;
            set_xattr(&right, RESOURCE_FORK_XATTR, &fork);
            assert_eq!(compare(&left, &right), MetadataComparison::OthersDiffer);
        }
    }
}
