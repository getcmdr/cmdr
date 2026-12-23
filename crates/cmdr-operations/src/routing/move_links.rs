//! Which of a move's folders a hidden link could sit in, asked before anything starts
//! (`../share_links.rs`).
//!
//! A folder that leaves its share goes file by file, so every one counts. One that stays on it is
//! renamed whole, links and all, and only merges, file by file, into a folder already there.

use std::sync::Arc;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic as _};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};

use crate::routed_writes::first_routed;
use crate::share_links::way_into;
use crate::types::{TransferLeaves, WriteOperationError};
use crate::wire_paths::start_key;

impl crate::Operations {
    /// The volume id to move `sources` off: their share's direct connection where one is
    /// involved, connected now if it's allowed and wasn't up.
    ///
    /// # Errors
    ///
    /// As [`way_into`]. An unregistered or unreachable destination is the route's to refuse.
    pub(super) async fn move_source_id(
        &self,
        source_volume_id: String,
        sources: &[AppPathBuf],
        (dest_volume_id, dest_path): (&str, &str),
        leaves: &TransferLeaves,
        accepted: bool,
    ) -> Result<String, WriteOperationError> {
        let volumes = self.host().volumes();
        let Some(share) = sources
            .first()
            .and_then(|first| volumes.share_at(&source_volume_id, first))
        else {
            return Ok(source_volume_id);
        };
        // What's inside a zip on the share is the zip's own, and goes by rewriting it.
        if first_routed(self.host(), &source_volume_id, sources).await.is_some() {
            return Ok(source_volume_id);
        }
        let mut taken_apart: Vec<AppPathBuf> = sources.iter().map(|source| start_key(source)).collect();
        if let Ok(landing) = self.resolve_destination(dest_volume_id, dest_path.to_string()).await
            && landing.routed.is_none()
            && volumes.share_at(dest_volume_id, &landing.path).as_ref() == Some(&share)
        {
            taken_apart = merging(&landing.volume, &landing.path, taken_apart, |source| {
                leaves
                    .chosen_name_at(source)
                    .map(str::to_string)
                    .or_else(|| source.file_name().map(|name| name.wire().into_owned()))
            })
            .await;
        }
        let way = way_into(self.host(), &source_volume_id, &taken_apart, accepted).await?;
        Ok(way.volume_id_or(source_volume_id))
    }
}

/// The `sources` whose place in `folder` holds a folder already, or won't say what it holds.
pub(super) async fn merging(
    volume: &Arc<dyn Volume>,
    folder: &AppPath,
    sources: Vec<AppPathBuf>,
    name_of: impl Fn(&AppPath) -> Option<String>,
) -> Vec<AppPathBuf> {
    let under = ListedFolder::new(folder);
    let mut merging = Vec::new();
    for source in sources {
        let landing = name_of(&source).and_then(|name| under.join(&AppName::from_listed_text(&name).ok()?).ok());
        let merges = match &landing {
            Some(landing) => match volume.entry_kind(landing).await {
                Ok(kind) => kind == EntryKind::Directory,
                Err(VolumeError::NotFound(_)) => false,
                Err(_) => true,
            },
            // No name to land under: the route refuses it.
            None => false,
        };
        if merges {
            merging.push(source);
        }
    }
    merging
}
