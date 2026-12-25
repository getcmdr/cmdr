//! Which of a move's folders a hidden link could sit in, asked before anything starts
//! (`../share_links.rs`).
//!
//! A folder that leaves its share goes file by file, so every one counts. One that stays on it is
//! renamed whole, links and all, and only merges, file by file, into a folder already there.

use std::sync::Arc;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic as _};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use crate::routed_writes::first_routed;
use crate::share_links::{WayIn, by_the_shares_name, share_of, way_into};
use crate::types::{TransferLeaves, WriteOperationError};
use crate::wire_paths::start_key;

impl crate::Operations {
    /// What to move and the volume id to move it off: over their share's direct connection where
    /// one is involved, connected now if it's allowed and wasn't up, else as asked.
    /// `may_rename`: whether nothing else names the sources by how they came.
    ///
    /// # Errors
    ///
    /// As [`way_into`]. An unregistered or unreachable destination is the route's to refuse.
    pub(super) async fn move_sources(
        &self,
        source_volume_id: String,
        sources: Vec<AppPathBuf>,
        (dest_volume_id, dest_path): (&str, &str),
        leaves: &TransferLeaves,
        accepted: bool,
        may_rename: bool,
    ) -> Result<(String, Vec<AppPathBuf>), WriteOperationError> {
        let host = self.host();
        let keyed: Vec<AppPathBuf> = sources.iter().map(|source| start_key(source)).collect();
        let from = match keyed.first().and_then(|first| first.parent()) {
            Some(folder) => share_of(host, &source_volume_id, folder).await,
            None => None,
        };
        let Some(share) = from else {
            return Ok((source_volume_id, sources));
        };
        // What's inside a zip on the share is the zip's own, and goes by rewriting it.
        if first_routed(host, &source_volume_id, &sources).await.is_some() {
            return Ok((source_volume_id, sources));
        }
        let mut taken_apart = keyed.clone();
        if let Ok(landing) = self.resolve_destination(dest_volume_id, dest_path.to_string()).await
            && landing.routed.is_none()
            && share_of(host, dest_volume_id, &landing.path).await == Some(share)
        {
            taken_apart = merging(&landing.volume, &landing.path, taken_apart, |source| {
                leaves
                    .chosen_name_at(source)
                    .map(str::to_string)
                    .or_else(|| source.file_name().map(|name| name.wire().into_owned()))
            })
            .await;
        }
        let renamed = match may_rename {
            true => by_the_shares_name(host, &source_volume_id, &taken_apart).await,
            false => None,
        };
        let (asked_on, taken_apart) = renamed.unwrap_or_else(|| (source_volume_id.clone(), taken_apart));
        match way_into(host, &asked_on, &taken_apart, accepted).await? {
            WayIn::AsAsked => {
                if !accepted {
                    host.volumes().connect_share_soon(&source_volume_id).await;
                }
                Ok((source_volume_id, sources))
            }
            WayIn::Direct { volume_id, .. } => {
                let all = match may_rename {
                    true => by_the_shares_name(host, &source_volume_id, &keyed).await,
                    false => None,
                };
                Ok((volume_id, all.map_or(sources, |(_, renamed)| renamed)))
            }
        }
    }
}

/// How many of a move's landing places are looked at at once.
const PLACES_AT_ONCE: usize = 16;

/// The `sources` whose place in `folder` holds a folder already, or won't say what it holds.
pub(super) async fn merging(
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
    sources: Vec<AppPathBuf>,
    name_of: impl Fn(&AppPath) -> Option<String>,
) -> Vec<AppPathBuf> {
    let under = ListedFolder::new(folder);
    let mut merging = Vec::new();
    for some in sources.chunks(PLACES_AT_ONCE) {
        let places = some.iter().map(|source| {
            // No name to land under: the route refuses it.
            let landing = name_of(source).and_then(|name| under.join(&AppName::from_listed_text(&name).ok()?).ok());
            async move {
                match landing {
                    Some(landing) => match volume.entry_kind(&landing).await {
                        Ok(kind) => kind == EntryKind::Directory,
                        Err(VolumeError::NotFound(_)) => false,
                        Err(_) => true,
                    },
                    None => false,
                }
            }
        });
        let merges = futures_util::future::join_all(places).await;
        merging.extend(
            some.iter()
                .zip(merges)
                .filter(|(_, merges)| *merges)
                .map(|(source, _)| source.clone()),
        );
    }
    merging
}
