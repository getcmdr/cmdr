//! Fresh compression with a password: every file entry is WinZip AES-256, the
//! archive opens with the right password through both the `zip` crate and Cmdr's
//! own reader, and refuses a wrong one or none.

use super::test_support::*;
use crate::types::{ArchivePassword, CompressEncryption, CompressFormat, CompressSettings};
use cmdr_archive::{ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::rt::Runtime;

const PASSWORD: &str = "test-password-12345678";

fn encrypted(level: Option<i64>) -> CompressSettings {
    CompressSettings {
        format: CompressFormat::Zip,
        level,
        encryption: Some(CompressEncryption {
            password: ArchivePassword::new(PASSWORD.into()).expect("non-empty"),
            encrypt_filenames: false,
        }),
        remember_originals_on: None,
        ..CompressSettings::default()
    }
}

/// Compresses `selection` under `src_root` into `dest` with
/// `settings`, and waits for the op to complete.
async fn compress_with(src_root: &Path, selection: Vec<PathBuf>, dest: &Path, settings: CompressSettings) {
    use cmdr_local::LocalVolume;

    let engine = TestOperations::new();
    let source_volume: Arc<dyn Volume> = Arc::new(LocalVolume::local_folder(
        "src",
        src_root.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compress_start_leaving_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            source_volume,
            crate::testing::app_paths_of(&selection),
            crate::testing::app_path_of(dest),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            settings,
            None,
            cmdr_operation_log::types::Initiator::User,
            OsJunkFiles::Include,
            None,
        )
        .await
        .expect("start compress");
    wait_until_async(Duration::from_secs(10), "the write-complete event", || {
        !events.complete.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(
        events.errors.lock_ignore_poison().is_empty(),
        "the compress must not fail"
    );
}

fn decrypt_entry(path: &Path, name: &str, password: &str) -> zip::result::ZipResult<Vec<u8>> {
    let file = std::fs::File::open(path).expect("open result zip");
    let mut archive = ZipArchive::new(file).expect("parse result zip");
    let mut entry = archive.by_name_decrypt(name, password.as_bytes())?;
    let mut buf = Vec::new();
    entry.read_to_end(&mut buf).expect("read decrypted entry");
    Ok(buf)
}

fn is_encrypted(path: &Path, name: &str) -> bool {
    let file = std::fs::File::open(path).expect("open result zip");
    let mut archive = ZipArchive::new(file).expect("parse result zip");
    let index = archive.index_for_name(name).expect("entry present");
    archive.by_index_raw(index).expect("raw entry").encrypted()
}

/// A tree with a plain file, an empty file, and a nested folder.
fn write_tree(src_root: &Path) {
    std::fs::create_dir_all(src_root.join("project/sub")).expect("mkdir");
    std::fs::write(src_root.join("project/readme.txt"), b"top secret notes").expect("w1");
    std::fs::write(src_root.join("project/empty.txt"), b"").expect("w2");
    std::fs::write(src_root.join("project/sub/deep.txt"), b"nested secret").expect("w3");
}

#[tokio::test]
async fn a_password_encrypts_every_file_and_opens_only_with_it() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.zip");

    compress_with(&src_root, vec![src_root.join("project")], &dest, encrypted(None)).await;

    for (name, body) in [
        ("project/readme.txt", b"top secret notes".as_slice()),
        ("project/empty.txt", b"".as_slice()),
        ("project/sub/deep.txt", b"nested secret".as_slice()),
    ] {
        assert!(is_encrypted(&dest, name), "{name} must be encrypted");
        assert_eq!(decrypt_entry(&dest, name, PASSWORD).expect("decrypts"), body, "{name}");
        assert!(
            matches!(
                decrypt_entry(&dest, name, "wrong-password"),
                Err(zip::result::ZipError::InvalidPassword)
            ),
            "{name} must refuse a wrong password"
        );
        assert_eq!(read_entry(&dest, name), None, "{name} must not read without a password");
    }
    // Folders stay plain entries, as every zip writer makes them.
    assert!(!is_encrypted(&dest, "project/sub/"));
}

#[tokio::test]
async fn cmdrs_own_reader_opens_it_with_the_password_and_types_a_wrong_one() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.zip");

    compress_with(&src_root, vec![src_root.join("project")], &dest, encrypted(None)).await;

    let bytes = std::fs::read(&dest).expect("read zip");
    let source: Arc<dyn cmdr_archive::ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Zip, None).expect("parse");
    assert!(index.has_encrypted_entries());

    let read = |password: Option<&'static str>| {
        let index = &index;
        let source = Arc::clone(&source);
        async move {
            let mut reader = index.open_read("project/readme.txt", source, password, &Runtime::current())?;
            let mut data = Vec::new();
            while let Some(chunk) = reader.next_chunk().await {
                data.extend(chunk?);
            }
            Ok::<_, ArchiveError>(data)
        }
    };
    assert_eq!(read(Some(PASSWORD)).await.expect("decrypts"), b"top secret notes");
    assert!(matches!(
        read(Some("wrong-password")).await,
        Err(ArchiveError::WrongPassword)
    ));
    assert!(matches!(read(None).await, Err(ArchiveError::Encrypted)));
}

/// AES runs AFTER deflate: a compressible payload still shrinks.
#[tokio::test]
async fn an_encrypted_archive_is_still_compressed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    std::fs::create_dir_all(&src_root).expect("mkdir");
    let payload = b"the quick brown fox jumps over the lazy dog\n".repeat(4_000);
    std::fs::write(src_root.join("data.txt"), &payload).expect("write");
    let dest = tmp.path().join("data.zip");

    compress_with(&src_root, vec![src_root.join("data.txt")], &dest, encrypted(Some(6))).await;

    assert_eq!(decrypt_entry(&dest, "data.txt", PASSWORD).expect("decrypts"), payload);
    let stored = std::fs::metadata(&dest).expect("stat").len();
    assert!(
        stored < payload.len() as u64 / 10,
        "stored size {stored} vs payload size {}: AES must wrap the deflated bytes",
        payload.len()
    );
}

#[tokio::test]
async fn no_password_still_writes_a_plain_archive() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.zip");

    compress_with(
        &src_root,
        vec![src_root.join("project")],
        &dest,
        CompressSettings::default(),
    )
    .await;

    assert!(!is_encrypted(&dest, "project/readme.txt"));
    assert_eq!(
        read_entry(&dest, "project/readme.txt").as_deref(),
        Some(b"top secret notes".as_slice())
    );
}
