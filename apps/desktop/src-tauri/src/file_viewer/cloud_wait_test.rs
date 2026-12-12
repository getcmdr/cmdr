//! Which viewer opens wait for a cloud provider, and what the window hears about it. Only a
//! provider can make a cloud-only stub, so the metadata check and the provider's name are
//! stand-ins here.

use std::path::Path;

use cmdr_fs::app_path::AppPath;

use super::ViewerCloudDownload;
use super::cloud_wait::cloud_download_for;

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical app path")
}

fn onedrive(_: &Path) -> Option<String> {
    Some("OneDrive".to_string())
}

#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn a_cloud_only_file_waits_and_names_its_provider() {
    let path = app("/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/big.log");

    let news = cloud_download_for(path, |_| true, onedrive);

    assert_eq!(
        news,
        Some(ViewerCloudDownload {
            provider: Some("OneDrive".to_string())
        })
    );
}

/// A stub in a folder Cmdr doesn't know still waits; the window just names no provider.
#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn a_cloud_only_file_in_an_unknown_place_waits_without_a_provider() {
    let news = cloud_download_for(app("/Volumes/test_share/big.log"), |_| true, |_| None);

    assert_eq!(news, Some(ViewerCloudDownload { provider: None }));
}

#[cfg(unix)] // The app path here is a POSIX native path.
#[test]
fn a_file_that_holds_its_bytes_opens_the_ordinary_way() {
    let path = app("/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/big.log");

    assert_eq!(cloud_download_for(path, |_| false, onedrive), None);
}

/// A server's or a phone's file has no native path, so the check isn't even asked.
#[test]
fn a_path_with_no_file_here_is_never_asked_about() {
    let news = cloud_download_for(
        app("sftp://testnas.local/home/big.log"),
        |_: &Path| panic!("a remote path must not reach the metadata check"),
        onedrive,
    );

    assert_eq!(news, None);
}
