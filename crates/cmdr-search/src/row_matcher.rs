//! The compiled query over an arena's rows: the one place a row becomes a [`Candidate`],
//! and where a words query reads the folders above one ([`Words`]).

use std::collections::HashMap;
use std::sync::Arc;

use super::arena::{ARENA_ROOT_ID, SearchIndex};
use super::matcher::{Candidate, CompiledQuery};
use super::query::{home_relative, to_index_relative};
use super::words::{WordSet, Words};

/// Judges an arena's rows against one query.
///
/// Make one per scan chunk ([`for_chunk`](Self::for_chunk)): the query's regexes and the
/// folder answers are its own, so no two threads meet in a lock (`engine.rs`).
pub struct RowMatcher<'a> {
    compiled: CompiledQuery,
    index: &'a SearchIndex,
    root: FolderWords,
    /// Home's folder names below the index's root, or `None` when home isn't on this volume.
    home: Option<Arc<[String]>>,
    memo: FolderMemo,
}

/// What one scan chunk has learned about folders.
#[derive(Debug, Default)]
struct FolderMemo {
    by_folder: HashMap<i64, FolderWords>,
    /// The rows a climb passes, kept so each climb doesn't allocate a list.
    passed: Vec<usize>,
}

/// The words a folder and every folder above it hold, as a row in it would show them.
#[derive(Debug, Clone, Copy)]
struct FolderWords {
    found: WordSet,
    /// How many of home's folder names lead here, while this folder is above home. Home
    /// itself and everything off that line is `None`.
    toward_home: Option<u32>,
}

impl<'a> RowMatcher<'a> {
    /// `path_prefix` is the index's root and `home_dir` the home folder, as
    /// [`search_ranked`](super::engine::search_ranked) takes them.
    pub fn new(compiled: &CompiledQuery, index: &'a SearchIndex, path_prefix: &str, home_dir: Option<&str>) -> Self {
        let words = compiled.words();
        let above_root = words.map_or(WordSet::NONE, |words| {
            words.in_shown_folder(&home_relative(path_prefix.trim_end_matches('/'), home_dir))
        });
        let home: Option<Arc<[String]>> = home_dir
            .filter(|_| words.is_some())
            .and_then(|home| to_index_relative(home, Some(path_prefix).filter(|root| !root.is_empty())))
            .map(|home| {
                home.split('/')
                    .filter(|name| !name.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .filter(|home: &Arc<[String]>| !home.is_empty());
        Self {
            compiled: compiled.clone(),
            index,
            root: FolderWords {
                found: above_root,
                toward_home: home.as_ref().map(|_| 0),
            },
            home,
            memo: FolderMemo::default(),
        }
    }

    /// The same question for another chunk of rows, with regexes and a memo of its own.
    pub fn for_chunk(&self) -> Self {
        Self {
            compiled: self.compiled.clone(),
            index: self.index,
            root: self.root,
            home: self.home.clone(),
            memo: FolderMemo::default(),
        }
    }

    /// Whether the entry at `row` satisfies every predicate.
    #[inline]
    pub fn matches(&mut self, row: usize) -> bool {
        let index = self.index;
        let candidate = Candidate {
            name: index.name(row),
            is_directory: index.is_directory(row),
            size: index.size(row),
            modified_at: index.modified_at(row),
        };
        let (root, home, memo) = (self.root, self.home.as_deref(), &mut self.memo);
        self.compiled.matches(&candidate, |words| {
            folder_words(words, index, index.parent_id(row), root, home, memo).found
        })
    }
}

/// The words of the folder `folder_id` and those above it, climbing only to a folder
/// `memo` already knows and remembering every one it passed.
fn folder_words(
    words: &Words,
    index: &SearchIndex,
    folder_id: i64,
    root: FolderWords,
    home: Option<&[String]>,
    memo: &mut FolderMemo,
) -> FolderWords {
    let mut current = folder_id;
    let mut known = loop {
        if current == ARENA_ROOT_ID || current == 0 {
            break root;
        }
        if let Some(&known) = memo.by_folder.get(&current) {
            break known;
        }
        // An orphan: its row shows the path from here down.
        let Some(row) = index.index_of_id(current) else {
            break root;
        };
        memo.passed.push(row);
        current = index.parent_id(row);
    };
    while let Some(row) = memo.passed.pop() {
        known = below(words, index.name(row), known, home);
        memo.by_folder.insert(index.id(row), known);
    }
    known
}

/// The words down to the folder `name`, from those down to its parent.
fn below(words: &Words, name: &str, parent: FolderWords, home: Option<&[String]>) -> FolderWords {
    let toward_home = parent.toward_home.zip(home).and_then(|(depth, home)| {
        let own = home.get(depth as usize)?;
        (own == name).then_some((depth + 1, home.len()))
    });
    match toward_home {
        // Home: rows show `~` from here, so nothing above it counts.
        Some((depth, whole)) if depth as usize == whole => FolderWords {
            found: words.in_name("~"),
            toward_home: None,
        },
        _ => FolderWords {
            found: parent.found.union(words.in_name(name)),
            toward_home: toward_home.map(|(depth, _)| depth),
        },
    }
}
