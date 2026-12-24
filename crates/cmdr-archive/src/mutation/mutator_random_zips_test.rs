//! Random edits of random zips whose names clash: several spellings of one path,
//! a file and a folder of one name, implied folders, composed and decomposed
//! accents, letter case, and names that climb. Whatever the zip, an edit changes
//! what was picked and nothing else, what it writes shows, and a refused edit
//! leaves the zip byte-identical (#2379).
//!
//! What a zip shows is worked out here, by [`shown`], ❌ never by asking the code
//! under test which entry is behind a path.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::*;
use crate::test_fixtures::{FixtureFile, build_zip, stored};
use crate::{ArchiveFormat, ArchiveIndex, LocalFileSource};

/// xorshift64*, so every run tries the same zips.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % sides
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }
}

/// An entry's stored name and its contents: a file's are unique in the zip, a folder has none.
type Entry = (String, String);

/// `é` as one character and as `e` with an accent are two names, as `a` and `A` are.
const PARTS: [&str; 7] = ["a", "a", "b", "A", "é", "e\u{301}", "mimetype"];

/// A few entries under few names, so that most zips hold a clash.
fn random_zip(dice: &mut Dice) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for at in 0..2 + dice.roll(7) {
        let parts = 1 + dice.roll(3);
        let mut name = String::from(*dice.pick(&["", "", "", "", "./", "/", r".\"]));
        let is_sidecar = dice.roll(4) == 0;
        if is_sidecar {
            name.push_str(dice.pick(&["__MACOSX/", r"__MACOSX\"]));
        }
        for part in 0..parts {
            let is_last = part + 1 == parts;
            if is_sidecar && is_last {
                name.push_str("._");
            }
            name.push_str(if dice.roll(25) == 0 { ".." } else { dice.pick(&PARTS) });
            if !is_last {
                name.push_str(dice.pick(&["/", "/", r"\", r"\", "//", "/./"]));
            }
        }
        if !is_sidecar && dice.roll(6) == 0 {
            name.push('/');
        }
        if entries.iter().all(|(taken, _)| *taken != name) {
            let body = if name.ends_with('/') {
                String::new()
            } else {
                format!("#{at}")
            };
            entries.push((name, body));
        }
    }
    entries
}

fn cleaned(name: &str) -> String {
    let parts = name.split(['/', '\\']).filter(|part| !matches!(*part, "" | "."));
    parts.collect::<Vec<_>>().join("/")
}

/// Whether a reader refuses the name, so nobody ever sees it and no edit touches it (#2240).
fn is_refused(name: &str) -> bool {
    let path = cleaned(name);
    path.is_empty() || path.split('/').any(|part| part == "..")
}

fn is_sidecar(name: &str) -> bool {
    cleaned(name).split('/').next() == Some("__MACOSX")
}

fn is_under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// The files and the folders a reader shows for `entries`: a file's path with its
/// contents. The first of a file and a folder at one path wins, the last of two files.
fn shown(entries: &[Entry]) -> (BTreeMap<String, String>, BTreeSet<String>) {
    let mut files = BTreeMap::new();
    let mut folders = BTreeSet::new();
    for (name, body) in entries.iter().filter(|(name, _)| !is_sidecar(name)) {
        let path = cleaned(name);
        if is_refused(name) {
            continue;
        }
        let mut parents: Vec<&str> = path.match_indices('/').map(|(at, _)| &path[..at]).collect();
        if name.ends_with('/') {
            parents.push(&path);
        }
        if parents.iter().any(|parent| files.contains_key(*parent)) {
            continue;
        }
        folders.extend(parents.into_iter().map(str::to_string));
        if !folders.contains(&path) {
            files.insert(path, body.clone());
        }
    }
    (files, folders)
}

/// Whether nothing shows the file stored as `name`, or the sidecar's file, and no newer version of
/// it either: a refused name, one beneath a file, one at a folder's path. The pane counts those as
/// not listed, so no edit touches one (#2240).
fn is_left_out(entries: &[Entry], name: &str) -> bool {
    if is_refused(name) {
        return true;
    }
    let (files, folders) = shown(entries);
    let path = cleaned(name);
    let beneath_a_file = |path: &str| path.match_indices('/').any(|(at, _)| files.contains_key(&path[..at]));
    if is_sidecar(name) {
        let item = path.trim_start_matches("__MACOSX/").replacen("._", "", 1);
        return beneath_a_file(&item);
    }
    !name.ends_with('/') && (beneath_a_file(&path) || folders.contains(&path))
}

/// How many files the pane says the zip holds that it doesn't list.
fn count_left_out(entries: &[Entry]) -> usize {
    let names = entries.iter().map(|(name, _)| name);
    let files = names.filter(|name| !name.ends_with('/') && is_left_out(entries, name));
    let counted = files.filter(|name| is_refused(name) || !is_sidecar(name));
    // A refused name has no path, so it's counted by the name.
    let once: BTreeSet<String> = counted
        .map(|name| if is_refused(name) { name.clone() } else { cleaned(name) })
        .collect();
    once.len()
}

/// The contents of the sidecar the item at `path` wears: the last one there.
fn worn(entries: &[Entry], path: &str) -> Option<String> {
    let sidecar = apple_double::sidecar_entry_name(path);
    let mut at_it = entries.iter().rev().filter(|(name, _)| cleaned(name) == sidecar);
    at_it.next().map(|(_, body)| body.clone())
}

fn write(path: &Path, entries: &[Entry]) {
    let files: Vec<FixtureFile> = entries
        .iter()
        .map(|(name, body)| stored(name, body.as_bytes()))
        .collect();
    std::fs::write(path, build_zip(&files)).expect("write the fixture");
}

fn read(path: &Path) -> Vec<Entry> {
    let mut archive = ZipArchive::new(File::open(path).expect("open the zip")).expect("the zip parses");
    (0..archive.len())
        .map(|at| {
            let mut entry = archive.by_index(at).expect("an entry");
            let mut body = String::new();
            entry.read_to_string(&mut body).expect("read the entry");
            (entry.name().expect("a text name").into_owned(), body)
        })
        .collect()
}

fn index(path: &Path) -> ArchiveIndex {
    let source = std::sync::Arc::new(LocalFileSource::open(path).expect("open the zip"));
    ArchiveIndex::parse(source, ArchiveFormat::Zip, None).expect("the zip browses")
}

/// What the app's reader lists: every file, and every folder.
fn listed(path: &Path) -> (BTreeSet<String>, BTreeSet<String>) {
    let index = index(path);
    let (mut files, mut folders) = (BTreeSet::new(), BTreeSet::new());
    let mut pending = vec![String::new()];
    while let Some(folder) = pending.pop() {
        for node in index.list(&folder).expect("a folder lists") {
            if node.is_dir {
                pending.push(node.path.clone());
                folders.insert(node.path);
            } else {
                files.insert(node.path);
            }
        }
    }
    (files, folders)
}

#[derive(Debug)]
enum Edit {
    Delete(String),
    MoveOut(String),
    Rename(String, String),
    Overwrite(String),
    /// A folder with one file in it, over a file.
    ReplaceByFolder(String),
    Add(String),
}

impl Edit {
    fn changeset(&self) -> Changeset {
        let new_file = |path: String| {
            vec![AddEntry {
                inner_path: path,
                source: AddSource::Bytes(b"new".to_vec()),
            }]
        };
        match self {
            Self::Delete(path) | Self::MoveOut(path) => Changeset {
                deletes: vec![path.clone()],
                deletes_spare_hidden: matches!(self, Self::MoveOut(_)),
                ..Changeset::default()
            },
            Self::Rename(from, to) => Changeset {
                renames: vec![(from.clone(), to.clone())],
                ..Changeset::default()
            },
            Self::Overwrite(path) => Changeset {
                replaced_files: vec![path.clone()],
                adds: new_file(path.clone()),
                ..Changeset::default()
            },
            Self::ReplaceByFolder(path) => Changeset {
                replaced_files: vec![path.clone()],
                mkdirs: vec![path.clone()],
                adds: new_file(format!("{path}/new")),
                ..Changeset::default()
            },
            Self::Add(path) => Changeset {
                adds: new_file(path.clone()),
                ..Changeset::default()
            },
        }
    }

    fn picked(&self) -> &str {
        match self {
            Self::Delete(path)
            | Self::MoveOut(path)
            | Self::Rename(path, _)
            | Self::Overwrite(path)
            | Self::ReplaceByFolder(path)
            | Self::Add(path) => path,
        }
    }

    /// Where the file it brings lands.
    fn brings(&self) -> Option<String> {
        match self {
            Self::Overwrite(path) | Self::Add(path) => Some(path.clone()),
            Self::ReplaceByFolder(path) => Some(format!("{path}/new")),
            Self::Delete(_) | Self::MoveOut(_) | Self::Rename(..) => None,
        }
    }
}

/// An edit of something `entries` shows, which the app would let through.
fn random_edit(dice: &mut Dice, entries: &[Entry]) -> Option<Edit> {
    let (files, folders) = shown(entries);
    let items: Vec<&String> = files.keys().chain(&folders).collect();
    let path = (*items.get(dice.roll(items.len().max(1)))?).clone();
    Some(match dice.roll(6) {
        0 => Edit::Delete(path),
        1 => Edit::MoveOut(path),
        2 if files.contains_key(&path) => Edit::Overwrite(path),
        3 if files.contains_key(&path) => Edit::ReplaceByFolder(path),
        4 if folders.contains(&path) && !items.contains(&&format!("{path}/new")) => Edit::Add(format!("{path}/new")),
        _ => {
            let to = match path.rsplit_once('/') {
                Some((parent, _)) => format!("{parent}/{}", dice.pick(&["a", "b", "new"])),
                None => (*dice.pick(&["a", "b", "new"])).to_string(),
            };
            if items.contains(&&to) {
                return None;
            }
            Edit::Rename(path, to)
        }
    })
}

/// Everything that has to hold once `edit` turned `before` into `after`.
fn check(edit: &Edit, before: &[Entry], after: &[Entry]) -> Result<(), String> {
    let (files, folders) = shown(before);
    let (files_after, _) = shown(after);
    let picked = edit.picked();
    let is_folder = folders.contains(picked);

    // Of the items, exactly what was picked goes.
    let goes = |(name, body): &Entry| -> bool {
        let path = cleaned(name);
        let in_folder = !is_left_out(before, name) && (path == picked || is_under(&path, picked));
        let shows = files.get(&path) == Some(body) || (name.ends_with('/') && folders.contains(&path));
        match edit {
            Edit::Delete(_) if is_folder => in_folder,
            Edit::MoveOut(_) if is_folder => in_folder && shows,
            Edit::Rename(..) | Edit::Add(_) => false,
            _ => files.get(picked) == Some(body),
        }
    };
    let mut expected: Vec<&str> = Vec::new();
    for entry in before.iter().filter(|(name, _)| !is_sidecar(name)) {
        if !goes(entry) {
            expected.push(&entry.1);
        }
    }
    let items = after.iter().filter(|(name, _)| !is_sidecar(name));
    let made = |entry: &Entry| {
        entry.1 == "new" || matches!(edit, Edit::ReplaceByFolder(path) if *entry.0 == format!("{path}/"))
    };
    let items = items.filter(|entry| !made(entry));
    let mut kept: Vec<&str> = items.map(|(_, body)| &**body).collect();
    expected.sort_unstable();
    kept.sort_unstable();
    if kept != expected {
        return Err(format!("the zip keeps {kept:?}, not {expected:?}"));
    }

    // Nobody was told where the files the pane doesn't list are, so each is still there as it was.
    for entry in before.iter().filter(|(name, _)| is_left_out(before, name)) {
        if !after.contains(entry) {
            return Err(format!(
                "{entry:?}, which the pane counts as not listed, is gone or changed"
            ));
        }
    }

    // Every file that showed still does, with its own attributes, where the edit left it.
    for (path, body) in &files {
        let in_pick = path == picked || is_under(path, picked);
        let now_at = match edit {
            Edit::Rename(from, to) if in_pick => format!("{to}{}", &path[from.len()..]),
            _ if in_pick => continue,
            _ => path.clone(),
        };
        if files_after.get(&now_at) != Some(body) {
            return Err(format!("{now_at} shows {:?}, not {body}", files_after.get(&now_at)));
        }
        if worn(after, &now_at) != worn(before, path) {
            return Err(format!("{now_at} has the sidecar {:?}", worn(after, &now_at)));
        }
    }
    if let Some(path) = edit.brings() {
        if files_after.get(&path).map(String::as_str) != Some("new") {
            return Err(format!("{path} shows {:?}, not the new file", files_after.get(&path)));
        }
        if let Some(sidecar) = worn(after, &path) {
            return Err(format!("the new {path} has the sidecar {sidecar}"));
        }
    }
    Ok(())
}

/// Tries `rounds` zips. A flush per edit makes a round some milliseconds, so the
/// tests below share the work and run side by side.
fn try_random_edits(seed: u64, rounds: usize) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("random.zip");
    let mut dice = Dice(seed);
    let (mut applied, mut refused) = (0, 0);
    for _ in 0..rounds {
        let before = random_zip(&mut dice);
        let Some(edit) = random_edit(&mut dice, &before) else {
            continue;
        };
        write(&path, &before);
        let (files, folders) = shown(&before);
        assert_eq!(listed(&path), (files.into_keys().collect(), folders), "{before:?}");
        assert_eq!(index(&path).unlisted_files(), count_left_out(&before), "{before:?}");
        let bytes = std::fs::read(&path).expect("read the original");

        match apply(&path, &edit.changeset(), &NoHooks) {
            Ok(()) => {
                applied += 1;
                let after = read(&path);
                assert_eq!(index(&path).unlisted_files(), count_left_out(&after), "{after:?}");
                if let Err(why) = check(&edit, &before, &after) {
                    panic!("{edit:?}: {why}\n  before: {before:?}\n  after:  {after:?}");
                }
            }
            Err(MutationError::DuplicateEntryName { .. } | MutationError::EntryUnderFile { .. }) => {
                refused += 1;
                assert_eq!(std::fs::read(&path).expect("reread"), bytes, "{edit:?} of {before:?}");
            }
            Err(other) => panic!("{edit:?} of {before:?}: {other:?}"),
        }
    }
    assert!(
        applied > rounds / 2 && refused < rounds / 10,
        "{applied} applied, {refused} refused"
    );
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_1() {
    try_random_edits(0x2379, 100);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_2() {
    try_random_edits(0x0591, 100);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_3() {
    try_random_edits(0x2380, 100);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_4() {
    try_random_edits(0x2313, 100);
}
