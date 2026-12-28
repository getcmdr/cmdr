use super::*;
use cmdr_fs::metadata::MetadataCaps;

fn caps(stores: MetadataClasses, reports: MetadataClasses) -> MetadataCaps {
    MetadataCaps {
        stores,
        reports,
        ..MetadataCaps::NONE
    }
}

const STREAMS: MetadataClasses = MetadataClasses::XATTRS.union(MetadataClasses::CREATED);

/// A destination that keeps xattrs wants their values; one that can't wants
/// their names for the loss note; a pair that never asks, or a share without
/// streams, lists nothing at all.
#[test]
fn a_read_lists_only_for_a_copy_that_asks_and_a_share_that_has_streams() {
    let smb = caps(STREAMS, STREAMS);
    let keeps = MetadataAsk::for_copy(smb, MetadataCaps::ALL);
    let loses = MetadataAsk::for_copy(smb, caps(MetadataClasses::CREATED, MetadataClasses::NONE));
    assert_eq!(XattrAsk::of(keeps, true), XattrAsk::Values);
    assert_eq!(XattrAsk::of(loses, true), XattrAsk::Names);
    assert_eq!(XattrAsk::of(keeps, false), XattrAsk::Nothing);
    assert_eq!(XattrAsk::of(MetadataAsk::default(), true), XattrAsk::Nothing);
    assert!(!XattrAsk::Nothing.lists());
}

/// ❗ A names-only answer never reaches `metadata`, or a destination would
/// write an empty value over the file's real one.
#[test]
fn names_alone_are_an_outline_and_never_values() {
    let tags = Xattr {
        name: OsString::from("com.apple.metadata:_kMDItemUserTags"),
        value: Vec::new(),
    };
    let names = SourceXattrs::Names(vec![tags.clone()]);
    assert!(names.values().is_empty());
    assert_eq!(names.outline(), vec![tags.clone()]);
    let values = SourceXattrs::Values(vec![tags.clone()]);
    assert_eq!(values.values(), vec![tags.clone()]);
    assert_eq!(values.outline(), vec![tags]);
}

#[test]
fn provenance_is_never_carried() {
    assert!(!carries_stream(PROVENANCE));
    assert!(carries_stream("AFP_AfpInfo"));
    assert!(carries_stream("com.apple.metadata:_kMDItemUserTags"));
}

/// ❗ A Windows disk names its streams by a table of its own (`cmdr-fs` can't reach smb2's), and a
/// Mac or a NAS has to find them under the names it uses over a share.
#[test]
fn a_windows_disk_and_a_share_name_an_xattrs_stream_alike() {
    use cmdr_fs::metadata::stream_names::{stream_of_xattr, xattr_of_stream};
    let every_character: String = ('\u{1}'..='\u{7F}').filter(|c| *c != '/').collect();
    for name in [
        "com.apple.metadata:_kMDItemUserTags",
        "com.apple.metadata:kMDItemFinderComment",
        "com.apple.FinderInfo",
        "com.apple.ResourceFork",
        "com.apple.lastuseddate#PS",
        // What Gatekeeper goes by once an app is back on a Mac.
        "com.apple.quarantine",
        "user.ends in a space ",
        "user.ends in a period.",
        &format!("user.{every_character}"),
    ] {
        let over_smb = smb2::name::encode_name(smb2::xattr_stream_name(name));
        assert_eq!(stream_of_xattr(name).as_deref(), Some(&*over_smb), "{name:?}");
        assert_eq!(xattr_of_stream(&over_smb).as_deref(), Some(name));
        assert_eq!(smb2::stream_xattr_name(&smb2::name::decode_name(&over_smb)), name);
    }
}
