//! A folder of the boot disk the index hasn't listed yet, read off the real disk. Its answers from
//! memory leave out what went since, so each row has to lead back to its own file.

// Only Linux makes a non-UTF-8 name (APFS refuses it, NTFS names are UTF-16).
#![cfg(target_os = "linux")]

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use cmdr_fs::volume::root_volume_id;

use super::*;

/// #2037: the read's rows came in lossy text, which names no file, so the first search found the file
/// and every later one took it for deleted and called itself complete.
#[test]
fn a_file_whose_name_is_not_utf8_is_found_again_and_again() {
    let _serialized = test_lock();
    let _one_run_at_a_time = live::test_registry_lock();
    volumes::forget_volume_for_test(&root_volume_id());
    let data = tempfile::tempdir().expect("index data dir");
    let _search_data = volumes::install_data_dir_for_test(data.path());
    let provider = FakeVolumeProvider::shared();
    let disk = InMemoryVolume::new("Disk").with_root("/").with_local_fs_access();
    provider.register(&root_volume_id(), Arc::new(disk) as Arc<dyn Volume>);
    let (_index, _installed) = Index::builder()
        .data_dir(data.path())
        .volumes(Arc::clone(&provider) as Arc<_>)
        .events(NoopEventSink::shared())
        .install_for_test();
    // In the working folder, since an index leaves `/tmp` out.
    let folder = tempfile::tempdir_in(std::env::current_dir().expect("cwd")).expect("a folder");
    let file = folder.path().join(OsStr::from_bytes(b"caf\xe9.txt"));
    std::fs::write(&file, "x").expect("a file");
    let query = SearchQuery {
        include_paths: Some(vec![folder.path().to_str().expect("a plain folder").to_string()]),
        ..query("", "caf*")
    };
    let search = || run_live(query.clone(), &root_volume_id()).paths;
    let row = format!("{}/caf\u{10FEE9}.txt", folder.path().display());

    assert_eq!(search(), [row.as_str()], "off the disk");
    assert_eq!(search(), [row.as_str()], "from memory");
    std::fs::remove_file(&file).expect("delete");
    assert!(search().is_empty(), "and once it's gone, it's out");

    volumes::forget_volume_for_test(&root_volume_id());
}
