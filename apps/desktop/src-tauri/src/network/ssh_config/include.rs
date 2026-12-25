//! Reading `~/.ssh/config` and what it includes, as one list of blocks in the order `ssh` meets
//! them. Every read is bounded: in bytes, in files, and in depth.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use super::parse::{Block, Guard, Line, read_line, wildcard_match};

/// OpenSSH's own limit on nested includes.
const MAX_DEPTH: usize = 16;
/// The most files one config may pull in, so a pile of includes stays a quick read.
const MAX_FILES: usize = 100;
/// The most bytes read across all of them.
const MAX_BYTES: u64 = 1024 * 1024;
/// The most names read from one folder an `Include` glob looks in.
const MAX_FOLDER_ENTRIES: usize = 1_000;

/// Every block of the config under `home`, includes in place.
pub(super) fn read_blocks(home: &Path) -> Vec<Block> {
    let mut reader = Reader {
        home,
        blocks: Vec::new(),
        open: Vec::new(),
        files_left: MAX_FILES,
        bytes_left: MAX_BYTES,
    };
    reader.read(&home.join(".ssh").join("config"), None);
    reader.blocks
}

struct Reader<'a> {
    home: &'a Path,
    blocks: Vec<Block>,
    /// The files being read right now, outermost first: one that includes itself is skipped.
    open: Vec<PathBuf>,
    files_left: usize,
    bytes_left: u64,
}

impl Reader<'_> {
    /// Append `path`'s blocks, all of them inside `within`.
    fn read(&mut self, path: &Path, within: Option<usize>) {
        if self.open.len() == MAX_DEPTH || self.files_left == 0 {
            return;
        }
        let Ok(real) = path.canonicalize() else { return };
        if self.open.contains(&real) {
            return;
        }
        let Some(text) = self.text_of(&real) else { return };
        self.open.push(real);
        let mut current = self.start(Guard::Always, within);
        for line in text.lines() {
            match read_line(line) {
                None => {}
                Some(Line::Setting(setting)) => self.blocks[current].settings.push(setting),
                Some(Line::Block(guard)) => current = self.start(guard, within),
                Some(Line::Include(patterns)) => {
                    for pattern in &patterns {
                        for file in self.expand(pattern) {
                            self.read(&file, Some(current));
                        }
                    }
                    // What follows comes after the included settings, and the first value wins.
                    current = self.start(Guard::Always, Some(current));
                }
            }
        }
        self.open.pop();
    }

    fn start(&mut self, guard: Guard, within: Option<usize>) -> usize {
        self.blocks.push(Block {
            guard,
            within,
            settings: Vec::new(),
        });
        self.blocks.len() - 1
    }

    /// The file's text, or `None` when it can't be read, isn't a plain file (a named pipe would
    /// block forever), or is past what's left of the byte budget.
    fn text_of(&mut self, path: &Path) -> Option<String> {
        if !path.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take(self.bytes_left + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        self.bytes_left = self.bytes_left.checked_sub(bytes.len() as u64)?;
        self.files_left -= 1;
        // A stray byte in a comment shouldn't cost every alias; a name holding one won't match.
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The files an `Include` names, in `glob(3)`'s order. A relative one sits in `~/.ssh`.
    fn expand(&self, pattern: &str) -> Vec<PathBuf> {
        let pattern = match pattern.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.home.join(".ssh").join(pattern),
        };
        let mut found = vec![PathBuf::new()];
        for part in pattern.components() {
            let wild = match part {
                Component::Normal(name) => name.to_str().filter(|name| name.contains(['*', '?'])),
                _ => None,
            };
            found = match wild {
                None => found.into_iter().map(|base| base.join(part)).collect(),
                Some(wild) => found.iter().flat_map(|base| matching_entries(base, wild)).collect(),
            };
            found.truncate(MAX_FILES);
        }
        found
    }
}

/// `folder`'s entries whose name matches, sorted. A dot-file only for a pattern that starts with one.
fn matching_entries(folder: &Path, wild: &str) -> Vec<PathBuf> {
    let Ok(entries) = cmdr_fs::dir_read::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .take(MAX_FOLDER_ENTRIES)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| (wild.starts_with('.') || !name.starts_with('.')) && wildcard_match(wild, name))
        .collect();
    names.sort();
    names.into_iter().map(|name| folder.join(name)).collect()
}
