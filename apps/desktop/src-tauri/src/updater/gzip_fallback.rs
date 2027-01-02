//! When an xz update doesn't install, the same release's gzip archive does (macOS, the only OS with both).
//! `DETAILS.md` § Archive formats.

use super::install_kind::XZ_KEY_SUFFIX;
use super::manifest::{self, UpdateInfo};
use super::{UpdateDownloadError, UpdateInstallError, UpdateInstalled, UpdateState};

/// The same release's gzip archive, when `offered` is its xz one.
pub(super) fn gzip_beside(
    manifest: &manifest::UpdateManifest,
    current_version: &str,
    platform_keys: &[String],
    offered: &UpdateInfo,
) -> Option<UpdateInfo> {
    if !offered.platform_key.ends_with(XZ_KEY_SUFFIX) {
        return None;
    }
    let gzip_keys: Vec<String> = platform_keys
        .iter()
        .filter(|key| !key.ends_with(XZ_KEY_SUFFIX))
        .cloned()
        .collect();
    match manifest::check_manifest(manifest, current_version, &gzip_keys) {
        Ok(manifest::ManifestAnswer::Update(gzip)) => Some(gzip),
        _ => None,
    }
}

/// Installs, and when an xz archive didn't, downloads the same release's gzip one and installs that.
///
/// At once rather than on the next check: that's hours away, so an install whose Mac can't unpack xz
/// and that never stays open so long would sit on its version for good. The gzip download passes the
/// same policy, license, and signature checks as any other. Once: it has no fallback of its own.
pub(super) async fn or_from_gzip<I, D>(
    state: &UpdateState,
    install: impl Fn() -> I,
    download: impl FnOnce() -> D,
) -> Result<UpdateInstalled, UpdateInstallError>
where
    I: Future<Output = Result<UpdateInstalled, UpdateInstallError>>,
    D: Future<Output = Result<(), UpdateDownloadError>>,
{
    let first = install().await;
    let Err(UpdateInstallError::Failed { detail }) = &first else {
        return first;
    };
    let Some(gzip) = state.slots().gzip_fallback.take() else {
        return first;
    };
    log::warn!("The xz update didn't install, so trying the gzip one: {detail}");
    state.slots().offered = Some(gzip);
    if let Err(e) = download().await {
        log::warn!("Couldn't download the gzip update either: {e:?}");
        return first;
    }
    install().await
}
