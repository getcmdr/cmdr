//! What a read of the drive index says to a caller working under a grant: the index with everything
//! outside left out, handed to a tool in the index's place, so no tool filters for itself.
//!
//! - **A folder's total is the sum of what's inside** ([`InsideIndex::dir_stats`]). The index keeps one
//!   number for a whole folder, so a folder holding one the grant leaves out is added up again from the
//!   parts that are inside, and so are the marks on it (a lower bound, still moving, out of date). ❌ Never
//!   the index's number less the part outside: the two are written at different moments, and the marks
//!   would still be the whole folder's. Only the folders above one left out are listed for it, so it costs
//!   a few reads, never a walk.
//! - **An entry outside keeps its name and its kind**, as any program sees them in the folder above: no
//!   size and no date, so an order by either can't rank it.
//! - **What moves or was missed outside isn't mentioned.**
//!
//! ❗ A never-grantable place is skipped where the sum meets it. One further down, in a folder the grant
//! holds whole, is in that folder's total: finding it would take a walk.

use std::sync::Arc;

use cmdr_index::store::{DirStats, EntryRow};

use crate::ctx::CallCtx;
use crate::host::{GrantedGround, Host, IndexReads, IndexVolumeFact};
use crate::place::VolumeFacts;

/// The volumes a call may hear of: all of them, or for a caller with a grant the ones with something
/// inside. A share's other addresses and a miss's "look here instead" come from this, so they name no other.
pub(crate) async fn volume_facts(host: &Host, call: &CallCtx) -> Option<VolumeFacts> {
    let mut facts = host.volume_facts().await?;
    if let Some(ground) = &call.scope {
        facts.volumes.retain(|volume| {
            !ground.roots_on(&volume.id).is_empty() || ground.holds(&volume.root) || ground.leads_inside(&volume.root)
        });
    }
    Some(facts)
}

/// The drive index as `call` may read it.
pub(crate) fn index_reads(host: &Host, call: &CallCtx) -> Option<Arc<dyn IndexReads>> {
    let index = Arc::clone(host.index_reads()?);
    Some(match &call.scope {
        None => index,
        Some(ground) => Arc::new(InsideIndex {
            index,
            ground: Arc::clone(ground),
        }),
    })
}

/// The index over the ground one call was given.
struct InsideIndex {
    index: Arc<dyn IndexReads>,
    ground: Arc<dyn GrantedGround>,
}

impl InsideIndex {
    /// Whether word of `folder` is word of something inside, or of the way there.
    fn concerns(&self, folder: &str) -> bool {
        self.ground.holds(folder) || self.ground.leads_inside(folder)
    }

    /// The total of what's inside `path`, a folder that holds one left out.
    fn sum(&self, volume_id: &str, path: &str) -> Result<Option<DirStats>, String> {
        let Some(rows) = self.index.list_children(volume_id, path)? else {
            return Ok(None);
        };
        let mut total = DirStats {
            path: path.to_string(),
            recursive_size: 0,
            recursive_physical_size: 0,
            recursive_file_count: 0,
            recursive_dir_count: 0,
            recursive_has_symlinks: false,
            recursive_size_pending: false,
            recursive_size_pending_changes_in: None,
            recursive_size_complete: true,
            recursive_size_stale: false,
            shown_size: Default::default(),
        };
        for row in rows {
            let child = join(path, &row.name);
            if !self.ground.holds(&child) {
                continue;
            }
            total.recursive_has_symlinks |= row.is_symlink;
            if !row.is_directory {
                total.recursive_file_count += 1;
                total.recursive_size = total.recursive_size.saturating_add(row.logical_size.unwrap_or(0));
                total.recursive_physical_size = total
                    .recursive_physical_size
                    .saturating_add(row.physical_size.unwrap_or(0));
                continue;
            }
            total.recursive_dir_count += 1;
            let Some(below) = self.dir_stats(volume_id, &child)? else {
                total.recursive_size_complete = false;
                continue;
            };
            total.recursive_size = total.recursive_size.saturating_add(below.recursive_size);
            total.recursive_physical_size = total
                .recursive_physical_size
                .saturating_add(below.recursive_physical_size);
            total.recursive_file_count += below.recursive_file_count;
            total.recursive_dir_count += below.recursive_dir_count;
            total.recursive_has_symlinks |= below.recursive_has_symlinks;
            total.recursive_size_pending |= below.recursive_size_pending;
            total.recursive_size_complete &= below.recursive_size_complete;
            total.recursive_size_stale |= below.recursive_size_stale;
        }
        Ok(Some(total))
    }
}

impl IndexReads for InsideIndex {
    fn list_children(&self, volume_id: &str, path: &str) -> Result<Option<Vec<EntryRow>>, String> {
        if !self.ground.holds(path) {
            return Ok(None);
        }
        let mut rows = self.index.list_children(volume_id, path)?;
        for row in rows.iter_mut().flatten() {
            if !self.ground.holds(&join(path, &row.name)) {
                row.logical_size = None;
                row.physical_size = None;
                row.modified_at = None;
                row.inode = None;
                row.tags.clear();
            }
        }
        Ok(rows)
    }

    fn entry(&self, volume_id: &str, path: &str) -> Result<Option<EntryRow>, String> {
        match self.ground.holds(path) {
            true => self.index.entry(volume_id, path),
            false => Ok(None),
        }
    }

    fn dir_stats(&self, volume_id: &str, path: &str) -> Result<Option<DirStats>, String> {
        if !self.ground.holds(path) {
            return Ok(None);
        }
        match self.ground.leaves_out_below(path) {
            true => self.sum(volume_id, path),
            false => self.index.dir_stats(volume_id, path),
        }
    }

    fn dir_stats_batch(&self, volume_id: &str, paths: &[String]) -> Result<Vec<Option<DirStats>>, String> {
        let whole = |path: &String| self.ground.holds(path) && !self.ground.leaves_out_below(path);
        let asked: Vec<String> = paths.iter().filter(|path| whole(path)).cloned().collect();
        let mut answers = self.index.dir_stats_batch(volume_id, &asked)?.into_iter();
        paths
            .iter()
            .map(|path| match whole(path) {
                true => Ok(answers.next().flatten()),
                false => self.dir_stats(volume_id, path),
            })
            .collect()
    }

    fn volume_status(&self, volume_id: &str) -> IndexVolumeFact {
        let mut status = self.index.volume_status(volume_id);
        status.rescans_due.retain(|folder| self.concerns(folder));
        status
    }

    fn walked_roots(&self, volume_id: &str) -> Vec<String> {
        let mut roots = self.index.walked_roots(volume_id);
        roots.retain(|folder| self.concerns(folder));
        roots
    }

    fn scan_skips(&self, volume_id: &str, path: &str) -> bool {
        self.index.scan_skips(volume_id, path)
    }
}

/// `name` in `folder`, an app path as the index spells it.
pub(crate) fn join(folder: &str, name: &str) -> String {
    match folder.ends_with('/') {
        true => format!("{folder}{name}"),
        false => format!("{folder}/{name}"),
    }
}

#[cfg(test)]
#[path = "inside_tests.rs"]
mod tests;
