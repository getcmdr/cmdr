//! Which viewer opens wait for a cloud provider, and what the window hears about it. Only a
//! provider can make a cloud-only stub, so the metadata check is a stand-in here; which file a
//! path reads first (its own, or its archive's) is `cmdr-fs`'s cell (`cloud_files_test.rs`).

use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;

use cmdr_fs::app_path::AppPath;
#[cfg(unix)]
use cmdr_fs::cloud_files::OnlineOnlyFile;

use super::cloud_wait::cloud_download_for;

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical app path")
}

const HOME: &str = "/Users/test_user_1";

#[cfg(target_os = "macos")] // Only macOS knows its cloud folders, so only it names a provider.
#[test]
fn a_cloud_only_file_waits_and_names_its_provider_and_size() {
    use super::ViewerCloudDownload;
    use cmdr_fs::cloud_files::CloudDownload;

    let native = "/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/big.log";
    let behind = |_: &AppPath| {
        Some(OnlineOnlyFile {
            path: PathBuf::from(native),
            bytes: 400_000_000,
        })
    };

    let news = cloud_download_for(app(native), behind, Some(Path::new(HOME)));

    assert_eq!(
        news,
        Some(ViewerCloudDownload {
            download: CloudDownload {
                file_name: "big.log".to_string(),
                provider: Some("OneDrive".to_string()),
                bytes: 400_000_000,
            }
        })
    );
}

/// F3 on an entry inside a cloud-only zip downloads the ZIP, so the window names the zip and
/// its size, not the entry.
#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn an_entry_inside_a_cloud_only_archive_names_the_archive() {
    let zip = "/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/backup.zip";
    let behind = |_: &AppPath| {
        Some(OnlineOnlyFile {
            path: PathBuf::from(zip),
            bytes: 3_000_000_000,
        })
    };

    let news = cloud_download_for(app(&format!("{zip}/notes/todo.txt")), behind, Some(Path::new(HOME)))
        .expect("an entry inside a cloud-only zip waits");

    assert_eq!(news.download.file_name, "backup.zip");
    assert_eq!(news.download.bytes, 3_000_000_000);
}

/// A stub in a folder Cmdr doesn't know still waits; the window just names no provider.
#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn a_cloud_only_file_in_an_unknown_place_waits_without_a_provider() {
    let behind = |_: &AppPath| {
        Some(OnlineOnlyFile {
            path: PathBuf::from("/Volumes/test_share/big.log"),
            bytes: 1,
        })
    };

    let news = cloud_download_for(app("/Volumes/test_share/big.log"), behind, Some(Path::new(HOME)))
        .expect("a stub waits wherever it is");

    assert_eq!(news.download.provider, None);
}

#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn a_file_that_holds_its_bytes_opens_the_ordinary_way() {
    let path = app("/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/big.log");

    assert_eq!(cloud_download_for(path, |_| None, Some(Path::new(HOME))), None);
}

/// A server's or a phone's file has no native path, so the check isn't even asked.
#[test]
fn a_path_with_no_file_here_is_never_asked_about() {
    let news = cloud_download_for(
        app("sftp://testnas.local/home/big.log"),
        |_: &AppPath| panic!("a remote path must not reach the metadata check"),
        Some(Path::new(HOME)),
    );

    assert_eq!(news, None);
}
