use super::*;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;

const VOLUME_ID: &str = "smb-192-168-50-10-445-testshare-bbe2c537964d80d0";

#[test]
fn the_wider_removal_takes_every_store_either_takes() {
    let all = [Removal::IndexRebuild, Removal::Forgotten, Removal::Unreachable];
    for a in all {
        for b in all {
            let wider = a.wider(b);
            for store in VolumeStore::ALL {
                assert_eq!(
                    wider.takes(store),
                    a.takes(store) || b.takes(store),
                    "{a:?}.wider({b:?}) = {wider:?} on {store:?}"
                );
            }
        }
    }
}

/// Write every file every store keeps for `volume_id`, and hand them back by
/// store.
fn write_every_file(dirs: &StoreDirs, volume_id: &VolumeId) -> Vec<(VolumeStore, PathBuf)> {
    let mut written = Vec::new();
    for store in VolumeStore::ALL {
        for file in store.files(&dirs.db_path(store, volume_id)) {
            std::fs::write(&file, [0u8; 16]).expect("write a store file");
            written.push((store, file));
        }
    }
    written
}

#[test]
fn a_store_names_its_database_after_the_volume_and_reads_the_id_back() {
    let root_id = test_volume_id("root");
    let dir = Path::new("/data");
    assert_eq!(
        VolumeStore::Index.db_path(dir, &root_id),
        PathBuf::from("/data/index-root.db")
    );
    assert_eq!(
        VolumeStore::Importance.db_path(dir, &test_volume_id(VOLUME_ID)),
        PathBuf::from(format!("/data/importance-{VOLUME_ID}.db"))
    );
    assert_eq!(
        VolumeStore::Media.db_path(dir, &root_id),
        PathBuf::from("/data/media-root.db")
    );

    assert_eq!(VolumeStore::Index.volume_id_of("index-root.db"), Some(root_id.clone()));
    // A volume id containing `-` and `:` (an MTP serial) survives the strip.
    assert_eq!(
        VolumeStore::Index.volume_id_of("index-mtp-AABBCC-1:65537.db"),
        Some(test_volume_id("mtp-AABBCC-1:65537"))
    );
    // Sidecars, other stores' files, and unrelated ones are nobody's database.
    assert_eq!(VolumeStore::Index.volume_id_of("index-root.db-wal"), None);
    assert_eq!(VolumeStore::Index.volume_id_of("importance-root.db"), None);
    assert_eq!(VolumeStore::Importance.volume_id_of("index-root.db"), None);
    assert_eq!(VolumeStore::Media.volume_id_of("media-root.clip.usearch"), None);
    assert_eq!(VolumeStore::Index.volume_id_of("operation-log.db"), None);
}

#[test]
fn the_media_store_carries_its_vector_index_files() {
    let files = VolumeStore::Media.files(Path::new("/data/media-root.db"));
    let names: Vec<&str> = files
        .iter()
        .map(|file| file.file_name().and_then(|n| n.to_str()).expect("name"))
        .collect();
    assert_eq!(
        names,
        [
            "media-root.db",
            "media-root.db-wal",
            "media-root.db-shm",
            "media-root.clip.usearch",
            "media-root.clip.usearch.meta",
            "media-root.clip.usearch.dirty",
        ]
    );
}

/// Which stores each reason takes, pinned as the table it is. A change here is
/// a change to what a user loses, so it should fail a test and be read.
#[test]
fn each_removal_takes_the_stores_it_names_and_no_others() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cases = [
        (Removal::Forgotten, vec![VolumeStore::Index, VolumeStore::Importance]),
        (Removal::IndexRebuild, vec![VolumeStore::Index, VolumeStore::Importance]),
        (Removal::Unreachable, VolumeStore::ALL.to_vec()),
    ];
    let dirs = StoreDirs::single(dir.path());
    for (why, taken) in cases {
        let written = write_every_file(&dirs, &test_volume_id(VOLUME_ID));

        remove(&dirs, &test_volume_id(VOLUME_ID), why).expect("remove");

        for (store, file) in &written {
            assert_eq!(file.exists(), !taken.contains(store), "{why:?} and {}", file.display());
        }
    }
}

/// Another volume's files are never touched, including one whose id this
/// volume's id is a prefix of.
#[test]
fn removing_a_volume_leaves_every_other_volumes_files() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dirs = StoreDirs::single(dir.path());
    write_every_file(&dirs, &test_volume_id("smb-nas"));
    let neighbours = write_every_file(&dirs, &test_volume_id("smb-testnas.local-photos"));
    let root = write_every_file(&dirs, &test_volume_id("root"));

    remove(&dirs, &test_volume_id("smb-nas"), Removal::Unreachable).expect("remove");

    for (_, file) in neighbours.iter().chain(&root) {
        assert!(file.exists(), "{} belongs to another volume", file.display());
    }
}

/// A holder lets go BEFORE the files are unlinked, and is told which data dir
/// and volume it is about.
#[test]
fn a_stores_holder_is_asked_to_let_go_before_its_files_are_deleted() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dirs = StoreDirs::single(dir.path());
    write_every_file(&dirs, &test_volume_id(VOLUME_ID));
    let media_db = VolumeStore::Media.db_path(dir.path(), &test_volume_id(VOLUME_ID));

    // What the holder saw when it was called: whether the database was still
    // on disk. Keyed on this test's own data dir, since the registry is
    // process-wide.
    let seen: std::sync::Arc<Mutex<Vec<bool>>> = std::sync::Arc::default();
    let (seen_by_holder, own_dir, held_db) = (seen.clone(), dir.path().to_path_buf(), media_db.clone());
    register_holder(
        VolumeStore::Media,
        Box::new(move |data_dir, volume_id| {
            if data_dir == own_dir && volume_id.as_str() == VOLUME_ID {
                seen_by_holder.lock_ignore_poison().push(held_db.exists());
            }
        }),
    );

    remove(&dirs, &test_volume_id(VOLUME_ID), Removal::Forgotten).expect("forget");
    assert!(
        seen.lock_ignore_poison().is_empty(),
        "a removal that keeps the store doesn't disturb whoever holds it"
    );

    remove(&dirs, &test_volume_id(VOLUME_ID), Removal::Unreachable).expect("sweep");
    assert_eq!(
        *seen.lock_ignore_poison(),
        [true],
        "asked once, while the database was still there"
    );
    assert!(!media_db.exists());
}

#[test]
fn the_volumes_on_disk_are_read_from_every_store_the_removal_takes() {
    let dir = tempfile::tempdir().expect("temp dir");
    for name in [
        "index-root.db",
        "index-root.db-wal",
        "importance-root.db",
        "importance-smb-index-already-gone.db",
        "media-smb-media-only.db",
        "operation-log.db",
    ] {
        std::fs::write(dir.path().join(name), [0u8; 10]).expect("write");
    }

    let dirs = StoreDirs::single(dir.path());
    let mut forgettable = volume_ids_on_disk(&dirs, Removal::Forgotten);
    forgettable.sort();
    assert_eq!(forgettable, ["root", "smb-index-already-gone"].map(test_volume_id));

    let mut rebuildable = volume_ids_on_disk(&dirs, Removal::IndexRebuild);
    rebuildable.sort();
    assert_eq!(rebuildable, ["root", "smb-index-already-gone"].map(test_volume_id));

    let mut unreachable = volume_ids_on_disk(&dirs, Removal::Unreachable);
    unreachable.sort();
    assert_eq!(
        unreachable,
        ["root", "smb-index-already-gone", "smb-media-only"].map(test_volume_id)
    );

    assert_eq!(bytes_on_disk(&dirs, &test_volume_id("root"), Removal::Forgotten), 30);
    assert_eq!(bytes_on_disk(&dirs, &test_volume_id("root"), Removal::IndexRebuild), 30);
}

/// An older build's combined store (weights AND visits) at `path`.
fn write_combined(path: &Path) {
    let conn = sqlite_util::open(path).expect("open");
    conn.execute_batch(
        "CREATE TABLE visits (path_folded TEXT PRIMARY KEY, path TEXT NOT NULL,
             visit_count INTEGER NOT NULL, last_visit_secs INTEGER NOT NULL);
         INSERT INTO visits VALUES ('/users/me', '/Users/me', 4, 40);",
    )
    .expect("combined store");
}

/// With one folder for both dirs, the weights path IS an older build's combined store
/// until its visits move out. Those are the person's, so no reason deletes that file,
/// and in the data dir of a host with two folders nothing here even looks at it.
#[test]
fn no_removal_deletes_an_older_builds_store_still_holding_visits() {
    let volume_id = test_volume_id(VOLUME_ID);
    for why in [Removal::Forgotten, Removal::IndexRebuild, Removal::Unreachable] {
        let root = tempfile::tempdir().expect("temp dir");
        let apart = StoreDirs {
            data: root.path().join("data"),
            drive_index: root.path().join("cache"),
        };
        for dirs in [apart, StoreDirs::single(&root.path().join("one"))] {
            std::fs::create_dir_all(&dirs.data).expect("data");
            let combined = VolumeStore::Importance.db_path(&dirs.data, &volume_id);
            write_combined(&combined);

            remove(&dirs, &volume_id, why).expect("remove");
            assert!(combined.exists(), "{why:?} keeps the visits in it");
        }
    }
}

/// Which folders a person opened is their data, and nothing that throws a cache away
/// can reach it: not through a reason, and not by listing or weighing what's on disk.
#[test]
fn no_removal_can_touch_what_a_person_visited() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dirs = StoreDirs::single(dir.path());
    let volume_id = test_volume_id(VOLUME_ID);
    let only_visited = test_volume_id("smb-visited-only");
    let visits: Vec<PathBuf> = [&volume_id, &only_visited]
        .iter()
        .flat_map(|id| sqlite_util::database_files(&dir.path().join(format!("visits-{id}.db"))))
        .collect();
    for file in &visits {
        std::fs::write(file, b"where the person went").expect("visits");
    }

    for why in [Removal::Forgotten, Removal::IndexRebuild, Removal::Unreachable] {
        assert!(volume_ids_on_disk(&dirs, why).is_empty(), "{why:?} lists no visits");
        assert_eq!(bytes_on_disk(&dirs, &volume_id, why), 0, "{why:?} counts no visits");
        write_every_file(&dirs, &volume_id);
        remove(&dirs, &volume_id, why).expect("remove");
        remove(&dirs, &volume_id, Removal::Unreachable).expect("take the rest");
        for file in &visits {
            assert_eq!(std::fs::read(file).expect("kept"), b"where the person went", "{why:?}");
        }
    }
    remove_every_media_store(&dirs).expect("media");
    assert!(visits.iter().all(|file| file.exists()));
}

/// The index can't name the visits' own store either: scoring is handed counts
/// (`importance::VisitCounts`), and a dependency would put the delete within reach.
#[test]
fn the_index_does_not_depend_on_the_visit_store() {
    let manifest = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).expect("manifest");
    assert!(!manifest.contains("cmdr-visits"));
}

/// With the drive index in a folder of its own, each store is found, measured,
/// and removed in ITS folder, and a stray file of one store sitting in the
/// other store's folder names no volume.
#[test]
fn a_drive_index_kept_apart_is_found_and_removed_in_its_own_folder() {
    let volume_id = test_volume_id(VOLUME_ID);
    let root = tempfile::tempdir().expect("temp dir");
    let dirs = StoreDirs {
        data: root.path().join("data"),
        drive_index: root.path().join("cache"),
    };
    std::fs::create_dir_all(&dirs.data).expect("data");
    std::fs::create_dir_all(&dirs.drive_index).expect("cache");
    let written = write_every_file(&dirs, &volume_id);
    std::fs::write(dirs.drive_index.join("media-stray.db"), [0u8; 4]).expect("stray");
    std::fs::write(dirs.data.join("index-left-behind.db"), [0u8; 4]).expect("stray");
    std::fs::write(dirs.data.join("importance-left-behind.db"), [0u8; 4]).expect("stray");

    assert_eq!(
        volume_ids_on_disk(&dirs, Removal::Unreachable),
        [test_volume_id(VOLUME_ID)]
    );
    assert_eq!(
        bytes_on_disk(&dirs, &volume_id, Removal::Unreachable),
        16 * written.len() as u64
    );
    // The rebuildable caches stay out of backups; what a scan can't bring back
    // stays in them.
    for store in [VolumeStore::Index, VolumeStore::Importance] {
        assert!(
            dirs.db_path(store, &volume_id).starts_with(&dirs.drive_index),
            "{store:?}"
        );
    }
    assert!(dirs.db_path(VolumeStore::Media, &volume_id).starts_with(&dirs.data));

    remove(&dirs, &volume_id, Removal::Unreachable).expect("remove");
    for (_, file) in &written {
        assert!(!file.exists(), "{} must go", file.display());
    }
}

/// #1001: where there's no image engine, every `media-*.db` was written by something
/// other than one (the test fake that used to be Linux's production backend). They all
/// go, with their vector-index sidecars, and every other store stays.
#[test]
fn removing_every_media_store_takes_each_volumes_media_files_and_nothing_else() {
    let dir = tempfile::tempdir().expect("temp dir");
    let dirs = StoreDirs::single(dir.path());
    let written: Vec<_> = ["root", VOLUME_ID]
        .iter()
        .flat_map(|volume_id| write_every_file(&dirs, &test_volume_id(volume_id)))
        .collect();

    remove_every_media_store(&dirs).expect("remove media");

    for (store, file) in &written {
        assert_eq!(
            file.exists(),
            *store != VolumeStore::Media,
            "{} after the media purge",
            file.display()
        );
    }
}
