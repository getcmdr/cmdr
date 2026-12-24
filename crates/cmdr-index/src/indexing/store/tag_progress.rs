//! Which rows' Finder tags have been read, and the row reads and writes the tag pass makes.
//!
//! A scan writes rows without their tags, and a pass of its own reads those afterwards
//! (`lifecycle/tag_pass.rs`). Ids only climb, so "what's left to read" is one number, kept in the
//! database: a restart carries on from it. The writer owns it (`writer/tag_ledger.rs`).

use std::collections::HashMap;

use rusqlite::{Connection, params};

use super::entries::{tags_from_sql, tags_to_sql};
use super::schema::ROOT_ID;
use super::{IndexStore, IndexStoreError};
use cmdr_fs::entry::TagRef;

/// Meta key holding the [`TagProgress`]. Absent means no row's tags were ever read, which is what
/// an index from before v17 says.
const TAG_PROGRESS_KEY: &str = "tag_progress";

/// How far the tag pass has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct TagProgress {
    /// Goes up whenever what was read stops counting: the ids started over, or a rescan may have
    /// missed tag changes. A batch read under an older one is dropped.
    pub(crate) generation: u64,
    /// Every row below this id has its tags; one at or above it may not. `None` once all do.
    pub(crate) unread_from: Option<i64>,
}

impl TagProgress {
    /// Nothing read yet, under `generation`.
    pub(crate) fn nothing_read(generation: u64) -> Self {
        Self {
            generation,
            unread_from: Some(0),
        }
    }

    fn to_stored(self) -> String {
        match self.unread_from {
            Some(id) => format!("{}:{id}", self.generation),
            None => format!("{}:", self.generation),
        }
    }

    /// A value nothing here wrote reads as "nothing read yet", which costs one more pass.
    fn from_stored(stored: &str) -> Self {
        let parsed = stored.split_once(':').and_then(|(generation, from)| {
            let unread_from = if from.is_empty() {
                None
            } else {
                Some(from.parse().ok()?)
            };
            Some(Self {
                generation: generation.parse().ok()?,
                unread_from,
            })
        });
        parsed.unwrap_or_else(|| Self::nothing_read(0))
    }
}

/// A row the pass is about to read tags for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TagRow {
    pub(crate) id: i64,
    pub(crate) parent_id: i64,
    pub(crate) name: String,
    /// The column as it stands, so the write can tell whether something newer got there first.
    pub(crate) stored: Option<Vec<u8>>,
}

/// What the pass found on disk for one row, when that isn't what the row says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FoundTags {
    pub(crate) row: TagRow,
    pub(crate) tags: Vec<TagRef>,
}

impl IndexStore {
    /// How far the tag pass has come on this index.
    pub(crate) fn tag_progress(conn: &Connection) -> Result<TagProgress, IndexStoreError> {
        Ok(Self::read_meta_value(conn, TAG_PROGRESS_KEY)?.map_or_else(
            || TagProgress::nothing_read(0),
            |stored| TagProgress::from_stored(&stored),
        ))
    }

    pub(crate) fn set_tag_progress(conn: &Connection, progress: TagProgress) -> Result<(), IndexStoreError> {
        Self::update_meta(conn, TAG_PROGRESS_KEY, &progress.to_stored())
    }

    /// The next `limit` rows at or above `from`, in id order.
    pub(crate) fn rows_to_read_tags_for(
        conn: &Connection,
        from: i64,
        limit: usize,
    ) -> Result<Vec<TagRow>, IndexStoreError> {
        let mut stmt =
            conn.prepare_cached("SELECT id, parent_id, name, tags FROM entries WHERE id >= ?1 ORDER BY id LIMIT ?2")?;
        let rows = stmt.query_map(params![from.max(ROOT_ID + 1), limit as i64], tag_row_from)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One row by id, for a second look at a path that wasn't there the first time.
    pub(crate) fn row_to_read_tags_for(conn: &Connection, id: i64) -> Result<Option<TagRow>, IndexStoreError> {
        use rusqlite::OptionalExtension;
        let mut stmt = conn.prepare_cached("SELECT id, parent_id, name, tags FROM entries WHERE id = ?1")?;
        Ok(stmt.query_row(params![id], tag_row_from).optional()?)
    }

    /// Whether any row sits at or above `from`.
    pub(crate) fn has_row_from(conn: &Connection, from: i64) -> Result<bool, IndexStoreError> {
        let mut stmt = conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM entries WHERE id >= ?1)")?;
        Ok(stmt.query_row(params![from.max(ROOT_ID + 1)], |row| row.get(0))?)
    }

    /// Store what the pass found, but only where the row is still the one it read: a rename, a
    /// delete, or a watched tag change since then knows better.
    pub(crate) fn write_found_tags(conn: &Connection, found: &FoundTags) -> Result<(), IndexStoreError> {
        let mut stmt = conn.prepare_cached(
            "UPDATE entries SET tags = ?1 WHERE id = ?2 AND parent_id = ?3 AND name = ?4 AND tags IS ?5",
        )?;
        let row = &found.row;
        stmt.execute(params![
            tags_to_sql(&found.tags),
            row.id,
            row.parent_id,
            row.name,
            row.stored
        ])?;
        Ok(())
    }

    /// Set one row's tags outright.
    pub(crate) fn set_entry_tags(conn: &Connection, id: i64, tags: &[TagRef]) -> Result<(), IndexStoreError> {
        let mut stmt = conn.prepare_cached("UPDATE entries SET tags = ?1 WHERE id = ?2")?;
        stmt.execute(params![tags_to_sql(tags), id])?;
        Ok(())
    }
}

/// What a search asks of the tags.
impl IndexStore {
    /// Whether every row's tags were read, so a file without any has none.
    pub fn all_tags_read(conn: &Connection) -> Result<bool, IndexStoreError> {
        Ok(Self::tag_progress(conn)?.unread_from.is_none())
    }

    /// The entries whose Finder tags pass `wanted`, which is asked once per distinct set of tags.
    pub fn ids_by_tags(conn: &Connection, wanted: impl Fn(&[TagRef]) -> bool) -> Result<Vec<i64>, IndexStoreError> {
        let mut stmt = conn.prepare_cached("SELECT id, tags FROM entries WHERE tags IS NOT NULL")?;
        let mut rows = stmt.query([])?;
        let mut verdicts: HashMap<Vec<u8>, bool> = HashMap::new();
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let stored = row.get_ref(1)?.as_blob().map_err(rusqlite::Error::from)?;
            let passes = match verdicts.get(stored) {
                Some(&known) => known,
                None => {
                    let passes = wanted(&tags_from_sql(Some(stored)));
                    verdicts.insert(stored.to_vec(), passes);
                    passes
                }
            };
            if passes {
                ids.push(row.get(0)?);
            }
        }
        Ok(ids)
    }

    /// Each entry's Finder tags, one answer per id, in order. None for an id that's gone.
    pub fn tags_by_ids(conn: &Connection, ids: &[i64]) -> Result<Vec<Vec<TagRef>>, IndexStoreError> {
        use rusqlite::OptionalExtension;
        let mut stmt = conn.prepare_cached("SELECT tags FROM entries WHERE id = ?1")?;
        ids.iter()
            .map(|id| {
                let stored: Option<Option<Vec<u8>>> = stmt.query_row(params![id], |row| row.get(0)).optional()?;
                Ok(tags_from_sql(stored.flatten().as_deref()))
            })
            .collect()
    }
}

fn tag_row_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<TagRow> {
    Ok(TagRow {
        id: row.get(0)?,
        parent_id: row.get(1)?,
        name: row.get(2)?,
        stored: row.get(3)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_survives_the_round_trip() {
        let conn = IndexStore::open_in_memory_write_connection().unwrap();
        assert_eq!(IndexStore::tag_progress(&conn).unwrap(), TagProgress::nothing_read(0));
        for progress in [
            TagProgress::nothing_read(3),
            TagProgress {
                generation: 4,
                unread_from: Some(1_234),
            },
            TagProgress {
                generation: 5,
                unread_from: None,
            },
        ] {
            IndexStore::set_tag_progress(&conn, progress).unwrap();
            assert_eq!(IndexStore::tag_progress(&conn).unwrap(), progress);
        }
        assert_eq!(TagProgress::from_stored("nonsense"), TagProgress::nothing_read(0));
    }
}
