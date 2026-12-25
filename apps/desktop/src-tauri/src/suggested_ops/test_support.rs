//! A counting fake of the drive index and the selector the suggestion tests share, here and in
//! `agent/suggestion_answers/`.

use std::cell::RefCell;

use rusqlite::Connection;

use super::{IndexedFile, OpSelector, SelectorIndex, SelectorRefusal};
use crate::location::Location;
use crate::main_db::{MIGRATIONS, run_migrations};

/// A drive index that answers from a fixed list, and counts how often it's asked. The count is
/// what proves freeze-at-creation: a selector that got re-resolved would ask twice.
pub(crate) struct FakeIndex {
    pub(crate) files: RefCell<Vec<IndexedFile>>,
    refusal: Option<SelectorRefusal>,
    pub(crate) calls: RefCell<u32>,
}

impl FakeIndex {
    pub(crate) fn holding(paths: &[&str]) -> Self {
        Self {
            files: RefCell::new(paths.iter().map(|p| file(p)).collect()),
            refusal: None,
            calls: RefCell::new(0),
        }
    }

    pub(crate) fn refusing(refusal: SelectorRefusal) -> Self {
        Self {
            files: RefCell::new(Vec::new()),
            refusal: Some(refusal),
            calls: RefCell::new(0),
        }
    }
}

impl SelectorIndex for FakeIndex {
    fn resolve(&self, _selector: &OpSelector) -> Result<Vec<IndexedFile>, SelectorRefusal> {
        *self.calls.borrow_mut() += 1;
        match &self.refusal {
            Some(refusal) => Err(refusal.clone()),
            None => Ok(self.files.borrow().clone()),
        }
    }

    fn resolve_stored(&self, selector: &OpSelector) -> Result<Vec<IndexedFile>, SelectorRefusal> {
        Err(SelectorRefusal::NotIndexed {
            volume_id: selector.root.volume_id.clone(),
        })
    }
}

pub(crate) fn file(path: &str) -> IndexedFile {
    IndexedFile {
        path: path.to_string(),
        size: Some(1_234),
        modified_at: Some(1_700_000_000),
        inode: Some(42),
    }
}

pub(crate) fn migrated_conn() -> Connection {
    let conn = crate::sqlite_util::open_in_memory().expect("in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    run_migrations(&conn, MIGRATIONS).expect("migrate");
    conn
}

pub(crate) fn downloads_dmgs() -> OpSelector {
    OpSelector {
        root: Location {
            volume_id: "root".to_string(),
            path: "/Users/someone/Downloads".to_string(),
        },
        name_glob: Some("*.dmg".to_string()),
        min_size: None,
        max_size: None,
        modified_before: Some(1_700_000_000),
        modified_after: None,
    }
}
