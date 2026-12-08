//! A password-protected RAR through the whole `ArchiveVolume`, held to what a
//! password-protected 7z does: a header-encrypted one prompts at browse, a
//! content-encrypted one at read and at a folder copy, a wrong password comes
//! back as the wrong-attempt prompt, and a re-minted volume (an LRU eviction)
//! has forgotten it. RAR 5 and RAR 4, local and remote parents.

use cmdr_fs::app_path;
use std::sync::Arc;

use super::*;
use crate::testing::at;
use cmdr_fs::volume::{InMemoryVolume, LockedContainer, Volume, VolumeError};

const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test-fixtures/rar");
const PASSWORD: &str = "test_password_1";

/// `notes.txt` and `hidden.txt` in the `cmdr*_encrypted` and
/// `cmdr*_header_encrypted` fixtures, by their goldens' SHA-256.
const NOTES_SHA256: &str = "078633b9e4719d6cb370af1e8ce34254cd4f462f32e8440ec29f9e11a9f6f0c1";
const HIDDEN_SHA256: &str = "81c3d4a9bd80d28a38ca2537b42c1c1bf5122ad3de1e54b9131509f025407994";

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn needs_password(wrong_attempt: bool) -> impl Fn(&VolumeError) -> bool {
    move |err| matches!(err, VolumeError::NeedsPassword { container: LockedContainer::Archive, wrong_attempt: w } if *w == wrong_attempt)
}

/// A fixture behind a remote parent (every byte through `read_range`) and the
/// same bytes behind a local one, both as fresh volumes, plus the local one's
/// directory (removed on drop).
async fn both_parents(name: &str) -> (Vec<ArchiveVolume>, cmdr_fs::testing::AppTestDir) {
    let bytes = std::fs::read(std::path::Path::new(FIXTURE_DIR).join(name)).expect("read fixture");
    let remote = Arc::new(InMemoryVolume::new("remote"));
    let path = app_path!("/remote/locked.rar");
    remote.create_file(path, &bytes).await.expect("load the archive");
    let remote = ArchiveVolume::new_at(
        remote as Arc<dyn Volume>,
        path.to_owned(),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    );
    let dir = cmdr_fs::testing::AppTestDir::new("archive-rar-password");
    std::fs::write(dir.native().join("locked.rar"), &bytes).expect("write");
    let local = ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        at(dir.app_path(), "locked.rar"),
        ArchiveFormat::Rar,
        VolumeHost::detached(),
    );
    (vec![remote, local], dir)
}

async fn read_all(volume: &ArchiveVolume, inner: &str) -> Result<Vec<u8>, VolumeError> {
    let mut stream = volume.open_read_stream(&at(volume.root(), inner)).await?;
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out)
}

/// A one-pass folder copy of the root, as `(member file name, SHA-256)`.
async fn copy_out(volume: &ArchiveVolume) -> Result<Vec<(String, String)>, VolumeError> {
    let mut extract = volume.open_sequential_extract(&[volume.root().to_owned()]).await?;
    let mut out = Vec::new();
    while let Some(file) = extract.next_file().await? {
        let mut stream = extract.current_stream();
        let mut bytes = Vec::new();
        while let Some(chunk) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk?);
        }
        let name = file
            .source_path
            .as_str()
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned();
        out.push((name, sha256_hex(&bytes)));
    }
    Ok(out)
}

fn names(entries: &[FileEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries.iter().map(|e| e.name.wire().into_owned()).collect();
    names.sort_unstable();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_header_encrypted_rar_prompts_at_browse_then_lists_and_reads() {
    for fixture in ["cmdr5_header_encrypted.rar", "cmdr4_header_encrypted.rar"] {
        let (volumes, _dir) = both_parents(fixture).await;
        for volume in volumes {
            let root = at(volume.root(), "");
            let locked = volume.list_directory(&root, None).await.expect_err(fixture);
            assert!(needs_password(false)(&locked), "{fixture}: {locked:?}");

            volume.set_password("not_the_password".to_string());
            let wrong = volume.list_directory(&root, None).await.expect_err(fixture);
            assert!(needs_password(true)(&wrong), "{fixture}: {wrong:?}");

            volume.set_password(PASSWORD.to_string());
            let listed = volume.list_directory(&root, None).await.expect(fixture);
            assert_eq!(names(&listed), ["hidden.txt", "notes.txt"], "{fixture}");
            let notes = read_all(&volume, "notes.txt").await.expect(fixture);
            assert_eq!(sha256_hex(&notes), NOTES_SHA256, "{fixture}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_content_encrypted_rar_lists_then_prompts_at_read_and_at_copy() {
    for fixture in ["cmdr5_encrypted.rar", "cmdr4_encrypted.rar"] {
        let (volumes, _dir) = both_parents(fixture).await;
        for volume in volumes {
            let listed = volume
                .list_directory(&at(volume.root(), ""), None)
                .await
                .expect(fixture);
            assert_eq!(names(&listed), ["hidden.txt", "notes.txt", "story.txt"], "{fixture}");

            let err = read_all(&volume, "hidden.txt").await.expect_err(fixture);
            assert!(needs_password(false)(&err), "{fixture}: {err:?}");
            let err = copy_out(&volume).await.expect_err(fixture);
            assert!(needs_password(false)(&err), "{fixture}: {err:?}");

            volume.set_password("not_the_password".to_string());
            let err = read_all(&volume, "hidden.txt").await.expect_err(fixture);
            assert!(needs_password(true)(&err), "{fixture}: {err:?}");
            let err = copy_out(&volume).await.expect_err(fixture);
            assert!(needs_password(true)(&err), "{fixture}: {err:?}");

            volume.set_password(PASSWORD.to_string());
            let hidden = read_all(&volume, "hidden.txt").await.expect(fixture);
            assert_eq!(sha256_hex(&hidden), HIDDEN_SHA256, "{fixture}");
            let copied = copy_out(&volume).await.expect(fixture);
            assert_eq!(copied.len(), 3, "{fixture}: {copied:?}");
            assert!(copied.contains(&("notes.txt".to_string(), NOTES_SHA256.to_string())));
        }
    }
}

/// A folder copy out of an encrypted SOLID archive decrypts each member with
/// its own IV while the dictionary carries across them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_encrypted_solid_rar_copies_out_with_its_password() {
    for fixture in ["rar5_solid_encrypted.rar", "rar4_solid_encrypted.rar"] {
        let (volumes, _dir) = both_parents(fixture).await;
        for volume in volumes {
            volume.set_password("password".to_string());
            let copied = copy_out(&volume).await.expect(fixture);
            assert!(copied.len() >= 2, "{fixture}: {copied:?}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reminted_volume_forgets_the_password_lru_eviction_semantic() {
    let (volumes, _dir) = both_parents("cmdr5_header_encrypted.rar").await;
    let mut volumes = volumes.into_iter();
    let unlocked = volumes.next().expect("remote");
    unlocked.set_password(PASSWORD.to_string());
    assert!(unlocked.list_directory(&at(unlocked.root(), ""), None).await.is_ok());
    // A fresh instance over the same bytes (an LRU re-mint) has no password.
    let reminted = volumes.next().expect("local");
    let err = reminted
        .list_directory(&at(reminted.root(), ""), None)
        .await
        .expect_err("locked again");
    assert!(needs_password(false)(&err), "{err:?}");
}
