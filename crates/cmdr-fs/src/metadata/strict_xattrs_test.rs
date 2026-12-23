use super::*;

#[test]
fn a_long_fork_reads_whole_or_not_at_all() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Font");
    std::fs::write(&path, b"").expect("write");
    let fork: Vec<u8> = (0..100_000u32).map(|n| n as u8).collect();
    xattr::set(&path, RESOURCE_FORK, &fork).expect("set the fork");
    let name = OsStr::new(RESOURCE_FORK);

    assert!(xattr_names_at(&path).expect("list").iter().any(|listed| listed == name));
    assert!(read_xattr_at(&path, name, 100_000).expect("read") == XattrValue::Whole(fork.clone()));
    let file = File::open(&path).expect("open");
    assert!(read_xattr_of(&file, name, 100_000).expect("read") == XattrValue::Whole(fork));
    assert_eq!(
        read_xattr_at(&path, name, 99_999).expect("read"),
        XattrValue::Longer(100_000)
    );
}

#[test]
fn a_refusal_is_not_an_empty_list() {
    let dir = tempfile::tempdir().expect("tempdir");

    assert!(xattr_names_at(&dir.path().join("missing")).is_err());
}
