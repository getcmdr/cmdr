//! Random edits of random zips whose names clash: several spellings of one path,
//! a file and a folder of one name, implied folders, composed and decomposed
//! accents, letter case, names that climb or nest too deep, `\` and old
//! encodings, links, and whatever `__MACOSX` can hold. Whatever the zip, an edit
//! changes what was picked and nothing else, what it writes shows, and a refused
//! edit leaves the zip byte-identical (#2379) and had a reason to be refused.
//!
//! What a zip shows is worked out by the tests' own [`shown`], and what an edit
//! makes of it by [`edited`], ❌ never by asking the code under test which entry is behind
//! a path.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use super::*;

#[path = "mutator_random_zips_model_test.rs"]
mod model;
use model::*;

/// An edit as the app would ask for it, with the entries it means, by their place in the zip.
#[derive(Debug, Default)]
struct Edit {
    /// What the edit takes away: a file's entry, or a folder's.
    gone: BTreeSet<usize>,
    deletes: Vec<String>,
    is_move_out: bool,
    replaced_files: Vec<String>,
    /// The entry a new file takes the place of.
    replaces: BTreeMap<String, usize>,
    rename: Option<(String, String)>,
    mkdirs: Vec<String>,
    adds: Vec<String>,
}

impl Edit {
    fn changeset(&self, any_folder: &Path) -> Changeset {
        let new_file = |path: &String| AddEntry {
            inner_path: path.clone(),
            source: AddSource::Bytes(b"new".to_vec()),
        };
        Changeset {
            deletes: self.deletes.clone(),
            deletes_spare_hidden: self.is_move_out,
            replaced_files: self.replaced_files.clone(),
            renames: self.rename.clone().into_iter().collect(),
            mkdir_sources: self
                .mkdirs
                .iter()
                .map(|dir| (dir.clone(), any_folder.to_path_buf()))
                .collect(),
            mkdirs: self.mkdirs.clone(),
            adds: self.adds.iter().map(new_file).collect(),
            ..Changeset::default()
        }
    }

    /// Notes everything of the item at `path` as gone: a file alone, ❌ never with what's stored
    /// beneath it, or a folder with all that the pane shows in it, and, but for a move out, the
    /// older versions of its files.
    fn takes(&mut self, entries: &[Entry], view: &Shown, path: &str) {
        if let Some(at) = view.files.get(path) {
            self.gone.insert(*at);
            return;
        }
        let was = shown(entries);
        for (at, entry) in entries.iter().enumerate() {
            let its_path = cleaned(&entry.name);
            let shows = match entry.kind {
                Kind::Folder => view.folders.contains(&its_path),
                _ => view.files.get(&its_path) == Some(&at),
            };
            if !in_macosx(&entry.name)
                && is_at_or_under(&its_path, path)
                && !was.leaves_out(entry)
                && (shows || !self.is_move_out)
            {
                self.gone.insert(at);
            }
        }
    }
}

/// A copy into a zip, planned as the app does (`cmdr-operations`' `copy_into_plan.rs`), every clash
/// answered with Overwrite.
struct CopyInto<'a> {
    entries: &'a [Entry],
    /// The zip without the files a folder replaced, and what it shows.
    left: Vec<Entry>,
    view: Shown,
    edit: Edit,
    /// Where the files and folders so far land. A second one there isn't this test's to resolve.
    claimed: BTreeSet<String>,
}

impl CopyInto<'_> {
    fn file(&mut self, path: String) {
        let edit = &mut self.edit;
        if !self.claimed.insert(path.clone()) {
            return;
        }
        if self.view.folders.contains(&path) {
            edit.deletes.push(path.clone());
            edit.takes(self.entries, &self.view, &path);
        } else if let Some(at) = self.view.files.get(&path) {
            edit.replaced_files.push(path.clone());
            edit.replaces.insert(path.clone(), *at);
            edit.gone.insert(*at);
        }
        edit.adds.push(path);
    }

    fn folder(&mut self, path: &str) {
        if !self.claimed.insert(path.to_string()) {
            return;
        }
        if let Some(at) = self.view.files.get(path) {
            self.edit.replaced_files.push(path.to_string());
            self.edit.gone.insert(*at);
            // Its place stays taken, by nothing anyone could see.
            self.left[*at].name.clear();
            self.view = shown(&self.left);
        }
        if !self.view.folders.contains(path) {
            self.edit.mkdirs.push(path.to_string());
        }
    }
}

fn joined(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_string()
    } else {
        format!("{folder}/{name}")
    }
}

/// An edit of something `entries` shows, which the app would let through.
fn random_edit(dice: &mut Dice, entries: &[Entry]) -> Option<Edit> {
    let view = shown(entries);
    let items: Vec<String> = view.items().into_iter().cloned().collect();
    if items.is_empty() {
        return None;
    }
    let new_names = ["a", "b", "A", "é", "表", "new", "mimetype"];
    let mut edit = Edit::default();
    match dice.roll(5) {
        kind @ 0..2 => {
            edit.is_move_out = kind == 1;
            for _ in 0..*dice.pick(&[1, 1, 2, 3]) {
                let path = dice.pick(&items);
                if !edit.deletes.contains(path) {
                    edit.takes(entries, &view, path);
                    edit.deletes.push(path.clone());
                }
            }
        }
        2 => {
            let from = dice.pick(&items);
            let parent = from.rsplit_once('/').map_or("", |(parent, _)| parent);
            let to = joined(parent, dice.pick(&new_names));
            if view.has(&to) {
                return None;
            }
            edit.rename = Some((from.clone(), to));
        }
        _ => {
            let folders: Vec<&str> = std::iter::once("")
                .chain(view.folders.iter().map(String::as_str))
                .collect();
            let into = dice.pick(&folders).to_string();
            let mut copy = CopyInto {
                entries,
                left: entries.to_vec(),
                view,
                edit,
                claimed: BTreeSet::new(),
            };
            for _ in 0..1 + dice.roll(2) {
                let path = joined(&into, dice.pick(&new_names));
                if copy.claimed.contains(&path) {
                    continue;
                }
                if dice.one_in(2) {
                    copy.file(path);
                    continue;
                }
                copy.folder(&path);
                for _ in 0..dice.roll(3) {
                    let child = joined(&path, dice.pick(&new_names));
                    if dice.one_in(3) {
                        copy.folder(&child);
                    } else {
                        copy.file(child);
                    }
                }
            }
            edit = copy.edit;
        }
    }
    Some(edit)
}

/// `name` with the last part of `from`, which it's at or under, replaced by the last part of `to`.
fn renamed(name: &str, from: &str, to: &str) -> String {
    let mut left = from.split('/').count();
    let mut out = String::new();
    for piece in name.split_inclusive(['/', '\\']) {
        let part = piece.trim_end_matches(['/', '\\']);
        let counts = !matches!(part, "" | ".");
        left = left.saturating_sub(usize::from(counts && left > 0));
        if counts && left == 0 {
            let at = out.len();
            out.push_str(to.rsplit('/').next().expect("a name"));
            out.push_str(&piece[part.len()..]);
            out.push_str(&name[at + piece.len()..]);
            return out;
        }
        out.push_str(piece);
    }
    panic!("{name} isn't under {from}");
}

/// What `edit` has to make of `before`, and where each entry of it goes: an entry that isn't
/// picked stays as stored, in its place.
fn edited(before: &[Entry], edit: &Edit) -> (Vec<Entry>, HashMap<usize, usize>) {
    let view = shown(before);
    // The sidecars an item at `path` takes along: every one at its name, or only the one it wears
    // when an older version of it stays behind.
    let sidecars_of = |path: &str| -> Vec<usize> {
        let stays_behind = |(at, entry): (usize, &Entry)| {
            view.files.get(path).is_some_and(|shown| *shown != at)
                && entry.kind != Kind::Folder
                && cleaned(&entry.name) == path
        };
        if before.iter().enumerate().any(stays_behind) {
            return worn(before, path).into_iter().collect();
        }
        let sidecar = sidecar_path(path);
        (0..before.len())
            .filter(|at| cleaned(&before[*at].name) == sidecar)
            .collect()
    };
    let sidecars_in = |folder: &str| -> Vec<usize> {
        let folder = format!("__MACOSX/{folder}");
        let goes = |at: &usize| is_at_or_under(&cleaned(&before[*at].name), &folder) && !view.leaves_out(&before[*at]);
        (0..before.len()).filter(goes).collect()
    };
    let every_sidecar_at = |path: &str| -> Vec<usize> {
        let sidecar = sidecar_path(path);
        (0..before.len())
            .filter(|at| cleaned(&before[*at].name) == sidecar)
            .collect()
    };

    let mut gone = edit.gone.clone();
    for path in edit.deletes.iter().chain(&edit.replaced_files) {
        gone.extend(sidecars_of(path));
    }
    for path in edit.deletes.iter().filter(|path| !view.files.contains_key(*path)) {
        gone.extend(sidecars_in(path));
    }
    for path in edit.adds.iter().chain(&edit.mkdirs) {
        gone.extend(every_sidecar_at(path));
    }
    let mut names: HashMap<usize, String> = HashMap::new();
    if let Some((from, to)) = &edit.rename {
        gone.extend(every_sidecar_at(to));
        gone.extend(sidecars_in(to));
        for at in sidecars_of(from) {
            names.insert(at, renamed(&before[at].name, &sidecar_path(from), &sidecar_path(to)));
        }
        if let Some(at) = view.files.get(from) {
            names.insert(*at, renamed(&before[*at].name, from, to));
        } else {
            for at in sidecars_in(from) {
                let (from, to) = (format!("__MACOSX/{from}"), format!("__MACOSX/{to}"));
                names.insert(at, renamed(&before[at].name, &from, &to));
            }
            for (at, entry) in before.iter().enumerate() {
                if is_at_or_under(&cleaned(&entry.name), from) && !view.leaves_out(entry) {
                    names.insert(at, renamed(&entry.name, from, to));
                }
            }
        }
    }

    let stays_as = |name: &[u8]| {
        let mut stay = before
            .iter()
            .enumerate()
            .filter(|(at, _)| !gone.contains(at) && !names.contains_key(at));
        stay.any(|(_, entry)| entry.raw == name)
    };
    let new = |name: String, kind| Entry {
        raw: name.clone().into_bytes(),
        name,
        kind,
        body: if kind == Kind::Folder {
            String::new()
        } else {
            "new".to_string()
        },
    };
    // The first entry of an EPUB or an OpenDocument file.
    let is_leading = |path: &&String| *path == "mimetype";
    let mut after: Vec<Entry> = Vec::new();
    after.extend(
        edit.adds
            .iter()
            .filter(is_leading)
            .map(|path| new(path.clone(), Kind::File)),
    );
    let mut now_at = HashMap::new();
    for (at, entry) in before.iter().enumerate() {
        let brings = edit
            .replaces
            .iter()
            .find(|(path, replaced)| **replaced == at && !is_leading(path));
        if let Some((path, _)) = brings {
            // A name nobody saw is taken, so the new file takes the one the old file had.
            let name = if stays_as(path.as_bytes()) { &entry.name } else { path };
            after.push(new(name.clone(), Kind::File));
        }
        if gone.contains(&at) {
            continue;
        }
        now_at.insert(at, after.len());
        after.push(match names.get(&at) {
            Some(name) if *name != entry.name => Entry {
                name: name.clone(),
                raw: name.clone().into_bytes(),
                ..entry.clone()
            },
            _ => entry.clone(),
        });
    }
    after.extend(edit.mkdirs.iter().map(|dir| new(format!("{dir}/"), Kind::Folder)));
    let last = edit
        .adds
        .iter()
        .filter(|path| !is_leading(path) && !edit.replaces.contains_key(*path));
    after.extend(last.map(|path| new(path.clone(), Kind::File)));
    (after, now_at)
}

/// Everything that has to hold once `edit` turned `before` into `after`, each entry that stayed now
/// at its place in `now_at`.
fn check(edit: &Edit, before: &[Entry], after: &[Entry], now_at: &HashMap<usize, usize>) -> Result<(), String> {
    let mut names = BTreeSet::new();
    if let Some(twice) = after.iter().find(|entry| !names.insert(&entry.raw)) {
        return Err(format!("{twice:?} has another entry's name"));
    }
    let (was, is) = (shown(before), shown(after));
    let moved = |path: &str| match &edit.rename {
        Some((from, to)) if is_at_or_under(path, from) => format!("{to}{}", &path[from.len()..]),
        _ => path.to_string(),
    };
    // Every file that showed still does, with its own attributes, where the edit left it.
    for (path, at) in was.files.iter().filter(|(_, at)| now_at.contains_key(at)) {
        let path_now = moved(path);
        if is.files.get(&path_now) != now_at.get(at) {
            return Err(format!("{path_now} doesn't show {:?}", before[*at]));
        }
        let sidecar = worn(before, path).map(|at| now_at.get(&at).copied());
        if sidecar.unwrap_or_default() != worn(after, &path_now) || sidecar == Some(None) {
            return Err(format!("{path_now} lost its sidecar, or got another one"));
        }
    }
    // So does every folder the zip has an entry for.
    for (at, entry) in before.iter().enumerate().filter(|(at, _)| now_at.contains_key(at)) {
        let path = cleaned(&entry.name);
        if entry.kind == Kind::Folder && was.folders.contains(&path) && !is.folders.contains(&moved(&path)) {
            return Err(format!("the folder {:?} doesn't show", before[at]));
        }
    }
    // Nobody was told where the files the pane doesn't list are, so each is still there as it was,
    // unless somebody saw it once the file above it was replaced.
    for (at, entry) in before.iter().enumerate() {
        let stayed = now_at.get(&at).is_some_and(|now| after[*now] == *entry);
        if was.leaves_out(entry) && !stayed && !edit.gone.contains(&at) && !is_sidecar_of_a_pick(edit, entry) {
            return Err(format!(
                "{entry:?}, which the pane counts as not listed, is gone or changed"
            ));
        }
        // And no new file reads as a newer version of one, which nothing would count.
        let path = cleaned(&entry.name);
        if was.leaves_out(entry) && stayed && edit.adds.contains(&path) && !edit.replaces.contains_key(&path) {
            return Err(format!("{entry:?} is out of sight behind the new {path}"));
        }
    }
    for path in &edit.adds {
        if is.files.get(path).is_none_or(|at| after[*at].body != "new") {
            return Err(format!("{path} doesn't show the new file"));
        }
        if worn(after, path).is_some() {
            return Err(format!("the new {path} has a sidecar"));
        }
    }
    match edit.mkdirs.iter().find(|dir| !is.folders.contains(*dir)) {
        Some(dir) => Err(format!("the new folder {dir} doesn't show")),
        None => Ok(()),
    }
}

/// Whether `entry` is the sidecar of something the edit takes or brings.
fn is_sidecar_of_a_pick(edit: &Edit, entry: &Entry) -> bool {
    let paths = edit
        .deletes
        .iter()
        .chain(&edit.replaced_files)
        .chain(&edit.adds)
        .chain(&edit.mkdirs);
    let paths = paths.chain(edit.rename.iter().flat_map(|(from, to)| [from, to]));
    let path = cleaned(&entry.name);
    paths.into_iter().any(|picked| path == sidecar_path(picked))
}

/// Tries 100 zips, or as many as `CMDR_RANDOM_ZIPS` says. A flush per edit makes a round some
/// milliseconds, so the tests below share the work and run side by side.
fn try_random_edits(seed: u64) {
    let rounds = std::env::var("CMDR_RANDOM_ZIPS").map_or(100, |rounds| rounds.parse().expect("a number of zips"));
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("random.zip");
    let mut dice = Dice(seed);
    let (mut applied, mut refused) = (0, 0);
    for _ in 0..rounds {
        let before = random_zip(&mut dice);
        let Some(edit) = random_edit(&mut dice, &before) else {
            continue;
        };
        let bytes = zip_of(&before);
        std::fs::write(&path, &bytes).expect("write the fixture");
        check_the_reader(&path, &before);
        let (after, now_at) = edited(&before, &edit);
        let verdict = check(&edit, &before, &after, &now_at);

        let result = apply(&path, &edit.changeset(tmp.path()), &NoHooks);
        let what = format!("{edit:?}\n  before: {before:?}\n  should be: {after:?}");
        match (result, verdict) {
            (Ok(()), Ok(())) => {
                applied += 1;
                let stored = |entry: &Entry| (entry.raw.escape_ascii().to_string(), entry.kind, entry.body.clone());
                assert_eq!(read(&path), after.iter().map(stored).collect::<Vec<_>>(), "{what}");
                check_the_reader(&path, &after);
            }
            (
                Err(
                    MutationError::DuplicateEntryName { .. }
                    | MutationError::EntryUnderFile { .. }
                    | MutationError::EntryNameRefused { .. },
                ),
                Err(_),
            ) => {
                refused += 1;
                assert_eq!(std::fs::read(&path).expect("reread"), bytes, "{what}");
            }
            (Ok(()), Err(why)) => panic!("{why}, and nothing refused {what}"),
            (Err(err), Ok(())) => panic!("{err:?} for nothing: {what}"),
            (Err(err), Err(why)) => panic!("{err:?}, where {why}: {what}"),
        }
    }
    assert!(
        applied > rounds / 2 && refused < rounds / 10,
        "{applied} applied, {refused} refused"
    );
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_1() {
    try_random_edits(0x2379);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_2() {
    try_random_edits(0x0591);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_3() {
    try_random_edits(0x2380);
}

#[test]
fn a_random_edit_changes_what_was_picked_and_nothing_else_4() {
    try_random_edits(0x2313);
}

/// A clash too rare for the dice: a zip can mark a folder by its mode alone, so its entry has a
/// file's name. Out of sight behind the file `mimetype`, it has the very name the new `mimetype`
/// takes, and the `zip` crate's own refusal is no answer for a person.
#[test]
fn a_new_file_never_meets_a_folder_entry_at_its_very_name() {
    let entry = |name: &str, kind, body: &str| Entry {
        name: name.to_string(),
        raw: name.as_bytes().to_vec(),
        kind,
        body: body.to_string(),
    };
    let before = [
        entry("./mimetype", Kind::File, "a file"),
        entry("mimetype", Kind::Folder, ""),
    ];
    let edit = Edit {
        replaced_files: vec!["mimetype".to_string()],
        adds: vec!["mimetype".to_string()],
        ..Edit::default()
    };
    let tmp = tempfile::tempdir().expect("tempdir");
    let path = tmp.path().join("a.zip");
    std::fs::write(&path, zip_of(&before)).expect("write the fixture");
    check_the_reader(&path, &before);

    let result = apply(&path, &edit.changeset(tmp.path()), &NoHooks);

    assert!(
        matches!(&result, Err(MutationError::DuplicateEntryName { name: Some(name) }) if name == "mimetype"),
        "{result:?}"
    );
    assert_eq!(std::fs::read(&path).expect("reread"), zip_of(&before));
}
