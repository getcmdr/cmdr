//! Reading what's on the server without changing it: PROPFIND, at depth 1 for
//! a listing and depth 0 for one resource.
use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::Presence;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::volume::listing_progress::{Pace, REPORT_EVERY};
use cmdr_fs::volume::{ListingProgress, SpaceInfo, VolumeError};
use log::debug;
use tokio_util::sync::CancellationToken;

use super::WebdavVolume;
use super::mapping::{href_name, members, propfind_to_file_entry};
use super::paths::child_of;
use crate::errors::{Attempted, map_refusal, map_transport_error};
use crate::propfind::PropfindEntry;
use crate::transport::{Depth, MAX_LISTING_BODY, PropfindOutcome, WebdavClient};

impl WebdavVolume {
    /// One PROPFIND at `remote`, in the `Volume` vocabulary.
    ///
    /// ❗ A listing the server cut short is an error, ❌ never a short one: what it left
    /// out would read as missing (`Volume::listings_end_early`).
    pub(super) async fn propfind(
        &self,
        client: &WebdavClient,
        remote: &str,
        collection: bool,
        depth: Depth,
    ) -> Result<Vec<PropfindEntry>, VolumeError> {
        self.propfind_telling(client, remote, collection, depth, &mut |_| {})
            .await
    }

    /// [`Self::propfind`], telling `on_bytes` how much of the answer is here as it comes.
    async fn propfind_telling(
        &self,
        client: &WebdavClient,
        remote: &str,
        collection: bool,
        depth: Depth,
        on_bytes: &mut (dyn FnMut(u64) + Send),
    ) -> Result<Vec<PropfindEntry>, VolumeError> {
        let url = client.url_for(remote, collection);
        match client
            .propfind_telling(url, depth, MAX_LISTING_BODY, on_bytes)
            .await
            .map_err(|e| map_transport_error(&e, self.volume_id(), remote))?
        {
            PropfindOutcome::Entries(entries) if entries.iter().any(|entry| entry.cut_short) => {
                Err(VolumeError::IoError {
                    message: "the server listed only part of the folder (507)".into(),
                    raw_os_error: None,
                })
            }
            PropfindOutcome::Entries(entries) => Ok(entries),
            PropfindOutcome::NotMultistatus => Err(VolumeError::IoError {
                message: "the server answered 207 without a multistatus body".into(),
                raw_os_error: None,
            }),
            PropfindOutcome::CutOff => Err(VolumeError::AnswerCutOff(ErrorDetail::path(remote))),
            PropfindOutcome::TooLarge { limit } => Err(VolumeError::IoError {
                // allowed-pluralize-noun: `limit` is a cap in mebibytes, never 1.
                message: format!("the server's listing ran past {limit} bytes").into(),
                raw_os_error: None,
            }),
            PropfindOutcome::Refused(response) => Err(map_refusal(&response, remote, Attempted::Reaching)),
        }
    }

    /// One `Depth: 1` PROPFIND, with the collection's own entry left out.
    ///
    /// ❗ The self entry is found by `self_entry_index` (decoded paths, then the
    /// shape a link-rewriting proxy keeps), ❌ never by position: RFC 4918
    /// promises no order.
    pub(super) async fn list_directory_impl(
        &self,
        path: &AppPath,
        on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<FileEntry>, VolumeError> {
        let remote = self.to_remote_path(path)?;
        let client = self.clone_client().await?;
        let mut pace = Pace::of(REPORT_EVERY);
        // Nothing can be counted before the whole answer is here, and its bytes say that the server is answering.
        let mut on_bytes = |so_far| {
            if let Some(on_progress) = on_progress.filter(|_| pace.is_due()) {
                on_progress(ListingProgress::answering(so_far));
            }
        };
        let props = self
            .propfind_telling(&client, &remote, true, Depth::One, &mut on_bytes)
            .await?;
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            return Err(VolumeError::Cancelled(remote.into()));
        }
        let own = format!(
            "{}{}",
            client.base_path().trim_end_matches('/'),
            remote.trim_end_matches('/')
        );
        let found = members(&own, &props);
        if found.unaddressable > 0 {
            debug!(
                target: "volume",
                "webdav: left {} member(s) out of a listing whose name isn't one plain name (`.`, `..`, or an encoded `/`)",
                found.unaddressable
            );
        }
        let mut entries = Vec::with_capacity(found.listed.len());
        let mut tally = ListingProgress::default();
        for (index, name) in found.listed {
            let prop = &props[index];
            // A delete's empty leftover aside goes the moment a listing sees it.
            if prop.is_collection && self.tidied_leftover(&client, &child_of(&remote, name), name).await {
                continue;
            }
            // An entry a misbehaving server names off the root (`..`, say) is
            // dropped, ❌ never listed under a path this volume would refuse.
            let Some(app_path) = self.row_path_of(&child_of(&remote, name)) else {
                continue;
            };
            let Ok(built) =
                propfind_to_file_entry(name, &app_path, prop).inspect_err(|why| why.skip_listed(name, &app_path))
            else {
                continue;
            };
            if built.is_directory {
                tally.dirs += 1;
            } else {
                tally.files += 1;
                tally.bytes += built.size.unwrap_or(0);
            }
            entries.push(built);
        }
        // One report for the whole listing, ❌ never one per entry.
        if let Some(on_progress) = on_progress {
            on_progress(tally);
        }
        Ok(entries)
    }

    /// One `Depth: 0` PROPFIND, as a `FileEntry`.
    pub(super) async fn get_metadata_impl(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        let remote = self.to_remote_path(path)?;
        let client = self.clone_client().await?;
        let prop = self.stat(&client, &remote).await?;
        // The server path's last name, split on `/` alone (a server path is POSIX on every
        // host); the server's root has none and reads as the volume's own name.
        let name = match href_name(&remote) {
            "" => self.name.clone(),
            name => name.to_owned(),
        };
        let app_path = self
            .row_path_of(&remote)
            .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))?;
        propfind_to_file_entry(&name, &app_path, &prop).map_err(cmdr_fs::entry::NotARow::into_volume_error)
    }

    /// The one entry a `Depth: 0` PROPFIND answers with.
    pub(super) async fn stat(&self, client: &WebdavClient, remote: &str) -> Result<PropfindEntry, VolumeError> {
        let is_root = remote == self.root_remote();
        self.propfind(client, remote, is_root, Depth::Zero)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| VolumeError::NotFound(remote.to_string()))
    }

    /// Whether `path` is there. A refusal (a 403 for this account) is `Unknown`.
    pub(super) async fn presence_impl(&self, path: &AppPath) -> Presence {
        Presence::of(&self.get_metadata_impl(path).await)
    }

    /// Space on the root, as far as the server is willing to say.
    ///
    /// Three answers, because servers give three:
    ///
    /// - **Both RFC 4331 numbers, both non-negative** ⇒ a quota'd account.
    ///   [`SpaceInfo::Bounded`], with the total built from the pair (RFC 4331
    ///   has no capacity property, so `available + used` IS the total). ❗ The
    ///   used figure here is `quota-used-bytes` and ❌ never `oc:size`, so the
    ///   three numbers stay one self-consistent set: a total assembled from one
    ///   source and a used figure from another can't be trusted to add up.
    /// - **No usable `quota-available-bytes`** ⇒ an account with no quota,
    ///   which is what a stock Nextcloud user is and so the common case.
    ///   sabre/dav answers `-3` there (`SPACE_UNLIMITED`); `-1` and `-2` are its
    ///   other sentinels, and a server that simply omits the property lands here
    ///   too. All mean the same thing: no ceiling. ❌ Reading the sentinel as a
    ///   size would put a nonsense figure under the user's pane. The used figure
    ///   comes from `oc:size`, falling back to `quota-used-bytes`, and
    ///   [`SpaceInfo::Unbounded`] shows it.
    /// - **Neither figure usable** ⇒ nothing to show. `NotSupported`. Apache
    ///   `mod_dav` is here: it sends none of these properties.
    ///
    /// ❗ `oc:size` leads in the unbounded branch because Nextcloud answers
    /// `quota-used-bytes: 0` for an unlimited account while `oc:size` reports
    /// what it actually holds (verified against the fixture's own Nextcloud,
    /// 2026-09-03: both accounts hold the same ~65 MB skeleton, and the
    /// unlimited one reports `quota-used-bytes: 0` next to `oc:size: 64934262`).
    /// Trusting the standard alone there renders "0 bytes used" for an account
    /// full of files.
    pub(super) async fn get_space_info_impl(&self) -> Result<SpaceInfo, VolumeError> {
        let root = self.root_remote();
        let client = self.clone_client().await?;
        let prop = self.stat(&client, &root).await?;
        let quota_used = prop.quota_used.filter(|used| *used >= 0).map(i64::unsigned_abs);
        match prop.quota_available.filter(|available| *available >= 0) {
            Some(available) => {
                let Some(used) = quota_used else {
                    return Err(VolumeError::NotSupported);
                };
                let available = available.unsigned_abs();
                Ok(SpaceInfo::Bounded {
                    total_bytes: available.saturating_add(used),
                    available_bytes: available,
                    used_bytes: used,
                })
            }
            None => {
                let Some(used) = prop.oc_size.or(quota_used) else {
                    return Err(VolumeError::NotSupported);
                };
                Ok(SpaceInfo::Unbounded { used_bytes: used })
            }
        }
    }
}

#[cfg(test)]
#[path = "query_test.rs"]
mod query_test;
