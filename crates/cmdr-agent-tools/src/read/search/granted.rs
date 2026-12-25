//! Where a `search` covers for a caller working under a grant, and what the answer says besides its rows.
//!
//! ❗ A place outside and one nobody has are one refusal here, and what every such answer says of the grant
//! is the same whatever is out there. The host's half (which rows are inside) is `LiveSearch::run_within`.

use cmdr_fs::pluralize::pluralize_grouped;
use cmdr_index::ROOT_VOLUME_ID;

use super::SearchRefusal;
use super::placement::{Placement, place};
use crate::host::{GrantedGround, Host, IndexVolumeFact};
use crate::tool::Failure;

/// The most folders an answer names as not indexed; the count goes past it.
pub(super) const NOT_INDEXED_NAMED: usize = 20;

/// The scope of a call: its own include paths, each of which has to be inside, or everything the caller
/// was given on the volume it names (the boot disk when it names none).
pub(super) async fn place_inside(
    host: &Host,
    ground: &dyn GrantedGround,
    volume_id: Option<&str>,
    include_paths: Option<Vec<String>>,
) -> Result<Placement, Failure<SearchRefusal>> {
    let outside = |field, path: &str| {
        Failure::Tool(SearchRefusal::OutsideGrant {
            field,
            path: path.to_string(),
        })
    };
    if let Some(path) = include_paths.iter().flatten().find(|path| !ground.holds(path)) {
        return Err(outside("/scope", path));
    }
    if volume_id.is_none() && include_paths.is_some() {
        return Ok(Placement {
            include_paths,
            on_index: None,
            offline: None,
        });
    }
    let volume_id = volume_id.unwrap_or(ROOT_VOLUME_ID);
    let paths = include_paths.unwrap_or_else(|| ground.roots_on(volume_id));
    if paths.is_empty() {
        return Err(outside("/volumeId", volume_id));
    }
    let facts = host.volume_facts().await.ok_or(Failure::Unavailable("volumeFacts"))?;
    // A miss names other volumes, so it's never handed on; and a volume that would move the paths, or
    // answer for itself while it's away, isn't one the grant was judged on.
    match place(&facts, Some(volume_id), Some(paths)) {
        Ok(placed)
            if placed.offline.is_none() && placed.include_paths.iter().flatten().all(|path| ground.holds(path)) =>
        {
            Ok(placed)
        }
        _ => Err(outside("/volumeId", volume_id)),
    }
}

/// The index's standing with the rescans outside left out: one of those says something changed there.
pub(super) fn standing_inside(ground: &dyn GrantedGround, mut standing: IndexVolumeFact) -> IndexVolumeFact {
    standing
        .rescans_due
        .retain(|folder| ground.holds(folder) || ground.leads_inside(folder));
    standing
}

/// What every answer under a grant says, whatever it found.
pub(super) const KEPT_TO_GRANT_NOTE: &str = "Note: this search covers only the places you've been given. Folders come without a size, so sizeMin and sizeMax match files alone.";

/// The folders inside that the index doesn't cover. It can still hold some of what's in one.
pub(super) fn not_indexed_note(folders: &[String]) -> String {
    let named = folders
        .iter()
        .take(NOT_INDEXED_NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let rest = folders.len().saturating_sub(NOT_INDEXED_NAMED);
    let folders = if rest > 0 {
        format!("{named}, and {}", pluralize_grouped(rest as u64, "more folder"))
    } else {
        named
    };
    format!(
        "Note: Cmdr hasn't read all of {folders} into its index, so what's in there can be missing here. Use list_dir to look inside."
    )
}
