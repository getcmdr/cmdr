//! `cmdr://importance` for a caller working under a grant.
//!
//! A score for a folder outside is a name and a fact about it, so it's dropped before anything folds, ranks,
//! or counts it. So is a folder that holds a place the grant leaves out: what makes one matter comes from
//! below it too.

use std::path::Path;

use cmdr_agent_tools::GrantedGround;
use cmdr_fs::volume::{VolumeId, root_volume_id};
use cmdr_index::ROOT_VOLUME_ID;
use cmdr_index::importance::read::scored_volume_ids;

use super::places::{BootDisk, on_another_disk};
use super::{
    Query, RankedFolder, RankedScope, build_path_text, build_ranked_text, kind_token, overview_usage, scope_label,
    snapshot_path_on, snapshot_threshold_of, snapshot_top_of, threshold_header, threshold_note, top_header,
};
use crate::location::resolve::VolumeFacts;
use crate::location::store_path::{from_store_path, to_store_path};
use crate::tools::ToolError;
use crate::tools::agent_path::scoped::outside_grant;
use crate::tools::agent_path::store_path;
use crate::tools::resources::granted::GrantedViews;

/// What `folder` says of a folder that holds a place outside.
pub(in crate::tools) const NOT_SHOWN_NOTE: &str =
    "You've been given only part of this folder, so its importance isn't said. Ask about a folder in it.";

/// The view for `q`, the query as the caller wrote it.
///
/// # Errors
///
/// `outsideGrant` or `protected` for a place in the query, and the path door's own.
pub(in crate::tools::resources) async fn build(
    data_dir: &Path,
    facts: &VolumeFacts,
    views: &GrantedViews<'_>,
    q: Query,
    now_secs: u64,
) -> Result<String, ToolError> {
    let boot = BootDisk::here();
    let ground = Ground {
        boot: &boot,
        facts,
        views,
    };
    if let Some(text) = q.get("path") {
        let place = views.place("path", text).await?;
        if views.scope().leaves_out_below(&place) {
            return Ok(format!("path: {place}\nstatus: notShown\nnote: {NOT_SHOWN_NOTE}"));
        }
        let found = match on_another_disk(data_dir, facts, &place) {
            Some(place) => snapshot_path_on(data_dir, &place.volume_id, &place.in_store, now_secs),
            None => {
                let in_store = boot.store_path_on(ROOT_VOLUME_ID, &place);
                snapshot_path_on(data_dir, &root_volume_id(), &in_store, now_secs)
            }
        };
        // How often the whole volume was scored goes up with what changes anywhere on it.
        let text = build_path_text(&place, &found);
        let lines: Vec<&str> = text.lines().filter(|line| !line.starts_with("generation: ")).collect();
        return Ok(lines.join("\n"));
    }

    let (top, threshold) = (q.get("top"), q.get("threshold"));
    if top.is_none() && threshold.is_none() {
        return Ok(ground.overview(data_dir));
    }
    let volume = q.get("volume").filter(|volume| !volume.is_empty()).map(String::as_str);
    let under = q.get("under").filter(|under| !under.is_empty()).map(String::as_str);
    let asked = RankedScope {
        volume,
        under,
        among: None,
    };
    if let Some(volume) = volume.filter(|volume| !views.covers_volume(volume, None)) {
        // Word for word what a volume with no scores gets.
        return Ok(super::no_data_for(volume));
    }
    let (volume, under) = ground.in_store(data_dir, volume, under).await?;
    let inside: Vec<String> = scored_volume_ids(data_dir)
        .into_iter()
        .filter(|id| views.covers_volume(id.as_str(), None))
        .map(VolumeId::into_unswept)
        .collect();
    let scope = RankedScope {
        volume: volume.as_deref(),
        under: under.as_deref(),
        among: Some(&inside),
    };
    let keep = |volume_id: &VolumeId, path: &str| ground.shows(volume_id, path);
    let as_the_app_names_them = |mut folders: Vec<RankedFolder>| {
        for folder in &mut folders {
            folder.path = boot.app_path_of(folder.volume_id.as_str(), &folder.path);
        }
        folders
    };
    if let Some(top) = top {
        let n = match super::parse_top(top) {
            Ok(n) => n,
            Err(refused) => return Ok(refused),
        };
        return Ok(match snapshot_top_of(data_dir, n, scope, now_secs, Some(&keep)) {
            Ok(folders) => build_ranked_text(
                &top_header(n, &scope_label(asked)),
                &as_the_app_names_them(folders),
                None,
            ),
            Err(message) => message,
        });
    }
    let value = match super::parse_threshold(threshold.map_or("", String::as_str)) {
        Ok(value) => value,
        Err(refused) => return Ok(refused),
    };
    Ok(
        match snapshot_threshold_of(data_dir, value, scope, now_secs, Some(&keep)) {
            Ok((folders, truncated)) => build_ranked_text(
                &threshold_header(value, &scope_label(asked)),
                &as_the_app_names_them(folders),
                truncated.then(threshold_note).as_deref(),
            ),
            Err(message) => message,
        },
    )
}

/// Where a store's rows are, for the caller's grant to judge.
struct Ground<'a> {
    boot: &'a BootDisk,
    facts: &'a VolumeFacts,
    views: &'a GrantedViews<'a>,
}

impl Ground<'_> {
    /// Whether a store's row is a folder the caller hears about.
    fn shows(&self, volume_id: &VolumeId, in_store: &str) -> bool {
        let path = match volume_id.as_str() {
            ROOT_VOLUME_ID => Some(self.boot.app_path_of(ROOT_VOLUME_ID, in_store)),
            other => self
                .facts
                .get(other)
                .and_then(|volume| from_store_path(in_store, &volume.root)),
        };
        path.is_some_and(|path| self.views.scope().holds(&path) && !self.views.scope().leaves_out_below(&path))
    }

    /// The query's `volume` and `under` as the stores spell them, `under` judged where it is.
    async fn in_store(
        &self,
        data_dir: &Path,
        volume: Option<&str>,
        under: Option<&str>,
    ) -> Result<(Option<String>, Option<String>), ToolError> {
        let Some(under) = under else {
            return Ok((volume.map(str::to_string), None));
        };
        if let Some(volume) = volume.filter(|volume| *volume != ROOT_VOLUME_ID) {
            // That store's own path: the folder it is on the mounted volume is what's judged.
            let typed = store_path("under", under)?;
            let place = self.facts.get(volume).and_then(|volume| {
                let place = from_store_path(&typed, &volume.root)?;
                Some((place, volume.root.as_str()))
            });
            if let Some((place, root)) = place
                && let Ok(place) = self.views.place("under", &place).await
                && let Some(in_store) = to_store_path(&place, root)
            {
                return Ok((Some(volume.to_string()), Some(in_store)));
            }
            return Err(outside_grant("under", under));
        }
        let place = self.views.place("under", under).await?;
        Ok(match on_another_disk(data_dir, self.facts, &place) {
            Some(there) => (Some(there.volume_id.into_unswept()), Some(there.in_store)),
            None => self.boot.store_scope(Some(ROOT_VOLUME_ID), Some(&place)),
        })
    }

    /// The query syntax, and which volumes have scores: no count and no generation, which are the whole
    /// volume's.
    fn overview(&self, data_dir: &Path) -> String {
        let mut lines = overview_usage();
        let scored: Vec<VolumeId> = scored_volume_ids(data_dir)
            .into_iter()
            .filter(|id| self.views.covers_volume(id.as_str(), None))
            .collect();
        if scored.is_empty() {
            lines.push("No importance data for the places you've been given.".to_string());
            return lines.join("\n");
        }
        lines.push("Scored volumes:".to_string());
        for id in scored {
            let kind = kind_token(&id).map(|kind| format!(" ({kind})")).unwrap_or_default();
            lines.push(format!("  {id}{kind}"));
        }
        lines.join("\n")
    }
}
