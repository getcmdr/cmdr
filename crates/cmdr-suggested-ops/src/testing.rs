//! A counting fake of the drive index and the selector the suggestion tests share, here and in
//! `agent/suggestion_answers/`.

use std::cell::RefCell;

use rusqlite::Connection;

use super::{IndexedFile, OpSelector, SelectorIndex, SelectorRefusal};
use cmdr_fs::location::Location;
use cmdr_main_db::{MIGRATIONS, run_migrations};

/// A drive index that answers from a fixed list, and counts how often it's asked. The count is
/// what proves freeze-at-creation: a selector that got re-resolved would ask twice.
pub struct FakeIndex {
    /// What it answers.
    pub files: RefCell<Vec<IndexedFile>>,
    refusal: Option<SelectorRefusal>,
    /// How often it was asked.
    pub calls: RefCell<u32>,
}

impl FakeIndex {
    /// An index that holds a file at each of `paths`.
    pub fn holding(paths: &[&str]) -> Self {
        Self {
            files: RefCell::new(paths.iter().map(|p| file(p)).collect()),
            refusal: None,
            calls: RefCell::new(0),
        }
    }

    /// An index that refuses every selector.
    pub fn refusing(refusal: SelectorRefusal) -> Self {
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

/// A file the index knows everything about.
pub fn file(path: &str) -> IndexedFile {
    IndexedFile {
        path: path.to_string(),
        size: Some(1_234),
        modified_at: Some(1_700_000_000),
        inode: Some(42),
    }
}

/// A migrated in-memory `main.db`.
pub fn migrated_conn() -> Connection {
    let conn = cmdr_fs::sqlite_util::open_in_memory().expect("in-memory db");
    conn.execute_batch("PRAGMA foreign_keys = ON;").expect("pragma");
    run_migrations(&conn, MIGRATIONS).expect("migrate");
    conn
}

/// Old installers in Downloads.
pub fn downloads_dmgs() -> OpSelector {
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
