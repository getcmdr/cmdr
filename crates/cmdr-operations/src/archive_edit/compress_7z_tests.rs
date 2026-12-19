//! Fresh compression to a `.7z`: the name picks the format, the archive goes
//! through the local spool, and it reads back through Cmdr's own reader, with or
//! without a password and an encrypted header.

use super::test_support::*;
use crate::types::{ArchivePassword, CompressEncryption, CompressSettings};
use cmdr_archive::{ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::rt::Runtime;

const PASSWORD: &str = "test-password-12345678";

fn write_tree(src_root: &Path) {
    std::fs::create_dir_all(src_root.join("project/sub")).expect("mkdir");
    std::fs::write(src_root.join("project/readme.txt"), b"top secret notes").expect("w1");
    std::fs::write(src_root.join("project/empty.txt"), b"").expect("w2");
    std::fs::write(src_root.join("project/sub/deep.txt"), b"nested secret").expect("w3");
}

fn settings(encryption: Option<(&str, bool)>) -> CompressSettings {
    CompressSettings {
        encryption: encryption.map(|(password, encrypt_filenames)| CompressEncryption {
            password: ArchivePassword::new(password.into()).expect("non-empty"),
            encrypt_filenames,
        }),
        ..CompressSettings::default()
    }
}

/// Compresses `project` under `src_root` into `dest` and waits for the outcome:
/// `Ok` on complete, the error event's payload otherwise.
async fn compress(src_root: &Path, dest: &Path, settings: CompressSettings) -> Result<(), WriteOperationError> {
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
            vec![crate::testing::app_path_of(&src_root.join("project"))],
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
        .await?;
    wait_until_async(Duration::from_secs(20), "the compress to settle", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;
    match events.errors.lock_ignore_poison().first() {
        Some(error) => Err(error.error.clone()),
        None => Ok(()),
    }
}

fn parse(path: &Path, password: Option<&str>) -> Result<(ArchiveIndex, Arc<dyn ArchiveByteSource>), ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(std::fs::read(path).expect("read 7z")));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::SevenZ, password)?;
    Ok((index, source))
}

async fn read(
    index: &ArchiveIndex,
    source: &Arc<dyn ArchiveByteSource>,
    path: &str,
    password: Option<&str>,
) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, Arc::clone(source), password, &Runtime::current())?;
    let mut data = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        data.extend(chunk?);
    }
    Ok(data)
}

#[tokio::test]
async fn a_7z_name_writes_a_7z_that_reads_back_whole() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.7z");

    compress(&src_root, &dest, settings(None)).await.expect("compress");

    let head = std::fs::read(&dest).expect("read");
    assert_eq!(&head[..6], b"7z\xBC\xAF\x27\x1C", "a 7z signature, not a zip");
    let (index, source) = parse(&dest, None).expect("parse");
    assert_eq!(
        read(&index, &source, "project/readme.txt", None).await.expect("read"),
        b"top secret notes"
    );
    assert_eq!(
        read(&index, &source, "project/empty.txt", None).await.expect("read"),
        b""
    );
    assert_eq!(
        read(&index, &source, "project/sub/deep.txt", None).await.expect("read"),
        b"nested secret"
    );
}

#[tokio::test]
async fn a_protected_7z_with_encrypted_filenames_lists_only_with_its_password() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.7z");

    compress(&src_root, &dest, settings(Some((PASSWORD, true))))
        .await
        .expect("compress");

    assert!(matches!(parse(&dest, None), Err(ArchiveError::Encrypted)));
    let (index, source) = parse(&dest, Some(PASSWORD)).expect("lists with the password");
    assert_eq!(
        read(&index, &source, "project/sub/deep.txt", Some(PASSWORD))
            .await
            .expect("decrypts"),
        b"nested secret"
    );
}

#[tokio::test]
async fn a_protected_7z_keeps_names_listable_unless_asked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.7z");

    compress(&src_root, &dest, settings(Some((PASSWORD, false))))
        .await
        .expect("compress");

    let (index, source) = parse(&dest, None).expect("names list without the password");
    assert!(index.has_encrypted_entries());
    assert!(matches!(
        read(&index, &source, "project/readme.txt", None).await,
        Err(ArchiveError::Encrypted)
    ));
    assert_eq!(
        read(&index, &source, "project/readme.txt", Some(PASSWORD))
            .await
            .expect("decrypts"),
        b"top secret notes"
    );
}

/// "Encrypt filenames" means nothing in a zip: its names always stay readable.
#[tokio::test]
async fn encrypt_filenames_leaves_a_zip_as_a_plain_named_zip() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.zip");

    compress(&src_root, &dest, settings(Some((PASSWORD, true))))
        .await
        .expect("compress");

    let file = std::fs::File::open(&dest).expect("open zip");
    let mut archive = ZipArchive::new(file).expect("a zip");
    assert!(archive.index_for_name("project/readme.txt").is_some());
    let mut entry = archive
        .by_name_decrypt("project/readme.txt", PASSWORD.as_bytes())
        .expect("decrypts");
    let mut body = Vec::new();
    entry.read_to_end(&mut body).expect("read");
    assert_eq!(body, b"top secret notes");
}

#[tokio::test]
async fn a_name_no_writer_makes_is_refused_before_anything_is_written() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let src_root = tmp.path().join("src");
    write_tree(&src_root);
    let dest = tmp.path().join("project.tar.gz");

    let refused = compress(&src_root, &dest, settings(None)).await;

    assert!(
        matches!(refused, Err(WriteOperationError::ReadOnlyDevice { .. })),
        "got {refused:?}"
    );
    assert!(!dest.exists());
}
