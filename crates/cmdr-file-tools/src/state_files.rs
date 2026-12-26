//! How a file tool's own list is read from and written to its JSON file, handed to the list by the
//! app when it points it at that file: the app keeps a file that won't read aside and tells the person.

use std::path::Path;

/// Takes a file's bytes, or answers why they don't read.
type Parser<'a> = &'a mut dyn FnMut(&[u8]) -> Result<(), String>;

/// Reads and writes one kind of list file.
#[derive(Clone, Copy)]
pub struct StateFiles {
    /// Hands the file's bytes to the parser, which answers why they don't read. A file that won't
    /// read or parse is kept aside, and the person told once.
    pub read: fn(&Path, Parser<'_>) -> Found,
    /// Writes the JSON durably (temp and rename), or refuses.
    pub write: fn(&Path, &str) -> Result<(), WriteRefusal>,
}

/// What reading a list's file came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// The parser took the file.
    Read,
    /// No file, or one that won't read: the list starts empty.
    Nothing,
}

/// Why a list's file wasn't written.
#[derive(Debug, thiserror::Error)]
pub enum WriteRefusal {
    /// The file is there but didn't load this session, so a write would replace it with what's only
    /// in memory.
    #[error("the file didn't load this session, so it isn't written over")]
    NotLoaded,
    /// The disk refused.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

impl StateFiles {
    /// The list `parse` reads from the file at `path`, `None` with no file or one that won't read.
    pub(crate) fn load<T>(self, path: &Path, parse: impl Fn(&[u8]) -> Result<T, String>) -> Option<T> {
        let mut list = None;
        let found = (self.read)(path, &mut |bytes| {
            list = Some(parse(bytes)?);
            Ok(())
        });
        match found {
            Found::Read => list,
            Found::Nothing => None,
        }
    }
}

/// Plain files for the lists' own tests: one that won't parse is kept beside it, as the app does.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};

    use super::{Found, StateFiles};

    pub(crate) const PLAIN_FILES: StateFiles = StateFiles {
        read: |path, parse| {
            let Ok(bytes) = std::fs::read(path) else {
                return Found::Nothing;
            };
            match parse(&bytes) {
                Ok(()) => Found::Read,
                Err(_) => {
                    std::fs::rename(path, kept_place(path)).expect("kept aside");
                    Found::Nothing
                }
            }
        },
        write: |path, json| Ok(std::fs::write(path, json)?),
    };

    fn kept_place(path: &Path) -> PathBuf {
        path.with_extension("kept")
    }

    /// The bytes of the file at `path` that was kept aside, `None` with none.
    pub(crate) fn kept(path: &Path) -> Option<Vec<u8>> {
        std::fs::read(kept_place(path)).ok()
    }
}
