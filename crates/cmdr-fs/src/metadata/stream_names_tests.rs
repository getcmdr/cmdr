//! The names Macs and Samba use, both ways, and the streams that aren't attributes.

use super::*;

/// Samba's own test (`source4/torture/vfs/fruit.c`) holds the first, byte for byte
/// (`com.apple.metadata\xef\x80\xa2_kMDItemUserTags`).
#[test]
fn an_attribute_and_its_stream_name_lead_to_each_other() {
    for (xattr, stream) in [
        (
            "com.apple.metadata:_kMDItemUserTags",
            "com.apple.metadata\u{F022}_kMDItemUserTags",
        ),
        (
            "com.apple.metadata:kMDItemFinderComment",
            "com.apple.metadata\u{F022}kMDItemFinderComment",
        ),
        ("com.apple.lastuseddate#PS", "com.apple.lastuseddate#PS"),
        ("com.apple.quarantine", "com.apple.quarantine"),
        ("com.apple.FinderInfo", "AFP_AfpInfo"),
        ("com.apple.ResourceFork", "AFP_Resource"),
        ("user.xdg.tags", "user.xdg.tags"),
        ("user.\u{1}\u{1F}", "user.\u{F001}\u{F01F}"),
        (
            "user.\"*:<>?\\|.",
            "user.\u{F020}\u{F021}\u{F022}\u{F023}\u{F024}\u{F025}\u{F026}\u{F027}\u{F029}",
        ),
        // Only the last character of the name.
        ("user.a. b ", "user.a. b\u{F028}"),
        ("user.a..", "user.a.\u{F029}"),
        ("user.é😀", "user.é😀"),
    ] {
        assert_eq!(stream_of_xattr(xattr).as_deref(), Some(stream), "{xattr:?}");
        assert_eq!(xattr_of_stream(stream).as_deref(), Some(xattr), "{stream:?}");
    }
}

/// ❗ What a list would show, a write replace, and a removal delete, if it were taken for ours.
#[test]
fn another_programs_stream_is_never_an_attribute() {
    for stream in [
        "Zone.Identifier",
        "zone.identifier",
        "SmartScreen",
        "encryptable",
        "OECustomProperty",
        "ms-properties",
        "tags",
        "com.dropbox.attrs",
        "com.dropbox.attributes",
        "com.dropbox.apple.metadata._kMDItemUserTags",
        "org.example.app",
        "{4c8cc155-6c1e-11d1-8e41-00c04fb9386d}",
        "\u{5}SummaryInformation",
        "",
        "user.",
        "com.apple.",
        "com.apple",
        // Kept in the `AFP_` streams, so no Mac puts anything here.
        "com.apple.FinderInfo",
        "com.apple.ResourceFork",
        // macOS's own, which no copy carries.
        "com.apple.provenance",
        // Not how a Mac writes these.
        "COM.APPLE.metadata\u{F022}_kMDItemUserTags",
        "user.a\u{F028}b",
        "user.\u{F022}x\u{F000}\u{F029}y",
        "AFP_AfpInfo2",
        "AFP_DeskTop",
        "AFP_IdIndex",
    ] {
        assert_eq!(xattr_of_stream(stream), None, "{stream:?}");
    }
    assert_eq!(xattr_of_stream("afp_afpinfo").as_deref(), Some(FINDER_INFO_XATTR));
}

/// A name that would come back as another one has no place, and neither has one outside the rule.
#[test]
fn a_name_that_cant_come_back_as_itself_is_refused() {
    let longest = format!("user.{}", "a".repeat(250));
    assert_eq!(stream_of_xattr(&longest).as_deref(), Some(longest.as_str()));
    let too_long = format!("user.{}", "😀".repeat(126));
    for name in [
        "",
        "user.",
        "Zone.Identifier",
        "AFP_AfpInfo",
        "org.example.app",
        "com.apple.provenance",
        "user.a/b",
        "user.a\0b",
        "user.a\u{F022}b",
        "user.a\u{F029}",
        &format!("{longest}a"),
        &too_long,
    ] {
        assert_eq!(stream_of_xattr(name), None, "{name:?}");
    }
}

/// Whatever a stream is called, it's an attribute only under the name that leads back to it.
#[test]
fn every_character_agrees_both_ways() {
    let characters = ('\0'..='\u{FF}').chain('\u{EFF0}'..='\u{F040}');
    for c in characters {
        for stream in [format!("user.{c}"), format!("user.{c}x")] {
            if let Some(name) = xattr_of_stream(&stream) {
                assert_eq!(stream_of_xattr(&name).as_deref(), Some(stream.as_str()));
            }
            if let Some(kept_as) = stream_of_xattr(&stream) {
                assert_eq!(xattr_of_stream(&kept_as).as_deref(), Some(stream.as_str()));
            }
        }
    }
}

#[test]
fn finder_info_sits_in_the_sixty_bytes_macs_and_samba_use() {
    let info: Vec<u8> = (100..132).collect();
    let fresh = afp_info_with(&[], &info).expect("32 bytes");
    assert_eq!(fresh.len(), 60);
    assert_eq!(
        fresh[..16],
        [b'A', b'F', b'P', 0, 0, 0, 1, 0, 0, 0, 0, 0, 0x80, 0, 0, 0]
    );
    assert_eq!(fresh[48..], [0; 12]);
    assert_eq!(finder_info_in(&fresh), Some(info.clone()));

    // The rest of a stream that's there stays: when it was backed up, and what's after.
    let mut existing = fresh;
    existing[12..16].copy_from_slice(&[1, 2, 3, 4]);
    existing[48..].fill(9);
    let changed = afp_info_with(&existing, &[7; 32]).expect("a well-formed stream");
    assert_eq!(changed[12..16], [1, 2, 3, 4]);
    assert_eq!(changed[48..], [9; 12]);
    assert_eq!(finder_info_in(&changed), Some(vec![7; 32]));

    assert_eq!(afp_info_with(&[], &[0; 31]), None);
    assert_eq!(afp_info_with(b"another program's", &info), None);
    assert_eq!(finder_info_in(b"another program's"), None);
}

/// Only the two `AFP_` ones: any other attribute may be empty and still be there.
#[test]
fn an_empty_fork_or_finder_info_was_cleared() {
    for name in [FINDER_INFO_XATTR, RESOURCE_FORK_XATTR] {
        assert!(is_cleared(name, 0));
        assert!(!is_cleared(name, 1));
    }
    assert!(!is_cleared("com.apple.metadata:_kMDItemUserTags", 0));
}
